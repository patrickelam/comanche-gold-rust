use super::*;
use crate::object::object_flags;
use cg_mission::{
    oracle_angle_degrees_signed as degrees,
    oracle_angle_turn_fraction as turn_fraction,
    position_units_for_feet as feet,
};

/// NPC helicopter constants byte-decoded from the HELO tick. Ranges are
/// object-position units; attitude constants use full-circle 2^32 units.
const AIR_ROUTE_CAPTURE_RANGE: i64 = feet(500);
pub(super) const AIR_ENGAGEMENT_COLLECTIVE: u8 = 145;
pub(super) const AIR_ROUTE_COLLECTIVE: u8 = 195;
const AIR_FAST_ROUTE_COLLECTIVE: u8 = 200;
const AIR_FALLBACK_COLLECTIVE: u8 = 205;
const AIR_CLEAR_DESCENT_COLLECTIVE: u8 = 135;
const AIR_ESCAPE_COLLECTIVE: u8 = 255;
pub(super) const AIR_ROTOR_RAIL_MAX: u32 = 1 << 30;
pub(super) const AIR_ROTOR_RAIL_STEP: i32 = 1 << 21;
const AIR_GEAR_RAIL_MAX: u32 = 5 << 28;
pub(super) const AIR_GEAR_RAIL_STEP: i32 = 1 << 24;
pub(super) const AIR_ROUTE_PITCH: u8 = 236;
pub(super) const AIR_FAST_ROUTE_PITCH: u8 = 226;
const AIR_TARGET_CLOSE_RANGE: i64 = feet(200);
const AIR_TARGET_FAR_RANGE: i64 = feet(1_100);
// WING engagement range classes byte-decoded from the `wing_move_tick`
// target branch at 0045c31f..0045c338: bit-`0x20`-clear targets use the
// smaller pair, bit-`0x20`-set (priority) targets the wider pair.
const WING_TARGET_CLOSE_RANGE: i64 = feet(100);
const WING_TARGET_FAR_RANGE: i64 = feet(800);
const WING_PRIORITY_TARGET_CLOSE_RANGE: i64 = feet(200);
const WING_PRIORITY_TARGET_FAR_RANGE: i64 = feet(1_100);
/// Command-5 destination magnitude at 0045c076: full high-32 product with
/// no final doubling, so the effective standoff is half this constant at
/// full sine/cosine amplitude.
const WING_FORMATION_DISTANCE: i64 = feet(2_800);
/// Continuously recomputed leader-relative reference for commands other
/// than 5/7/8: the leader heading rotated by five-sixteenths of a turn
/// (byte value `0x50000000`) scaled by the smaller constant.
const WING_ECHELON_DISTANCE: i64 = feet(400);
const WING_ECHELON_ANGLE: u32 = turn_fraction(5, 16);
/// Targetless steering byte pairs at 0045c5f4..0045c63a: the loiter/arrival
/// range, the far-range selector, and the near/far speed words whose low
/// byte is control byte 1 and high byte control byte 3.
const WING_NAV_LOITER_RANGE: u32 = feet(150) as u32 + 1;
const WING_NAV_FAR_RANGE: u32 = feet(800) as u32 - 1;
const WING_NAV_NEAR_SPEED: u16 = (195 << 8) | 235;
const WING_NAV_FAR_SPEED: u16 = (230 << 8) | 213;
/// Scan class bias preloaded by the `004502ec`/`004502d6` entries into one
/// of the two scanner bonus cells.
const WING_SCAN_CLASS_BONUS: u32 = feet(4_000) as u32;
const WING_ENGAGEMENT_PROPULSION: u8 = 135;
const WING_FALLBACK_PROPULSION: u8 = 205;
// Byte-pinned at 0045cac9: the WING auxiliary/stores rail steps by
// 0x01000000, four times the value used by the rotor rail.
const WING_AUX_RAIL_STEP: i32 = 1 << 24;
const AIR_TERRAIN_NEAR_MARGIN: i64 = feet(15);
const AIR_TERRAIN_FAR_MARGIN: i64 = feet(12);
const AIR_TERRAIN_CLEARANCE: i64 = feet(110);
const AIR_TERRAIN_OBSTACLE: u32 = feet(10) as u32;
/// CHIN retunes of the same lanes (spec §5.2): both collective writes are
/// 250, the clearance compare borrows the shared approach bound, the deep
/// probes add a larger altitude bias, and the escape pick is heavier.
const CHIN_ENGAGEMENT_COLLECTIVE: u8 = 250;
const CHIN_FALLBACK_COLLECTIVE: u8 = 250;
const CHIN_TERRAIN_FAR_MARGIN: i64 = feet(50);
const CHIN_TERRAIN_CLEARANCE: i64 = feet(200);
const CHIN_TERRAIN_OBSTACLE: u32 = feet(20) as u32;
const AIR_ELEVATION_CLAMP: i32 = degrees(25);
// AIRP control-byte constants byte-decoded from verb 0x45cedf..0x45d914.
const AIRP_ENGAGEMENT_COLLECTIVE: u8 = 225;
pub(super) const AIRP_ROUTE_COLLECTIVE: u8 = 235;
const AIRP_ABOVE_VICTIM_PITCH: u8 = 10;
const AIRP_BELOW_VICTIM_COLLECTIVE: u8 = 195;
const AIRP_BELOW_VICTIM_PITCH: u8 = 246;
const AIRP_DEEP_CLEARANCE_COLLECTIVE: u8 = 200;
/// 0x45d371: probe-1 clearance below which the ×32 lookahead is skipped
/// without the deep-clearance collective write.
const AIRP_DEEP_CLEARANCE: u32 = feet(250) as u32;
/// 0x45d32d: uniform +bias added to each packed-cell lookahead sample.
const AIRP_TERRAIN_MARGIN: u32 = feet(20) as u32;
/// 0x45d183: out-of-cone engagements only steer when at/above this range.
const AIRP_FAR_TURN_RANGE: u32 = feet(1_400) as u32;
/// 0x45d2cf: waypoint capture threshold on the octagonal range magnitude.
const AIRP_ROUTE_CAPTURE_RANGE: u32 = feet(500) as u32;
/// 0x45d6eb: level-0 clearance cap for the AIRP headroom/lift product.
const AIRP_HEADROOM_CEILING: u32 = feet(110) as u32;
/// 0x45d68d: altitude above which non-descending vy is halved each tick.
const AIRP_HIGH_ALTITUDE: i64 = 192 * crate::flight::CELL_UNITS as i64;
/// 0x45cf1f: airborne death burst - eight CHUNK constructors, then AIRBOOM.
const AIRP_AIRBORNE_DEATH_CHUNKS: usize = 8;
/// 0x4a9f60: hitpoint lane written by the type-7 round constructor.
const AIRP_ROUND_HITPOINTS: i64 = 51;

/// NPC aircraft move verbs. CHIN shares the HELO brain in the oracle but
/// carries its own tuning constants (ai-aircraft-spec §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AircraftMoveVerb {
    Helo,
    Wing,
    Chin,
    /// Fixed-wing AI aircraft verb 0x45cedf..0x45d914: ballistic flight
    /// model, eight-byte packed control record at DAT_0046ed80, and a
    /// two-branch verb-owned death.
    Airp,
}

impl AircraftMoveVerb {
    pub fn from_move_verb(verb: &str) -> Option<Self> {
        match verb.to_ascii_uppercase().as_str() {
            "HELO" => Some(Self::Helo),
            "WING" => Some(Self::Wing),
            "CHIN" => Some(Self::Chin),
            "AIRP" => Some(Self::Airp),
            _ => None,
        }
    }

    /// Helicopter-family verbs run the shared HELO/CHIN byte skeleton; the
    /// fixed-wing verbs (WING, AIRP) take their own bodies.
    fn is_rotor(self) -> bool {
        !matches!(self, AircraftMoveVerb::Wing | AircraftMoveVerb::Airp)
    }
}

/// Persistent NPC helicopter control ai_state - the independent representation
/// of the oracle's eight-byte per-object control record plus route/AI flag,
/// target links, actuator direction bits, and positional ammunition lanes.
/// The decision producer writes `control` on its cadence; the physics
/// consumer reads exactly those bytes every tick.
#[derive(Debug, Clone, Copy)]
pub struct AircraftAiState {
    pub move_verb: AircraftMoveVerb,
    /// DAT_0046bd80: compiled waypoint index; zero means no active route.
    pub route: u8,
    /// DAT_0046c580: capability/control byte. Bit 0x08 is hold-fire; bit
    /// 0x20 selects finite ordnance accounting rather than permission.
    pub control: u8,
    /// DAT_0046ed80 analogue: persistent packed control bytes.
    pub controls: crate::replay::OracleControlFrame,
    /// DAT_0048ad80 analogue: current target object.
    pub target: Option<ObjectId>,
    pub previous_target: Option<ObjectId>,
    /// Positional ammunition lanes for modes 1/2/3: rockets, Stingers,
    /// Hellfire-family rounds. Defaults are the common object-init values.
    pub ammo: [u8; 3],
    /// DAT_004a3580 actuator direction bits used by the rotor/gear rails.
    rotor_reversing: bool,
    pub(super) gear_reversing: bool,
    hardpoint_parity: bool,
    /// DAT_00490d80 analogue in the HELO target branch: last horizontal
    /// octagonal target range. WING reuses the same independent field for
    /// engagement range; its separate auxiliary propulsion rail is below.
    pub target_range: u32,
    /// WING-only auxiliary propulsion rail (`DAT_00490d80` in the oracle's
    /// fixed-wing tick). It advances with actuator bit 0x04 and uses the
    /// same unsigned endpoint domain as the primary rail.
    pub wing_aux_rail: i32,
    wing_aux_reversing: bool,
    /// WING DAT_004a6d80 analogue: mode-0 cannon-fire noise. An accepted
    /// shot writes 4 and even object-phase ticks decrement it while nonzero.
    pub cannon_noise: u8,
    /// DAT_004a6580 analogue: last-tick snapshot of packed-control byte 6,
    /// refreshed in the actuator block after the auxiliary and rotor rails
    /// are serviced and before the gear rail. Rail-edge positional sounds
    /// compare the live byte against this copy.
    pub(super) control6_prev: u8,
    /// DAT_004a7580 analogue: the AIRP tick's fire-timer byte. The weapon
    /// block at 0045d5d2 writes 4 on every accepted shot; the byte is
    /// decremented on global-phase `& 3 == 0` ticks while nonzero.
    pub airp_fire_timer: u8,
}

impl AircraftAiState {
    pub(super) fn new(move_verb: AircraftMoveVerb, route: u8, control: u8) -> Self {
        AircraftAiState {
            move_verb,
            route,
            control,
            controls: crate::replay::OracleControlFrame::default(),
            target: None,
            previous_target: None,
            ammo: [32, 6, 10],
            rotor_reversing: false,
            gear_reversing: false,
            hardpoint_parity: false,
            target_range: 0,
            wing_aux_rail: 0,
            wing_aux_reversing: false,
            control6_prev: 0,
            cannon_noise: 0,
            airp_fire_timer: 0,
        }
    }

    /// Reconstruct the presentation-visible channel of an aircraft AI lane.
    /// Hidden actuator mechanics intentionally start neutral: they are not
    /// presentation authority and are never consumed through this type by
    /// simulation code. This constructor exists so a host-side read-only
    /// world replica can use the same typed view as a local sim.
    #[allow(clippy::too_many_arguments)]
    pub fn presentation_snapshot(
        move_verb: AircraftMoveVerb,
        route: u8,
        control: u8,
        controls: crate::replay::OracleControlFrame,
        target: Option<ObjectId>,
        ammo: [u8; 3],
        target_range: u32,
        wing_aux_rail: i32,
        cannon_noise: u8,
        airp_fire_timer: u8,
    ) -> Self {
        let mut state = Self::new(move_verb, route, control);
        state.controls = controls;
        state.target = target;
        state.ammo = ammo;
        state.target_range = target_range;
        state.wing_aux_rail = wing_aux_rail;
        state.cannon_noise = cannon_noise;
        state.airp_fire_timer = airp_fire_timer;
        state
    }
}

/// WING-tail detection signature at 0045cc27..0045cc96. Unlike caseD this
/// branch has no gear-rail term and no special-command suppression input: the
/// rail contribution is three times DAT_00490d80, or the fixed EFAMS override
/// 0xc0000000 before the shared unsigned `>> 6`. Cannon noise adds the WING
/// constant 0x010aaa68. Height above terrain is the same wrapping dword
/// clearance lane used by the lift calculation immediately below it.
pub(super) fn wing_detection_radius(
    object_radius: u32,
    height_above_terrain: i64,
    aux_rail: u32,
    efams: bool,
    cannon_signature_active: bool,
) -> u32 {
    let height_lane = height_above_terrain as u32;
    let altitude_excess = if height_lane >= feet(32) as u32 {
        height_lane - feet(32) as u32
    } else {
        0
    };
    let altitude_term = altitude_excess.wrapping_mul(8);
    let mut detection_radius = object_radius << 6;
    let altitude_delta = altitude_term.wrapping_sub(feet(1_600) as u32);
    if altitude_term < feet(1_600) as u32 {
        detection_radius = detection_radius.wrapping_add(altitude_delta);
    }
    let rail_term = if efams {
        3u32 << 30
    } else {
        aux_rail.wrapping_mul(3)
    };
    detection_radius = detection_radius.wrapping_add(rail_term >> 6);
    if cannon_signature_active {
        detection_radius = detection_radius.wrapping_add(feet(200) as u32);
    }
    detection_radius
}

/// AIRP-tail detection signature at 0x45d6de..0x45d717: object collision
/// radius << 6 plus the shared clearance*8 - 0x42aa9a0 altitude penalty
/// while under the bound. Unlike HELO's radius*0x50 there is no other term.
pub(super) fn airp_detection_radius(object_radius: u32, height_above_terrain: i64) -> u32 {
    let altitude_term = (height_above_terrain as u32).wrapping_mul(8);
    let mut detection_radius = object_radius << 6;
    if altitude_term < feet(800) as u32 {
        detection_radius = detection_radius
            .wrapping_add(altitude_term.wrapping_sub(feet(800) as u32));
    }
    detection_radius
}

/// NPC HELO-tail detection signature at 00459c49..00459c65 (with the identical
/// sibling writer at 0045bb20..0045bb3a). Unlike the WING variant there is no
/// rail, EFAMS, or cannon contribution: the lane is the object collision radius
/// times 0x50, plus the shared `clearance*8 - 0x42aa9a0` altitude penalty when
/// clearance*8 is below that bound. Height above terrain is the same wrapping
/// dword clearance lane used by the lift calculation immediately below it.
pub(super) fn helo_detection_radius(object_radius: u32, height_above_terrain: i64) -> u32 {
    let altitude_term = (height_above_terrain as u32).wrapping_mul(8);
    let mut detection_radius = object_radius.wrapping_mul(80);
    if altitude_term < feet(800) as u32 {
        detection_radius = detection_radius
            .wrapping_add(altitude_term.wrapping_sub(feet(800) as u32));
    }
    detection_radius
}

/// Apply the shared terrain-escape response: a climb impulse plus one
/// master-RNG draw whose low bytes become roll/pitch noise. The draw remains
/// inside this helper so both HELO and WING consume the shared stream at the
/// same point in their terrain branches.
fn apply_terrain_escape_response(
    object: &mut crate::object::Object,
    ai_state: &mut AircraftAiState,
    terrain_excess: u32,
    rng: &mut u32,
) {
    // CHIN halves the climb impulse at 0x45b74a (`shr edx, 7`) versus the
    // shared `shr edx, 6` used by HELO at 0x459875 and WING.
    let climb_shift = match ai_state.move_verb {
        AircraftMoveVerb::Chin => 7,
        _ => 6,
    };
    object.vy += i64::from((terrain_excess >> climb_shift) as i32);
    // CHIN retunes the escape threshold and the climb bias pick at the
    // corresponding bytes (0045b74f..0045b787): 0x0c/0x02 for CHIN versus
    // the shared 0x0f/0x04 used by HELO and WING.
    let bias = match ai_state.move_verb {
        AircraftMoveVerb::Chin if terrain_excess >= CHIN_TERRAIN_OBSTACLE => 12,
        AircraftMoveVerb::Chin => 2,
        _ if terrain_excess >= AIR_TERRAIN_OBSTACLE => 15,
        _ => 4,
    };
    let random = cg_mission::ai::advance_oracle_rng(rng);
    let roll_noise = i32::from((random as u8 as i8) >> 5);
    let pitch_noise = i32::from(((random >> 8) as u8 as i8) >> 5);
    ai_state.controls.bytes[3] = AIR_ESCAPE_COLLECTIVE;
    ai_state.controls.bytes[0] = roll_noise as u8;
    ai_state.controls.bytes[1] = (pitch_noise + bias) as u8;
}

