//! `MissionDocument`: the editable, JSON-serializable model of a complete
//! Comanche Gold mission bundle (`.MIS` + `.POS` + `.INF` + `.JIM` + `.ORD`).
//!
//! Field-for-field mirrors of the `cg-mission` parsed types with serde
//! support and stable placement ids for edit operations. Conversion back to
//! engine types is total: every field the canonical serializers need is
//! retained, including the `.POS` player-count gate tier of each placement
//! and trailing separator count, so `parse -> document -> serialize`
//! reproduces the original byte stream.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod header;

pub use header::HeaderDoc;

/// One `.POS` placement record plus its player-count gate tier.
/// `tier` counts preceding `0xff` separators: placements with tier 0 load
/// for every player count, tier 1 needs at least two players, and so on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// Stable document-local id for edit operations.
    pub id: u64,
    /// `.AI` type-table index; `ai_types[type_index]` is the unit template.
    pub type_index: u8,
    /// Mission-unit group (packed byte-1 low six bits).
    pub unit_group: u8,
    /// Flag-override bits (packed byte-1 high two bits), applied only when
    /// the type template is collidable.
    pub team_bits: u8,
    /// Route byte (`DAT_0046bd80`): `group*10 + ordinal` over the A..P
    /// waypoint grid; 0 = no route.
    pub route: u8,
    /// Mutable control/state byte (`DAT_0046c580`).
    pub control: u8,
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
    /// Player-count gate segment index (0 = always loaded).
    pub tier: u32,
}

impl Placement {
    pub fn from_pos(pos_placement: &cg_mission::PosPlacement, id: u64, tier: u32) -> Self {
        Placement {
            id,
            type_index: pos_placement.type_index,
            unit_group: pos_placement.unit(),
            team_bits: pos_placement.team_bits(),
            route: pos_placement.route_waypoint(),
            control: pos_placement.control_state(),
            x: pos_placement.x,
            z: pos_placement.z,
            alt: pos_placement.alt,
            yaw: pos_placement.yaw,
            pitch: pos_placement.pitch,
            roll: pos_placement.roll,
            tier,
        }
    }

    pub fn to_pos(&self) -> cg_mission::PosPlacement {
        cg_mission::PosPlacement {
            type_index: self.type_index,
            raw_byte1: (self.team_bits & 0xc0) | (self.unit_group & 0x3f),
            field2: self.route,
            field3: self.control,
            x: self.x,
            z: self.z,
            alt: self.alt,
            yaw: self.yaw,
            pitch: self.pitch,
            roll: self.roll,
        }
    }

    /// Map-cell coordinates on the 1024-cell terrain image.
    pub fn cell(&self, map_size: i64) -> (i64, i64) {
        (
            (i64::from(self.x) >> 19).rem_euclid(map_size),
            (i64::from(self.z) >> 19).rem_euclid(map_size),
        )
    }
}

/// Player waypoint (`NAME, x, y` in 0..8191 script units).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaypointDoc {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// NPC route polyline for one letter group B..P.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NpcRouteDoc {
    /// Single ASCII letter label, `b`..=`p`.
    pub letter: String,
    /// Points in the same script units as player waypoints.
    pub points: Vec<(i32, i32)>,
}

/// Wind timeline row (`W,start,stop,heading_degrees,speed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindDoc {
    pub start: i64,
    pub stop: i64,
    /// Heading in degrees as written in the `.MIS` wind row (the file's
    /// unshifted value; the engine stores it `<< 0x18`).
    pub heading: i32,
    pub speed: u32,
}

/// `.INF` briefing/radio resources.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefingDoc {
    /// `>TEXT` loading-screen lines (FONTMGR pipe escapes verbatim).
    pub loading_text: Vec<String>,
    /// `>RMnn` record payloads keyed by record number.
    pub rm_text: BTreeMap<i64, String>,
}

/// One nine-byte `.JIM` overview-map record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JimRecordDoc {
    pub class: u8,
    pub x: i16,
    pub y: i16,
    pub ordinal: u32,
}

