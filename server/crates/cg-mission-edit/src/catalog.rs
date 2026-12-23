//! Asset catalog: enumerates retail missions, `.AI` unit/structure
//! templates, and terrain sets from the operator-supplied `Cgold.pff` and
//! `Resource.pff` archives through the `cg-asset` decoders.
//!
//! `AssetSource` deliberately exposes no entry-listing operation, so the
//! catalog consumes `NamedAssets`: an `AssetSource` plus the member-name
//! list of its archive (or directory). `NamedAssets::from_pff` fills the
//! name list from the canonical PFF reader's entry table; `from_dir`
//! covers loose asset directories such as `<data_dir>/assets`.

use cg_asset::{AssetSource, PffError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek};
use std::path::Path;

/// An `AssetSource` together with the entry-name list of its archive.
/// Implements `AssetSource` by delegating to the inner source.
pub struct NamedAssets<'a> {
    names: Vec<String>,
    inner: &'a mut dyn AssetSource,
}

impl<'a> NamedAssets<'a> {
    /// Wrap a source with an explicit member-name list.
    pub fn new(names: Vec<String>, source: &'a mut dyn AssetSource) -> NamedAssets<'a> {
        NamedAssets { names, inner: source }
    }

    /// Wrap a mounted PFF archive, taking the entry names from its table.
    pub fn from_pff<R: Read + Seek>(pff: &'a mut cg_asset::Pff<R>) -> NamedAssets<'a> {
        let names = pff.entries().iter().map(|entry| entry.name.clone()).collect();
        NamedAssets { names, inner: pff }
    }

    /// Wrap a loose directory of extracted asset files.
    pub fn from_dir(
        dir: &Path,
        source: &'a mut dyn AssetSource,
    ) -> std::io::Result<NamedAssets<'a>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_string());
                }
            }
        }
        Ok(NamedAssets { names, inner: source })
    }

    /// Member names in archive order (first match wins on lookup, exactly
    /// like the canonical reader).
    pub fn entry_names(&self) -> &[String] {
        &self.names
    }

    /// Convenience extract that returns `Ok(None)` for missing names.
    pub fn get(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        self.inner.extract(name)
    }
}

impl AssetSource for NamedAssets<'_> {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        self.inner.extract(name)
    }

    fn exists(&mut self, name: &str) -> bool {
        self.inner.exists(name)
    }
}

/// One retail mission entry discovered in the archives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogMission {
    /// Mission stem (e.g. `C1M4`, `MP01`).
    pub stem: String,
    /// Display title — derived from the `.ORD` briefing's first meaningful
    /// line when available, else the stem.
    pub title: String,
    /// Theater: `green` | `desert` | `snow` | other camo string.
    pub theater: String,
    /// Precipitation mode: `clear` | `snow` | `rain`.
    pub weather: String,
    /// Terrain set stem (the color-map filename without `_c.pcx`).
    pub terrain_set: String,
    /// 0 co-op, 1 melee.
    pub mission_type: i32,
    /// Which archive supplies it: `resource` | `cgold`.
    pub source: String,
    /// Placement count in the always-loaded tier-0 segment.
    pub placement_count: usize,
    /// Player waypoint count.
    pub waypoint_count: usize,
    /// `.MIS` header music field verbatim (playlist letter(s) such as
    /// `"A"`, `"D"`, `"N"` — the client resolves `<first>.MPL`).
    pub music: String,
}

/// One `.AI` unit/structure template in the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogUnit {
    /// `.AI` file stem (uppercase).
    pub stem: String,
    /// Move verb (`HELO`, `WING`, `TANK`, `TRCK`, `COLL`, `TOWR`, …).
    pub move_verb: String,
    /// Coarse destruction family derived from the move verb.
    pub move_family: String,
    pub hit_points: i32,
    /// `.AI` object-class byte.
    pub object_class: i32,
    /// Editor-facing category: `player` | `aircraft` | `vehicle` |
    /// `structure` | `ordnance` | `other`.
    pub category: String,
    /// Display name from the `.AI` header.
    pub display_name: String,
    /// Flag preview for palette badges.
    pub collidable: bool,
    pub projectile: bool,
    pub good_team: bool,
    pub bad_team: bool,
    /// Whether the template carries a weapon — a `Turret`/`Gun` node in
    /// the high-detail plot assembly (turreted vehicles, SAM launchers),
    /// or a fire-capable move routine whose weapon is part of the hull
    /// (aircraft ordnance routines, fixed gun emplacements).
    pub armed: bool,
}

