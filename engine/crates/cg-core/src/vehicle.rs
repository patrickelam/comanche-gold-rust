//! Player vehicle profile - the per-aircraft behavioral parameter set.
//!
//! The oracle simulates exactly one player airframe (the RAH-66 Comanche)
//! with every physical constant hardcoded inside the caseD integrator.
//! This type lifts those constants into data so other helicopters can be
//! flown with different power, agility, drag, signature, sensor, and
//! equipment characteristics.
//!
//! Bit-exactness contract: [`VehicleProfile::COMANCHE`] carries the oracle's
//! own values verbatim, and every invented multiplier defaults to
//! [`FIXED_ONE`] (1.0 in 16.16 fixed point). A stock profile must produce
//! byte-identical integrator output to the pre-parameterization build -
//! deviations exist only when a profile actually deviates.
//!
//! Multiplayer determinism: the profile is a mission-construction input
//! threaded through `MissionBuildOptions`; like gameplay tuning it must be
//! identical on every peer once aircraft selection exists.

use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction, oracle_angle_degrees_signed as degrees,
    position_units_for_feet as feet,
};

/// 1.0 in the 16.16 fixed-point scale used by every invented multiplier
/// field. `scale_fixed(x, FIXED_ONE) == x` exactly, which is what makes
/// stock-profile behavior bit-identical.
pub const FIXED_ONE: i32 = 1 << 16;

/// Fixed-point multiply `value × scale ÷ 2^16`. Exact identity at
/// `scale == FIXED_ONE` for any input that does not overflow the wide
/// intermediate (all integrand lanes here are small).
#[inline]
pub fn scale_fixed(value: i32, scale: i32) -> i32 {
    ((value as i64 * scale as i64) >> 16) as i32
}

