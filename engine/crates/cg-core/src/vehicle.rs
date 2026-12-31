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
//! identical on every peer once aircraft selection exists. The roster of
//! per-aircraft profiles is baked into the `cg-aircraft` content crate as
//! typed literals over this baseline - compile-time identical everywhere
//! by construction.

use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction, oracle_angle_degrees_signed as degrees,
    position_units_for_feet as feet,
};

/// 1.0 in the 16.16 fixed-point scale used by every invented multiplier
/// field. `scale_fixed(x, FIXED_ONE) == x` exactly, which is what makes
/// stock-profile behavior bit-identical.
pub const FIXED_ONE: i32 = 1 << 16;

/// Maximum cannon mounts modeled on one player aircraft. The oracle carries
/// exactly one logical cannon; two covers every current multi-gun airframe
/// without turning the deterministic state or network lanes variable-length.
pub const CANNON_MOUNT_CAPACITY: usize = 2;

/// How one cannon mount obtains its aiming command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CannonMountAim {
    /// The mount solves lead, ballistic drop, and training limits from its
    /// own attachment position.
    Independent,
    /// The mount copies the primary mount's converged servo command exactly.
    /// Any physical displacement still comes from its own attachment point.
    SlaveToPrimary,
}

/// How the battery chooses which mount may consume a cannon cadence window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CannonBatteryMode {
    /// Every mount has an independent cadence clock. This is also the stock
    /// single-mount behavior; staggered phase offsets make multi-mount
    /// batteries alternate rather than fire in unison.
    Independent,
    /// Exactly one side-mounted gun is eligible at a time. Fire control
    /// selects the mount on the locked target's side of the airframe.
    SideExclusive,
}