impl CatalogUnit {
    /// Packed `.POS` byte-1 override bits declared by this template:
    /// `bad_team` → `0x40` (Enemy/Red), `good_team` → `0x80`
    /// (Friendly/Blue), neither → `0x00` (Neutral). This is the default a
    /// `place_unit` op applies when the caller leaves `team_bits` unset.
    pub fn team_override(&self) -> u8 {
        if self.bad_team {
            0x40
        } else if self.good_team {
            0x80
        } else {
            0x00
        }
    }
}

/// One retail terrain set: a `*_c.pcx` color map paired with its `*_d.pcx`
/// elevation map (plus character-map partner when present).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogTerrain {
    /// Terrain-set stem (the `*_c.pcx` name minus `_c.pcx`).
    pub stem: String,
    pub color_map: String,
    pub elevation_map: String,
    /// `*_m.pcx` character map when present.
    pub character_map: Option<String>,
    /// Image dimensions (usually 1024×1024); `0` when the decode failed.
    pub width: usize,
    pub height: usize,
}

/// A static catalog of editable assets. Built once at server start from
/// the two retail archives and shared by REST, MCP, and validation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetCatalog {
    pub missions: Vec<CatalogMission>,
    pub units: Vec<CatalogUnit>,
    pub terrains: Vec<CatalogTerrain>,
}

fn weather_name(snowfall: i32) -> String {
    match snowfall {
        1 => "snow".into(),
        2 => "rain".into(),
        _ => "clear".into(),
    }
}

fn theater_name(camo: &str) -> String {
    cg_mission::Theater::from_camo(camo)
        .map(|theater| match theater {
            cg_mission::Theater::Green => "green".to_string(),
            cg_mission::Theater::Desert => "desert".to_string(),
            cg_mission::Theater::Snow => "snow".to_string(),
        })
        .unwrap_or_else(|| camo.trim().to_string())
}

/// FONTMGR pipe escapes: `|` plus one formatting byte. Stripping the pair
/// yields the visible text — `|.|1|wFort Rucker` → "Fort Rucker".
fn strip_font_escapes(text: &str) -> String {
    let mut stripped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '|' {
            chars.next();
        } else {
            stripped.push(ch);
        }
    }
    stripped.trim_start_matches(|ch| ch == '.' || ch == '-' || ch == '/')
        .trim()
        .to_string()
}

/// Terrain-set stem of a color-map filename (`C1M4_C.PCX` → `c1m4`).
pub fn terrain_stem(color_map: &str) -> String {
    let trimmed = color_map.trim();
    let no_ext = trimmed
        .strip_suffix(".pcx")
        .or_else(|| trimmed.strip_suffix(".PCX"))
        .unwrap_or(trimmed);
    no_ext
        .strip_suffix("_c")
        .or_else(|| no_ext.strip_suffix("_C"))
        .unwrap_or(no_ext)
        .to_ascii_lowercase()
}

/// Weapon-carrying templates. The `Turret`/`Gun` assembly roles cover
/// turreted movers (`TANK`/`WTNK`/`2SA6`/`NANU`/`SHAL` plots); verbs in
/// `FIRE_CAPABLE` are routines with a weapon-fire path whose gun is part
/// of the rigid hull — aircraft ordnance routines (`HELO`/`WING`/`COMA`/
/// `WOLF`/`PROP`), fixed emplacements (`GUN1..4`, `TGUN`, `WGUN`, `WMSL`),
/// and the armed watchtower (`TOWR`). Transports (`TRCK`/`TRAC`/`LCAC`/
/// `CHIN`) and the cosmetic families stay unarmed.
fn unit_armed(objtype: &cg_mission::ObjectType) -> bool {
    const FIRE_CAPABLE: &[&str] = &[
        "HELO", "WING", "COMA", "WOLF", "PROP", "GUN1", "GUN2", "GUN3", "GUN4", "TGUN", "WGUN",
        "WMSL", "TOWR",
    ];
    if FIRE_CAPABLE.contains(&objtype.move_verb.to_ascii_uppercase().as_str()) {
        return true;
    }
    objtype
        .plot
        .first()
        .map(|plot| cg_mission::plot_assembly(plot, objtype.parts.len()))
        .is_some_and(|assembly| {
            assembly.iter().any(|assembly_entry| {
                matches!(
                    assembly_entry.role,
                    cg_mission::AssemblyRole::Gun | cg_mission::AssemblyRole::Turret
                )
            })
        })
}