/// Per-aircraft behavioral parameters. All angles use the oracle's
/// full-circle signed units; all distances use object-position units.
///
/// Consumption status: powertrain/control/aero/damage/signature/sensor
/// fields are read by the integrator and targeting paths; the equipment
/// group is enforced in the fire control, ordnance dispatch, detection,
/// and loadout-construction paths. Stock values preserve oracle behavior
/// exactly in every consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehicleProfile {
    // ---- powertrain / lift ----
    /// Rotor actuator rail step per enabled tick (oracle 0x200000). Larger
    /// values spool up faster; heavy aircraft spool slowly.
    pub rotor_spool_step: i32,
    /// Gravity/lift bias added into vertical velocity every tick (oracle
    /// -0x610). This is the weight knob: a more negative value is a heavier
    /// aircraft that needs more collective to hover and sinks harder.
    pub gravity_bias: i32,
    /// Engine power: fixed-point multiplier on the computed lift. Above 1.0
    /// climbs harder and hovers at lower collective; below 1.0 struggles.
    pub lift_scale: i32,
    /// Torque value above which overtorque stress accumulates (oracle 105).
    pub overtorque_stress_threshold: i32,
    /// Stress value above which the main rotor takes damage (oracle 899).
    pub overtorque_damage_threshold: i32,
    /// Fixed-point multiplier on airspeed-derived translational lift.
    pub translational_lift_scale: i32,
    /// Ground-cushion base altitude term (oracle 56 feet). Larger values
    /// strengthen the ground-effect cushion.
    pub ground_effect_base: i32,
    /// Altitude at which high-altitude vertical damping engages
    /// (oracle 94<<20). Lower values give a lower effective service ceiling.
    pub ceiling_altitude: i32,
    /// Shift strength of the high-altitude vertical damping (oracle 14).
    pub ceiling_damping_shift: u32,

    // ---- control authority ----
    /// Cyclic attitude gain per control unit, pitch and roll (oracle
    /// 3<<15). The primary agility knob.
    pub cyclic_gain: i32,
    /// Auto-level spring rate: per-tick attitude pullback is
    /// `(angle >> 8) × -spring_rate` (oracle 5). Larger is more stable and
    /// more sluggish; smaller is twitchier.
    pub attitude_spring_rate: i32,
    /// Bank-to-yaw coupling gain (oracle 3<<16).
    pub bank_coupling_gain: i32,
    /// Pedal yaw-authority gain (oracle 7<<9).
    pub pedal_gain: i32,
    /// Yaw-rate damping shift: per tick `yaw_rate -= yaw_rate >> shift`
    /// (oracle 5).
    pub yaw_damping_shift: u32,
    /// Stabilised-collective altitude-target rate: collective deflection
    /// multiplies this into the target integral (oracle 242). Larger values
    /// make the vertical channel more responsive.
    pub collective_target_rate: i32,

    // ---- aerodynamics ----
    /// Airspeed at which rotor flap-back forcing begins (oracle 218584).
    /// This is the top-speed knob: later onset means a faster aircraft.
    pub flapback_onset: i32,
    /// Airspeed at which flap-back strengthens (oracle 235776).
    pub flapback_strong_onset: i32,
    /// Per-tick flap-back nose-down bias below the strong onset
    /// (oracle 0.5 degrees).
    pub flapback_bias: i32,
    /// Per-tick flap-back nose-down bias above the strong onset
    /// (oracle 2 degrees).
    pub flapback_bias_strong: i32,
    /// Fixed-point multiplier on sideslip drag force.
    pub sideslip_drag_scale: i32,
    /// Cosine-weighted-airspeed threshold for weathervane torque
    /// (oracle 12280).
    pub weathervane_threshold: i32,
    /// Weathervane torque gain per unit airspeed (oracle -20).
    pub weathervane_gain: i32,
    /// Lower horizontal-damping airspeed band edge (oracle 112976).
    pub damping_band_low: i32,
    /// Upper horizontal-damping airspeed band edge (oracle 217356).
    pub damping_band_high: i32,
    /// Wind susceptibility: fixed-point multiplier on the wind vector
    /// advecting the airframe. Heavy aircraft use less than 1.0, light
    /// aircraft more.
    pub wind_scale: i32,
    /// Turbulence sensitivity: fixed-point multiplier on the vertical
    /// turbulence noise term.
    pub turbulence_scale: i32,

    /// Fuselage-underside constant of the ground-contact plane (oracle
    /// 9 feet). The deployed contact depth is this plus the gear-strut
    /// rail term (`rail × 0x77ffd` high product). Per-aircraft tuning
    /// sets the total depth through the `gear_contact_depth` cfg key,
    /// which converts through the stock strut constant - the rail-transit
    /// shape stays the Comanche's, which fixed-gear aircraft never see
    /// because their rail is always fully deployed.
    pub gear_underside: i32,
    // ---- damage ----
    /// Impact-velocity allowance with gear deployed before hull damage
    /// (oracle 7ft/12). Fixed-gear aircraft with energy-absorbing gear
    /// can tolerate harder landings.
    pub landing_allowance_gear_down: i32,
    /// Impact-velocity allowance with gear retracted (oracle 3ft/20).
    pub landing_allowance_gear_up: i32,
    /// Hull hit points when this aircraft is the player. `None` keeps the
    /// stock behavior of reading the mission type-list slot-0 .AI record
    /// (PLAYXTRM/PLAYBUFF/PLAYER); the Comanche uses `None` because the
    /// original game varies hull by mission. Other aircraft set explicit
    /// values from their .AI records.
    pub hull_override: Option<i32>,

    // ---- signature / sensors ----
    /// Stealth: fixed-point multiplier on the dynamically-computed player
    /// detection radius. Values below 1.0 are stealthier than the airframe
    /// geometry alone implies; above 1.0 is louder.
    pub detection_scale: i32,
    /// Sensor reach: fixed-point multiplier on the player's scan/lock
    /// acquisition radius. The oracle has no observer-side sensor stat -
    /// scan range is the target's own detection radius - so this is an
    /// invented observer-side term, applied where the scan and LOS
    /// engagement-validity gates share `observer_scan_radius`.
    pub sensor_range_scale: i32,
    /// Detection floor in position units: the dynamically-computed player
    /// detection radius never drops below this value, no matter how low
    /// the aircraft flies. Large unshaped airframes cannot mask completely;
    /// zero (stock) means nap-of-earth flight can hide the aircraft fully.
    pub stealth_floor: i32,

    // ---- equipment ----
    /// Whether the landing gear retracts in flight. Fixed-gear aircraft
    /// ignore the gear actuator; the rail stays deployed.
    pub retractable_gear: bool,
    /// Whether the aircraft has the Comanche's internal weapons bay with
    /// its opening stores rail. Aircraft without a bay fire ordnance
    /// immediately (no open animation delay) but their stores are
    /// permanently exposed in the detection-signature formula.
    pub internal_bay: bool,
    /// Whether the aircraft can carry EFAMS external Hellfire rails.
    /// Incapable airframes never receive the EFAMS bypass or its
    /// detection-signature term regardless of the mission loadout.
    pub efams_capable: bool,
    /// Whether the cannon is trainable at all. Fixed guns clamp both
    /// fire-control servo commands to zero, so rounds leave on boresight.
    pub trainable_cannon: bool,
    /// Cannon azimuth training window in oracle full-circle units,
    /// relative to the nose. The oracle Comanche is symmetric ±60 degrees
    /// about boresight; door-gunner style mounts shift the whole window
    /// off-center (a right-side door gun might span +40..+130 degrees).
    pub gun_azimuth_min: i32,
    /// Cannon azimuth training upper limit - see `gun_azimuth_min`.
    pub gun_azimuth_max: i32,
    /// Cannon elevation lower limit (oracle -50 degrees).
    pub gun_elevation_min: i32,
    /// Cannon elevation upper limit (oracle +22 degrees).
    pub gun_elevation_max: i32,
    /// Fixed-cannon boresight tilt in oracle angle units, negative
    /// depressing the bore below the nose attitude. Trainable mounts
    /// ignore it: their servo articulates the gun freely. Fixed mounts
    /// clamp their servo command to this constant instead of zero, so
    /// rounds leave on the tilted bore - the level-flight strafing
    /// depression real fixed-gun fits carry. Stock zero: the Comanche's
    /// trainable gun never reads it.
    pub cannon_fixed_tilt: i32,
    /// Fixed-cannon articulation arc in oracle angle units: how far the
    /// fire-control solution may steer the bore in every direction
    /// despite the mount being classed fixed. Real mostly-fixed chin
    /// mounts (the Hip's flexible nose gun) keep a few degrees of fine
    /// aim; zero is a rigid bolt-on. The arc applies symmetrically to
    /// azimuth and to elevation around the tilted bore. Trainable mounts
    /// ignore it - they articulate to the min/max limits instead.
    pub cannon_fixed_arc: i32,
    /// Cannon fire-report asset name. Presentation metadata only - the
    /// deterministic sim never reads it; the host audio pass stages this
    /// asset for the ownship fire voice instead of the stock `CANNON.WAV`.
    pub cannon_sound: &'static str,
    /// `.AI` type-record asset the airframe's visual model loads from
    /// (oracle `PLAYER.AI` - the 24-part articulated COMA layout). Kept in
    /// the profile so aircraft selection threads as one value; eventually
    /// the sim-side type registration consumes it too, at construction
    /// time only.
    pub model_asset: &'static str,
    /// Cannon round damage payload - the spawned bullet's hull (oracle 3).
    /// Wired: the player cannon constructor reads this directly.
    pub cannon_payload: i64,
    /// Cannon rate-of-fire multiplier (fixed-point). The oracle cadence
    /// is one acceptance window every 8 object-phase ticks; the scale
    /// compresses or stretches that window spacing deterministically from
    /// the absolute tick counter - 1.0 reproduces the oracle `(tick & 7)
    /// == 0` cadence bit-exactly.
    pub cannon_rof_scale: i32,
    /// Ammunition units consumed per accepted cannon shot. The oracle
    /// decrements two per shot - the spawned tracer stands for an
    /// invisible ball round between tracers. High-rate-of-fire guns
    /// (a door-gunner minigun) account one round per tracer instead.
    pub cannon_rounds_per_shot: i64,
    /// Internal ordnance hardpoint count. The oracle alternates a boolean
    /// parity byte across exactly two rails; other counts become a mod-N
    /// launch counter. Counts above 2 currently alias into the two
    /// Comanche rail positions until per-aircraft attachment geometry
    /// exists.
    pub hardpoint_count: u8,
    /// Loadout-screen capacity: always-present hardpoint slots. The oracle
    /// Comanche has six internal bay slots; the Apache's four stub-wing
    /// pylons expose sixteen. Presentation/construction metadata - the
    /// deterministic sim never reads it; the preflight loadout state sizes
    /// its allocation table from this pair.
    pub base_hardpoints: u8,
    /// Loadout-screen capacity: additional slots the EFAMS boundary
    /// exposes when open (oracle 8 on the Comanche, 0 everywhere else).
    pub efams_hardpoints: u8,
    /// Cannon muzzle pivot: BODY attachment triple in native oracle vector
    /// order `(x lateral, longitudinal/aft, vertical)`, pre-scale. The
    /// oracle reads PLAYER.AI body-part attachment 0x0c (byte evidence:
    /// oracle cannon acceptance `004aba62..004ac089` and the PLAYER.AI
    /// part-13 attachment table); other airframes place the chin/belly
    /// gun where the model puts it.
    pub gun_mount_attachment: [i32; 3],
    /// Ordnance launch-rail attachment triples in native oracle vector
    /// order `(x lateral, longitudinal/aft, vertical)`, indexed by the
    /// mod-`hardpoint_count` launch counter. The oracle carries exactly
    /// two internal bay rails (PLAYER.AI body attachments 0x0f/0x10); the
    /// table widens to four so quad-pylon airframes (the Apache) give
    /// every station its own launch position. Values are the green-theater
    /// 3DO attachment triples; the desert/snow variants decrement the
    /// vertical by one exactly like the oracle's theater-variant tables.
    pub ordnance_attachments: [[i32; 3]; 4],
    /// EFAMS external rail attachment triples, same encoding (oracle EFAMS
    /// part attachments 0/1). Only read when the mission exposes EFAMS
    /// rails, which only the Comanche does.
    pub efams_attachments: [[i32; 3]; 2],
    /// Weapon categories this airframe cannot use, OR-ed
    /// `weapon_toggle` bits. Disabled classes cannot be selected by
    /// cycling or direct selection and never consume fire quanta.
    pub disabled_weapons: u8,
    /// Per-class store caps independent of the mission loadout. `None`
    /// means the mission header counts apply uncapped (stock Comanche
    /// behavior). Caps clamp both the runtime stores and the FARP
    /// rearm capacities at loadout construction.
    pub store_caps: Option<crate::weapons::WeaponStores>,
    /// Pilot seat lateral displacement in model-attachment units, same
    /// encoding as the ordnance attachment triples' x component (positive
    /// toward the airframe's right side). Zero is the centerline seat of
    /// tandem/single-seat aircraft; side-by-side airframes carry the
    /// pilot-in-command seat offset here (right seat positive, left seat
    /// negative). Presentation-only: consumed by the cockpit camera pose,
    /// never by the simulation.
    pub seat_lateral_offset: i32,
}