/// Object-loop integration arm for player and non-route-AI NPC helicopters.
/// This helper is a split-borrow extraction: it consumes only the object,
/// flight services, input/replay control sources, actuator pulses, tick,
/// collision switch, wind vector, and master RNG needed by the arm.
pub(super) fn integrate_helicopter_object_arm(
    object: &mut crate::object::Object,
    is_player: bool,
    flight_services: &FlightServices,
    player_flight_input: FlightInput,
    altitude_lock: bool,
    oracle: Option<crate::replay::OracleControlFrame>,
    gear_toggle: bool,
    rotor_toggle: bool,
    sim_tick: i64,
    collisions_enabled: bool,
    wind_x: i32,
    wind_z: i32,
    wind_rng: &mut u32,
    mission_ended: bool,
    control_record: Option<&mut crate::replay::OracleControlFrame>,
    // Bilinear terrain sampler (oracle 0042caf6) for the contact path's
    // `ground_contact_align` probes - the same reader the AI contact and
    // spawn hooks use, kept distinct from `flight_services.terrain_height`'s packed-cell
    // lane. `None` falls back to the flight services probe.
    ground_contact_height: Option<&dyn Fn(i32, i32) -> i32>,
    // Type-record +0x9c upper vertical extent for the oracle water
    // full-submersion test.
    case_d_upper_extent: i64,
    // Pre-arm FUN_0044fccd result on the tick's entry lanes. The arm
    // applies it only inside the airborne arm - the contact path never
    // reaches the oracle's collision region.
    case_d_collision: Option<crate::helicopter_dynamics::CaseDObjectCollision>,
    // Player-aircraft behavioral profile. The Comanche values reproduce
    // oracle behavior bit-exactly; other airframes deviate by design.
    vehicle: &crate::vehicle::VehicleProfile,
) {
    let input = if is_player {
        player_flight_input
    } else {
        FlightInput::default()
    };
    // semantic per-mille axes → oracle control bytes:
    // cyclic signed ±127. The collective byte is
    // mode-independent: an unsigned lever 0..255 centred at
    // 0x80. Stabiliser deflection is decoded inside the flight model as
    // sx8(raw + 0x80), not by changing the input byte frame.
    // Rotor actuator ai_state is persistent inside the flight
    // model; byte 6 here carries only input-owned assists.
    let collective = (input.collective / 4).clamp(0, 255);
    // Input-layer control processing is architecturally
    // separate from the physics core (flight-controls spec
    // §8/§9): the raw bytes pass through the assist/mode
    // transforms first, and BOTH flight models share the
    // same caseD integrator downstream.
    let raw_input = crate::helicopter_dynamics::RawControlInput {
        // §3.7/§9.6 transcription: byte 0 drives roll, byte 1
        // drives pitch (and couples into yaw through roll).
        // The conversion is the oracle's rounded arithmetic
        // shift with the positive-endpoint adjustment, not a
        // truncating integer division.
        roll_cyclic: crate::helicopter_dynamics::oracle_axis_control_byte(input.roll),
        pitch_cyclic: crate::helicopter_dynamics::oracle_axis_control_byte(-input.pitch),
        pedal: crate::helicopter_dynamics::oracle_axis_control_byte(input.yaw),
        collective,
        right_shift_held: input.right_shift,
        altitude_lock: is_player && altitude_lock,
    };
    let mut control_frame = if is_player {
        if let Some(frame) = oracle {
            // `.REC` bytes are already the post-assist input
            // mapper output. Injecting them below this point is
            // the only non-lossy replay path; running
            // process_controls here would apply assists twice.
            // Special-command packets neutralize only bytes
            // 0..3; their parameter must never become cyclic
            // or collective input.
            frame.physics_control_frame()
        } else {
            crate::helicopter_dynamics::process_controls(
                raw_input,
                flight_services.tuning.flight_model,
                &flight_services.tuning.assists,
                object.dynamics.stress,
            )
        }
    } else {
        crate::helicopter_dynamics::process_controls(
            raw_input,
            flight_services.tuning.flight_model,
            &flight_services.tuning.assists,
            object.dynamics.stress,
        )
    };
    if is_player && object.hull <= 0 {
        // caseD's hp<=0 arm feeds the shared tail from the packed record
        // lanes themselves: the death head already zeroed the second
        // dword (record bytes 4..8) and may have reseeded the first at
        // its count-0xf draw - the cyclic/flag channels must reflect
        // exactly what the lane now holds.
        if let Some(record) = control_record.as_deref() {
            let frame = record.control_frame();
            control_frame.roll_cyclic = frame.roll_cyclic;
            control_frame.pitch_cyclic = frame.pitch_cyclic;
            control_frame.pedal = frame.pedal;
            control_frame.collective = frame.collective;
            control_frame.control_flags = frame.control_flags;
            control_frame.response_flags = frame.response_flags;
        }
    }
    if is_player && oracle.is_none() {
        // Actuator commands are one-tick control-byte pulses;
        // the airframe owns the persistent traversal latches.
        // Replay byte 6 already carries these bits verbatim.
        // Fixed-gear airframes have no actuator: the gear rail stays
        // deployed for the whole sortie and the toggle pulse is dropped.
        if gear_toggle && vehicle.retractable_gear {
            control_frame.control_flags |= 1 << 0;
        }
        if rotor_toggle {
            control_frame.control_flags |= 1 << 1;
        }
        // The stores rail is stepped in Sim before weapon
        // processing because internal ordnance consumes it.
    }
    // A parked NPC HELO whose rotor actuator never started
    // is inert in the oracle's HELO tick. Do not run the
    // player airframe integrator on it: gravity-only placeholder
    // flight would otherwise pull a correctly terrain-settled
    // hull back into the ground before NPC route AI exists.
    let parked_npc = !is_player
        && !object.dynamics.rotor_moving
        && object.dynamics.rotor_rail == 0;
    if !parked_npc {
        let tick = sim_tick + 1;
        let collisions = collisions_enabled;
        let packed_terrain_height = (flight_services.terrain_height)(object.x as i32, object.z as i32);
        let centre_is_water = flight_services
            .terrain_character
            .as_ref()
            .map(|probe| probe(object.x as i32, object.z as i32) >= WATER_TERRAIN_CHARACTER_MIN)
            .unwrap_or(false);
        let terrain_contact = crate::helicopter_dynamics::CaseDTerrainContact {
            water: centre_is_water,
            upper_extent: case_d_upper_extent,
        };
        let mut dynamics = object.dynamics;
        // Oracle caseD ended-ai_state block at `LAB_004aabb4`
        // (004aaaef/004a7ec0): once `DAT_004b3ba0 == 2` every object whose
        // packed-control byte 5 bit 0 is clear latches the rotor rail at
        // full authority, restores the engine/rotor health channels, and
        // consumes one master-stream draw whose bits rewrite the first
        // control dword while byte 4 (fire quanta) clears. The low flags
        // byte keeps only bits 0x00..0x1f. The player record lane is the
        // merged `oracle_control_record`; observed oracle cadence is one
        // draw per tick for the player object.
        if mission_ended && is_player {
            dynamics.rotor_rail = 1 << 30;
            dynamics.engine_health = 10;
            dynamics.rotor_health = 10;
            let ended = cg_mission::ai::advance_oracle_rng(wind_rng) as i32;
            object.flags = (object.flags & !object_flags::FLAGS_BYTE)
                | u32::from((object.flags as u8) & 31);
            // The oracle rewrites the packed control lane before the shared
            // physics tail reads it. The rewrite is therefore not merely
            // replay/export bookkeeping: it is the effective control frame
            // for this tick, even when the live semantic-input path has no
            // persistent packed-record lane of its own.
            let mut rewritten_record = control_record
                .as_ref()
                .map(|record| **record)
                .unwrap_or_default();
            rewritten_record.write_end_mission_draw(ended);
            let rewritten = rewritten_record.control_frame();
            control_frame.roll_cyclic = rewritten.roll_cyclic;
            control_frame.pitch_cyclic = rewritten.pitch_cyclic;
            control_frame.pedal = rewritten.pedal;
            control_frame.collective = rewritten.collective;
            if let Some(record) = control_record {
                record.write_end_mission_draw(ended);
            }
        }
        // The contact path's ground_contact_align probes terrain through
        // the bilinear reader 0042caf6 - the packed-cell reader behind `th`
        // is the clearance/lift lane, not the align lane.
        let align_probe = ground_contact_height.unwrap_or(&*flight_services.terrain_height);
        crate::helicopter_dynamics::integrate_airframe_with_wind(
            object,
            &mut dynamics,
            &control_frame,
            tick,
            packed_terrain_height,
            collisions,
            wind_x,
            wind_z,
            wind_rng,
            |a| flight_services.sin_table.sin(a),
            |a| flight_services.sin_table.cos(a),
            align_probe,
            terrain_contact,
            case_d_collision,
            vehicle,
        );
        object.dynamics = dynamics;
    }
}

impl Sim {
    /// Apply the NPC helicopter acquisition scan. Awareness side effects
    /// occur before the hold-fire branch: bit 0x08 clears both target links
    /// but does not suppress SEES/ENCO latching.
    fn aircraft_apply_threat_scan(
        &mut self,
        observer_id: ObjectId,
        observer: &crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) -> bool {
        let old_target = ai_state.target;
        let Some((best, second)) =
            self.ground_scan_threat_weighted(observer_id.index, observer, ai_state.control)
        else {
            ai_state.previous_target = None;
            ai_state.target = None;
            return false;
        };
        let selected = if Some(best) == old_target {
            second.unwrap_or(best)
        } else {
            best
        };
        ai_state.previous_target = old_target;
        ai_state.target = Some(selected);
        self.record_threat_helper_scan_lock_for(observer_id, selected);
        if ai_state.control & (1 << 3) != 0 {
            ai_state.previous_target = None;
            ai_state.target = None;
            return false;
        }
        true
    }

    /// HELO combat steering and fire-control control-byte producer. Angles
    /// are full-circle wrapping values; the pedal/cyclic writes are the
    /// byte-decoded proportional or fixed-rate forms of the oracle branch.
    fn aircraft_engagement_control(
        &mut self,
        index: u32,
        target_index: u32,
        object: &mut crate::object::Object,
        target: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        phase: u32,
    ) {
        if object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }
        ai_state.controls.bytes[3] = if ai_state.move_verb == AircraftMoveVerb::Chin {
            CHIN_ENGAGEMENT_COLLECTIVE
        } else {
            AIR_ENGAGEMENT_COLLECTIVE
        };