impl From<cg_mission::JimRecord> for JimRecordDoc {
    fn from(record: cg_mission::JimRecord) -> Self {
        JimRecordDoc { class: record.class, x: record.x, y: record.y, ordinal: record.ordinal }
    }
}

impl JimRecordDoc {
    pub fn to_jim(self) -> cg_mission::JimRecord {
        cg_mission::JimRecord { class: self.class, x: self.x, y: self.y, ordinal: self.ordinal }
    }
}

/// `.ORD` loadout bounds and `.JIM` overview-map markers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OverviewDoc {
    /// `.ORD` briefing text (FONTMGR escapes verbatim).
    pub ord_briefing: String,
    /// `.ORD` objective names between `>>>>` and `<<<<`.
    pub objectives: Vec<String>,
    /// `.ORD` overview-map image filename.
    pub map_image: String,
    /// `.ORD` waypoint captions in first-group `.JIM` order.
    pub waypoint_captions: Vec<String>,
    /// First-group `.JIM` markers (player + waypoint markers).
    pub jim_waypoint_records: Vec<JimRecordDoc>,
    /// Post-sentinel `.JIM` objective markers.
    pub jim_objective_records: Vec<JimRecordDoc>,
    /// Fixed 16-byte caption slots, one per first-group record.
    pub jim_fallback_captions: Vec<String>,
}

/// A complete editable mission bundle.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MissionDocument {
    /// 4–8 character mission identifier used for filenames (`<stem>.MIS` …).
    pub stem: String,
    /// Optional display title shown in catalogs and editors.
    #[serde(default)]
    pub title: String,
    pub header: HeaderDoc,
    /// Ordered `.AI` stem list; slot 0 is the player type record.
    pub ai_types: Vec<String>,
    pub placements: Vec<Placement>,
    /// `.POS` separators that follow the last placement (usually 1 — the
    /// terminating gate of the last tier segment).
    #[serde(default)]
    pub trailing_separators: u32,
    pub player_waypoints: Vec<WaypointDoc>,
    pub npc_routes: Vec<NpcRouteDoc>,
    pub wind_segments: Vec<WindDoc>,
    /// Raw trigger script lines per section (validated through
    /// `cg_mission::trigger::compile_section`).
    pub trigger_sections: Vec<Vec<String>>,
    pub briefing: BriefingDoc,
    pub overview: OverviewDoc,
    /// Next placement id handed out by `place_unit`.
    #[serde(default)]
    pub next_placement_id: u64,
    /// Retail mission stem whose `<STEM>_PAL.PCX` master palette this
    /// mission inherits. The client derives the palette carrier name from
    /// the mission stem (`<STEM>_PAL.PCX`), which only exists for retail
    /// stems — bundles for custom stems inject the chosen palette under
    /// the custom stem at serve time. `None` keeps the terrain
    /// color-map fallback palette.
    #[serde(default)]
    pub palette_stem: Option<String>,
}