impl VehicleProfile {
    /// Display-speed overspeed warning threshold. The oracle flashes the
    /// airspeed readout above 166 for the Comanche; the flapback onset is
    /// the profile's top-speed knob, so the warning scales with it -
    /// faster airframes warn later, slower ones earlier. Stock reproduces
    /// the oracle 166 exactly.
    pub fn overspeed_display_threshold(&self) -> i32 {
        (166_i64 * i64::from(self.flapback_onset) / 218_584) as i32
    }

    /// The RAH-66 Comanche: the oracle's own values verbatim. Every
    /// multiplier is exactly 1.0 and every constant matches the hardcoded
    /// value the caseD integrator used before parameterization, so this
    /// profile is bit-identical to stock behavior.
    pub const COMANCHE: Self = VehicleProfile {
        rotor_spool_step: 1 << 21,
        gravity_bias: crate::helicopter_dynamics::GRAVITY_BIAS,
        lift_scale: FIXED_ONE,
        overtorque_stress_threshold: 105,
        overtorque_damage_threshold: 899,
        translational_lift_scale: FIXED_ONE,
        ground_effect_base: feet(56) as i32,
        ceiling_altitude: 94 << 20,
        ceiling_damping_shift: 14,

        cyclic_gain: 3 << 15,
        attitude_spring_rate: 5,
        bank_coupling_gain: 3 << 16,
        pedal_gain: 7 << 9,
        yaw_damping_shift: 5,
        collective_target_rate: 242,

        flapback_onset: 218_584,
        flapback_strong_onset: 235_776,
        flapback_bias: degree_fraction(1, 2),
        flapback_bias_strong: degrees(2),
        sideslip_drag_scale: FIXED_ONE,
        weathervane_threshold: 12_280,
        weathervane_gain: -20,
        damping_band_low: 112_976,
        damping_band_high: 217_356,
        wind_scale: FIXED_ONE,
        turbulence_scale: FIXED_ONE,

        gear_underside: feet(9) as i32,
        landing_allowance_gear_down: (feet(7) / 12) as i32,
        landing_allowance_gear_up: (feet(3) / 20) as i32,
        hull_override: None,

        detection_scale: FIXED_ONE,
        sensor_range_scale: FIXED_ONE,
        stealth_floor: 0,

        retractable_gear: true,
        internal_bay: true,
        efams_capable: true,
        trainable_cannon: true,
        gun_azimuth_min: -degrees(60),
        gun_azimuth_max: degrees(60),
        gun_elevation_min: -degrees(50),
        gun_elevation_max: degrees(22),
        cannon_fixed_tilt: 0,
        cannon_fixed_arc: 0,
        cannon_sound: "CANNON.WAV",
        model_asset: "PLAYER.AI",
        cannon_payload: 3,
        cannon_rof_scale: FIXED_ONE,
        cannon_rounds_per_shot: 2,
        hardpoint_count: 2,
        base_hardpoints: 6,
        efams_hardpoints: 8,
        gun_mount_attachment: [-409, -835_342, -515_741],
        ordnance_attachments: [
            [260_653, -75_040, -498_022],
            [-261_295, -75_040, -498_022],
            [260_653, -75_040, -498_022],
            [-261_295, -75_040, -498_022],
        ],
        efams_attachments: [
            [-451_125, -75_040, -498_022],
            [448_248, -75_040, -498_022],
        ],
        disabled_weapons: 0,
        store_caps: None,
        seat_lateral_offset: 0,
    };