/// Complete cannon-armament parameters for one mount. The primary mount's
/// values remain in the legacy flat `VehicleProfile` fields because those
/// fields are the oracle-stock compatibility surface; multi-mount behavior
/// consumes this uniform view rather than reading the flat fields directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CannonMountProfile {
    /// Cannon muzzle pivot: BODY attachment triple in native oracle vector
    /// order `(x lateral, longitudinal/aft, vertical)`, pre-scale.
    pub attachment: [i32; 3],
    /// Whether this mount is trainable. Fixed guns clamp both fire-control
    /// servo commands to their fixed bore and fine-aim arc.
    pub trainable: bool,
    /// Azimuth training window in oracle full-circle units, relative to the
    /// nose. Windows may be asymmetric or entirely off boresight.
    pub azimuth_min: i32,
    /// See `azimuth_min`.
    pub azimuth_max: i32,
    /// Elevation lower limit in oracle full-circle units.
    pub elevation_min: i32,
    /// Elevation upper limit in oracle full-circle units.
    pub elevation_max: i32,
    /// Fixed-mount boresight tilt in oracle angle units.
    pub fixed_tilt: i32,
    /// Fixed-mount fine-aim arc in oracle angle units.
    pub fixed_arc: i32,
    /// Round damage payload for this mount.
    pub payload: i64,
    /// Mount-specific rate-of-fire multiplier in 16.16 fixed point.
    pub rof_scale: i32,
    /// Shared-pool ammunition units consumed per accepted round/tracer.
    pub rounds_per_shot: i64,
    /// Cadence phase offset in 1/256ths of the cannon cadence period. Zero
    /// preserves the oracle `(tick & 7) == 0` phase at scale 1.0; 128 places
    /// a same-rate mount halfway between the primary mount's windows.
    pub cadence_phase_offset: u8,
    /// Whether this mount solves its own aim or copies the primary mount.
    pub aim: CannonMountAim,
}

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
    /// rail term (`rail × 0x77ffd` high product). Per-aircraft values are
    /// baked into the roster as the total mined underside depth converted
    /// through the stock strut constant - the rail-transit shape stays the
    /// Comanche's, which fixed-gear aircraft never see because their rail
    /// is always fully deployed.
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
    /// Optional wide target-acquisition envelope override, expressed as the
    /// half-angle of the blind cone directly behind the aircraft. `None`
    /// preserves the oracle's mode-specific scan geometry exactly. `Some`
    /// applies to the priority and target-memory acquisition scans (not the
    /// deliberately narrow heading/circular scan): horizontally, every
    /// bearing outside the rear blind cone is eligible, including abeam and
    /// rear-quarter bearings; vertically, the oracle's generous
    /// quarter-distance tolerance is measured against horizontal range
    /// rather than forward projection so abeam targets do not vanish.
    /// Acquisition only - lock retention remains geometry-independent.
    pub target_scan_rear_blind_half_angle: Option<i32>,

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
    /// Whether the Hellfires weapon slot represents a manually beam-riding
    /// ATGM rather than the stock lock-guided Hellfire. The round still uses
    /// the Hellfire visual/damage class; guidance is continuous beam pursuit
    /// with weak direct-lock magnetism rather than target ownership.
    pub beam_riding_atgm: bool,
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
    /// Cannon fire-report asset name. The host audio pass stages this asset
    /// for the flat ownship fire voice; multiplayer also maps it to the
    /// canonical numbered sound table for positional remote-player reports.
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
    /// Cannon fire-control solution refresh period in object-phase ticks.
    /// The oracle recomputes desired gun/rocket lanes every 8 ticks while
    /// the positional servos chase those commands every tick. Custom
    /// airframes may refresh more often; values below 1 behave as 1.
    pub cannon_fire_control_refresh_period: u8,
    /// Ammunition units consumed per accepted cannon shot. The oracle
    /// decrements two per shot - the spawned tracer stands for an
    /// invisible ball round between tracers. High-rate-of-fire guns
    /// (a door-gunner minigun) account one round per tracer instead.
    pub cannon_rounds_per_shot: i64,
    /// Optional second cannon mount. Mount zero is synthesized from the
    /// legacy flat cannon fields above so stock single-gun profiles keep
    /// their existing oracle-compatibility authoring surface unchanged.
    pub secondary_cannon_mount: Option<CannonMountProfile>,
    /// Multi-mount cadence eligibility rule. Single-mount aircraft ignore
    /// this value by construction.
    pub cannon_battery_mode: CannonBatteryMode,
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
    /// Airframe-authored default cannon load. The mission header's cannon
    /// count is the Comanche-authored oracle baseline; a non-`None` value
    /// replaces that count before lobby ammunition scaling, gameplay tuning,
    /// and the airframe store cap. `None` preserves stock mission behavior.
    pub default_cannon_rounds: Option<i64>,
    /// Airframe-authored default expendable ordnance. This is the starting
    /// and reset loadout for rockets, Stingers, and Hellfires before lobby
    /// ammunition scaling, gameplay tuning, and store caps; manual preflight
    /// edits still override it. `None` preserves the mission-header defaults
    /// exactly, as the Comanche family requires.
    pub default_ordnance_loadout: Option<crate::weapons::OrdnanceLoadout>,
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
    /// Uniform mount-zero view of the legacy flat cannon fields. Every
    /// fire-control, spawn, and cadence consumer uses this abstraction;
    /// at stock values it is exactly the oracle's one logical cannon.
    pub const fn primary_cannon_mount(&self) -> CannonMountProfile {
        CannonMountProfile {
            attachment: self.gun_mount_attachment,
            trainable: self.trainable_cannon,
            azimuth_min: self.gun_azimuth_min,
            azimuth_max: self.gun_azimuth_max,
            elevation_min: self.gun_elevation_min,
            elevation_max: self.gun_elevation_max,
            fixed_tilt: self.cannon_fixed_tilt,
            fixed_arc: self.cannon_fixed_arc,
            payload: self.cannon_payload,
            rof_scale: self.cannon_rof_scale,
            rounds_per_shot: self.cannon_rounds_per_shot,
            cadence_phase_offset: 0,
            aim: CannonMountAim::Independent,
        }
    }

    /// Uniform immutable view of one cannon mount, if present.
    pub const fn cannon_mount(&self, index: usize) -> Option<CannonMountProfile> {
        match index {
            0 => Some(self.primary_cannon_mount()),
            1 => self.secondary_cannon_mount,
            _ => None,
        }
    }

    /// Number of populated cannon mounts, always at least the oracle primary.
    pub const fn cannon_mount_count(&self) -> usize {
        if self.secondary_cannon_mount.is_some() {
            CANNON_MOUNT_CAPACITY
        } else {
            1
        }
    }

    /// Display-speed overspeed warning threshold. The oracle flashes the
    /// airspeed readout above 166 for the Comanche; the flapback onset is
    /// the profile's top-speed knob, so the warning scales with it -
    /// faster airframes warn later, slower ones earlier. Stock reproduces
    /// the oracle 166 exactly.
    pub fn overspeed_display_threshold(&self) -> i32 {
        (166_i64 * i64::from(self.flapback_onset) / 218_584) as i32
    }

    /// Numbered-sound table identity `(sound_number, range_class)` used when
    /// this aircraft's cannon report is emitted as a positional multiplayer
    /// event. The direct-fire NPC constructors pin these mappings: sound 7 is
    /// `GUN.WAV`, sound 10 is `TANKBOOM.WAV`, and sound 12 is `CANNON.WAV`.
    pub fn cannon_positional_sound(&self) -> (u8, u8) {
        if self.cannon_sound.eq_ignore_ascii_case("GUN.WAV") {
            (7, 2)
        } else if self.cannon_sound.eq_ignore_ascii_case("TANKBOOM.WAV") {
            (10, 1)
        } else {
            (12, 2)
        }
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
        target_scan_rear_blind_half_angle: None,

        retractable_gear: true,
        internal_bay: true,
        efams_capable: true,
        beam_riding_atgm: false,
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
        cannon_fire_control_refresh_period: 8,
        cannon_rounds_per_shot: 2,
        secondary_cannon_mount: None,
        cannon_battery_mode: CannonBatteryMode::Independent,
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
        default_cannon_rounds: None,
        default_ordnance_loadout: None,
        store_caps: None,
        seat_lateral_offset: 0,
    };
}