impl MissionDocument {
    /// Build a document from parsed bundle parts. `pos_items` is the full
    /// decoded `.POS` stream (placements + separators); missing `.INF`,
    /// `.JIM`, or `.ORD` inputs yield empty sections.
    pub fn from_parts(
        stem: &str,
        mission: &cg_mission::Mission,
        pos_items: &[cg_mission::PosItem],
        inf: Option<&cg_mission::InfResources>,
        jim: Option<&cg_mission::JimFile>,
        ord: Option<&cg_mission::OrdFile>,
    ) -> Self {
        let mut placements = Vec::new();
        let mut tier = 0u32;
        let mut next_id = 1u64;
        let mut trailing = 0u32;
        for item in pos_items {
            match item {
                cg_mission::PosItem::Placement(p) => {
                    placements.push(Placement::from_pos(p, next_id, tier));
                    next_id += 1;
                    trailing = 0;
                }
                cg_mission::PosItem::Separator => {
                    tier += 1;
                    trailing += 1;
                }
            }
        }

        MissionDocument {
            // Retail-loaded documents keep the stem-derived palette.
            palette_stem: None,
            stem: stem.to_string(),
            title: String::new(),
            header: HeaderDoc::from(&mission.header),
            ai_types: mission.ai_files.clone(),
            placements,
            trailing_separators: trailing,
            player_waypoints: mission
                .waypoints
                .iter()
                .map(|waypoint| WaypointDoc { name: waypoint.name.clone(), x: waypoint.x, y: waypoint.y })
                .collect(),
            npc_routes: mission
                .npc_waypoints
                .iter()
                .map(|(letter, points)| NpcRouteDoc {
                    letter: (*letter as char).to_string(),
                    points: points.clone(),
                })
                .collect(),
            wind_segments: mission
                .wind_segments
                .iter()
                .map(|segment| WindDoc {
                    start: segment.start,
                    stop: segment.stop,
                    heading: (segment.heading >> 0x18) as i32,
                    speed: segment.speed,
                })
                .collect(),
            trigger_sections: mission.trigger_sections.clone(),
            briefing: inf
                .map(|inf_resources| BriefingDoc {
                    loading_text: inf_resources.loading_text.clone(),
                    rm_text: inf_resources.rm_text.iter().map(|(key, text)| (*key, text.clone())).collect(),
                })
                .unwrap_or_default(),
            overview: OverviewDoc {
                ord_briefing: ord.map(|ord_file| ord_file.briefing.clone()).unwrap_or_default(),
                objectives: ord.map(|ord_file| ord_file.objectives.clone()).unwrap_or_default(),
                map_image: ord.map(|ord_file| ord_file.map_image.clone()).unwrap_or_default(),
                waypoint_captions: ord.map(|ord_file| ord_file.waypoint_captions.clone()).unwrap_or_default(),
                jim_waypoint_records: jim
                    .map(|jim_file| jim_file.waypoint_records.iter().copied().map(JimRecordDoc::from).collect())
                    .unwrap_or_default(),
                jim_objective_records: jim
                    .map(|jim_file| jim_file.objective_records.iter().copied().map(JimRecordDoc::from).collect())
                    .unwrap_or_default(),
                jim_fallback_captions: jim.map(|jim_file| jim_file.fallback_captions.clone()).unwrap_or_default(),
            },
            next_placement_id: next_id,
        }
    }

    /// Rebuild the canonical `cg_mission::Mission` (`.MIS` content).
    pub fn to_mission(&self) -> cg_mission::Mission {
        cg_mission::Mission {
            header: self.header.to_header(),
            ai_files: self.ai_types.clone(),
            waypoints: self
                .player_waypoints
                .iter()
                .map(|waypoint| cg_mission::Waypoint { name: waypoint.name.clone(), x: waypoint.x, y: waypoint.y })
                .collect(),
            wind_segments: self
                .wind_segments
                .iter()
                .map(|segment| cg_mission::WindSegment {
                    start: segment.start,
                    stop: segment.stop,
                    heading: ((segment.heading as u32) & 0xff) << 0x18,
                    speed: segment.speed,
                })
                .collect(),
            npc_waypoints: self
                .npc_routes
                .iter()
                .filter_map(|route| {
                    route
                        .letter
                        .bytes()
                        .next()
                        .map(|letter| (letter.to_ascii_lowercase(), route.points.clone()))
                })
                .collect(),
            trigger_sections: self.trigger_sections.clone(),
        }
    }

    /// Rebuild the full `.POS` item stream: placements grouped by ascending
    /// tier with separators between tiers and `trailing_separators`
    /// sentinels after the last record.
    pub fn pos_items(&self) -> Vec<cg_mission::PosItem> {
        let mut items = Vec::with_capacity(self.placements.len() + 8);
        let mut current_tier = 0u32;
        for placement in &self.placements {
            while current_tier < placement.tier {
                items.push(cg_mission::PosItem::Separator);
                current_tier += 1;
            }
            items.push(cg_mission::PosItem::Placement(placement.to_pos()));
        }
        for _ in 0..self.trailing_separators {
            items.push(cg_mission::PosItem::Separator);
        }
        items
    }

    pub fn placement(&self, id: u64) -> Option<&Placement> {
        self.placements.iter().find(|placement| placement.id == id)
    }

    pub fn placement_mut(&mut self, id: u64) -> Option<&mut Placement> {
        self.placements.iter_mut().find(|placement| placement.id == id)
    }
}