    /// Apply one `helicopters.cfg` section's overrides on top of this
    /// profile. Every key is optional; absent keys keep the receiver's
    /// value, so a sparse section inherits the full Comanche stock baseline.
    ///
    /// Key schema (section name is the aircraft id):
    ///
    /// ```text
    /// name/display/cannon_sound/model are host metadata, not read here.
    ///
    /// Fixed-point multipliers are decimal floats with 1.0 = stock:
    ///   lift_scale, translational_lift_scale, sideslip_drag_scale,
    ///   wind_scale, turbulence_scale, detection_scale, sensor_range_scale,
    ///   cannon_rof_scale
    ///
    /// Raw oracle integer units:
    ///   rotor_spool_step, gravity_bias, overtorque_stress_threshold,
    ///   overtorque_damage_threshold, ground_effect_base, ceiling_altitude,
    ///   ceiling_damping_shift, cyclic_gain, attitude_spring_rate,
    ///   bank_coupling_gain, pedal_gain, yaw_damping_shift,
    ///   collective_target_rate, flapback_onset, flapback_strong_onset,
    ///   flapback_bias, flapback_bias_strong, weathervane_threshold,
    ///   weathervane_gain, damping_band_low, damping_band_high,
    ///   landing_allowance_gear_down, landing_allowance_gear_up,
    ///   cannon_payload, hardpoint_count
    ///
    /// Angle keys are decimal degrees (fractional allowed), converted to
    /// oracle full-circle units through the per-degree quantum:
    ///   gun_azimuth_min, gun_azimuth_max, gun_elevation_min, gun_elevation_max
    ///   (legacy `gun_azimuth_limit` sets both azimuth bounds to ±N when the
    ///   explicit keys are absent)
    ///
    /// Booleans (true/yes/1/on):
    ///   retractable_gear, internal_bay, efams_capable, trainable_cannon
    ///
    /// hull = N            -> hull_override Some(N); absent keeps stock None
    /// cannon_sound = NAME -> fire-report asset; string is process-leaked so
    ///                        the Copy profile can carry it (config loads
    ///                        once per process)
    /// disabled_weapons = cannon,rockets,stingers,hellfires,artillery,
    ///                    sidewinders,ground_missiles   (comma-separated)
    /// cap_cannon/cap_rockets/cap_stingers/cap_hellfires/cap_artillery/
    /// cap_sidewinders = N -> store caps; any cap key builds Some(caps)
    ///                        with unspecified classes left uncapped
    /// ```
    pub fn apply_config(mut self, config: &crate::Config, section: &str) -> Self {
        let int = |key: &str, default: i32| config.int_or(section, key, default);
        let scale = |key: &str, default: i32| {
            config
                .get(section, key)
                .and_then(|raw| raw.parse::<f64>().ok())
                .map(|value| (value * 65536.0).round() as i32)
                .unwrap_or(default)
        };
        let degrees = |key: &str, default: i32| {
            config
                .get(section, key)
                .and_then(|raw| raw.parse::<f64>().ok())
                .map(|value| {
                    (value * f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE)).round() as i32
                })
                .unwrap_or(default)
        };

