//! Wire types for semantic mission edits: the [`EditOp`] command enum,
//! its [`OpError`] failure type, and the [`EditDiff`] change record
//! broadcast to live editor sessions. Split from `ops.rs`; application
//! logic stays there.

use crate::document::WaypointDoc;
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub enum OpError {
    UnknownPlacement(u64),
    UnknownRoute(String),
    UnknownTrigger(usize),
    BadTypeIndex(u8),
    CompileError(String),
    MissingTerrainProbe,
    InvalidInput(String),
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::UnknownPlacement(id) => write!(f, "unknown placement id {id}"),
            OpError::UnknownRoute(letter) => write!(f, "unknown NPC route group {letter:?}"),
            OpError::UnknownTrigger(rule_index) => write!(f, "unknown trigger rule {rule_index}"),
            OpError::BadTypeIndex(type_index) => write!(f, "type index {type_index} out of range"),
            OpError::CompileError(message) => write!(f, "trigger does not compile: {message}"),
            OpError::MissingTerrainProbe => write!(f, "snap requires a terrain elevation probe"),
            OpError::InvalidInput(message) => write!(f, "invalid input: {message}"),
        }
    }
}

impl std::error::Error for OpError {}

/// A semantic edit operation. Serde-tagged so `POST /api/missions/:id/ops`
/// and MCP tool calls share the same wire shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// Add a unit/structure placement.
    PlaceUnit {
        type_index: u8,
        /// Unit type stem (e.g. `APACHE`); when present it resolves to
        /// `type_index`, appending to `ai_types` when new.
        #[serde(default)]
        unit_type: Option<String>,
        x: i32,
        z: i32,
        #[serde(default)]
        alt: i32,
        #[serde(default)]
        yaw: u32,
        #[serde(default)]
        unit_group: u8,
        /// Packed-byte-1 high-two-bits override. `None` (field absent)
        /// defaults the team from the `.AI` template via the caller's
        /// resolver: `bad_team` → `0x40`, `good_team` → `0x80`, else
        /// `0x00`. An explicit value — including `0` — is stored as-is
        /// (masked to `0xc0`).
        #[serde(default)]
        team_bits: Option<u8>,
        #[serde(default)]
        route: u8,
        #[serde(default)]
        control: u8,
        #[serde(default)]
        tier: u32,
        /// Snap `alt` to the terrain surface via the elevation probe.
        #[serde(default)]
        snap: bool,
    },
    /// Reposition or rotate an existing placement.
    MoveUnit {
        id: u64,
        x: i32,
        z: i32,
        #[serde(default)]
        alt: Option<i32>,
        #[serde(default)]
        yaw: Option<u32>,
    },
    /// Patch arbitrary placement fields.
    UpdateUnit {
        id: u64,
        #[serde(default)]
        type_index: Option<u8>,
        #[serde(default)]
        unit_group: Option<u8>,
        #[serde(default)]
        team_bits: Option<u8>,
        #[serde(default)]
        route: Option<u8>,
        #[serde(default)]
        control: Option<u8>,
        #[serde(default)]
        tier: Option<u32>,
        #[serde(default)]
        pitch: Option<u32>,
        #[serde(default)]
        roll: Option<u32>,
    },
    /// Remove a placement.
    DeleteUnit { id: u64 },
    /// Duplicate a placement verbatim — same type, group, team bits,
    /// route, control, attitude, altitude, and gate tier — under a fresh
    /// id, optionally shifted by `dx`/`dz` object units.
    CloneUnit {
        id: u64,
        #[serde(default)]
        dx: i32,
        #[serde(default)]
        dz: i32,
    },
    /// Snap a placement's altitude to the terrain surface.
    SnapPlacementToTerrain { id: u64 },
    /// Replace the full player-waypoint list.
    SetPlayerWaypoints { waypoints: Vec<WaypointDoc> },
    /// Replace (or clear with `points: []`) one NPC route group b..p.
    SetNpcRoute { letter: String, points: Vec<(i32, i32)> },
    /// Append a trigger rule (`if .. then ..` lines) to the mission
    /// trigger section; validated through `compile_section` first.
    AddTrigger { lines: Vec<String> },
    /// Replace the lines of one trigger rule (rules are `if`-delimited
    /// groups inside the mission trigger section).
    UpdateTrigger { rule_index: usize, lines: Vec<String> },
    /// Remove one trigger rule.
    DeleteTrigger { rule_index: usize },
    /// Atmosphere/terrain-set patch — only `Some` fields change.
    SetAtmosphere {
        #[serde(default)]
        terrain_camo: Option<String>,
        #[serde(default)]
        color_map: Option<String>,
        #[serde(default)]
        elevation_map: Option<String>,
        #[serde(default)]
        character_map: Option<String>,
        #[serde(default)]
        cloud_layer: Option<String>,
        #[serde(default)]
        sky_gradient: Option<String>,
        #[serde(default)]
        sun_slope: Option<i32>,
        #[serde(default)]
        cloud_layer_feet: Option<i32>,
        #[serde(default)]
        terrain_scale_bits: Option<i32>,
        #[serde(default)]
        gamma: Option<i32>,
        #[serde(default)]
        saturation: Option<i32>,
        #[serde(default)]
        rgb: Option<[i32; 3]>,
        #[serde(default)]
        snowfall: Option<i32>,
        #[serde(default)]
        music: Option<String>,
        /// Line-of-sight radar mode (header line 25): nonzero occludes
        /// blips behind terrain; zero gives JSTAR-style radar.
        #[serde(default)]
        line_of_sight: Option<u8>,
        /// EFAMS instrumentation shown on the player HUD.
        #[serde(default)]
        show_efams: Option<bool>,
        /// "Realistic Loadout" lock: nonzero suppresses adjustable-loadout
        /// initialization in the retail editor's dialog.
        #[serde(default)]
        fixed_loadout_suppression: Option<i32>,
        /// Retail mission stem whose `<STEM>_PAL.PCX` palette this
        /// mission inherits; empty/`None` leaves it unset (terrain
        /// color-map fallback palette).
        #[serde(default)]
        palette_stem: Option<String>,
    },
    /// Default ordnance counts in the mission header.
    SetLoadoutLimits {
        #[serde(default)]
        cannon_rounds: Option<i32>,
        #[serde(default)]
        rockets: Option<i32>,
        #[serde(default)]
        stingers: Option<i32>,
        #[serde(default)]
        hellfire: Option<i32>,
        #[serde(default)]
        artillery: Option<i32>,
        #[serde(default)]
        wingmen: Option<i32>,
        #[serde(default)]
        sidewinders: Option<i32>,
    },
    /// Briefing / radio-text update.
    SetBriefingText {
        #[serde(default)]
        loading_text: Option<Vec<String>>,
        #[serde(default)]
        rm_text: Option<std::collections::BTreeMap<i64, String>>,
    },
    /// Replace the wind-gust timeline (retail Wind Manager; max 24 rows
    /// in the retail editor — the validator warns past that).
    SetWind { segments: Vec<crate::document::WindDoc> },
    /// Rename the mission's stem and/or display title (custom missions
    /// only — the store owns the id).
    SetMissionMeta {
        #[serde(default)]
        stem: Option<String>,
        #[serde(default)]
        title: Option<String>,
        /// Multiplayer mission type: 0 = co-op, 1 = melee.
        #[serde(default)]
        mission_type: Option<i32>,
    },
}

/// What an operation changed — broadcast to live editor sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditDiff {
    /// Operation tag, e.g. `"place_unit"`.
    pub op: String,
    /// Placement ids touched, when applicable.
    #[serde(default)]
    pub placement_ids: Vec<u64>,
    /// Human-readable summary.
    pub summary: String,
    /// Operation-specific structured payload (new placement, waypoint
    /// list, trigger index, …).
    #[serde(default)]
    pub detail: serde_json::Value,
}