fn unit_category(objtype: &cg_mission::ObjectType) -> String {
    if objtype.projectile {
        return "ordnance".into();
    }
    match cg_mission::move_family(&objtype.move_verb) {
        cg_mission::MoveFamily::Aircraft => "aircraft",
        cg_mission::MoveFamily::GroundVehicle => "vehicle",
        _ => {
            let verb = objtype.move_verb.to_ascii_uppercase();
            if matches!(verb.as_str(), "EDIT" | "GENR") {
                "player"
            } else {
                "structure"
            }
        }
    }
    .to_string()
}

fn collect_mission(assets: &mut NamedAssets, stem: &str, source: &str, missions: &mut Vec<CatalogMission>) {
    let Ok(Some(mis_bytes)) = assets.get(&format!("{stem}.MIS")) else {
        return;
    };
    let Ok(mission) = cg_mission::parse(&cg_mission::decode_oracle_text_bytes(&mis_bytes)) else {
        return;
    };
    let placement_count = assets
        .get(&format!("{stem}.POS"))
        .ok()
        .flatten()
        .and_then(|pos_bytes| cg_mission::parse_gated(&pos_bytes, 1).ok())
        .map(|items| {
            items
                .iter()
                .filter(|item| matches!(item, cg_mission::PosItem::Placement(_)))
                .count()
        })
        .unwrap_or(0);
    // Mission display title. The `.INF` loading text's first line is the
    // authored mission name for both campaign and MP maps
    // (`|.|1|wFort Rucker` → "Fort Rucker"). The `.ORD` briefing's
    // `MISSION <n>: <name>` line is the fallback.
    let title = assets
        .get(&format!("{stem}.INF"))
        .ok()
        .flatten()
        .map(|inf_bytes| cg_mission::parse_inf(&cg_mission::decode_oracle_text_bytes(&inf_bytes)))
        .and_then(|inf_resources| {
            inf_resources
                .loading_text
                .iter()
                .map(|line| strip_font_escapes(line))
                .find(|line| !line.is_empty())
        })
        .or_else(|| {
            assets
                .get(&format!("{stem}.ORD"))
                .ok()
                .flatten()
                .and_then(|ord_bytes| cg_mission::parse_ord_bytes(&ord_bytes).ok())
                .and_then(|ord_file| {
                    ord_file
                        .briefing
                        .lines()
                        .map(strip_font_escapes)
                        .find(|line| {
                            let upper = line.to_ascii_uppercase();
                            upper.starts_with("MISSION") && upper.contains(':')
                        })
                        .and_then(|line| line.split_once(':').map(|(_, title_text)| title_text.trim().to_string()))
                        .filter(|title| !title.is_empty())
                        .or_else(|| {
                            ord_file
                                .briefing
                                .lines()
                                .map(strip_font_escapes)
                                .find(|line| !line.is_empty())
                        })
                })
        })
        .unwrap_or_else(|| stem.to_string());
    missions.push(CatalogMission {
        stem: stem.to_string(),
        title,
        theater: theater_name(&mission.header.terrain_camo),
        weather: weather_name(mission.header.snowfall),
        terrain_set: terrain_stem(&mission.header.color_map),
        mission_type: mission.header.mission_type,
        source: source.to_string(),
        placement_count,
        waypoint_count: mission.waypoints.len(),
        music: mission.header.music.trim().to_string(),
    });
}