        self.rotor_spool_step = int("rotor_spool_step", self.rotor_spool_step);
        self.gravity_bias = int("gravity_bias", self.gravity_bias);
        self.lift_scale = scale("lift_scale", self.lift_scale);
        self.overtorque_stress_threshold =
            int("overtorque_stress_threshold", self.overtorque_stress_threshold);
        self.overtorque_damage_threshold =
            int("overtorque_damage_threshold", self.overtorque_damage_threshold);
        self.translational_lift_scale =
            scale("translational_lift_scale", self.translational_lift_scale);
        self.ground_effect_base = int("ground_effect_base", self.ground_effect_base);
        self.ceiling_altitude = int("ceiling_altitude", self.ceiling_altitude);
        self.ceiling_damping_shift =
            int("ceiling_damping_shift", self.ceiling_damping_shift as i32) as u32;

        self.cyclic_gain = int("cyclic_gain", self.cyclic_gain);
        self.attitude_spring_rate = int("attitude_spring_rate", self.attitude_spring_rate);
        self.bank_coupling_gain = int("bank_coupling_gain", self.bank_coupling_gain);
        self.pedal_gain = int("pedal_gain", self.pedal_gain);
        self.yaw_damping_shift = int("yaw_damping_shift", self.yaw_damping_shift as i32) as u32;
        self.collective_target_rate = int("collective_target_rate", self.collective_target_rate);