impl Default for VehicleProfile {
    fn default() -> Self {
        Self::COMANCHE
    }
}

/// Maximum direct-fire weapon entries in one player ground vehicle's fixed
/// armament table. The proof vehicles use one entry; the small fixed table
/// keeps profile construction compile-time and deterministic.
pub const GROUND_WEAPON_CAPACITY: usize = 4;

/// Miles-per-hour conversion into oracle object-position units per 60 Hz
/// tick. Positions use `POSITION_UNITS_PER_FOOT`; one mile per hour is
/// 22/15 feet per second and one tick is 1/60 second.
pub const fn ground_speed_mph(mph: i64) -> i64 {
    mph * cg_mission::position_units_for_feet(22) / (15 * 60)
}

/// Feet-per-second conversion into oracle object-position units per 60 Hz
/// tick, for projectile muzzle velocities. The oracle's stock cannon
/// impulse is 10 feet per tick = 600 ft/s.
pub const fn muzzle_velocity_fps(fps: i64) -> i32 {
    (fps * cg_mission::position_units_for_feet(1) / 60) as i32
}



/// Chassis integration family selected by the vehicle's `.AI` move verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundChassisKind {
    /// TRCK wheeled steering: a steering-angle lane integrates toward its
    /// commanded value and forward motion follows the resulting arc.
    Wheeled,
    /// TANK-family tracked steering: the turn lane is a direct yaw rate and
    /// pivot steering is available near zero speed.
    Tracked,
}

/// Oracle ground-discharge constructor family reused by a player weapon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundDischargeKind {
    /// GUN1 tracer constructor family.
    Gun1,
    /// GUN2 heavy direct-fire constructor family.
    Gun2,
    /// GUN3 missile/rocket constructor family, fixed-rocket branch (the
    /// NPC control byte's 0x40 arm).
    Gun3,
    /// GUN3 guided-missile branch (control byte 0x40 clear): the dynamic
    /// Stinger-family constructor tracking the launcher lane's target
    /// link. Player composite loadouts use this for fire-and-forget missile
    /// armament.
    Gun3Guided,
    /// Beam-riding SACLOS ATGM: the heavy guided-missile visual/payload
    /// family, but no target object is captured. The round rides the
    /// launcher-maintained barrel/designator beam, so accuracy comes from
    /// the gunner keeping the sight on target through flight.
    Atgm,
}

/// Direct-fire gun caliber/role class. This is semantic armament data rather
/// than a discharge constructor family: machine guns, autocannons, and heavy
/// tank guns can share projectile behavior while needing distinct gunnery
/// presentation and tuning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundCannonClass {
    /// Machine guns and light cannon, including coaxial guns.
    Light,
    /// Roughly 20-30mm autocannon armament.
    Medium,
    /// Heavy direct-fire tank guns.
    Heavy,
}

/// Direct-hit damage of one player-ground-vehicle weapon against airborne
/// and ground victims. The oracle payload normally lives in the projectile's
/// hitpoint lane; the split lets one weapon class have separate anti-air and
/// anti-ground lethality without inventing a new projectile behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundWeaponDamage {
    pub ground: i64,
    pub air: i64,
}