fn collect_units(assets: &mut NamedAssets, units: &mut Vec<CatalogUnit>) {
    let names = assets.entry_names().to_vec();
    for name in names {
        if !name.to_ascii_lowercase().ends_with(".ai") {
            continue;
        }
        let stem = name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&name)
            .to_ascii_uppercase();
        if units.iter().any(|unit| unit.stem == stem) {
            continue;
        }
        let Ok(Some(ai_bytes)) = assets.get(&name) else {
            continue;
        };
        // Theater only affects 3DO part fall-through; move verb, hit
        // points, class, and display name are theater-independent.
        let Ok(objtype) =
            cg_mission::parse_ai(&cg_mission::decode_oracle_text_bytes(&ai_bytes), cg_mission::Theater::Green)
        else {
            continue;
        };
        units.push(CatalogUnit {
            stem,
            move_verb: objtype.move_verb.clone(),
            move_family: format!("{:?}", cg_mission::move_family(&objtype.move_verb)),
            hit_points: objtype.hit_points,
            object_class: objtype.object_class,
            category: unit_category(&objtype),
            display_name: objtype.display_name.clone(),
            collidable: objtype.collidable,
            projectile: objtype.projectile,
            good_team: objtype.good_team,
            bad_team: objtype.bad_team,
            armed: unit_armed(&objtype),
        });
    }
}

impl AssetCatalog {
    /// Enumerate the two retail archives. `cgold` supplies MP01–MP09 and
    /// menu data; `resource` supplies the campaign missions, `.AI` types,
    /// and terrain maps. Either may be absent (empty catalog sections).
    pub fn from_archives(
        cgold: Option<&mut NamedAssets>,
        resource: Option<&mut NamedAssets>,
    ) -> AssetCatalog {
        let mut catalog = AssetCatalog::default();

        // Missions, units, and terrains are collected per archive; the
        // resource archive is canonical for campaign missions and types.
        if let Some(res) = resource {
            for name in res.entry_names().to_vec() {
                if !name.to_ascii_lowercase().ends_with(".mis") {
                    continue;
                }
                let stem = name
                    .rsplit_once('.')
                    .map(|(stem_part, _)| stem_part)
                    .unwrap_or(&name)
                    .to_ascii_uppercase();
                collect_mission(res, &stem, "resource", &mut catalog.missions);
            }
            collect_units(res, &mut catalog.units);
            collect_terrains(res, &mut catalog.terrains);
        }
        if let Some(cg) = cgold {
            for name in cg.entry_names().to_vec() {
                if !name.to_ascii_lowercase().ends_with(".mis") {
                    continue;
                }
                let stem = name
                    .rsplit_once('.')
                    .map(|(stem_part, _)| stem_part)
                    .unwrap_or(&name)
                    .to_ascii_uppercase();
                if catalog.missions.iter().any(|mission| mission.stem == stem) {
                    continue;
                }
                collect_mission(cg, &stem, "cgold", &mut catalog.missions);
            }
            // cgold .AI entries not already cataloged from resource.
            collect_units(cg, &mut catalog.units);
        }

        catalog.missions.sort_by(|left, right| left.stem.cmp(&right.stem));
        catalog.units.sort_by(|left, right| left.stem.cmp(&right.stem));
        catalog.terrains.sort_by(|left, right| left.stem.cmp(&right.stem));
        catalog
    }

    pub fn mission(&self, stem: &str) -> Option<&CatalogMission> {
        self.missions.iter().find(|mission| mission.stem.eq_ignore_ascii_case(stem))
    }

    pub fn unit(&self, stem: &str) -> Option<&CatalogUnit> {
        self.units.iter().find(|unit| unit.stem.eq_ignore_ascii_case(stem))
    }

    pub fn terrain(&self, stem: &str) -> Option<&CatalogTerrain> {
        self.terrains.iter().find(|terrain| terrain.stem.eq_ignore_ascii_case(stem))
    }
}