        self.flapback_onset = int("flapback_onset", self.flapback_onset);
        self.flapback_strong_onset = int("flapback_strong_onset", self.flapback_strong_onset);
        self.flapback_bias = int("flapback_bias", self.flapback_bias);
        self.flapback_bias_strong = int("flapback_bias_strong", self.flapback_bias_strong);
        self.sideslip_drag_scale = scale("sideslip_drag_scale", self.sideslip_drag_scale);
        self.weathervane_threshold = int("weathervane_threshold", self.weathervane_threshold);
        self.weathervane_gain = int("weathervane_gain", self.weathervane_gain);
        self.damping_band_low = int("damping_band_low", self.damping_band_low);
        self.damping_band_high = int("damping_band_high", self.damping_band_high);
        self.wind_scale = scale("wind_scale", self.wind_scale);
        self.turbulence_scale = scale("turbulence_scale", self.turbulence_scale);

        self.landing_allowance_gear_down =
            int("landing_allowance_gear_down", self.landing_allowance_gear_down);
        self.landing_allowance_gear_up =
            int("landing_allowance_gear_up", self.landing_allowance_gear_up);
        // Total deployed underside depth in position units, converted into
        // the fuselage constant through the stock strut term at full rail
        // deployment (0x50000000). Round-trips exactly: the Comanche's
        // total depth maps back onto feet(9).
        if let Some(raw) = config.get(section, "gear_contact_depth") {
            if let Ok(depth) = raw.trim().parse::<i32>() {
                let full_strut =
                    cg_mission::unsigned_high_product(5 << 28, 491_517);
                self.gear_underside = depth - full_strut;
            }
        }
        if let Some(raw) = config.get(section, "hull") {
            if let Ok(hull) = raw.parse::<i32>() {
                self.hull_override = Some(hull);
            }
        }

        self.detection_scale = scale("detection_scale", self.detection_scale);
        self.sensor_range_scale = scale("sensor_range_scale", self.sensor_range_scale);
        // Detection floor is authored in feet (fractional allowed) and
        // converted to position units; zero keeps the stock no-floor lane.
        if let Some(raw) = config.get(section, "stealth_floor") {
            if let Ok(value) = raw.trim().parse::<f64>() {
                self.stealth_floor = (value * feet(1) as f64).round() as i32;
            }
        }