impl GroundWeaponDamage {
    /// Oracle GUN1 tracer payload. This is the stock-equivalent starting
    /// point for machine guns and autocannons, not a balance prescription.
    pub const TRACER: Self = Self { ground: 3, air: 3 };
    /// Light machine-gun payload for coaxial weapons: deliberately weak
    /// per round, with lethality coming from ammunition capacity rather
    /// than individual hit strength.
    pub const LIGHT: Self = Self { ground: 1, air: 1 };
    /// Light-medium payload for the BRDM's 14.5mm heavy machine gun:
    /// stock tracer strength, below true autocannon lethality.
    pub const LIGHT_MEDIUM: Self = Self { ground: 3, air: 3 };
    /// Medium autocannon payload for 25-30mm infantry-fighting-vehicle
    /// cannon. The reduced anti-air side reflects the light hulls of the
    /// helicopter roster without making every hit tank-shell lethal.
    pub const MEDIUM: Self = Self { ground: 15, air: 15 };
    /// Oracle GUN2 heavy direct-fire payload.
    pub const HEAVY: Self = Self { ground: 51, air: 51 };
    /// Oracle unguided rocket direct-hit payload.
    pub const ROCKET: Self = Self { ground: 15, air: 15 };
    /// Stinger-family payload: 15 against ground victims, 30 against
    /// victims carrying the oracle airborne-target bit.
    pub const GUIDED_MISSILE: Self = Self { ground: 15, air: 30 };
    /// Heavy beam-riding ATGM payload, currently the Hellfire-family 100.
    pub const ATGM: Self = Self { ground: 100, air: 100 };
}

/// One player-ground-vehicle weapon entry. `slot` selects the deterministic
/// ammunition lane in `WeaponStores`; `capacity` is both the construction
/// load and the FARP ceiling for that lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundWeaponProfile {
    pub slot: crate::weapons::WeaponSlot,
    pub discharge: GroundDischargeKind,
    /// Direct-fire caliber/role class for gun entries. Missile and rocket
    /// entries leave this `None`; coaxial and light guns use `Light`, which
    /// preserves the stock cannon sight presentation.
    pub gun_class: Option<GroundCannonClass>,
    /// Direct-hit lethality against ground and airborne victims. Roster
    /// presets initially preserve the discharge family's stock payload;
    /// per-vehicle balance can override either side independently.
    pub damage: GroundWeaponDamage,
    pub cadence_ticks: u8,
    pub capacity: i64,
    /// Gun-space muzzle mount table in the 16.16 fixed-point feet convention
    /// of the 3DO attachment records: x right, y aft-positive (negative =
    /// barrel-forward), z up-positive. The mount rotates through the full
    /// hull/turret-yaw/gun-elevation transform chain, so each entry is the
    /// barrel tip relative to the gun pivot. Successive shots alternate
    /// through the table, which is how multi-barrel mounts (the ZSU's quad
    /// 23mm cradle pair, the 2S6M's twin side-by-side cannons) distribute
    /// their fire across the visual barrels.
    ///
    /// An empty table keeps the model-driven behavior: the gun part's own
    /// attachment 0 when the 3DO authors one (the tank/howitzer barrel
    /// tips), or the plain turret-pivot chain when it does not.
    pub mounts: &'static [[i32; 3]],
    /// Muzzle velocity in oracle object-position units per tick, authored
    /// through `muzzle_velocity_fps`. Player fire uses this instead of the
    /// oracle's universal 600 ft/s impulse, and the lock-on fire-control
    /// solution derives its flight-time estimate from the same lane so
    /// lead and ballistic drop stay consistent with the round actually
    /// fired. Inert for missile entries (the guided constructors own
    /// their acceleration profiles) and never consumed by NPC fire,
    /// which keeps the byte-exact oracle impulse.
    pub muzzle_velocity: i32,
}