        let delta_x = wrapped_position_delta(target.x - object.x);
        let delta_z = wrapped_position_delta(target.z - object.z);
        let bearing = bearing32(delta_x, delta_z);
        let yaw_error = bearing.wrapping_sub(object.yaw) as i32;
        object.dynamics.desired_gun_azimuth = yaw_error;
        let horizontal_range = i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32));
        ai_state.target_range = horizontal_range as u32;

        // Byte-decoded triangular time-of-flight drop correction. The
        // multiplication is by the signed gravity/lift bias, not division.
        let range_quantum = (horizontal_range.max(0) as u32) / (feet(10) as u32);
        let triangular_number =
            ((u64::from(range_quantum) * u64::from(range_quantum) + u64::from(range_quantum)) >> 1) as u32;
        let mut drop_offset = triangular_number.wrapping_mul(ORACLE_GRAVITY as u32);
        drop_offset = drop_offset.wrapping_neg().wrapping_mul(3) >> 3;
        let target_profile = self.collision_profile_at(target_index, target);
        let own_profile = self.collision_profile_at(index, object);
        // Type-record +0x94 is the arithmetic midpoint of the vertical
        // collision interval +0x98/+0x9c (collision-spec §6.2).
        let target_centre =
            target.alt + ((target_profile.upper_extent + target_profile.lower_extent) >> 1);
        let own_centre = object.alt + ((own_profile.upper_extent + own_profile.lower_extent) >> 1);
        let height_delta = target_centre
            .wrapping_sub(own_centre)
            .wrapping_add(i64::from(drop_offset as i32));
        let (elevation, _) = elevation32(height_delta, horizontal_range);
        let elevation_error = elevation
            .wrapping_sub(object.pitch as i32)
            .clamp(-AIR_ELEVATION_CLAMP, AIR_ELEVATION_CLAMP);
        object.dynamics.desired_gun_elevation = elevation_error;
        // The HELO fire-control path copies DAT_0047cd80 into the launcher
        // pitch-rate slot DAT_00476d80 as decision state
        // (ai-aircraft-spec §4.2); the mode-1 rocket constructor adds that
        // lane to the launcher pitch at spawn.
        object.dynamics.desired_rocket_pitch_offset = elevation_error;
        object.dynamics.rocket_pitch_offset = elevation_error;

        let quantized_yaw_error = yaw_error.wrapping_add(1 << 23) >> 24;
        let magnitude = pseudoabs32(quantized_yaw_error) as u8;
        if magnitude <= 15 {
            if phase & (1 << 7) == 0 {
                if ai_state.control & (1 << 4) == 0 || phase & ((1 << 6) | (1 << 5)) == 0 {
                    // 00459576..004595a1: the HELO mode-0 fire request
                    // commits the gun-servo lanes from the desired
                    // fire-control lanes in the same instant
                    // (472d80 <- 47ad80, 478d80/476d80 <- 47cd80), exactly
                    // like the WING commit at 0045c2e1, so the round leaves
                    // on the target bearing rather than along the nose.
                    object.dynamics.gun_azimuth = object.dynamics.desired_gun_azimuth;
                    object.dynamics.gun_elevation = object.dynamics.desired_gun_elevation;
                    ai_state.controls.bytes[7] = 0;
                    ai_state.controls.bytes[4] = 1;
                }
            } else {
                let gate_open = if ai_state.control & (1 << 4) != 0 {
                    phase & ((1 << 8) | (1 << 6) | (1 << 5) | (1 << 4)) == 0
                } else {
                    phase & ((1 << 6) | (1 << 5) | (1 << 4)) == 0
                };
                if gate_open {
                    ai_state.controls.bytes[4] = 1;
                    ai_state.controls.bytes[7] = if ai_state.control & (1 << 6) != 0 { 1 } else { 2 };
                }
            }
        }

        if magnitude <= 30 {
            let negated = quantized_yaw_error.wrapping_neg();
            ai_state.controls.bytes[2] = negated as u8;
        } else {
            let fixed: i32 = if ai_state.control & (1 << 1) != 0 {
                60
            } else {
                20
            };
            ai_state.controls.bytes[2] = if quantized_yaw_error >= 0 {
                fixed.wrapping_neg() as u8
            } else {
                fixed as u8
            };
        }

        let noise = ((cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as u8) as i8) >> 5;
        let mut roll_cmd = 6 + i32::from(noise);
        if ai_state.control & (1 << 2) != 0 {
            roll_cmd = -roll_cmd;
        }
        let mut pitch_cmd = 0i32;
        if horizontal_range < AIR_TARGET_CLOSE_RANGE {
            roll_cmd = ai_state.controls.bytes[2] as i8 as i32;
            pitch_cmd = 20;
        }
        if horizontal_range > AIR_TARGET_FAR_RANGE {
            roll_cmd = ai_state.controls.bytes[2] as i8 as i32;
            pitch_cmd = -25;
        }
        ai_state.controls.bytes[0] = roll_cmd as u8;
        ai_state.controls.bytes[1] = pitch_cmd as u8;
    }

    /// HELO route/cruise/no-route control-byte producer, including capture,
    /// unit/waypoint awareness bitmap latching, and compiler-chain advance.
    pub(super) fn aircraft_route_control(
        &mut self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        if ai_state.route == 0 {
            ai_state.controls.set_axes(
                0,
                241,
                251,
                if ai_state.move_verb == AircraftMoveVerb::Chin {
                    CHIN_FALLBACK_COLLECTIVE
                } else {
                    AIR_FALLBACK_COLLECTIVE
                },
            );
            ai_state.controls.bytes[4] = 0;
            return;
        }
        if object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }
        if ai_state.control & (1 << 7) != 0 {
            ai_state.controls.bytes[1] = AIR_FAST_ROUTE_PITCH;
            ai_state.controls.bytes[3] = AIR_FAST_ROUTE_COLLECTIVE;
        } else {
            ai_state.controls.bytes[1] = AIR_ROUTE_PITCH;
            ai_state.controls.bytes[3] = AIR_ROUTE_COLLECTIVE;
        }
        let Some((waypoint_x, waypoint_z)) = self.compiled_waypoint_position(ai_state.route) else {
            return;
        };
        let delta_x = wrapped_position_delta(waypoint_x - object.x);
        let delta_z = wrapped_position_delta(waypoint_z - object.z);
        let distance = i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32));
        if distance <= AIR_ROUTE_CAPTURE_RANGE {
            if let Some(unit) = object.unit {
                self.set_waypoint_latch(unit, UnitRef(ai_state.route as u32));
            }
            let route_link = self.compiled_route_link(ai_state.route);
            ai_state.route = if route_link == 255 {
                ai_state.route.wrapping_add(1)
            } else {
                route_link
            };
            // The oracle HELO body writes DAT_0046bd80 in place - the
            // advanced byte is the same slot lane the POS loader seeded.
            let route_object_id = crate::object::ObjectId { index, generation: 0 };
            let (_, control_lane) = self.objects.route_control(route_object_id).unwrap_or((0, 0));
            self.objects.write_route_control(route_object_id, ai_state.route, control_lane);
            return;
        }
        let bearing = bearing32(delta_x, delta_z);
        let yaw_error = bearing.wrapping_sub(object.yaw) as i32;
        let error_quantum = yaw_error.wrapping_add(1 << 23) >> 24;
        let negated = error_quantum.wrapping_neg();
        ai_state.controls.bytes[2] = negated as u8;
        // The roll shift deliberately happens on the full-width negated
        // angular command before byte truncation; it is not sign extension
        // through the already-truncated pedal byte.
        ai_state.controls.bytes[0] = (negated >> 3) as u8;
    }

    /// WING terrain-probe chain at 0045c69b..0045c7f2. Unlike HELO, the
    /// clear-descent measurement is the ×32-velocity probe and its unsigned
    /// threshold is 0x006aaa90; the ×32 probe precedes the ×64 probe.
    fn wing_terrain_avoidance(
        &mut self,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        let mut avoidance_excess = None;
        let mut clearance32 = None;
        let avoidance_probe = self.terrain_avoidance_height.as_deref();
        if let Some(flight) = self.flight.as_ref() {
            let sample = |x: i64, z: i64| {
                avoidance_probe.map_or_else(
                    || (flight.terrain_height)(x as i32, z as i32),
                    |sampler| sampler(x as i32, z as i32),
                ) as u32
            };
            let lookahead_level = |lookahead_scale: i64, margin: i64| {
                let lookahead_x = wrapped_position_add(object.x, object.vx.wrapping_mul(lookahead_scale));
                let lookahead_z = wrapped_position_add(object.z, object.vz.wrapping_mul(lookahead_scale));
                sample(lookahead_x, lookahead_z).wrapping_add(margin as u32)
            };
            let alt = object.alt as u32;
            let near_level = lookahead_level(1, AIR_TERRAIN_NEAR_MARGIN);
            if near_level >= alt {
                avoidance_excess = Some(near_level.wrapping_sub(alt));
            } else {
                let mid_level = lookahead_level(32, AIR_TERRAIN_FAR_MARGIN);
                if mid_level >= alt {
                    avoidance_excess = Some(mid_level.wrapping_sub(alt));
                } else {
                    clearance32 = Some(alt.wrapping_sub(mid_level));
                    let far_level = lookahead_level(64, AIR_TERRAIN_FAR_MARGIN);
                    if far_level >= alt {
                        avoidance_excess = Some(far_level.wrapping_sub(alt));
                    }
                }
            }
        }
        if let Some(clearance) = clearance32 {
            if clearance >= feet(80) as u32 {
                ai_state.controls.bytes[3] = AIR_CLEAR_DESCENT_COLLECTIVE;
            }
        }
        let Some(terrain_excess) = avoidance_excess else {
            return;
        };
        apply_terrain_escape_response(object, ai_state, terrain_excess, &mut self.wind.rng);
    }

    /// Terrain-probe chain shared by every HELO decision path. The oracle
    /// samples the coarse mip-level heightfield through DAT_004291cc, not the
    /// direct level-0 contact plane: positions are biased by half a coarse
    /// cell (0x00100000), addressed as a 256×256 mip over the world, and the
    /// packed cell is read as `(dword & 0xffffff00) >> 3`.
    fn aircraft_terrain_avoidance(
        &mut self,
        _index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        if ai_state.move_verb == AircraftMoveVerb::Wing {
            self.wing_terrain_avoidance(object, ai_state);
            return;
        }
        let mut avoidance_excess = None;
        let mut first_clearance = None;
        let avoidance_probe = self.terrain_avoidance_height.as_deref();
        if let Some(flight) = self.flight.as_ref() {
            let sample = |x: i64, z: i64| {
                avoidance_probe.map_or_else(
                    || (flight.terrain_height)(x as i32, z as i32),
                    |sampler| sampler(x as i32, z as i32),
                ) as u32
            };
            let lookahead_level = |lookahead_scale: i64, margin: i64| {
                let lookahead_x = wrapped_position_add(object.x, object.vx.wrapping_mul(lookahead_scale));
                let lookahead_z = wrapped_position_add(object.z, object.vz.wrapping_mul(lookahead_scale));
                sample(lookahead_x, lookahead_z).wrapping_add(margin as u32) as i32 as i64
            };
            let far_margin = if ai_state.move_verb == AircraftMoveVerb::Chin {
                CHIN_TERRAIN_FAR_MARGIN
            } else {
                AIR_TERRAIN_FAR_MARGIN
            };
            let near_level = lookahead_level(1, AIR_TERRAIN_NEAR_MARGIN);
            if (near_level as u32) >= (object.alt as u32) {
                avoidance_excess = Some((near_level as u32).wrapping_sub(object.alt as u32));
            } else {
                first_clearance = Some((object.alt as u32).wrapping_sub(near_level as u32));
                let mid_level = lookahead_level(32, far_margin);
                if (mid_level as u32) >= (object.alt as u32) {
                    avoidance_excess = Some((mid_level as u32).wrapping_sub(object.alt as u32));
                } else {
                    let far_level = lookahead_level(64, far_margin);
                    if (far_level as u32) >= (object.alt as u32) {
                        avoidance_excess = Some((far_level as u32).wrapping_sub(object.alt as u32));
                    }
                }
            }
        }
        if let Some(clearance) = first_clearance {
            let clearance_bound = if ai_state.move_verb == AircraftMoveVerb::Chin {
                CHIN_TERRAIN_CLEARANCE
            } else {
                AIR_TERRAIN_CLEARANCE
            };
            if i64::from(clearance as i32) >= clearance_bound {
                ai_state.controls.bytes[3] = AIR_CLEAR_DESCENT_COLLECTIVE;
            }
        }
        let Some(terrain_excess) = avoidance_excess else {
            return;
        };
        apply_terrain_escape_response(object, ai_state, terrain_excess, &mut self.wind.rng);
    }

    /// The complete object-phased 16-tick HELO decision pass in oracle
    /// order: proximity, existing-target validation, acquisition, combat or
    /// route/fallback control, then terrain override.
    fn aircraft_decision_control(
        &mut self,
        index: u32,
        generation: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        let phase = self.ground_phase_tick(index);
        if ai_state.route != 0 && object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }

        // Shared obstruction scan 0044fe64. Despite the helper's use in the
        // WING decision branch, HELO invokes it first as well: candidates are
        // x-ring ordered collidable objects and the hit predicate is the
        // expanded cube `3*radius[subject] + radius[victim]` independently in
        // x/z/y. A victim at/below the subject bypasses even terrain control;
        // a higher victim skips navigation but still enters the terrain chain.
        let mut proximity_override = false;
        let mut proximity_bypasses_terrain = false;
        let scan_result = self.wing_expanded_object_scan(index, object);
        if let Some((_, victim_alt)) = scan_result {
            if (object.alt as u32) < (victim_alt as u32) {
                // 004593f6..0045940d: below the victim, write 0x87 and jump
                // into the terrain-probe chain at 00459756.
                ai_state.controls.bytes[3] = AIR_CLEAR_DESCENT_COLLECTIVE;
                proximity_override = true;
            } else {
                // 004593f8..00459400: at/above the victim, write 0xff and
                // jump straight to 004598af, bypassing the terrain chain.
                ai_state.controls.bytes[3] = AIR_ESCAPE_COLLECTIVE;
                proximity_bypasses_terrain = true;
            }
        }

        if !proximity_override && !proximity_bypasses_terrain {
            let target_valid = ai_state
                .target
                .and_then(|target| {
                    self.objects.get(target).map(|target_object| (target, target_object))
                })
                .map(|(target, target_object)| {
                    target_object.has_scan_identity()
                        && self.observer_line_of_sight_clear(
                            index,
                            object.flags,
                            target.index,
                            target_object,
                        )
                        && phase & 511 != 0
                })
                .unwrap_or(false);
            if target_valid {
                if let Some(target_id) = ai_state.target {
                    if let Some(target_object) = self.objects.get(target_id).cloned() {
                        self.aircraft_engagement_control(
                            index,
                            target_id.index,
                            object,
                            &target_object,
                            ai_state,
                            phase,
                        );
                    }
                }
            } else {
                let observer_id = ObjectId { index, generation };
                self.aircraft_apply_threat_scan(observer_id, object, ai_state);
                // Newly acquired targets intentionally skip combat/route
                // control for this decision pass in the oracle.
            }
        }

        if !proximity_bypasses_terrain && !proximity_override && ai_state.target.is_none() {
            // A scan pass that acquired a target jumps straight to terrain
            // control. Only passes with no usable target reach route/fallback.
            self.aircraft_route_control(index, object, ai_state);
        }
        if !proximity_bypasses_terrain {
            self.aircraft_terrain_avoidance(index, object, ai_state);
        }
    }

    /// Consume the object-bound wingman order exactly once in the accepting
    /// object's behavior pass. Command-specific one-shot destination writes
    /// mirror the oracle mailbox consumer; the persistent mode remains in
    /// `last_wingman_command` for later decision quanta.
    fn wingman_accept_order(
        &mut self,
        index: u32,
        generation: u32,
        object: &mut crate::object::Object,
    ) {
        let Some((id, command)) = self.wingman_behavior_command else {
            return;
        };
        if id.index != index || id.generation != generation {
            return;
        }
        self.wingman_behavior_command = None;
        match command {
            5 => {
                if let Some(player_id) = self.player {
                    if let Some(player) = self.objects.get(player_id) {
                        // 0045c076: reverse player heading through the coarse
                        // table, scaled by the 60-foot octagonal unit product.
                        let angle = player.yaw.wrapping_add(1 << 31);
                        let goal_offset_x = signed_high_product(
                            WING_FORMATION_DISTANCE as i32,
                            crate::flight::oracle_sin(angle),
                        );
                        let goal_offset_z = signed_high_product(
                            WING_FORMATION_DISTANCE as i32,
                            crate::flight::oracle_cos(angle),
                        );
                        self.wingman_command_goal = (
                            wrapped_position_add(player.x, i64::from(goal_offset_x)),
                            wrapped_position_add(player.z, i64::from(goal_offset_z)),
                        );
                    }
                }
            }
            7 => {
                self.wingman_command_goal = (object.x, object.z);
            }
            9 => {
                object.hull = 0;
            }
            _ => {}
        }
    }

    /// Fixed-wing target steering/fire-control producer. This follows the
    /// WING branch's byte layout: byte 3 is propulsion, byte 2 is the signed
    /// yaw-rate command, bytes 0/1 are roll/pitch, byte 4 is the fire burst,
    /// and byte 7 selects the weapon class.
    fn wing_engagement_control(
        &mut self,
        index: u32,
        target_index: u32,
        object: &mut crate::object::Object,
        target: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        phase: u32,
    ) {
        // 0045c146..0045c150: valid-target engagement starts an unspooled
        // rotor with bit 0x02 only. Auxiliary bay/stores actuator bit 0x04
        // is requested later by the ordnance gate at 0045c997, not here.
        if object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }
        ai_state.controls.bytes[3] = WING_ENGAGEMENT_PROPULSION;

        let delta_x = wrapped_position_delta(target.x - object.x);
        let delta_z = wrapped_position_delta(target.z - object.z);
        let bearing = bearing32(delta_x, delta_z);
        let yaw_error = bearing.wrapping_sub(object.yaw) as i32;
        object.dynamics.desired_gun_azimuth = yaw_error;
        let horizontal_range = i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32));
        ai_state.target_range = horizontal_range as u32;

        // Byte-decoded time-of-flight correction at 0045c186..0045c1c6:
        // q = range / 0xd5552, then the triangular number (q*q + q) >> 1
        // scaled by gravity times -3 and shifted right by 3, all in wrapping
        // 32-bit arithmetic. This term is added to the height difference
        // before the elevation atan2.
        let range_quantum = (horizontal_range.max(0) as u32) / (feet(10) as u32);
        let triangular_number = (range_quantum.wrapping_mul(range_quantum).wrapping_add(range_quantum) >> 1) as i32;
        let drop_offset = triangular_number.wrapping_mul(ORACLE_GRAVITY as i32).wrapping_mul(-3) >> 3;
        let height_delta = target
            .alt
            .wrapping_add(i64::from(drop_offset))
            .wrapping_sub(object.alt);
        let (elevation, _) = elevation32(height_delta, horizontal_range);
        let elevation_error = elevation.wrapping_sub(object.pitch as i32);
        let clamped_elevation = elevation_error.clamp(-degrees(25), degrees(25));
        object.dynamics.desired_gun_elevation = clamped_elevation;
        // WING fire-control likewise copies DAT_0047cd80 into the launcher
        // pitch-rate slot DAT_00476d80; the mode-1 rocket constructor adds
        // that lane to the launcher pitch at spawn.
        object.dynamics.desired_rocket_pitch_offset = clamped_elevation;
        object.dynamics.rocket_pitch_offset = clamped_elevation;

        // The fire cone and steering byte are quantized from the horizontal
        // bearing error, not the elevation error: byte ((yaw_error +
        // 0x800000) >> 0x18) folded through the oracle sign-xor pseudoabs.
        let quantized_yaw_error = (yaw_error.wrapping_add(1 << 23) >> 24) as u8;
        let abs_yaw_error = quantized_yaw_error ^ ((quantized_yaw_error as i8) >> 7) as u8;
        if abs_yaw_error < 13 {
            // Friendly-fire safing at 0045c20b..0045c22b: bearing/range to
            // the leader object is recomputed and fire is suppressed while
            // the leader is closer than 0x355548 horizontal units.
            let near_leader = self
                .player
                .and_then(|player_id| self.objects.get(player_id))
                .is_some_and(|player| {
                    let leader_delta_x = wrapped_position_delta(player.x - object.x);
                    let leader_delta_z = wrapped_position_delta(player.z - object.z);
                    (i64::from(oracle_vector_magnitude(leader_delta_x as i32, leader_delta_z as i32)) as u32)
                        < feet(40) as u32
                });
            // 0045c2ce..0045c2e1 / 0045c337..0045c346: when the fire-control
            // target IS the player handoff slot DAT_004a7d80, every fire
            // request - cannon and ordnance alike - rechecks the shared
            // line-of-sight helper 004506e7 first, suppressing the shot when
            // sight fails. The handoff entry at 0045c0d2 copies the slot
            // into the target lane WITHOUT the validation conjunction's LOS
            // test, so this fire-time recheck is the only sight gate a
            // handoff engagement ever receives.
            let handoff_los_blocked = self.wingman_handoff_target >= 0
                && target_index == self.wingman_handoff_target as u32
                && !self.observer_line_of_sight_clear(index, object.flags, target_index, target);
            if !near_leader && !handoff_los_blocked {
                if !target.is_high_priority_target() || phase & (1 << 7) == 0 {
                    if ai_state.control & (1 << 4) == 0 || phase & ((1 << 6) | (1 << 5)) == 0 {
                        // 0045c2e1..0045c314: the mode-0 fire request commits
                        // the gun-servo lanes from the desired fire-control
                        // lanes in the same instant (472d80 <- 47ad80,
                        // 478d80/476d80 <- 47cd80), so the type-7 constructor
                        // builds the round exactly on the target bearing with
                        // the time-of-flight elevation correction rather than
                        // along the nose.
                        object.dynamics.gun_azimuth = object.dynamics.desired_gun_azimuth;
                        object.dynamics.gun_elevation = object.dynamics.desired_gun_elevation;
                        ai_state.controls.bytes[7] = 0;
                        ai_state.controls.bytes[4] = 1;
                    }
                } else {
                    let gate_open = if ai_state.control & (1 << 4) != 0 {
                        phase & ((1 << 8) | (1 << 6) | (1 << 5) | (1 << 4)) == 0
                    } else {
                        phase & ((1 << 6) | (1 << 5) | (1 << 4)) == 0
                    };
                    if gate_open {
                        ai_state.controls.bytes[4] = 1;
                        ai_state.controls.bytes[7] = if ai_state.control & (1 << 6) != 0 {
                            1
                        } else if target.airborne() {
                            2
                        } else {
                            3
                        };
                    }
                }
            }
        }

        // Yaw-rate byte: inside the +-0x1e steering cone the negated
        // quantized error; outside it the fixed rate 0x14 (or 0x3c with
        // control bit 0x02) sign-folded with the error's sign byte and then
        // negated, matching 0045c2c5..0045c2f1.
        if abs_yaw_error <= 30 {
            ai_state.controls.bytes[2] = (quantized_yaw_error as i8).wrapping_neg() as u8;
        } else {
            let fixed_rate: u8 = if ai_state.control & (1 << 1) != 0 {
                60
            } else {
                20
            };
            let error_sign_mask = (yaw_error.wrapping_add(1 << 23) >> 31) as u8;
            ai_state.controls.bytes[2] = fixed_rate ^ error_sign_mask;
            ai_state.controls.bytes[2] = ai_state.controls.bytes[2].wrapping_neg();
        }

        // Randomized weave roll: oracle caller return address 0045c38e
        // inside the WING target-steering tail (0045c34e..0045c3d4),
        // (rng >> 5) + 6 as a signed byte, negated when control bit 0x04
        // is set. The roll byte rides in the high half of the control
        // word; only the pitch low byte is overwritten by the close/far
        // range classes.
        let noise = ((cg_mission::ai::advance_oracle_rng_at(&mut self.wind.rng, 0x0045_c38e) as u8) as i8) >> 5;
        let mut roll_cmd = 6 + i32::from(noise);
        if ai_state.control & (1 << 2) != 0 {
            roll_cmd = -roll_cmd;
        }
        let mut pitch_cmd = 0i32;
        let priority = target.is_high_priority_target();
        let (close, far) = if priority {
            (
                WING_PRIORITY_TARGET_CLOSE_RANGE,
                WING_PRIORITY_TARGET_FAR_RANGE,
            )
        } else {
            (WING_TARGET_CLOSE_RANGE, WING_TARGET_FAR_RANGE)
        };
        if horizontal_range < close {
            // 0045c3c8: range-class writes replace the weave roll byte BH
            // with the just-written yaw byte CH; only the pitch low byte BL
            // receives the range constant.
            roll_cmd = ai_state.controls.bytes[2] as i8 as i32;
            pitch_cmd = 20;
        }
        if horizontal_range > far {
            roll_cmd = ai_state.controls.bytes[2] as i8 as i32;
            pitch_cmd = -25;
        }
        ai_state.controls.bytes[0] = roll_cmd as u8;
        ai_state.controls.bytes[1] = pitch_cmd as u8;
        let _ = target_index;
    }

    /// Targetless WING steering byte writer at 0045c60f..0045c69a. The
    /// oracle steers toward a single destination point; inside the loiter
    /// range it writes randomized small control bytes (the weave), outside
    /// it selects the near/far speed word pair and quantizes the steering
    /// byte through the `+0x16c16c0` biased conversion. `intercept` forces
    /// the fast speed word and skips the loiter test, matching the
    /// threat-centroid branch at 0045c552..0045c57e.
    fn wing_steer_toward_point(
        &mut self,
        object: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        waypoint_x: i64,
        waypoint_z: i64,
        intercept: bool,
    ) {
        let delta_x = wrapped_position_delta(waypoint_x - object.x);
        let delta_z = wrapped_position_delta(waypoint_z - object.z);
        let bearing = bearing32(delta_x, delta_z);
        let distance = i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32)) as u32;
        if !intercept && distance < WING_NAV_LOITER_RANGE {
            let rnd = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            ai_state.controls.bytes[0] = ((rnd as u8) as i8 >> 5) as u8;
            ai_state.controls.bytes[1] = ((rnd as u16) as i16 >> 13) as u8;
            ai_state.controls.bytes[2] = 0;
            return;
        }
        let speed_word = if intercept || distance > WING_NAV_FAR_RANGE {
            WING_NAV_FAR_SPEED
        } else {
            WING_NAV_NEAR_SPEED
        };
        let yaw_error = bearing.wrapping_sub(object.yaw);
        let error_quantum = (yaw_error as u32).wrapping_add(cg_mission::oracle_angle_degrees(2)) >> 24;
        let yaw_cmd = (error_quantum as u8).wrapping_neg();
        ai_state
            .controls
            .set_axes(((yaw_cmd as i8) >> 3) as u8, speed_word as u8, yaw_cmd, (speed_word >> 8) as u8);
    }

    /// Goal/formation steering for WING. The oracle's targetless branch
    /// knows no compiled-route steering at all: destinations are the
    /// accepted command goal (orders 5/7), the patrol base (order 8), or -
    /// for every other command - the continuously recomputed leader
    /// reference point at an eighth-circle offset behind the leader's
    /// shoulder scaled by `0x021554d0`. When the scan produced threat
    /// candidates under an intercept-capable command (2/3/4/6) the wingman
    /// instead steers toward the centroid of the top candidates at the fast
    /// speed word; this is the oracle's cover/pave steering.
    fn wing_navigation_control(
        &mut self,
        object: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        candidates: [Option<ObjectId>; 3],
    ) {
        // No rotor-start write exists in the oracle targetless-navigation
        // region. Byte scan of 0045be4f..0045cede finds bit 0x02 writes only
        // in the startup gate 0045c090..0045c09a and the valid-target branch
        // 0045c146..0045c150; navigation must not bypass either gate.
        let command = self.last_wingman_command;
        if matches!(command, 2 | 3 | 4 | 6) {
            if let Some(best) = candidates[0] {
                if let Some(best_object) = self.objects.get(best).cloned() {
                    // 0045c549..0045c565: the oracle passes cand−self to
                    // vec_angle, which is bearing32(self−cand) - the
                    // steering byte then drives yaw AWAY from the threat
                    // centroid (cover/evade semantics, not intercept).
                    let delta_x = wrapped_position_delta(object.x - best_object.x);
                    let delta_z = wrapped_position_delta(object.z - best_object.z);
                    let mut bearing = bearing32(delta_x, delta_z);
                    if let Some(second) = candidates[1] {
                        if let Some(second_object) = self.objects.get(second) {
                            let second_delta_x = wrapped_position_delta(object.x - second_object.x);
                            let second_delta_z = wrapped_position_delta(object.z - second_object.z);
                            let second_bearing = bearing32(second_delta_x, second_delta_z);
                            // 0045c55f: midpoint of the two candidate
                            // bearings via the arithmetic-shift halving.
                            let bearing_delta = (second_bearing as i32).wrapping_sub(bearing as i32);
                            bearing = ((bearing as i32).wrapping_add(bearing_delta >> 1)) as u32;
                        }
                    }
                    // 0045c56f..0045c57e: intercept always uses the fast
                    // speed word, then the shared biased steering bytes.
                    let yaw_error = bearing.wrapping_sub(object.yaw);
                    let error_quantum = (yaw_error as u32).wrapping_add(cg_mission::oracle_angle_degrees(2)) >> 24;
                    let yaw_cmd = (error_quantum as u8).wrapping_neg();
                    ai_state.controls.set_axes(
                        ((yaw_cmd as i8) >> 3) as u8,
                        WING_NAV_FAR_SPEED as u8,
                        yaw_cmd,
                        (WING_NAV_FAR_SPEED >> 8) as u8,
                    );
                    return;
                }
            }
        }
        let goal = match command {
            8 => Some(self.wingman_base_goal),
            5 | 7 => Some(self.wingman_command_goal),
            _ => self
                .player
                .and_then(|player_id| self.objects.get(player_id))
                .map(|player| {
                    // 0045c5cf: leader heading rotated an eighth of a
                    // circle, scaled by the smaller reference constant with
                    // the plain high-32 product.
                    let angle = player.yaw.wrapping_add(WING_ECHELON_ANGLE);
                    let goal_offset_x = signed_high_product(
                        WING_ECHELON_DISTANCE as i32,
                        crate::flight::oracle_sin(angle),
                    );
                    let goal_offset_z = signed_high_product(
                        WING_ECHELON_DISTANCE as i32,
                        crate::flight::oracle_cos(angle),
                    );
                    (
                        wrapped_position_add(player.x, i64::from(goal_offset_x)),
                        wrapped_position_add(player.z, i64::from(goal_offset_z)),
                    )
                }),
        };
        let Some((waypoint_x, waypoint_z)) = goal else {
            ai_state.controls.set_axes(0, 241, 251, WING_FALLBACK_PROPULSION);
            ai_state.controls.bytes[4] = 0;
            return;
        };
        self.wing_steer_toward_point(object, ai_state, waypoint_x, waypoint_z, false);
    }

    /// Reverse target-link lookup used by WING orders 4/6 in the oracle. The
    /// independent representation stores owner links separately for player,
    /// ground, and aircraft ai_state maps.
    fn owner_target_link(&self, index: u32, generation: u32) -> Option<ObjectId> {
        if self
            .player
            .is_some_and(|id| id.index == index && id.generation == generation)
        {
            return self.current_target;
        }
        let record_key = object_key(index, generation);
        self.ground_ai
            .get(&record_key)
            .and_then(|ai_state| ai_state.target)
            .or_else(|| self.helicopter_ai.get(&record_key).and_then(|ai_state| ai_state.target))
    }

    /// WING obstruction scan `0044fe64`, called from the decision pass at
    /// 0045c0a1. This is the expanded cube scan, not the helicopter crash
    /// cylinder and not terrain LOS: candidates are collidable objects
    /// (flag bit 0x02), ordered forward then backward through the x-sorted
    /// neighbor table, and the hit predicate is
    /// `3*radius[subject] + radius[victim]` independently in x/z/y. On a
    /// hit the helper returns the victim index and altitude; response is
    /// caller-owned.
    fn wing_expanded_object_scan(
        &self,
        index: u32,
        object: &crate::object::Object,
    ) -> Option<(u32, i64)> {
        let subject_radius = self.collision_profile_at(index, object).coarse_radius as u32;
        // The oracle x-sort keys and scan arithmetic are dword lanes. The
        // sorted table is the shared neighbor table rebuilt by `0044fba8`
        // only when the pre-increment mission tick has `tick & 0xf == 0`
        // (sim.rs `refresh_neighbor_xsort`), so its x keys can be up to
        // fifteen ticks stale; the scan then reads the victim slot's live
        // flag/position lanes. Preserve that split instead of treating the
        // snapshot as a frozen world: a fast victim can sort on its stale
        // key position while its live lanes still satisfy the cube.
        let entries = &self.neighbor_xsort_entries;
        let count = entries.len();
        if count == 0 {
            return None;
        }

        // The rank array is one-based. The oracle preincrements it and uses
        // the raw integer as a zero-based x-key table index in the unsigned
        // subject_x >= table_x skip loop. It then adds four because the scan
        // cursor addresses a circular copy with five guard entries on each
        // side: cursor c corresponds to sorted index c-5, indices -5..-1
        // duplicate the tail, and indices n..n+4 duplicate the head. Thus
        // the first forward candidate is one sorted position before the
        // last compared skip key, including the oracle's stale-table slack.
        let subject_rank = self
            .neighbor_xsort_ranks
            .get(&index)
            .copied()
            .unwrap_or(0) as usize;
        let subject_x = object.x as u32;
        let mut forward_index = subject_rank + 1;
        while forward_index < count && subject_x >= entries[forward_index].0 {
            forward_index += 1;
        }
        let start_cursor = forward_index + 4;
        let ring_index = |cursor: usize| {
            // 0044fc78..0044fccb physically copies the guard ring rather
            // than modulo-indexing it. The high guard is sorted entries
            // 0..5, but the low guard is sourced one slot earlier than the
            // naive tail copy: for count >= 6 its cursors contain sorted
            // entries count-6..count-2. Consequently the five highest-x
            // entries scanned by the forward pass are not repeated when the
            // backward pass wraps. Tiny synthetic tables overlap in oracle
            // memory; keep the prior modulo approximation there rather than
            // modeling out-of-object lanes.
            if count >= 6 {
                if cursor < 5 {
                    count + cursor - 6
                } else if cursor < count + 5 {
                    cursor - 5
                } else {
                    cursor - (count + 5)
                }
            } else {
                (cursor as isize - 5).rem_euclid(count as isize) as usize
            }
        };

        let live_victim = |candidate_index: u32| {
            let victim = self.objects.get_index(candidate_index)?;
            if !victim.is_collidable() {
                return None;
            }
            Some((
                victim.x,
                victim.z,
                victim.alt,
                self.collision_profile_at(candidate_index, victim),
            ))
        };
        let scan_candidate = |candidate_index: u32| {
            if candidate_index == index {
                return Some((false, None));
            }
            let (victim_x, victim_z, victim_alt, victim_profile) = live_victim(candidate_index)?;
            let broad_phase_radius = subject_radius
                .wrapping_mul(3)
                .wrapping_add(victim_profile.coarse_radius as u32);
            // 0044feba..0044fec7: the live victim-x broad-phase window is
            // unsigned and terminates the scan before the narrow predicate.
            if pseudoabs32(position_delta32(victim_x, object.x)) > feet(300) as u32 {
                return Some((true, None));
            }
            // 0044ff4b..0044ff7c: x/z are victim-minus-subject, while y is
            // subject-minus-victim. The sign-xor pseudoabs makes that
            // direction visible at exact one-unit boundary cases.
            let hit = pseudoabs32(position_delta32(victim_x, object.x)) < broad_phase_radius
                && pseudoabs32(position_delta32(victim_z, object.z)) < broad_phase_radius
                && pseudoabs32(position_delta32(object.alt, victim_alt)) < broad_phase_radius;
            Some((false, hit.then_some(victim_alt)))
        };

        // Forward pass: cursors start_cursor..count+10. The first cursor
        // normally denotes the first sorted entry after the subject.
        for cursor in start_cursor..(count + 10) {
            let candidate_index = entries[ring_index(cursor)].1;
            let Some((out_of_window, hit_alt)) = scan_candidate(candidate_index) else {
                continue;
            };
            if out_of_window {
                break;
            }
            if let Some(hit_alt) = hit_alt {
                return Some((candidate_index, hit_alt));
            }
        }
        // Backward pass starts one cursor below the same seed, so cursor
        // subject+5 is the subject itself. The oracle tests it, skips it by
        // index equality, and only then reaches lower-x neighbors.
        let mut cursor = start_cursor as isize - 1;
        while cursor >= 0 {
            let candidate_index = entries[ring_index(cursor as usize)].1;
            let Some((out_of_window, hit_alt)) = scan_candidate(candidate_index) else {
                cursor -= 1;
                continue;
            };
            if out_of_window {
                break;
            }
            if let Some(hit_alt) = hit_alt {
                return Some((candidate_index, hit_alt));
            }
            cursor -= 1;
        }
        None
    }

    /// Object-phased fixed-wing decision pass. Attack orders retain the
    /// oracle's target-validation cadence; otherwise WING steers toward its
    /// command destination, compiled route, or stationary fallback.
    fn wing_decision_control(
        &mut self,
        index: u32,
        generation: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        self.wingman_accept_order(index, generation, object);
        if object.hull <= 0 {
            return;
        }
        let phase = self.ground_phase_tick(index);
        let command = self.last_wingman_command;

        // 0045c040..0045c060: once airborne with the gear rail at least
        // one fifth deployed, the decision pass requests gear retraction.
        if !object.dynamics.ground_contact_prev && object.dynamics.gear_channel >= 1 << 28 {
            ai_state.controls.request_gear_pulse();
        }
        // 0045c061..0045c0a0: an unspooled rotor does not start merely
        // because navigation wants motion. It starts immediately for an
        // active player target handoff, after the oracle startup timeout,
        // or when the leader's packed control byte 3 is nonzero. The oracle
        // instruction is `cmp cl,[leader*8+0x46ed83]` with CL zeroed at
        // 0045c061; it does not read the post-processed effective collective
        // DAT_004aa370 lane.
        if object.dynamics.rotor_rail == 0 {
            if self.wingman_handoff_target >= 0
                || self.tick + 1 >= 1_200
                || self.leader_collective_control_byte != 0
            {
                ai_state.controls.request_rotor_pulse();
            }
        }

        // Expanded object-obstruction scan at 0045c0a1..0045c0cd. This is
        // not a player-separation steering behavior and not a crash damage
        // path: on a hit WING writes only collective. If the unsigned wing
        // altitude is at/above the victim origin it uses full collective and
        // jumps straight to the physics tail; below the victim it writes the
        // descent/clear collective and still enters the terrain-probe chain.
        if let Some((_, victim_alt)) = self.wing_expanded_object_scan(index, object) {
            if (object.alt as u32) < (victim_alt as u32) {
                ai_state.controls.bytes[3] = 135;
                self.aircraft_terrain_avoidance(index, object, ai_state);
            } else {
                ai_state.controls.bytes[3] = 255;
            }
            return;
        }

        // Player team-handoff consumption at 0045c0d2..0045c13b precedes
        // ordinary retention. A valid handed-off slot is copied directly into
        // the WING object's target lane and enters engagement without the
        // 512-tick/LOS retention conjunction. The global handoff slot stays
        // nonnegative while valid (HUD LINK ACTIVE); it is reset only when
        // the target no longer carries any 0xe0 target bits.
        let mut target_valid = false;
        if self.wingman_handoff_target >= 0 {
            let handoff_index = self.wingman_handoff_target as u32;
            let handoff_object = self.objects.get_index(handoff_index).cloned();
            // 0045c0dc..0045c102: a handoff equal to the WING object itself
            // falls into the same invalidate-and-rescan branch as a target
            // whose 0xe0 bits are clear. The slot copy and validity test are
            // otherwise direct; there is no generation check in the oracle.
            if handoff_index != index
                && handoff_object
                    .as_ref()
                    .is_some_and(|target| target.has_scan_identity())
            {
                if let Some(target) = handoff_object {
                    ai_state.target = Some(ObjectId {
                        index: handoff_index,
                        generation: target.generation,
                    });
                }
                target_valid = true;
            } else {
                self.wingman_handoff_target = -1;
                ai_state.target = None;
            }
        }

        // Ordinary target validation at 0045c104..0045c135 is a strict
        // conjunction: target bits nonzero, the object-phased 512-tick
        // reconsideration window nonzero, AND the carry-clear LOS result.
        if !target_valid {
            if let Some(target_id) = ai_state.target {
                target_valid = self
                    .objects
                    .get(target_id)
                    .is_some_and(|target| {
                        target.has_scan_identity()
                            && phase & 511 != 0
                            && self.observer_line_of_sight_clear(
                                index,
                                object.flags,
                                target_id.index,
                                target,
                            )
                    });
            }
        }

        let mut candidates = [None, None, None];
        if !target_valid {
            // The oracle scans on every targetless decision pass regardless
            // of the last command - including command zero, the hold/scout/
            // base orders and the follow orders. Only the scan entry biases
            // differ: order 2 enters through 004502ec (bit-0x10-clear
            // candidates penalized by 0x14d55020), order 3 through 004502d6
            // (bit-0x10-set penalized), everything else through the unbiased
            // 00450302 entry.
            let (air_bonus, ground_bonus) = match command {
                2 => (0, WING_SCAN_CLASS_BONUS),
                3 => (WING_SCAN_CLASS_BONUS, 0),
                _ => (0, 0),
            };
            let scan_old_target = ai_state.target;
            candidates =
                self.scan_threat_candidates(index, object, ai_state.control, air_bonus, ground_bonus);
            if let Some(best) = candidates[0] {
                // Scanner tail 00450350..00450363: when the best candidate is
                // the scan entry's old target and a second candidate exists,
                // acquisition/handoff uses the second candidate. Awareness
                // writes happen for that selected candidate before any WING
                // command-specific retention rejection.
                let scan_selected = if Some(best) == scan_old_target {
                    candidates[1].unwrap_or(best)
                } else {
                    best
                };
                let observer_id = ObjectId { index, generation };
                self.record_threat_helper_scan_lock_for(observer_id, scan_selected);
                // 004503a4..004503b8: hold-fire bit 0x08 still writes
                // awareness, then exits through the scanner failure branch
                // that clears both target lanes. Otherwise the old target is
                // copied into the previous-target lane before WING applies
                // its command-specific retention filter.
                if ai_state.control & (1 << 3) != 0 {
                    ai_state.previous_target = None;
                    ai_state.target = None;
                    self.aircraft_terrain_avoidance(index, object, ai_state);
                    return;
                }
                ai_state.previous_target = scan_old_target;
                let best_flags = self
                    .objects
                    .get(scan_selected)
                    .map(|target| target.flags)
                    .unwrap_or(0);
                // Post-scan retention filter at 0045c448..0045c516: order 2
                // retains only bit-0x10-set targets, order 3 only
                // bit-0x10-clear targets, and order 4 never retains - it is
                // the weapons-hold evade command. Order 6 overrides the
                // scan choice with the first candidate whose own target is
                // the leader object and whose flags carry bit 0x20.
                let mut retained = match command {
                    2 if best_flags & object_flags::AIRBORNE == 0 => None,
                    3 if best_flags & object_flags::AIRBORNE != 0 => None,
                    4 => None,
                    _ => Some(scan_selected),
                };
                if command == 6 {
                    retained = None;
                    for candidate in candidates.into_iter().flatten() {
                        let attacker_of_player = self.player.is_some_and(|player| {
                            self.owner_target_link(candidate.index, candidate.generation)
                                .is_some_and(|link_id| link_id.index == player.index)
                        });
                        let is_priority = self
                            .objects
                            .get(candidate)
                            .is_some_and(|target| target.is_high_priority_target());
                        if attacker_of_player && is_priority {
                            retained = Some(candidate);
                            break;
                        }
                    }
                }
                if let Some(selected) = retained {
                    if self
                        .objects
                        .get(selected)
                        .is_some_and(|target| target.has_scan_identity())
                    {
                        ai_state.previous_target = ai_state.target;
                        ai_state.target = Some(selected);
                        // The oracle ends the decision pass after a scan
                        // retention: no navigation or fire-control bytes are
                        // produced, so the previous control bytes persist
                        // until the next 16-tick quantum validates the fresh
                        // target. Only terrain avoidance still runs.
                        self.aircraft_terrain_avoidance(index, object, ai_state);
                        return;
                    }
                }
            }
        }

        if target_valid {
            if let Some(target_id) = ai_state.target {
                if let Some(target_object) = self.objects.get(target_id).cloned() {
                    self.wing_engagement_control(
                        index,
                        target_id.index,
                        object,
                        &target_object,
                        ai_state,
                        phase,
                    );
                }
            }
        } else {
            ai_state.target = None;
            self.wing_navigation_control(object, ai_state, candidates);
        }
        self.aircraft_terrain_avoidance(index, object, ai_state);
    }

    /// Weapon execution cadence for HELO. Modes 1/2/3 consume the persistent
    /// burst byte once per accepted 8-tick quantum; finite ammunition bit
    /// 0x20 checks and decrements the positional lane, while clear means
    /// infinite ammunition rather than no permission.
    pub(super) fn aircraft_weapon_spawn(
        &mut self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> Option<(crate::object::Object, Option<MissileState>)> {
        let mode = ai_state.controls.bytes[7];
        // Weapon-category tuning suppresses fire at acceptance: modes
        // 0..=3 map to cannon/rockets/Stingers/Hellfires. A disabled
        // category produces no shot and consumes no burst/ammo lanes.
        if mode <= 3 {
            let bit = match mode {
                0 => weapon_toggle::CANNON,
                1 => weapon_toggle::ROCKETS,
                2 => weapon_toggle::STINGERS,
                _ => weapon_toggle::HELLFIRES,
            };
            if let Some(side) = self.tuning_side_for_index(index, object.flags) {
                if self.tuning.group(side).weapon_disabled(bit) {
                    return None;
                }
            }
        }
        let mut spawn_position = (object.x, object.z, object.alt);
        if mode == 0 {
            if ai_state.controls.bytes[4] == 0 && !ai_state.controls.trigger_held() {
                return None;
            }
            ai_state.controls.bytes[4] = 0;
            if ai_state.move_verb.is_rotor() {
                // 00459a00..00459a1b: the HELO/CHIN mode-0 cannon path
                // offsets the spawn origin by part-0 attachment 7 through
                // 00428b71 before the shared 004a8ac5 constructor.
                spawn_position = self.npc_mount_position(index, object, 7, spawn_position);
            }
            if ai_state.move_verb == AircraftMoveVerb::Wing {
                // 0045c96f..0045c978: WING mode-0 fire first reports
                // AX=0x0c02 through positional helper 0040db7e, then writes
                // noise byte 4. The tail decrements the noise byte on even
                // object-phase ticks and feeds it to the detection signature
                // in the same tick. The oracle reports from the part-0x0c
                // muzzle position; cg-core does not yet carry that attachment
                // offset, so the event uses the same constructor origin as
                // the projectile until hardpoint geometry is represented.
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: WING_DIRECT_FIRE_SOUND,
                    x: spawn_position.0,
                    z: spawn_position.1,
                    alt: spawn_position.2,
                    source: None,
                });
                ai_state.cannon_noise = 4;
            }
            if ai_state.move_verb.is_rotor() {
                // 00459a00..00459a1b: HELO/CHIN mode-0 fire shares the
                // 004a8ac5 tracer constructor whose packed sound bytes are
                // AX=0x0702 - sound 7, range class 2 - reported at the
                // mount-displaced spawn origin.
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: GUN1_DIRECT_FIRE_SOUND,
                    x: spawn_position.0,
                    z: spawn_position.1,
                    alt: spawn_position.2,
                    source: None,
                });
            }
            // 004a8b16..004a8b47 / 004a8c36..004a8c67: both type-7 tracer
            // constructors build the round's attitude from the airframe
            // attitude lanes plus the live gun-servo offsets (478d80 added
            // to the pitch lane, 472d80 to the yaw lane; roll passes
            // unmodified), then rotate the -0xd5552 impulse through that
            // servo-adjusted attitude. Velocity inheritance differs by
            // constructor: the rotorcraft path 004a8ac5 (callers
            // 00459a28/0045a43b) adds the full launcher velocity lanes,
            // while the WING path 004a8bee (caller 0045c97f) halves each
            // lane with sar-1 first.
            let pitch = object.pitch.wrapping_add(object.dynamics.gun_elevation as u32);
            let yaw = object.yaw.wrapping_add(object.dynamics.gun_azimuth as u32);
            let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
                0,
                -BULLET_IMPULSE,
                0,
                cg_mission::TransformEntry {
                    pitch,
                    roll: object.roll,
                    yaw,
                },
            );
            let inherited_velocity = if ai_state.move_verb.is_rotor() {
                (object.vx, object.vz, object.vy)
            } else {
                (object.vx >> 1, object.vz >> 1, object.vy >> 1)
            };
            return Some((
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
                    vx: inherited_velocity.0 + i64::from(impulse_x),
                    vz: inherited_velocity.1 + i64::from(impulse_z),
                    vy: inherited_velocity.2 + i64::from(impulse_y),
                    pitch,
                    yaw,
                    roll: object.roll,
                    rotor: 0,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                },
                None,
            ));
        }
        if mode > 3 || ai_state.controls.bytes[4] == 0 {
            return None;
        }
        // WING ordnance gate at 0045c997..0045c9ac: every nonzero weapon
        // mode waits for the auxiliary bay/stores rail to reach exactly the
        // endpoint. A closed rail only requests actuator bit 0x04; it does
        // not consume the burst byte or toggle the hardpoint.
        if ai_state.move_verb == AircraftMoveVerb::Wing
            && ai_state.wing_aux_rail < AIR_ROTOR_RAIL_MAX as i32
        {
            ai_state.controls.request_stores_pulse();
            return None;
        }
        let ammo_index = usize::from(mode - 1);
        // Oracle HELO ordnance ordering (00459a40..00459aac): the burst byte
        // and hardpoint parity are consumed before the ammunition lane is
        // consulted, so a dry fire still advances the alternation.
        if ai_state.move_verb.is_rotor() {
            ai_state.controls.bytes[4] = ai_state.controls.bytes[4].saturating_sub(1);
            ai_state.hardpoint_parity = !ai_state.hardpoint_parity;
            // 00459a89..00459aac: the launch origin is the object position
            // plus part-0 attachment record (parity & 1) + 5 - the
            // alternating left/right rocket rail - via 00428b71.
            let mount_index = usize::from(ai_state.hardpoint_parity) + 5;
            spawn_position = self.npc_mount_position(index, object, mount_index, spawn_position);
        }
        if ai_state.control & (1 << 5) != 0 {
            if ai_state.ammo[ammo_index] == 0 {
                return None;
            }
            ai_state.ammo[ammo_index] -= 1;
        }
        if ai_state.move_verb == AircraftMoveVerb::Wing {
            ai_state.controls.bytes[4] = ai_state.controls.bytes[4].saturating_sub(1);
            ai_state.hardpoint_parity = !ai_state.hardpoint_parity;
        }
        if mode == 1 {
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
                    // Spawn 004a8df9: launch pitch is the airframe pitch
                    // plus the live DAT_00476d80 vertical fire-control
                    // channel - the same lane the player path names
                    // rocket_pitch_offset.
                    pitch: object
                        .pitch
                        .wrapping_add(object.dynamics.rocket_pitch_offset as u32),
                    yaw: object.yaw,
                    roll: 0,
                    rotor: 0,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                },
                None,
            ));
        }
        let weapon_class = if mode == 2 {
            WeaponSlot::Stingers
        } else {
            WeaponSlot::Hellfires
        };
        let target_lock = ai_state
            .target
            .map(|target_id| target_id.index as i64)
            .unwrap_or(-1);
        let (projectile, mut guidance) =
            Self::guided_spawn(object, spawn_position, weapon_class, target_lock, index as i64, false, snapshot);
        if ai_state.move_verb == AircraftMoveVerb::Wing && mode == 3 {
            // 0045ca98: the WING class-3 branch overwrites the spawned
            // type-6 round's tick vector with 004a96f5, the fire-and-forget
            // homing variant. In the independent representation that is the
            // own-link guidance mode rather than launcher-retargeted HELL.
            guidance.sidewinder = true;
        }
        Some((projectile, Some(guidance)))
    }

    /// NPC airframe mount-displaced spawn origin: oracle `00428b71` scales
    /// the launcher type's part-0 attachment record by the object scale lane
    /// `DAT_00447ae0` (0x15555 for observed aircraft) and rotates it by the
    /// airframe attitude with direct 512-entry trig lookups. Types without a
    /// registered attachment table keep the unshifted launcher origin.
    fn npc_mount_position(
        &self,
        index: u32,
        object: &crate::object::Object,
        mount_index: usize,
        base_position: (i64, i64, i64),
    ) -> (i64, i64, i64) {
        let record_key = object_key(index, object.generation);
        let Some(attachment) = self
            .destruction
            .get(&record_key)
            .and_then(|destruction| destruction.registration.body_attachments.get(mount_index))
            .copied()
        else {
            return base_position;
        };
        let (delta_x, delta_z, delta_alt) = geometry::spawn_mount_displacement(
            attachment,
            PLAYER_OBJECT_SCALE,
            object.pitch as u32,
            object.roll as u32,
            object.yaw as u32,
        );
        (
            base_position.0.wrapping_add(delta_x as i64),
            base_position.1.wrapping_add(delta_z as i64),
            base_position.2.wrapping_add(delta_alt as i64),
        )
    }

    /// Steering-byte writer shared by the AIRP engagement cone dispatch
    /// (0x45d1e5..0x45d209) and the route-following steer (0x45d2d5..
    /// 0x45d2ec): `control[0] = -steering_input`, `control[1] = 0`,
    /// `control[2] = (-steering_input) - ((-steering_input) sar 2)`.
    fn airp_steering_write(ai_state: &mut AircraftAiState, steering_input: i8) {
        let negated = steering_input.wrapping_neg();
        ai_state.controls.bytes[0] = negated as u8;
        ai_state.controls.bytes[1] = 0;
        ai_state.controls.bytes[2] = negated.wrapping_sub(negated >> 2) as u8;
    }

    /// AIRP route leg 0x45d250..0x45d2ec: compiled waypoint tables
    /// DAT_0045ffb0/DAT_00460330, faction-packed waypoint latch
    /// DAT_00462408, chain advance via DAT_004606b0, else steering bytes.
    fn airp_route_waypoint_control(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        let Some((waypoint_x, waypoint_z)) = self.compiled_waypoint_position(ai_state.route) else {
            return;
        };
        let delta_x = wrapped_position_delta(waypoint_x - object.x);
        let delta_z = wrapped_position_delta(waypoint_z - object.z);
        // 00453c63 returns the octagonal magnitude in ecx; the oracle
        // registers carry self-minus-waypoint deltas while the independent
        // helpers take target-minus-self - the magnitude is sign-symmetric.
        let distance = oracle_vector_magnitude(delta_x as i32, delta_z as i32) as u32;
        if distance <= AIRP_ROUTE_CAPTURE_RANGE {
            // 0x45d281..0x45d2a7: bitmap write `(faction<<8 + route)>>3` -
            // the same `unit*256 + designator` bit index set_waypoint_latch
            // uses; 0x46b580 is the object's mission-unit/faction byte.
            if let Some(unit) = object.unit {
                self.set_waypoint_latch(unit, UnitRef(ai_state.route as u32));
            }
            // 0x45d2a8..0x45d2b7: chain advance - the route link byte, with
            // 0xff meaning plain +1.
            let route_link = self.compiled_route_link(ai_state.route);
            ai_state.route = if route_link == 255 {
                ai_state.route.wrapping_add(1)
            } else {
                route_link
            };
            // The oracle AIRP body writes DAT_0046bd80 in place - the
            // advanced byte is the same slot lane the POS loader seeded.
            let route_object_id = crate::object::ObjectId { index, generation: 0 };
            let (_, control_lane) = self.objects.route_control(route_object_id).unwrap_or((0, 0));
            self.objects.write_route_control(route_object_id, ai_state.route, control_lane);
            return;
        }
        // 0x45d2bf..0x45d2ec: quantized bearing error, negated into the
        // shared steering-byte writer. The oracle's pseudoabs fold is
        // computed but unused on this path.
        let bearing = bearing32(delta_x, delta_z);
        let quantized_yaw_error =
            (bearing.wrapping_sub(object.yaw) as i32).wrapping_add(1 << 23) >> 24;
        Self::airp_steering_write(ai_state, quantized_yaw_error as i8);
    }

    /// AIRP engagement body 0x45d09d..0x45d209: spin-up, engagement
    /// collective, fire-control lanes, cone dispatch, steering bytes.
    /// Returns whether control continues into the terrain lookahead; the
    /// out-of-cone close-range branch jumps straight to the jitter tail.
    fn airp_engagement_control(
        &mut self,
        index: u32,
        target_index: u32,
        object: &mut crate::object::Object,
        target: &crate::object::Object,
        ai_state: &mut AircraftAiState,
        phase: u32,
    ) -> bool {
        // 0x45d09d..0x45d0b2: a stopped thrust rail requests actuator bit 2
        // regardless of the route byte.
        if object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }
        ai_state.controls.bytes[3] = AIRP_ENGAGEMENT_COLLECTIVE;
        let delta_x = wrapped_position_delta(target.x - object.x);
        let delta_z = wrapped_position_delta(target.z - object.z);
        // 00453c63 receives self-minus-target register deltas and returns
        // the angle in eax plus the octagonal range in ecx; bearing32 and
        // oracle_vector_magnitude supply the same pair.
        let bearing = bearing32(delta_x, delta_z);
        let yaw_error = bearing.wrapping_sub(object.yaw) as i32;
        object.dynamics.desired_gun_azimuth = yaw_error;
        let distance = oracle_vector_magnitude(delta_x as i32, delta_z as i32);
        ai_state.target_range = distance as u32;

        // 0x45d0f9..0x45d118: triangular time-of-flight drop - the same
        // dword pipeline as the HELO term: q=range/0xd5552 unsigned,
        // low32((q*q+q)>>1 * gravity), negate, times three, shr 3.
        let range_quantum = (distance as u32) / (feet(10) as u32);
        let triangular_number =
            ((u64::from(range_quantum) * u64::from(range_quantum) + u64::from(range_quantum)) >> 1) as u32;
        let mut drop_offset = triangular_number.wrapping_mul(ORACLE_GRAVITY as u32);
        drop_offset = drop_offset.wrapping_neg().wrapping_mul(3) >> 3;
        let target_profile = self.collision_profile_at(target_index, target);
        let own_profile = self.collision_profile_at(index, object);
        // Type-record +0x94 is the midpoint of the +0x98/+0x9c vertical
        // collision interval (collision-spec §6.2).
        let target_mid =
            target.alt + ((target_profile.upper_extent + target_profile.lower_extent) >> 1);
        let own_mid = object.alt + ((own_profile.upper_extent + own_profile.lower_extent) >> 1);
        let height_delta = target_mid
            .wrapping_sub(own_mid)
            .wrapping_add(i64::from(drop_offset as i32));
        let (elevation, _) = elevation32(height_delta, i64::from(distance));
        // 0x45d14b..0x45d152: unclamped angle-minus-pitch lane write.
        object.dynamics.desired_gun_elevation = elevation.wrapping_sub(object.pitch as i32);

        // 0x45d159..0x45d199: quantized azimuth error, pseudoabs fold, then
        // `add al,al` - the doubled low byte feeds the steering write for
        // the two inner cones.
        let quantized_yaw_error = yaw_error.wrapping_add(1 << 23) >> 24;
        let abs_yaw_error = pseudoabs32(quantized_yaw_error) as u8;
        let doubled_error_byte = (quantized_yaw_error as u8).wrapping_mul(2) as i8;
        if abs_yaw_error <= 6 {
            // 0x45d19d..0x45d1dd: near cone - servo snapshot plus the
            // fire-request byte. Control bit 0x10 holds fire unless the
            // global tick & 0x60 window is clear.
            if ai_state.control & (1 << 4) == 0 || phase & ((1 << 6) | (1 << 5)) == 0 {
                object.dynamics.gun_azimuth = object.dynamics.desired_gun_azimuth;
                object.dynamics.gun_elevation = object.dynamics.desired_gun_elevation;
                object.dynamics.desired_rocket_pitch_offset = object.dynamics.desired_gun_elevation;
                ai_state.controls.bytes[7] = 0;
                ai_state.controls.bytes[4] = 1;
            }
            Self::airp_steering_write(ai_state, doubled_error_byte);
            true
        } else if abs_yaw_error <= 16 {
            Self::airp_steering_write(ai_state, doubled_error_byte);
            true
        } else if ai_state.target_range < AIRP_FAR_TURN_RANGE {
            // 0x45d17b..0x45d186: out-of-cone inside the turn radius -
            // straight to the jitter tail, no steering writes.
            false
        } else {
            // 0x45d18c..0x45d19b: fixed-turn constant 0x2d (0x50 with
            // control bit 0x02) xored with the quantized sign byte.
            let turn: u8 = if ai_state.control & (1 << 1) != 0 { 80 } else { 45 };
            let quantized_high_byte = (quantized_yaw_error >> 8) as u8;
            Self::airp_steering_write(ai_state, (turn ^ quantized_high_byte) as i8);
            true
        }
    }

    /// AIRP three-probe lookahead 0x45d317..0x45d432: packed-cell mip-2
    /// samples at position + velocity*multiplier for multipliers
    /// 1/32/64, each biased +0x1aaaa4 and unsigned-compared against
    /// altitude. Probe-1 deep clearance (at least 0x14d5502 below) relaxes
    /// the collective to 0xc8; any probe at/above altitude runs the escape
    /// maneuver at 0x45d434.
    fn airp_terrain_lookahead(
        &mut self,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        let avoidance_probe = self.terrain_avoidance_height.as_deref();
        let Some(flight) = self.flight.as_ref() else {
            return;
        };
        let sample = |x: i64, z: i64| -> u32 {
            avoidance_probe.map_or_else(
                || (flight.terrain_height)(x as i32, z as i32),
                |sampler| sampler(x as i32, z as i32),
            ) as u32
        };
        let lookahead_level = |lookahead_scale: i64| -> u32 {
            let lookahead_x = wrapped_position_add(object.x, object.vx.wrapping_mul(lookahead_scale));
            let lookahead_z = wrapped_position_add(object.z, object.vz.wrapping_mul(lookahead_scale));
            sample(lookahead_x, lookahead_z).wrapping_add(AIRP_TERRAIN_MARGIN)
        };
        let alt = object.alt as u32;
        let near_level = lookahead_level(1);
        if near_level >= alt {
            Self::airp_escape_controls(ai_state, &mut self.wind.rng);
            return;
        }
        // 0x45d36f..0x45d378: deep probe-1 clearance relaxes the collective.
        if alt.wrapping_sub(near_level) >= AIRP_DEEP_CLEARANCE {
            ai_state.controls.bytes[3] = AIRP_DEEP_CLEARANCE_COLLECTIVE;
        }
        if lookahead_level(32) >= alt || lookahead_level(64) >= alt {
            Self::airp_escape_controls(ai_state, &mut self.wind.rng);
        }
    }

    /// AIRP escape maneuver 0x45d434..0x45d45d: one master draw; its
    /// arithmetically shifted low byte drives roll (>>4) and pedal (>>5),
    /// with the fixed climb/turn pair 0xff/0x0a.
    fn airp_escape_controls(ai_state: &mut AircraftAiState, rng: &mut u32) {
        let draw = (cg_mission::ai::advance_oracle_rng(rng) as u8) as i8;
        let roll = draw >> 4;
        ai_state
            .controls
            .set_axes(roll as u8, 10, (roll >> 1) as u8, u8::MAX);
    }

    /// AIRP decision block 0x45cffe..0x45d45e, entered on global-phase
    /// `& 0xf == 0` ticks while the aircraft is live: spin-up request,
    /// shared obstruction scan 0044fe64, engagement or rescan+route
    /// control, and the terrain-lookahead chain.
    fn airp_decision_control(
        &mut self,
        index: u32,
        generation: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) {
        let phase = self.ground_phase_tick(index);
        // 0x45cffe..0x45d01c: route byte set with a stopped thrust rail
        // requests actuator bit 0x02 - the same spin-up idiom as HELO.
        if ai_state.route != 0 && object.dynamics.rotor_rail == 0 {
            ai_state.controls.request_rotor_pulse();
        }
        // 0x45d023..0x45d061: shared obstruction scan. A victim at-or-below
        // this aircraft's altitude (unsigned dword compare) produces the
        // climb-and-bank byte pair and jumps straight to the jitter tail;
        // a victim above descends and falls into the terrain lookahead.
        if let Some((_, victim_alt)) = self.wing_expanded_object_scan(index, object) {
            if (object.alt as u32) >= (victim_alt as u32) {
                ai_state.controls.bytes[3] = AIR_ESCAPE_COLLECTIVE;
                ai_state.controls.bytes[1] = AIRP_ABOVE_VICTIM_PITCH;
                return;
            }
            ai_state.controls.bytes[3] = AIRP_BELOW_VICTIM_COLLECTIVE;
            ai_state.controls.bytes[1] = AIRP_BELOW_VICTIM_PITCH;
            self.airp_terrain_lookahead(object, ai_state);
            return;
        }
        // 0x45d066..0x45d097: retained-target validation - lane present,
        // flag bits 0xe0 set, rescan quantum not reached (global tick
        // & 0x1ff != 0), and line-of-sight clear.
        let target_valid = ai_state
            .target
            .and_then(|target| {
                self.objects.get(target).map(|target_object| (target, target_object))
            })
            .map(|(target, target_object)| {
                target_object.has_scan_identity()
                    && phase & 511 != 0
                    && self.observer_line_of_sight_clear(
                        index,
                        object.flags,
                        target.index,
                        target_object,
                    )
            })
            .unwrap_or(false);
        if target_valid {
            if let Some(target_id) = ai_state.target {
                if let Some(target_object) = self.objects.get(target_id).cloned() {
                    if self.airp_engagement_control(
                        index,
                        target_id.index,
                        object,
                        &target_object,
                        ai_state,
                        phase,
                    ) {
                        self.airp_terrain_lookahead(object, ai_state);
                    }
                    return;
                }
            }
        }
        // 0x45d20e..0x45d223: no-target lane clears plus the zero-bonus
        // weighted rescan 00450302 - a lock skips route control.
        object.dynamics.desired_gun_elevation = 0;
        object.dynamics.desired_gun_azimuth = 0;
        let observer_id = ObjectId { index, generation };
        if self.aircraft_apply_threat_scan(observer_id, object, ai_state) {
            self.airp_terrain_lookahead(object, ai_state);
            return;
        }
        // 0x45d229..0x45d24d: rescan found nothing - clear the fire-request
        // byte, then cruise or follow the compiled route.
        ai_state.controls.bytes[4] = 0;
        if ai_state.route == 0 {
            // 0x45d2ee..0x45d30f: route-free cruise bytes e7/00/ee/c3.
            ai_state
                .controls
                .set_axes(231, 0, 238, AIRP_BELOW_VICTIM_COLLECTIVE);
        } else {
            // 0x45d23e..0x45d24d: route-following fixed pitch/collective.
            ai_state.controls.bytes[1] = 0;
            ai_state.controls.bytes[3] = AIRP_ROUTE_COLLECTIVE;
            self.airp_route_waypoint_control(index, object, ai_state);
        }
        self.airp_terrain_lookahead(object, ai_state);
    }

    /// AIRP jitter/attitude tail 0x45d45f..0x45d4ed - the identical byte
    /// sequence to the HELO jitter front: roll/pitch input expansion,
    /// sar-6 decay, one master draw into the yaw-rate lane, pedal feed.
    /// Runs whenever the contact byte is clear, live or airborne-dead.
    fn airp_jitter_tail(&mut self, object: &mut crate::object::Object, ai_state: &AircraftAiState) {
        if object.dynamics.ground_contact_prev {
            return;
        }
        let roll_input = i32::from(ai_state.controls.bytes[0] as i8).wrapping_mul(3 << 15);
        let pitch_input = i32::from(ai_state.controls.bytes[1] as i8).wrapping_mul(3 << 15);
        object.roll = object.roll.wrapping_sub(roll_input as u32);
        object.pitch = object.pitch.wrapping_add(pitch_input as u32);
        object.roll = object.roll.wrapping_sub(((object.roll as i32) >> 6) as u32);
        object.pitch = object.pitch.wrapping_sub(((object.pitch as i32) >> 6) as u32);
        // 0x45d4be: the per-tick master draw - the first oracle divergence
        // for AIRP aircraft in the c1m5 replay binds at this call.
        let random = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32;
        let mut yaw_rate = object.dynamics.yaw_rate.wrapping_add(random >> 22);
        let mut damping = yaw_rate >> 4;
        if damping >= 0 {
            damping >>= 1;
        }
        yaw_rate = yaw_rate.wrapping_sub(damping);
        yaw_rate = yaw_rate.wrapping_add(i32::from(ai_state.controls.bytes[2] as i8) << 12);
        object.dynamics.yaw_rate = yaw_rate;
        object.yaw = object.yaw.wrapping_sub(yaw_rate as u32);
    }

    /// AIRP weapon dispatch 0x45d509..0x45d5d9 plus the type-7 round
    /// constructor 0x4a9e65: mount-0 displaced origin, fire-timer write,
    /// servo-adjusted attitude, launcher velocity plus the rotated
    /// -0xd5552 impulse. The AX=0x0a01 positional report plays before the
    /// slot claim. Gate: `controls[7] == 0` and either the fire-request
    /// byte or actuator bit 0x80.
    fn airp_weapon_spawn(
        &mut self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &mut AircraftAiState,
    ) -> Option<crate::object::Object> {
        if ai_state.controls.bytes[7] != 0
            || (ai_state.controls.bytes[4] == 0 && !ai_state.controls.trigger_held())
        {
            return None;
        }
        // 0x45d540: the request byte is consumed before the spawn context
        // is built.
        ai_state.controls.bytes[4] = 0;
        // 0x45d548..0x45d5cc: scratch context - attitude/position/scale
        // globals, depth 1, mount index 0 through 00425744.
        let spawn_position = self.npc_mount_position(index, object, 0, (object.x, object.z, object.alt));
        // 0x45d5d2: fire timer write precedes the constructor call.
        ai_state.airp_fire_timer = 4;
        // 0x4a9e79: constructor report AX=0x0a01 through 0040db7e, emitted
        // at the displaced origin before the slot claim.
        self.positional_sound_events.push(PositionalSoundEvent {
            spec: GUN2_DIRECT_FIRE_SOUND,
            x: spawn_position.0,
            z: spawn_position.1,
            alt: spawn_position.2,
            source: None,
        });
        // 0x4a9eb6..0x4a9f2c: the round's attitude is the airframe attitude
        // plus the live gun-servo offsets (472d80/478d80); the -0xd5552
        // impulse rotates through that new-object attitude (the rotation
        // helpers index edi - the round under construction - during the
        // calls, before the esi/edi swap at 0x4a9f83), then full launcher
        // velocity is added.
        let pitch = object.pitch.wrapping_add(object.dynamics.gun_elevation as u32);
        let yaw = object.yaw.wrapping_add(object.dynamics.gun_azimuth as u32);
        let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
            0,
            -BULLET_IMPULSE,
            0,
            cg_mission::TransformEntry {
                pitch,
                roll: object.roll,
                yaw,
            },
        );
        Some(crate::object::Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Bullet,
            unit: None,
            x: spawn_position.0,
            z: spawn_position.1,
            alt: spawn_position.2,
            // 0x4a9eab: flags lane copied from type-record 7's +0xad byte -
            // the 0x10 scanner-priority bit matches the observed rounds.
            flags: object_flags::AIRBORNE,
            damage: 0,
            // 0x4a9f60: hitpoint/payload lane 0x33.
            hull: AIRP_ROUND_HITPOINTS,
            age: 0,
            vx: object.vx.wrapping_add(i64::from(impulse_x)),
            vz: object.vz.wrapping_add(i64::from(impulse_z)),
            vy: object.vy.wrapping_add(i64::from(impulse_y)),
            pitch,
            yaw,
            roll: object.roll,
            rotor: 0,
            // 0x4a9f6e: the per-object radius lane carries the type-7
            // radius 0xaaaa8.
            blast_radius: feet(8),
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        })
    }

    /// AIRP actuator/signature/contact/ballistic tail 0x45d5de..0x45d914.
    /// Runs every tick for live and airborne-dead airframes alike.
    fn integrate_airp(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
        wind_x: i32,
        wind_z: i32,
    ) {
        // 0x45d5de..0x45d61c: thrust rail - actuator bit 0x02, direction
        // latch bit 0x08 of DAT_004a3580, unsigned JBE endpoint.
        if ai_state.controls.rotor_pulse() {
            let rail_step = if ai_state.rotor_reversing {
                -AIR_ROTOR_RAIL_STEP
            } else {
                AIR_ROTOR_RAIL_STEP
            };
            let next_rail = object.dynamics.rotor_rail.wrapping_add(rail_step);
            if (next_rail as u32) <= AIR_ROTOR_RAIL_MAX {
                object.dynamics.rotor_rail = next_rail;
            } else {
                ai_state.rotor_reversing = !ai_state.rotor_reversing;
                ai_state.controls.clear_rotor_pulse();
            }
        }
        object.dynamics.rotor_moving = ai_state.controls.rotor_pulse();
        object.dynamics.rotor_reversing = ai_state.rotor_reversing;
        // 0x45d623..0x45d67b: the previous control-byte-6 copy refreshes
        // between the rails, then the gear rail - actuator bit 0x01,
        // rising-edge AX=0x805 report with no contact suppression,
        // direction latch 0x04, unsigned JBE endpoint 0x50000000.
        let control6_prev = ai_state.control6_prev;
        ai_state.control6_prev = ai_state.controls.bytes[6];
        if ai_state.controls.gear_pulse() {
            if control6_prev & 1 == 0 {
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: NPC_GEAR_RAIL_SOUND,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    source: None,
                });
            }
            let rail_step = if ai_state.gear_reversing {
                -AIR_GEAR_RAIL_STEP
            } else {
                AIR_GEAR_RAIL_STEP
            };
            let next_rail = object.dynamics.gear_channel.wrapping_add(rail_step);
            if (next_rail as u32) <= AIR_GEAR_RAIL_MAX {
                object.dynamics.gear_channel = next_rail;
            } else {
                ai_state.gear_reversing = !ai_state.gear_reversing;
                ai_state.controls.clear_gear_pulse();
            }
        }
        object.dynamics.gear_moving = ai_state.controls.gear_pulse();
        object.dynamics.gear_reversing = ai_state.gear_reversing;
        object.rotor = i64::from(object.dynamics.rotor_rail);

        // 0x45d682..0x45d6a3: altitude guard - a non-descending vy halves
        // above 0x6000000 (signed compare).
        if object.alt > AIRP_HIGH_ALTITUDE && object.vy >= 0 {
            object.vy = i64::from((object.vy as i32) >> 1);
        }
        // 0x45d6a4..0x45d6dc: level-0 packed-cell probe (DAT_004291c4) -
        // the same rounded direct reader behind flight.terrain_height.
        let terrain = self
            .flight
            .as_ref()
            .map(|flight| (flight.terrain_height)(object.x as i32, object.z as i32) as i64)
            .unwrap_or(0);
        let clearance = object.alt.wrapping_sub(terrain);
        // 0x45d6de..0x45d717: signature = radius<<6 plus the shared
        // clearance*8 - 0x42aa9a0 altitude penalty while under the bound.
        let record_key = object_key(index, object.generation);
        let object_radius = self
            .destruction
            .get(&record_key)
            .map(|destruction| destruction.registration.collision.coarse_radius as u32)
            .unwrap_or(0);
        let signature = airp_detection_radius(object_radius, clearance);
        if let Some(destruction) = self.destruction.get_mut(&record_key) {
            destruction.detection_radius = signature;
        }
        // 0x45d71e..0x45d733: lift = hi32(low32(headroom*c3) * rail>>16),
        // with headroom = 0x92aa86 - min_u(clearance, 0x92aa86).
        let capped = (clearance as u32).min(AIRP_HEADROOM_CEILING);
        let headroom = AIRP_HEADROOM_CEILING.wrapping_sub(capped);
        let low = headroom.wrapping_mul(u32::from(ai_state.controls.bytes[3]));
        let lift = ((u64::from(low)
            * u64::from((object.dynamics.rotor_rail as u32) >> 16))
            >> 32) as u32 as i32;
        object.dynamics.lift_inst = lift;

        // 0x45d73a..0x45d756: contact byte clears first, then the signed
        // test terrain - type+0x98 >= alt.
        object.dynamics.ground_contact_prev = false;
        let lower_extent = self.collision_profile_at(index, object).lower_extent;
        let contact_y = terrain.wrapping_sub(lower_extent);
        if contact_y >= object.alt {
            // 0x45d758..0x45d7a4: ground-contact align (004a82f1, bilinear
            // probes), snap to the contact plane, clear horizontal
            // velocity, gravity-half + lift into vy, clamp, set the byte.
            if let Some(flight) = self.flight.as_ref() {
                let align_probe = self
                    .ground_contact_height
                    .as_deref()
                    .unwrap_or(&*flight.terrain_height);
                crate::flight::ground_contact_align(object, |x, z| align_probe(x, z));
            }
            object.alt = contact_y;
            object.vx = 0;
            object.vz = 0;
            object.vy += (ORACLE_GRAVITY >> 1) + i64::from(lift);
            if object.vy < 0 {
                object.vy = 0;
            }
            object.dynamics.ground_contact_prev = true;
        } else {
            // 0x45d7a9..0x45d8be: ballistic force accumulation - three
            // accumulator lanes, the lift trig products, the
            // lift+(rail>>0x15) forward brake, the yaw basis transform,
            // wind advection, and gravity-half into vy.
            let sin_pitch = crate::flight::oracle_sin(object.pitch);
            let cos_pitch = crate::flight::oracle_cos(object.pitch);
            let sin_roll = crate::flight::oracle_sin(object.roll);
            let cos_roll = crate::flight::oracle_cos(object.roll);
            let sin_yaw = crate::flight::oracle_sin(object.yaw);
            let cos_yaw = crate::flight::oracle_cos(object.yaw);
            let mut acc_longitudinal = 0i32;
            let mut acc_lateral = 0i32;
            let mut acc_vertical = lift;
            acc_longitudinal = acc_longitudinal.wrapping_add(crate::flight::fmul31(
                crate::flight::fmul31(lift, cos_roll),
                sin_pitch,
            ));
            acc_lateral = acc_lateral.wrapping_sub(crate::flight::fmul31(
                crate::flight::fmul31(lift, cos_pitch),
                sin_roll,
            ));
            let brake = lift.wrapping_add(((object.dynamics.rotor_rail as u32) >> 21) as i32);
            acc_longitudinal =
                acc_longitudinal.wrapping_sub(crate::flight::fmul31(brake, cos_pitch));
            acc_vertical = acc_vertical.wrapping_add(crate::flight::fmul31(brake, sin_pitch));
            object.vx += i64::from(
                crate::flight::fmul31(acc_longitudinal, sin_yaw)
                    .wrapping_add(crate::flight::fmul31(acc_lateral, cos_yaw))
                    .wrapping_add(wind_x),
            );
            object.vz += i64::from(
                crate::flight::fmul31(acc_longitudinal, cos_yaw).wrapping_sub(
                    crate::flight::fmul31(acc_lateral, sin_yaw).wrapping_add(wind_z),
                ),
            );
            object.vy += i64::from(((ORACLE_GRAVITY as i32) >> 1).wrapping_add(acc_vertical));
        }
        // 0x45d8bf..0x45d90d: position integrate, then sar-7 damping -
        // the vertical damp term is doubled.
        object.x = wrapped_position_add(object.x, object.vx);
        object.z = wrapped_position_add(object.z, object.vz);
        object.alt = wrapped_position_add(object.alt, object.vy);
        object.vx -= object.vx >> 7;
        object.vz -= object.vz >> 7;
        object.vy -= (object.vy >> 7) * 2;
    }

    /// Composite AIRP verb 0x45cedf..0x45d914. The verb owns its death:
    /// contact death is charged to the destruction slot at this scan
    /// position (the oracle path retemplates in place and tail-calls
    /// 0x4a863a), while airborne death counts in the verb head and keeps
    /// ticking the jitter/force tail so its master draws bind at this
    /// slot.
    fn airp_move_tick(
        &mut self,
        index: u32,
        generation: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
        wind_x: i32,
        wind_z: i32,
        spawns: &mut Vec<(u32, crate::object::Object, Option<MissileState>, bool)>,
    ) {
        let phase = self.ground_phase_tick(index);
        let record_key = object_key(index, generation);
        if object.hull > 0 {
            // 0x45cfbd..0x45cfc7: airspeed accumulator adds rail>>3 each
            // live tick.
            object.dynamics.rotor_angle = object
                .dynamics
                .rotor_angle
                .wrapping_add((object.dynamics.rotor_rail as u32) >> 3);
            // 0x45cfce..0x45cfe8: the 4-tick noise cell cycles 0→1→2→0.
            if phase & 3 == 0 {
                ai_state.cannon_noise = if ai_state.cannon_noise >= 2 {
                    0
                } else {
                    ai_state.cannon_noise + 1
                };
            }
            // 0x45cfee: the 16-tick decision quantum.
            if phase & 15 == 0 {
                self.airp_decision_control(index, generation, object, ai_state);
            }
        } else if object.dynamics.ground_contact_prev {
            // 0x45cf4a..0x45cfb8: contact death - persistent fire, smoke,
            // classify, in-place +0x100 retemplate, twelve chunks, and the
            // 0x4a863a terrain-explosion tail-call. The verb stops there;
            // route through the destruction slot at this scan position.
            self.scan_processed_destruction.insert(record_key);
            let mut visibility = Vec::new();
            self.process_destruction_slot(index, generation, &mut visibility);
            if let Some(fresh) = self.objects.get_index(index).cloned() {
                *object = fresh;
            }
            self.helicopter_ai.remove(&record_key);
            return;
        } else {
            // 0x45cef6..0x45cf45: airborne death - the counter lane
            // increments every tick; at count two one master draw reseeds
            // controls[0..4] and the eight-chunk burst plus AIRBOOM run
            // before the jitter tail. The hulk keeps ticking the tail and
            // drawing its jitter RNG each tick.
            self.scan_processed_destruction.insert(record_key);
            let burst = match self.destruction.get_mut(&record_key) {
                Some(destruction) => {
                    destruction.death_count += 1;
                    destruction.death_count == 2
                }
                None => false,
            };
            if burst {
                let repeated_noise_mask = 143 | (143 << 8) | (143 << 16);
                let seeded = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) & repeated_noise_mask;
                ai_state.controls.write_control_dword_le(seeded);
                self.spawn_debris_burst(
                    AIRP_AIRBORNE_DEATH_CHUNKS,
                    object.x,
                    object.z,
                    object.alt,
                    object.vx,
                    object.vy,
                    object.vz,
                    Some(index),
                );
                self.spawn_effect_object(
                    crate::weapons::EffectKind::AirBoom,
                    object.x,
                    object.z,
                    object.alt,
                    false,
                );
                self.debug_explosion_site_counts
                    .entry("airp-death")
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: LAND_EXPLOSION_SOUND,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    source: None,
                });
            }
        }
        // 0x45d45f: jitter/attitude tail, gated on the contact byte.
        self.airp_jitter_tail(object, ai_state);
        // 0x45d4ee..0x45d503: fire-timer decay on 4-tick quanta.
        if ai_state.airp_fire_timer != 0 && phase & 3 == 0 {
            ai_state.airp_fire_timer -= 1;
        }
        // 0x45d509..0x45d53a: every-8-tick weapon dispatch.
        if phase & 7 == 0 {
            if let Some(projectile) = self.airp_weapon_spawn(index, object, ai_state) {
                spawns.push((index, projectile, None, true));
            }
        }
        self.integrate_airp(index, object, ai_state, wind_x, wind_z);
    }

    /// NPC HELO per-tick actuator/lift/force consumer. This is deliberately
    /// separate from the player caseD integrator: control bytes are already
    /// post-AI bytes and receive no player assist or HoverHold processing.
    pub(super) fn integrate_npc_helicopter(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut AircraftAiState,
        wind_x: i32,
        wind_z: i32,
    ) {
        let prior_grounded = object.dynamics.ground_contact_prev;
        if !prior_grounded {
            let roll_input = i32::from(ai_state.controls.bytes[0] as i8).wrapping_mul(3 << 15);
            let pitch_input = i32::from(ai_state.controls.bytes[1] as i8).wrapping_mul(3 << 15);
            object.roll = object.roll.wrapping_sub(roll_input as u32);
            // Oracle HELO bytes 0x4598d2..0x4598e6 and the matching WING
            // tail both execute `add [pitch], eax` after the
            // movsx/lea×3/shl-0xf input expansion: pitch ADDS the scaled
            // signed cyclic byte while roll subtracts it. The negative
            // cruise bytes (0xec/0xe2) therefore drive nose-down pitch and
            // forward acceleration along the physical nose axis.
            object.pitch = object.pitch.wrapping_add(pitch_input as u32);
            object.roll = object.roll.wrapping_sub(((object.roll as i32) >> 6) as u32);
            object.pitch = object.pitch.wrapping_sub(((object.pitch as i32) >> 6) as u32);

            let random = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32;
            let mut yaw_rate = object.dynamics.yaw_rate.wrapping_add(random >> 22);
            let mut damping = yaw_rate >> 4;
            if damping >= 0 {
                damping >>= 1;
            }
            yaw_rate = yaw_rate.wrapping_sub(damping);
            yaw_rate = yaw_rate.wrapping_add(i32::from(ai_state.controls.bytes[2] as i8) << 12);
            object.dynamics.yaw_rate = yaw_rate;
            object.yaw = object.yaw.wrapping_sub(yaw_rate as u32);
        }

        if ai_state.controls.rotor_pulse() {
            let rail_step = if ai_state.rotor_reversing {
                -AIR_ROTOR_RAIL_STEP
            } else {
                AIR_ROTOR_RAIL_STEP
            };
            let next_rail = object.dynamics.rotor_rail.wrapping_add(rail_step);
            if (next_rail as u32) <= AIR_ROTOR_RAIL_MAX {
                object.dynamics.rotor_rail = next_rail;
            } else {
                ai_state.rotor_reversing = !ai_state.rotor_reversing;
                ai_state.controls.clear_rotor_pulse();
            }
        }
        object.dynamics.rotor_moving = ai_state.controls.rotor_pulse();
        object.dynamics.rotor_reversing = ai_state.rotor_reversing;
        if ai_state.move_verb == AircraftMoveVerb::Wing && ai_state.controls.stores_pulse() {
            // 0045cab0..0045cabd: the stores-rail request reports AX=0x0905
            // on its rising edge - the live bit set while the previous
            // control-byte-6 copy still has it clear.
            if ai_state.control6_prev & (1 << 2) == 0 {
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: WING_AUX_RAIL_SOUND,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    source: None,
                });
            }
            let rail_step = if ai_state.wing_aux_reversing {
                -WING_AUX_RAIL_STEP
            } else {
                WING_AUX_RAIL_STEP
            };
            let next_rail = ai_state.wing_aux_rail.wrapping_add(rail_step);
            if (next_rail as u32) <= AIR_ROTOR_RAIL_MAX {
                ai_state.wing_aux_rail = next_rail;
            } else {
                ai_state.wing_aux_reversing = !ai_state.wing_aux_reversing;
                ai_state.controls.clear_stores_pulse();
            }
        }
        // Oracle actuator tail (HELO 00459b6e..00459b93, WING
        // 0045cb48..0045cb76): the previous control-byte-6 copy is
        // refreshed after the auxiliary/rotor rails are serviced and
        // before the gear rail; the gear request reports AX=0x0805 on its
        // rising edge. The WING copy is additionally gated on the oracle
        // ground-contact byte DAT_004a2d80[object] == 0, which the contact
        // suppression below already models.
        let control6_prev = ai_state.control6_prev;
        ai_state.control6_prev = ai_state.controls.bytes[6];
        if ai_state.controls.gear_pulse() {
            if ai_state.move_verb == AircraftMoveVerb::Wing && object.dynamics.ground_contact_prev {
                // WING byte sequence 0045cb5f..0045cb9e: contact suppresses
                // gear travel and drops the actuator request outright.
                ai_state.controls.clear_gear_pulse();
            } else {
                if control6_prev & 1 == 0 {
                    self.positional_sound_events.push(PositionalSoundEvent {
                        spec: NPC_GEAR_RAIL_SOUND,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        source: None,
                    });
                }
                let rail_step = if ai_state.gear_reversing {
                    -AIR_GEAR_RAIL_STEP
                } else {
                    AIR_GEAR_RAIL_STEP
                };
                let next_rail = object.dynamics.gear_channel.wrapping_add(rail_step);
                let endpoint_accepts = if ai_state.move_verb == AircraftMoveVerb::Wing {
                    // WING uses unsigned JBE at 0045cb95; HELO uses JB.
                    (next_rail as u32) <= AIR_GEAR_RAIL_MAX
                } else {
                    (next_rail as u32) < AIR_GEAR_RAIL_MAX
                };
                if endpoint_accepts {
                    object.dynamics.gear_channel = next_rail;
                    if ai_state.move_verb == AircraftMoveVerb::Wing {
                        // 0045cbaf..0045cbc5: field +0x98 is recomputed as
                        // -(hi32u(0x00077ffd * gear_rail) + 0x000bfffd).
                        let high = ((491_517u64 * u64::from(next_rail as u32)) >> 32) as u32;
                        object.dynamics.gear_offset = high
                            .wrapping_add(feet(9) as u32)
                            .wrapping_neg() as i32;
                    }
                } else {
                    ai_state.gear_reversing = !ai_state.gear_reversing;
                    ai_state.controls.clear_gear_pulse();
                }
            }
        }
        object.dynamics.gear_moving = ai_state.controls.gear_pulse();
        object.dynamics.gear_reversing = ai_state.gear_reversing;
        object.rotor = i64::from(object.dynamics.rotor_rail);

        // DAT_00476d80 - NPC vertical rocket fire-control channel. The
        // engagement producers above copy the desired-rate lane
        // DAT_0047cd80 (desired_gun_elevation) into it; the NPC move
        // routine does not execute the shared rate-chase integrator, so
        // the channel simply keeps its last fire-control value here and
        // the mode-1 rocket spawn adds it to the launcher pitch once at
        // construction.

        if object.alt > i64::from(192 * crate::flight::CELL_UNITS) && object.vy >= 0 {
            object.vy >>= 1;
        }

        let terrain = self
            .flight
            .as_ref()
            .map(|flight| (flight.terrain_height)(object.x as i32, object.z as i32) as i64)
            .unwrap_or(0);
        let clearance = object.alt.wrapping_sub(terrain);
        // The per-object detection-radius array entry is rewritten every tick
        // by each NPC aircraft integrator immediately before the lift product.
        // WING uses its own signature at 0045cc27..0045cc96 (auxiliary stores
        // rail, EFAMS, cannon noise); HELO uses the simpler 00459c49..00459c65
        // variant shared with the sibling writer at 0045bb20..0045bb3a.
        let record_key = object_key(index, object.generation);
        let object_radius = self
            .destruction
            .get(&record_key)
            .map(|destruction| destruction.registration.collision.coarse_radius as u32)
            .unwrap_or(0);
        let detection_radius = match ai_state.move_verb {
            AircraftMoveVerb::Wing => wing_detection_radius(
                object_radius,
                clearance,
                ai_state.wing_aux_rail as u32,
                self.mission_efams,
                ai_state.cannon_noise != 0,
            ),
            AircraftMoveVerb::Helo | AircraftMoveVerb::Chin => {
                helo_detection_radius(object_radius, clearance)
            }
            // The AIRP verb has its own integrator; this arm only exists
            // for exhaustiveness and would produce the same signature.
            AircraftMoveVerb::Airp => airp_detection_radius(object_radius, clearance),
        };
        if let Some(destruction) = self.destruction.get_mut(&record_key) {
            destruction.detection_radius = detection_radius;
        }
        let capped_clearance = clearance.min(feet(40));
        let ground_factor = feet(70).wrapping_sub(capped_clearance) as u32;
        let descent_term = if object.vy < 0 {
            ((-object.vy) >> 2) as u32
        } else {
            0
        };
        let rotor_term = ((object.dynamics.rotor_rail as u32) >> 17).wrapping_add(descent_term);
        let collective_term = u32::from(ai_state.controls.bytes[3]).wrapping_add(76);
        let first = ground_factor.wrapping_mul(collective_term);
        let lift = (((u64::from(first) * u64::from(rotor_term)) >> 32) as u32) as i32;
        object.dynamics.lift_inst = lift;
        let rotor_excess = (rotor_term as i32).wrapping_add((ORACLE_GRAVITY as i32) >> 2);
        if rotor_excess >= 0 {
            object.dynamics.rotor_angle = object
                .dynamics
                .rotor_angle
                .wrapping_add((rotor_excess << 13) as u32);
        }

        let lower_extent = if ai_state.move_verb == AircraftMoveVerb::Wing {
            // WING mutates type-record +0x98 from its gear rail every rail
            // step; the independent per-object analogue is gear_offset.
            i64::from(object.dynamics.gear_offset)
        } else {
            self.collision_profile_at(index, object).lower_extent
        };
        let contact_y = terrain.wrapping_sub(lower_extent);
        if contact_y >= object.alt {
            if let Some(flight) = self.flight.as_ref() {
                // Oracle 004a82f1 probes terrain exclusively through the
                // bilinear reader 0042caf6 on every call - spawn hook and
                // in-flight contact alike - never through the direct
                // packed-cell reader used by the clearance probe above.
                let align_probe = self
                    .ground_contact_height
                    .as_deref()
                    .unwrap_or(&*flight.terrain_height);
                crate::flight::ground_contact_align(object, |x, z| align_probe(x, z));
            }
            object.alt = contact_y;
            let attitude_sum =
                pseudoabs32(object.pitch as i32).wrapping_add(pseudoabs32(object.roll as i32));
            if attitude_sum <= GROUND_PITCH_SLOPE_THRESHOLD as u32 {
                if ai_state.move_verb == AircraftMoveVerb::Wing {
                    // WING-only soft-contact quirk at 0045cd3d..0045cd43:
                    // the contact-height dword plus -0x02d82d80 is written
                    // directly over pitch. On ordinary low-height terrain
                    // this is effectively the spawn hook's nose-down trim,
                    // but the byte-level position contribution is real.
                    object.pitch = (contact_y as i32)
                        .wrapping_add(cg_mission::WING_SECONDARY_PITCH_TRIM)
                        as u32;
                }
                object.dynamics.yaw_rate = 1 << 19;
                object.vx = 0;
                object.vz = 0;
                object.vy += i64::from(lift) + ORACLE_GRAVITY;
                if object.vy < 0 {
                    object.vy = 0;
                }
                object.x = wrapped_position_add(object.x, object.vx);
                object.z = wrapped_position_add(object.z, object.vz);
                object.alt = wrapped_position_add(object.alt, object.vy);
                object.vx = 0;
                object.vz = 0;
                object.vy -= object.vy >> 8;
                object.dynamics.ground_contact_prev = true;
                return;
            }
        }

        let sin_pitch = crate::flight::oracle_sin(object.pitch);
        let cos_pitch = crate::flight::oracle_cos(object.pitch);
        let sin_roll = crate::flight::oracle_sin(object.roll);
        let cos_roll = crate::flight::oracle_cos(object.roll);
        let sin_yaw = crate::flight::oracle_sin(object.yaw);
        let cos_yaw = crate::flight::oracle_cos(object.yaw);
        let vertical = crate::flight::fmul31(crate::flight::fmul31(lift, cos_pitch), cos_roll);
        let longitudinal = crate::flight::fmul31(crate::flight::fmul31(lift, cos_roll), sin_pitch);
        let lateral =
            crate::flight::fmul31(crate::flight::fmul31(lift, cos_pitch), sin_roll).wrapping_neg();
        object.vx += i64::from(
            crate::flight::fmul31(longitudinal, sin_yaw)
                .wrapping_add(crate::flight::fmul31(lateral, cos_yaw))
                .wrapping_add(wind_x),
        );
        object.vz += i64::from(
            crate::flight::fmul31(longitudinal, cos_yaw)
                .wrapping_sub(crate::flight::fmul31(lateral, sin_yaw))
                .wrapping_sub(wind_z),
        );
        object.vy += i64::from(vertical) + ORACLE_GRAVITY;
        object.x = wrapped_position_add(object.x, object.vx);
        object.z = wrapped_position_add(object.z, object.vz);
        object.alt = wrapped_position_add(object.alt, object.vy);
        object.vx -= object.vx >> 8;
        object.vz -= object.vz >> 8;
        object.vy -= object.vy >> 8;
        object.dynamics.ground_contact_prev = false;
    }

    /// Composite NPC helicopter tick. HELO decision bytes are persistent
    /// between object-phased 16-tick quanta; weapon bookkeeping is every 8
    /// ticks; rails, attitude, lift and integration run every tick.
    pub(super) fn update_aircraft_ai(
        &mut self,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
        wind_x: i32,
        wind_z: i32,
        freeze_to_dynamic_slots: bool,
    ) {
        // The oracle runs one ascending object scan. Beyond airframes, live
        // LOCO/BOXC consist cars carry their own move verb (00438eed) at
        // their slot: folding them into this candidate list places the
        // consist's phased jitter draw between the draws of the airframe
        // slots that surround each car, exactly where the oracle's single
        // scan produces it. PUFF/CPUF emitters keep their own interleaved
        // cursor below.
        let candidates: Vec<(u32, u32)> = self
            .objects
            .iter_indexed()
            .filter(|(index, object)| {
                let scan_slot = matches!(
                    object.behavior,
                    crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing
                ) || (object.behavior == crate::object::Behavior::Structure
                    && self.is_loco_scan_verb(*index, object.generation));
                scan_slot && (!freeze_to_dynamic_slots || *index < 10)
            })
            .map(|(index, object)| (index, object.generation))
            .collect();
        let ledger_active = cg_mission::rng_ledger::rng_ledger_enabled();
        // PUFF/CPUF emitter verbs belong to the oracle's single ascending
        // scan. Their spawn_scatter_object draws must interleave with the
        // batched airframe draws at the emitter's own slot position, so any
        // live emitter slot below the current airframe slot drains first
        // here. Emitters with no drawing airframe after them still run at
        // their slot inside the object scan.
        let puff_slots: Vec<u32> = self
            .objects
            .iter_indexed()
            .filter(|(index, object)| {
                object.behavior == crate::object::Behavior::Structure
                    && (!freeze_to_dynamic_slots || *index < 10)
                    && self
                        .destruction
                        .get(&object_key(*index, object.generation))
                        .is_some_and(|ai_state| {
                            matches!(
                                ai_state.structure_verb,
                                StructureMoveVerb::Puff | StructureMoveVerb::Cpuf
                            )
                        })
            })
            .map(|(index, _)| index)
            .collect();
        if candidates.is_empty() && puff_slots.is_empty() {
            return;
        }
        let mut puff_cursor = 0usize;
        let mut spawns = Vec::new();
        for (index, generation) in candidates {
            while puff_cursor < puff_slots.len() && puff_slots[puff_cursor] < index {
                let puff_index = puff_slots[puff_cursor];
                puff_cursor += 1;
                if let Some(object) = self.objects.get_mut_index(puff_index) {
                    if object.has_live_flags_byte() && object.hull > 0 {
                        if ledger_active {
                            cg_mission::rng_ledger::rng_ledger_set_object(i64::from(puff_index));
                        }
                        Self::tick_puff_emitter_verb(
                            object,
                            puff_index,
                            self.tick,
                            &mut self.wind.rng,
                            &mut self.destruction,
                            &mut self.scan_processed_destruction,
                            &mut self.pending_puff_spawns,
                        );
                    }
                }
            }
            if self.player.map(|player| player.index) == Some(index) {
                continue;
            }
            if ledger_active {
                cg_mission::rng_ledger::rng_ledger_set_object(i64::from(index));
            }
            let record_key = object_key(index, generation);
            if self.is_loco_scan_verb(index, generation) {
                self.tick_loco_car_slot(index, generation);
                continue;
            }
            let Some(mut ai_state) = self.helicopter_ai.get(&record_key).copied() else {
                continue;
            };
            let Some(mut object) = self.objects.get_mut_index(index).cloned() else {
                self.helicopter_ai.remove(&record_key);
                continue;
            };
            if object.generation != generation {
                self.helicopter_ai.remove(&record_key);
                continue;
            }
            // CHIN verb prologue (0045b14a..0045b159): every tick, before
            // the death gate, the capability byte is ORed with 0x08 and the
            // plot articulation lane DAT_00486d80 advances 1/256 of a turn.
            // The lane is consumed only by the CHIN plot routine, so the
            // simulation keeps just the control-byte update.
            if ai_state.move_verb == AircraftMoveVerb::Chin {
                ai_state.control |= 1 << 3;
            }
            if !object.has_live_flags_byte() || object.hull <= 0 {
                // AIRP owns its death inside the move verb (0x45cef6
                // airborne counter / 0x45cf4a contact transition); only
                // non-AIRP airframes and fully retired slots take the
                // destruction-phase early-out here. A dead airframe's own
                // behavior vector is its destruction phase verb (the FALL
                // wreck family) - the oracle invokes it at this slot's
                // position in the single ascending scan, so its master-RNG
                // draws must bind here rather than in the post-scan
                // destruction pass.
                if ai_state.move_verb != AircraftMoveVerb::Airp || !object.has_live_flags_byte() {
                    if self.destruction_has_scan_verb(record_key) {
                        self.scan_processed_destruction.insert(record_key);
                        let mut discarded = Vec::new();
                        self.process_destruction_slot(index, generation, &mut discarded);
                    }
                    continue;
                }
            }
            let phase = self.ground_phase_tick(index);
            if ai_state.move_verb == AircraftMoveVerb::Airp {
                self.airp_move_tick(
                    index,
                    generation,
                    &mut object,
                    &mut ai_state,
                    wind_x,
                    wind_z,
                    &mut spawns,
                );
                if let Some(object_slot) = self.objects.get_mut_index(index) {
                    *object_slot = object;
                }
                self.helicopter_ai.insert(record_key, ai_state);
                continue;
            }
            if phase & 15 == 0 {
                if ai_state.move_verb == AircraftMoveVerb::Wing {
                    self.wing_decision_control(index, generation, &mut object, &mut ai_state);
                } else {
                    self.aircraft_decision_control(index, generation, &mut object, &mut ai_state);
                }
            }
            // WING tail 0045c8bc..0045c8d1 decrements cannon noise before
            // the 8-tick weapon-dispatch block. The cadence cell is the
            // object-index-XORed phase lane used by the rest of the tick.
            if ai_state.move_verb == AircraftMoveVerb::Wing
                && ai_state.cannon_noise != 0
                && phase & 1 == 0
            {
                ai_state.cannon_noise -= 1;
            }
            if phase & 7 == 0 {
                if let Some((projectile, missile_guidance)) =
                    self.aircraft_weapon_spawn(index, &object, &mut ai_state, collision_snapshot)
                {
                    spawns.push((index, projectile, missile_guidance, false));
                }
            }
            self.integrate_npc_helicopter(index, &mut object, &mut ai_state, wind_x, wind_z);
            if let Some(object_slot) = self.objects.get_mut_index(index) {
                *object_slot = object;
            }
            self.helicopter_ai.insert(record_key, ai_state);
        }
        for (owner, projectile, missile_guidance, launcher_link) in spawns {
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
            if launcher_link {
                // 0x4a9f83: constructor 004a9e65's mutual owner-link write -
                // the launcher's own 49ed80 lane receives the round index.
                self.launcher_missile_links.insert(owner, projectile_id.index);
            }
            if let Some(guidance) = missile_guidance {
                self.missile_states.insert(projectile_id.index, guidance);
            }
        }
        if ledger_active {
            cg_mission::rng_ledger::rng_ledger_set_object(-1);
        }
    }
}