        self.retractable_gear = config.bool_or(section, "retractable_gear", self.retractable_gear);
        self.internal_bay = config.bool_or(section, "internal_bay", self.internal_bay);
        self.efams_capable = config.bool_or(section, "efams_capable", self.efams_capable);
        self.trainable_cannon =
            config.bool_or(section, "trainable_cannon", self.trainable_cannon);
        // Legacy symmetric key: `gun_azimuth_limit = N` sets both bounds
        // to ±N when the explicit min/max keys are absent.
        if let Some(raw) = config.get(section, "gun_azimuth_limit") {
            if let Ok(value) = raw.parse::<f64>() {
                let units = (value * f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE)).round() as i32;
                self.gun_azimuth_min = -units;
                self.gun_azimuth_max = units;
            }
        }
        self.gun_azimuth_min = degrees("gun_azimuth_min", self.gun_azimuth_min);
        self.gun_azimuth_max = degrees("gun_azimuth_max", self.gun_azimuth_max);
        self.gun_elevation_min = degrees("gun_elevation_min", self.gun_elevation_min);
        self.gun_elevation_max = degrees("gun_elevation_max", self.gun_elevation_max);
        self.cannon_fixed_tilt = degrees("cannon_fixed_tilt", self.cannon_fixed_tilt);
        self.cannon_fixed_arc = degrees("cannon_fixed_arc", self.cannon_fixed_arc);
        if let Some(name) = config.get(section, "cannon_sound") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                // Process-lifetime internment: the profile is Copy, and
                // helicopters.cfg loads once per process, so the leak is
                // bounded by the number of distinct configured sounds.
                self.cannon_sound = Box::leak(trimmed.to_string().into_boxed_str());
            }
        }
        if let Some(name) = config.get(section, "model") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                self.model_asset = Box::leak(trimmed.to_string().into_boxed_str());
            }
        }
        self.cannon_payload = int("cannon_payload", self.cannon_payload as i32) as i64;
        self.cannon_rof_scale = scale("cannon_rof_scale", self.cannon_rof_scale);
        self.cannon_rounds_per_shot = int(
            "cannon_rounds_per_shot",
            self.cannon_rounds_per_shot as i32,
        ) as i64;
        self.hardpoint_count = int("hardpoint_count", i32::from(self.hardpoint_count)) as u8;
        self.base_hardpoints = int("base_hardpoints", i32::from(self.base_hardpoints)) as u8;
        self.efams_hardpoints = int("efams_hardpoints", i32::from(self.efams_hardpoints)) as u8;
        self.seat_lateral_offset = int("seat_lateral_offset", self.seat_lateral_offset);
        // Attachment geometry: comma-separated components, semicolon-
        // separated stations. `gun_mount = x,y,z` is one triple;
        // `ordnance_attachments = x,y,z;x,y,z;...` and the efams variant
        // are station triples in launch-counter order.
        let parse_ints = |raw: &str| -> Vec<i32> {
            raw.split(',')
                .filter_map(|token| token.trim().parse::<i32>().ok())
                .collect()
        };
        if let Some(raw) = config.get(section, "gun_mount") {
            let values = parse_ints(raw);
            if values.len() == 3 {
                self.gun_mount_attachment = [values[0], values[1], values[2]];
            }
        }
        if let Some(raw) = config.get(section, "ordnance_attachments") {
            for (slot, station) in raw.split(';').take(4).enumerate() {
                let values = parse_ints(station);
                if values.len() == 3 {
                    self.ordnance_attachments[slot] = [values[0], values[1], values[2]];
                }
            }
        }
        if let Some(raw) = config.get(section, "efams_attachments") {
            for (slot, station) in raw.split(';').take(2).enumerate() {
                let values = parse_ints(station);
                if values.len() == 3 {
                    self.efams_attachments[slot] = [values[0], values[1], values[2]];
                }
            }
        }
        if let Some(raw) = config.get(section, "disabled_weapons") {
            use crate::sim::weapon_toggle as wt;
            let mut mask = 0u8;
            for token in raw.split(',').map(str::trim).filter(|token| !token.is_empty()) {
                mask |= match token.to_ascii_lowercase().as_str() {
                    "cannon" => wt::CANNON,
                    "rockets" => wt::ROCKETS,
                    "stingers" => wt::STINGERS,
                    "hellfires" => wt::HELLFIRES,
                    "artillery" => wt::ARTILLERY,
                    "sidewinders" => wt::SIDEWINDERS,
                    "ground_missiles" => wt::GROUND_MISSILES,
                    _ => 0,
                };
            }
            self.disabled_weapons = mask;
        }
        let cap = |key: &str| {
            config
                .get(section, key)
                .and_then(|raw| raw.parse::<i64>().ok())
        };
        let caps = [
            ("cap_cannon", 0usize),
            ("cap_rockets", 1),
            ("cap_stingers", 2),
            ("cap_hellfires", 3),
            ("cap_artillery", 4),
            ("cap_sidewinders", 5),
        ];
        if caps.iter().any(|(key, _)| cap(key).is_some()) {
            let mut stores = self.store_caps.unwrap_or(crate::weapons::WeaponStores {
                cannon: i64::MAX,
                rockets: i64::MAX,
                stingers: i64::MAX,
                hellfires: i64::MAX,
                artillery: i64::MAX,
                wingmen: i64::MAX,
                sidewinders: i64::MAX,
            });
            for (key, index) in caps {
                if let Some(value) = cap(key) {
                    match index {
                        0 => stores.cannon = value,
                        1 => stores.rockets = value,
                        2 => stores.stingers = value,
                        3 => stores.hellfires = value,
                        4 => stores.artillery = value,
                        _ => stores.sidewinders = value,
                    }
                }
            }
            self.store_caps = Some(stores);
        }
        self
    }
}