/// Compile-time player ground-drive constants. Speeds and accelerations are
/// oracle object-position units per tick (or per tick squared); angles use
/// the oracle full-circle `u32` unit system viewed as signed `i32` lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundDriveProfile {
    pub max_forward_speed: i64,
    pub max_reverse_speed: i64,
    pub acceleration: i64,
    pub brake_deceleration: i64,
    pub coast_deceleration: i64,
    /// Steering servo rate in angle units per tick. Wheeled vehicles apply
    /// this to `steering_angle_limit`; tracked vehicles treat the limit as
    /// their maximum yaw rate instead.
    pub steering_rate: i32,
    pub steering_angle_limit: i32,
    /// Tracked chassis may pivot in place when the throttle is zero.
    pub pivot_steering: bool,
    /// Invert the steering demand while reversing so the controls keep
    /// their car-like backing-up meaning. Most drivers expect this on;
    /// the roster can ship it off for vehicles whose controls mimic the
    /// raw transmission, and the host config can override per player.
    pub invert_reverse_steering: bool,
}

/// Manual turret behavior. Yaw limits are optional because a tank turret
/// rotates through the full circle; pitch limits are signed oracle angle
/// units with positive values elevated, matching the ground-AI turret lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundTurretProfile {
    pub yaw_min: Option<i32>,
    pub yaw_max: Option<i32>,
    /// Depression limit over the hull forward/rear centerline, signed oracle
    /// angle units with negative values depressed. This is the conservative
    /// limit that keeps the barrel from striking the hull decks.
    pub pitch_min: i32,
    pub pitch_max: i32,
    /// Depression limit over the hull flanks, when the vehicle can aim lower
    /// once the barrel clears the decks. `None` means uniform depression
    /// (`pitch_min` at every azimuth). When set, the effective depression
    /// limit interpolates between `pitch_min` on the centerline and this
    /// value on the beams, weighted by `|sin(turret yaw)|`.
    pub pitch_min_side: Option<i32>,
    /// Mesh-authored barrel rest elevation, signed oracle angle units. The
    /// gun model's barrels are cranked upward in the mesh itself (the ZSU's
    /// AA mount sits at roughly +25 degrees at zero joint), so the physical
    /// barrel direction is always `joint + gun_rest_elevation`. The fire
    /// direction, the lock-on solution, and the HUD sight all consume the
    /// physical angle so the tracers match the visual barrels at every
    /// elevation. `pitch_min`/`pitch_max`/`pitch_min_side` are authored as
    /// PHYSICAL barrel limits; the joint clamps are derived by subtracting
    /// this rest angle.
    pub gun_rest_elevation: i32,
    /// Manual trim rates at full input deflection, angle units per tick.
    pub yaw_trim_rate: i32,
    pub pitch_trim_rate: i32,
    /// Servo rate used while tracking a locked target.
    pub lock_on_rate: i32,
    /// Return-to-center rate for the recenter command.
    pub center_rate: i32,
}

impl GroundTurretProfile {
    /// Effective depression limit at one hull-relative turret yaw, in the
    /// same signed angle units as `pitch_min`. The interpolation weight is
    /// the CORDIC `|sin|` of the yaw, so the limit relaxes smoothly from
    /// the centerline value to the flank value as the barrel swings abeam.
    pub fn effective_pitch_min(&self, turret_yaw: i32) -> i32 {
        let Some(side) = self.pitch_min_side else {
            return self.pitch_min;
        };
        let weight = cg_mission::fixed_trig::sin32(turret_yaw as u32).abs();
        self.pitch_min + (((i64::from(side) - i64::from(self.pitch_min)) * weight) >> 30) as i32
    }

    /// Depression clamp for the servo joint lane at one hull-relative yaw.
    /// The authored limits are physical barrel angles; the joint sits the
    /// mesh rest elevation below them, so a vehicle whose barrels are
    /// cranked in the mesh can still depress the physical barrel onto the
    /// plane - the joint simply travels negative past zero.
    pub fn joint_pitch_min(&self, turret_yaw: i32) -> i32 {
        self.effective_pitch_min(turret_yaw) - self.gun_rest_elevation
    }

    /// Elevation clamp for the servo joint lane: the authored physical
    /// maximum minus the mesh rest angle.
    pub fn joint_pitch_max(&self) -> i32 {
        self.pitch_max - self.gun_rest_elevation
    }
}

