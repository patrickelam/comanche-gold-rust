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