impl Default for VehicleProfile {
    fn default() -> Self {
        Self::COMANCHE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_one_is_exact_identity() {
        for value in [0, 1, -1, 4096, -940_028, i32::MAX / 65536, -(i32::MAX / 65536)] {
            assert_eq!(scale_fixed(value, FIXED_ONE), value);
        }
    }

    #[test]
    fn stock_profile_matches_oracle_constants() {
        let v = VehicleProfile::COMANCHE;
        assert_eq!(v.gravity_bias, -1_552);
        assert_eq!(v.cyclic_gain, 3 << 15);
        assert_eq!(v.pedal_gain, 7 << 9);
        assert_eq!(v.flapback_onset, 218_584);
        assert_eq!(v.rotor_spool_step, 1 << 21);
        assert!(v.retractable_gear && v.internal_bay && v.efams_capable && v.trainable_cannon);
        assert_eq!(v.hull_override, None);
        assert_eq!(v.store_caps, None);
    }

    #[test]
    fn empty_config_section_preserves_stock() {
        let config = crate::Config::parse("[apache]\n");
        let profile = VehicleProfile::COMANCHE.apply_config(&config, "apache");
        assert_eq!(profile, VehicleProfile::COMANCHE);
    }

    #[test]
    fn config_scales_parse_as_fixed_point_floats() {
        let config = crate::Config::parse("[apache]\nlift_scale = 1.25\nwind_scale = 0.5\n");
        let profile = VehicleProfile::COMANCHE.apply_config(&config, "apache");
        assert_eq!(profile.lift_scale, (1.25 * 65536.0) as i32);
        assert_eq!(profile.wind_scale, FIXED_ONE / 2);
        // Unspecified scales keep the stock value.
        assert_eq!(profile.turbulence_scale, FIXED_ONE);
    }

    #[test]
    fn config_angles_parse_as_degrees() {
        let config = crate::Config::parse("[apache]\ngun_azimuth_limit = 120\n");
        let profile = VehicleProfile::COMANCHE.apply_config(&config, "apache");
        let units = (120.0 * f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE)).round() as i32;
        assert_eq!(profile.gun_azimuth_min, -units);
        assert_eq!(profile.gun_azimuth_max, units);
    }

    #[test]
    fn config_asymmetric_azimuth_window_overrides_legacy_limit() {
        let config = crate::Config::parse(
            "[blackhawk]\ngun_azimuth_limit = 120\ngun_azimuth_min = 40\ngun_azimuth_max = 130\n",
        );
        let profile = VehicleProfile::COMANCHE.apply_config(&config, "blackhawk");
        let unit = f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE);
        assert_eq!(profile.gun_azimuth_min, (40.0 * unit).round() as i32);
        assert_eq!(profile.gun_azimuth_max, (130.0 * unit).round() as i32);
    }

    #[test]
    fn config_equipment_flags_and_metadata_apply() {
        let text = "[apache]\nretractable_gear = false\ninternal_bay = false\n\
                    efams_capable = false\nhull = 25\ndisabled_weapons = stingers,hellfires\n\
                    cap_hellfires = 8\nhardpoint_count = 4\n";
        let config = crate::Config::parse(text);
        let profile = VehicleProfile::COMANCHE.apply_config(&config, "apache");
        assert!(!profile.retractable_gear && !profile.internal_bay && !profile.efams_capable);
        assert!(profile.trainable_cannon, "unspecified flags inherit stock");
        assert_eq!(profile.hull_override, Some(25));
        assert_eq!(
            profile.disabled_weapons,
            crate::sim::weapon_toggle::STINGERS | crate::sim::weapon_toggle::HELLFIRES
        );
        let caps = profile.store_caps.expect("any cap key builds the caps struct");
        assert_eq!(caps.hellfires, 8);
        assert_eq!(caps.rockets, i64::MAX, "unmentioned classes stay uncapped");
        assert_eq!(profile.hardpoint_count, 4);
    }
}