/// Player-ground target-scan geometry. Ground vehicles have no oracle
/// player baseline, so the stock-equivalent scan envelope is lifted into
/// explicit data: the turret-centred direction still comes from the sensor
/// sweep machinery, while range and cone shape are per-vehicle balance
/// levers. Horizontal angles are half-angles about the turret azimuth;
/// the vertical angle is an elevation tolerance about the scan plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundScanProfile {
    /// Observer detection radius multiplier in 16.16 fixed point. This is
    /// the ground counterpart of `VehicleProfile::sensor_range_scale` and
    /// affects both first contact and reacquisition range.
    pub sensor_range_scale: i32,
    /// Horizontal half-angle of the circular scan cone in oracle angle
    /// units. The stock circular envelope is approximately ±26.565 degrees.
    pub circular_half_angle: i32,
    /// Horizontal half-angle of the acquisition scan cone in oracle angle
    /// units. The stock acquisition envelope is approximately ±45 degrees.
    pub acquisition_half_angle: i32,
    /// Vertical half-angle in oracle angle units. The stock envelope uses an
    /// effective vertical slope of 4 (approximately ±75.964 degrees) where
    /// the oracle scan mode has a vertical test; customized ground envelopes
    /// apply the angle to circular, priority, and target-memory scans.
    pub vertical_half_angle: i32,
}

impl GroundScanProfile {
    /// Stock-equivalent ground scan envelope. Exact oracle comparisons for
    /// this profile continue to use the hardcoded stock inequalities; these
    /// angle values are the balancing baseline for customized vehicles.
    pub const STANDARD: Self = Self {
        sensor_range_scale: FIXED_ONE,
        circular_half_angle: degree_fraction(26_565_051, 1_000_000),
        acquisition_half_angle: degrees(45),
        vertical_half_angle: degree_fraction(75_963_757, 1_000_000),
    };
}

/// Player-ground behavioral profile. This is the ground counterpart of
/// [`VehicleProfile`]: presentation-independent deterministic parameters
/// baked by the content roster. Unlike aircraft there is no oracle player
/// baseline, so every constant is an explicit proof-vehicle value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundVehicleProfile {
    /// `.AI` record loaded for the live vehicle.
    pub model_asset: &'static str,
    /// Dead-template `.AI` record used by the destruction transition.
    pub dead_model_asset: &'static str,
    /// Oracle move-verb spelling (for example `TRCK` or `TANK`).
    pub move_verb: &'static str,
    pub chassis: GroundChassisKind,
    /// Replacement hull when the `.AI` record's authored hit points should
    /// not be the player proof value.
    pub hull_override: Option<i32>,
    pub drive: GroundDriveProfile,
    pub turret: Option<GroundTurretProfile>,
    /// Target-scan range and aperture geometry. The sweep remains centred
    /// in azimuth on the composed hull/turret direction; this profile
    /// controls how far, how wide, and how vertically tolerant that search
    /// is.
    pub scan: GroundScanProfile,
    /// Fixed armament table, sorted in weapon-selection order.
    pub weapons: &'static [GroundWeaponProfile],
    /// Collision damage multiplier in 16.16 fixed point.
    pub collision_damage_scale: i32,
    /// Presentation camera vertical seat offset in object-position units.
    pub camera_height: i64,
    /// Presentation driver-eye forward offset in object-position units,
    /// positive toward the nose. On turretless platforms camera 1 is the
    /// driver's windshield view and the eye slides forward in the HULL
    /// frame to where the cab glass would be. On turreted platforms the
    /// offset applies in the TURRET frame - it slides the gunner eye
    /// forward along the gun direction past roofline clutter (launcher
    /// rails, radar heads) that would otherwise fill the sight picture.
    pub camera_forward: i64,
    /// Presentation override for the camera-1 eye raise above the pivot in
    /// object-position units. `None` keeps the default half camera height,
    /// which situates the gunner eye just above the roofline on vehicles
    /// with clean turret roofs. Vehicles with tall turret clutter (SA-8's
    /// radar head, SA-13's launcher pods) need an explicit lift so the
    /// sight line clears the obstruction.
    pub camera_eye_lift: Option<i64>,
    /// Presentation chase-camera distance in object-position units.
    pub chase_distance: i64,
    /// Gunsight magnification cap in hundredths (400 = 4x). Presentation-only
    /// zoom-range data: wider than the oracle helicopter floor because ground
    /// gunnery reaches much further than the cannon solutions the oracle
    /// clamp was tuned for.
    pub max_zoom_x100: u32,
    /// Preflight loadout-screen fit. `None` keeps the vehicle entirely on its
    /// fixed roster weapon table (pure gun platforms, unarmed trucks); `Some`
    /// exposes assignable hardpoints on the preflight screen, and the
    /// Rockets/Stingers/Hellfires ammunition lanes become loadout-driven
    /// instead of roster-fixed. The roster weapon entries for those lanes
    /// still carry cadence/discharge/mount data - the loadout governs round
    /// counts only.
    pub loadout: Option<GroundLoadoutProfile>,
}

