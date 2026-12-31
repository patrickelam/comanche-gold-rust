//! Simulation core: object system, game state, the 60hz locked tick.
//!
//! Oracle anchors: object system type records DAT_0042e204×0x40 with
//! function-pointer behavior at +0x2c, object_behavior_call 00437108,
//! sim_frame_step 00450958, master tick DAT_00449b18.
//!
//! Structural independence per the architecture decisions: objects are
//! owned structs in an arena, behaviors are enum dispatch - not the
//! oracle's parallel raw arrays. What matches exactly: tick ordering,
//! fixed-point numerics, edge-trigger state semantics, the 60hz rate.
//!
//! Sim/presentation separation is inviolable: nothing in this crate knows
//! rendering exists. Deterministic multiplayer stepping only synchronizes this machine.

pub mod atan_table;
pub mod trig_table;
pub mod helicopter_dynamics;
pub mod config;
pub mod flight;
pub mod menu_text_input;
pub mod object;
pub mod replay;
pub mod savegame;
pub mod sim;
pub mod vehicle;
pub mod weapons;

pub use config::{
    Config, FlightModel, FlightTuning, Keybinds, PilotAssists, CYCLIC_AFT, CYCLIC_FORWARD,
    CYCLIC_LEFT, CYCLIC_LIMIT_OVERRIDE, CYCLIC_RIGHT, DEBRIEF_EXIT, DEBRIEF_PLAYBACK,
    DEBRIEF_RESTART, FIRE, MENU_ACCEPT, MENU_BACK, MENU_DOWN, MENU_LEFT, MENU_RIGHT, MENU_UP,
    MISSION_END, MISSION_EXIT, PEDAL_LEFT, PEDAL_RIGHT, REPLAY_TAKEOVER, TARGET_BREAK,
    TARGET_CYCLE, TEAM_MATE_ORDERS, TURRET_DOWN, TURRET_LEFT, TURRET_RECENTER, TURRET_RIGHT,
    TURRET_UP, VEHICLE_BRAKE, VEHICLE_FORWARD, VEHICLE_REVERSE, VEHICLE_STEER_LEFT,
    VEHICLE_STEER_RIGHT,
};
pub use flight::{flight_tick, FlightInput, SinTable};
pub use object::{object_flags, Object, ObjectArena, ObjectId};
pub use replay::{
    pack_ground_generation_control, pack_oracle_generation_control, playback_application_at_upcoming_tick,
    playback_consumption_at_completed_tick, AppliedPlaybackFrame, DemoPlaybackMode, OracleControlFrame,
    OracleDemo, OracleDemoState, OracleGenerationInput, OracleRec, OracleReplayPump, OracleSpecialCommand,
    PlaybackConsumption, PlaybackConsumeResult, PlaybackStartError, RecFrame, RecParseError,
    RecordWriteResult, TakeoverRestore, TICKS_PER_INPUT_GENERATION,
};
pub use savegame::{
    campaign_grid_update, mission_grid_position, mission_score, CareerImage, PreferenceBlock,
    CAREER_IMAGE_LEN, GRID_AVAILABLE, GRID_BEATEN, GRID_LOCKED, PILOT_SLOTS,
    PREFERENCE_BLOCK_LEN,
};
pub use sim::{
    GroundAiState, GroundMoveVerb, ObjectSoundLoop, PlayerKillStats, PositionalSoundEvent,
    PositionalSoundSpec, ScanCandidateDiagnosis, ScanDiagnosticMode, ScanRejectReason, Sim,
    SimInputs, SimModifiers, BEAM_SNAP_CONE, GUN1_DIRECT_FIRE_SOUND, GUN2_DIRECT_FIRE_SOUND,
    MISSILE_OBJECT_SOUND_LOOP, PLAYER_GROUND_VEHICLE_SOUND_NUMBER, WING_DIRECT_FIRE_SOUND,
};
pub use vehicle::{
    ground_speed_mph, muzzle_velocity_fps, scale_fixed, GroundCannonClass, GroundChassisKind,
    GroundControlInput, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile, GroundScanProfile,
    GroundTurretProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, PlayerPlatform,
    VehicleProfile, FIXED_ONE,
    GROUND_WEAPON_CAPACITY,
};
pub use weapons::{OrdnanceLoadout, WeaponSlot, WeaponStores};

/// The sim tick rate - locked, inviolable.
pub const TICK_HZ: u32 = 60;