fn collect_terrains(assets: &mut NamedAssets, out: &mut Vec<CatalogTerrain>) {
    for name in assets.entry_names().to_vec() {
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with("_c.pcx") {
            continue;
        }
        let stem = name[..name.len() - "_c.pcx".len()].to_string();
        let elev_name = format!("{stem}_d.pcx");
        if !assets.exists(&elev_name) {
            continue;
        }
        let char_name = format!("{stem}_m.pcx");
        let character_map = assets.exists(&char_name).then_some(char_name);
        let (width, height) = assets
            .get(&name)
            .ok()
            .flatten()
            .and_then(|color_bytes| cg_asset::lzp1::decode(&color_bytes).ok())
            .map(|image| (image.width, image.height))
            .unwrap_or((0, 0));
        out.push(CatalogTerrain {
            stem: stem.to_ascii_lowercase(),
            color_map: name.clone(),
            elevation_map: elev_name,
            character_map,
            width,
            height,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemoryAssets {
        entries: Vec<(String, Vec<u8>)>,
    }

    impl MemoryAssets {
        fn entry(&self, name: &str) -> Option<&Vec<u8>> {
            self.entries
                .iter()
                .find(|(entry_name, _)| entry_name.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes)
        }
    }

    impl AssetSource for MemoryAssets {
        fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
            Ok(self.entry(name).cloned())
        }

        fn exists(&mut self, name: &str) -> bool {
            self.entry(name).is_some()
        }
    }

    fn push_line(bytes: &mut Vec<u8>, line: &[u8]) {
        bytes.extend_from_slice(line);
        bytes.push(b'\n');
    }

    fn synthetic_mis() -> Vec<u8> {
        let header_lines: [&[u8]; 34] = [
            b"green", b"color.pcx", b"elev.pcx", b"char.pcx", b"disp.pcx", b"shader.pcx",
            b"charcolor.pcx", b"clouds", b"sky", b"sun", b"stars", b"25", b"600", b"1250",
            b"20", b"128,128", b"128,128,128", b"500", b"38", b"0", b"0", b"0", b"0", b"0",
            b"1", b"1", b"M\x80", b"0", b"0", b"40", b"0", b"0", b"0", b"1",
        ];
        let mut bytes = Vec::new();
        for line in header_lines {
            push_line(&mut bytes, line);
        }
        push_line(&mut bytes, b"<");
        push_line(&mut bytes, b"PLAYER");
        push_line(&mut bytes, b"<");
        push_line(&mut bytes, b"W,0,0,0,10");
        push_line(&mut bytes, b"<");
        bytes
    }

    fn catalog_for(entries: Vec<(&str, Vec<u8>)>) -> AssetCatalog {
        let names = entries.iter().map(|(name, _)| name.to_string()).collect();
        let mut source = MemoryAssets {
            entries: entries.into_iter().map(|(name, bytes)| (name.to_string(), bytes)).collect(),
        };
        let mut named = NamedAssets::new(names, &mut source);
        AssetCatalog::from_archives(None, Some(&mut named))
    }

    #[test]
    fn catalog_preserves_mission_family_high_bytes() {
        let inf_bytes = b">TEXT\nloading mat\x80riel\n<\n".to_vec();
        let ord_bytes = b"their mat\xe9riel\n>>>>\nobjective\n<<<<\nmap.pcx\ncaption\n".to_vec();
        let ai_bytes = b"part.3do\n<<\nPLOT,0,100\nPLOT,0\nPLOT,0\nMOVEV\n<\n1\n0\n1\n1\n0\n0\n1\n500\n2\nMat\x80riel\n<\n".to_vec();
        let catalog = catalog_for(vec![
            ("HI80.MIS", synthetic_mis()),
            ("HI80.INF", inf_bytes),
            ("OE80.MIS", synthetic_mis()),
            ("OE80.ORD", ord_bytes),
            ("UNIT.AI", ai_bytes),
        ]);

        let inf_mission = catalog.mission("HI80").expect("INF mission cataloged");
        let ord_mission = catalog.mission("OE80").expect("ORD mission cataloged");
        let unit = catalog.unit("UNIT").expect("unit cataloged");
        assert_eq!(inf_mission.music, "M\u{80}");
        assert_eq!(inf_mission.title, "loading mat\u{80}riel");
        assert_eq!(ord_mission.title, "their mat\u{e9}riel");
        assert_eq!(unit.display_name, "Mat\u{80}riel");
        assert!(!inf_mission.music.contains('\u{fffd}'));
        assert!(!inf_mission.title.contains('\u{fffd}'));
        assert!(!ord_mission.title.contains('\u{fffd}'));
        assert!(!unit.display_name.contains('\u{fffd}'));
    }
}