/// Player-ground-vehicle preflight hardpoint fit. The loadout screen's
/// count-cycle machinery is family-agnostic: each activation consumes one
/// hardpoint slot and adds the oracle family quantum (4 rockets or 2
/// stingers per slot). The allow flags are the per-vehicle balancing lever -
/// a stinger-only carrier refuses rocket increments regardless of free
/// slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundLoadoutProfile {
    /// Assignable hardpoint slots. There is no EFAMS boundary on a ground
    /// vehicle; every slot is always present.
    pub hardpoints: u8,
    pub rockets_allowed: bool,
    pub stingers_allowed: bool,
    /// The Hellfires compatibility lane costs one slot per round (the
    /// oracle quantum). Ground vehicles may use that lane for beam-riding
    /// ATGMs rather than helicopter laser Hellfires; because one round per
    /// slot is the densest anti-armor fit, the flag stays vehicle-specific.
    pub hellfires_allowed: bool,
}

/// The player object's platform: either an aircraft using the existing
/// [`VehicleProfile`] behavior surface or a ground vehicle using
/// [`GroundVehicleProfile`]. Aircraft remains the default in every legacy
/// construction path, which is what keeps stock digests and network traffic
/// unchanged when no ground vehicle is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerPlatform {
    Aircraft(VehicleProfile),
    Ground(GroundVehicleProfile),
}

impl PlayerPlatform {
    pub const COMANCHE: Self = Self::Aircraft(VehicleProfile::COMANCHE);

    pub const fn is_ground(self) -> bool {
        matches!(self, Self::Ground(_))
    }

    pub const fn aircraft(self) -> Option<VehicleProfile> {
        match self {
            Self::Aircraft(profile) => Some(profile),
            Self::Ground(_) => None,
        }
    }

    pub const fn ground(self) -> Option<GroundVehicleProfile> {
        match self {
            Self::Aircraft(_) => None,
            Self::Ground(profile) => Some(profile),
        }
    }

    /// Aircraft behavior profile for systems that remain aircraft-only.
    /// Ground platforms intentionally fall back to the stock airframe here;
    /// callers that change behavior must branch on `is_ground` first.
    pub const fn aircraft_or_comanche(self) -> VehicleProfile {
        match self {
            Self::Aircraft(profile) => profile,
            Self::Ground(_) => VehicleProfile::COMANCHE,
        }
    }

    pub const fn behavior(self) -> crate::object::Behavior {
        match self {
            Self::Aircraft(_) => crate::object::Behavior::Helicopter,
            Self::Ground(_) => crate::object::Behavior::Vehicle,
        }
    }

    /// Optical-zoom magnification cap in hundredths. Aircraft keep the oracle
    /// floor - cot(30°) at the narrowest clamped scalar is 1.732x; ground
    /// platforms read their authored gunsight value.
    pub const fn max_zoom_x100(self) -> u32 {
        match self {
            Self::Aircraft(_) => 173,
            Self::Ground(profile) => profile.max_zoom_x100,
        }
    }

    pub const fn model_asset(self) -> &'static str {
        match self {
            Self::Aircraft(profile) => profile.model_asset,
            Self::Ground(profile) => profile.model_asset,
        }
    }

    pub const fn hull_override(self) -> Option<i32> {
        match self {
            Self::Aircraft(profile) => profile.hull_override,
            Self::Ground(profile) => profile.hull_override,
        }
    }
}

impl Default for PlayerPlatform {
    fn default() -> Self {
        Self::COMANCHE
    }
}

/// Semantic player-ground control sample. `throttle` and `steering` use the
/// same ±1020 internal-axis magnitude as cyclic input: positive throttle is
/// forward and positive steering is right. `turret_yaw` and `turret_pitch`
/// are rate commands in the same units; `brake` is a level and
/// `recenter_turret` is consumed as a command edge by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GroundControlInput {
    pub throttle: i32,
    pub steering: i32,
    pub turret_yaw: i32,
    pub turret_pitch: i32,
    pub brake: bool,
    pub recenter_turret: bool,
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
        assert_eq!(v.default_cannon_rounds, None);
        assert_eq!(v.default_ordnance_loadout, None);
        assert_eq!(v.store_caps, None);
        assert_eq!(v.target_scan_rear_blind_half_angle, None);
    }
}
