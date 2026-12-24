//! Lossless writers for the mission bundle files and export packaging.
//!
//! `.POS` serialization delegates to the canonical
//! `cg_mission::serialize_pos`; `.MIS`, `.INF`, `.JIM`, and `.ORD` writers
//! live here because `cg-mission` ships parsers only. The `String` writers
//! produce the logical text model; file output uses the `*_bytes` writers so
//! scalars `U+0000..=U+00FF` become single oracle bytes rather than UTF-8.
//! Every writer emits the canonical section ordering the oracle parser expects:
//!
//! ```text
//! .MIS: header(34 lines) < AI stems < wind rows < player waypoints
//!       < NPC route groups (B..P, positional, unnamed) < trigger lines
//! .INF: >TEXT loading block, then >RMnn records, each closed by <
//! .ORD: briefing \n >>>> objectives <<<< map image, waypoint captions
//! .JIM: first-group records, 9-byte zero sentinel, objective records,
//!       1 zero byte, 16-byte caption slots per first-group record
//! ```

use crate::document::MissionDocument;
use crate::{pff_write, zip};

#[derive(Debug)]
pub enum SerializeError {
    InvalidStem(String),
    MissingField(String),
    NonOracleText { field: String, character: char },
    ResourceLimit(String),
    Io(std::io::Error),
}

impl std::fmt::Display for SerializeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SerializeError::InvalidStem(stem) => write!(f, "invalid mission stem {stem:?}"),
            SerializeError::MissingField(field) => write!(f, "missing required field: {field}"),
            SerializeError::NonOracleText { field, character } => {
                write!(f, "{field} cannot encode character U+{:04X} as oracle byte text", *character as u32)
            }
            SerializeError::ResourceLimit(field) => write!(f, "mission exceeds resource limit: {field}"),
            SerializeError::Io(err) => write!(f, "io error: {err}"),
        }
    }
}

impl std::error::Error for SerializeError {}

impl From<std::io::Error> for SerializeError {
    fn from(err: std::io::Error) -> Self {
        SerializeError::Io(err)
    }
}

/// Validate a mission stem: 4–8 ASCII alphanumeric characters.
pub fn check_stem(stem: &str) -> Result<String, SerializeError> {
    let valid = (4..=8).contains(&stem.len())
        && stem.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(stem.to_ascii_uppercase())
    } else {
        Err(SerializeError::InvalidStem(stem.to_string()))
    }
}

/// Resource ceilings for editable mission documents. They are deliberately
/// far above retail mission sizes; their purpose is to stop tiny JSON or
/// repeated authenticated edits from expanding into unbounded memory/disk
/// output, especially `.POS` gate separators encoded as compact integers.
pub const MAX_MISSION_PLACEMENTS: usize = 4096;
pub const MAX_POS_GATE_TIER: u32 = 64;
pub const MAX_POS_TRAILING_SEPARATORS: u32 = 64;
pub const MAX_AI_TYPES: usize = 256;
pub const MAX_PLAYER_WAYPOINTS: usize = 1024;
pub const MAX_NPC_ROUTE_POINTS_TOTAL: usize = 4096;
pub const MAX_WIND_SEGMENTS: usize = 1024;
pub const MAX_TRIGGER_LINES_TOTAL: usize = 8192;
pub const MAX_JIM_RECORDS_TOTAL: usize = 4096;
pub const MAX_TEXT_PAYLOAD_BYTES: usize = 1024 * 1024;

fn check_count(field: &str, count: usize, max: usize) -> Result<(), SerializeError> {
    if count > max {
        return Err(SerializeError::ResourceLimit(format!("{field} count {count} exceeds {max}")));
    }
    Ok(())
}

/// Validate document resource bounds before serialization or persistence.
/// This is not semantic mission validation; it only rejects shapes whose
/// serialized output or in-memory expansion is unreasonable for the server.
pub fn validate_document_bounds(doc: &MissionDocument) -> Result<(), SerializeError> {
    check_count("placements", doc.placements.len(), MAX_MISSION_PLACEMENTS)?;
    check_count("ai_types", doc.ai_types.len(), MAX_AI_TYPES)?;
    check_count("player_waypoints", doc.player_waypoints.len(), MAX_PLAYER_WAYPOINTS)?;
    check_count("wind_segments", doc.wind_segments.len(), MAX_WIND_SEGMENTS)?;
    check_count(
        "jim_records",
        doc.overview.jim_waypoint_records.len() + doc.overview.jim_objective_records.len(),
        MAX_JIM_RECORDS_TOTAL,
    )?;
    check_count(
        "npc_route_points",
        doc.npc_routes.iter().map(|route| route.points.len()).sum(),
        MAX_NPC_ROUTE_POINTS_TOTAL,
    )?;
    check_count(
        "trigger_lines",
        doc.trigger_sections.iter().map(Vec::len).sum(),
        MAX_TRIGGER_LINES_TOTAL,
    )?;
    for placement in &doc.placements {
        if placement.tier > MAX_POS_GATE_TIER {
            return Err(SerializeError::ResourceLimit(format!(
                "placement tier {} exceeds {MAX_POS_GATE_TIER}",
                placement.tier
            )));
        }
    }
    if doc.trailing_separators > MAX_POS_TRAILING_SEPARATORS {
        return Err(SerializeError::ResourceLimit(format!(
            "trailing separators {} exceed {MAX_POS_TRAILING_SEPARATORS}",
            doc.trailing_separators
        )));
    }
    let text_bytes = doc
        .briefing
        .loading_text
        .iter()
        .map(String::len)
        .sum::<usize>()
        + doc.briefing.rm_text.values().map(String::len).sum::<usize>()
        + doc.overview.ord_briefing.len()
        + doc.overview.objectives.iter().map(String::len).sum::<usize>()
        + doc.overview.waypoint_captions.iter().map(String::len).sum::<usize>();
    if text_bytes > MAX_TEXT_PAYLOAD_BYTES {
        return Err(SerializeError::ResourceLimit(format!(
            "text payload {text_bytes} bytes exceeds {MAX_TEXT_PAYLOAD_BYTES}"
        )));
    }
    Ok(())
}

/// Encode oracle plaintext back to bytes. This is the exact inverse of
/// `cg_mission::decode_oracle_text_bytes`: scalars `U+0000..=U+00FF` become
/// one byte each. Scalars outside that range cannot exist in the byte-oriented
/// mission formats and are an export error rather than UTF-8 text.
pub fn encode_oracle_text_bytes(text: &str, field: &str) -> Result<Vec<u8>, SerializeError> {
    text.chars()
        .map(|character| {
            let scalar = character as u32;
            if scalar <= 0xff {
                Ok(scalar as u8)
            } else {
                Err(SerializeError::NonOracleText {
                    field: field.to_string(),
                    character,
                })
            }
        })
        .collect()
}

/// Serialize the `.MIS` text stream: the 34 header lines followed by the
/// AI-list, wind, player-waypoint, NPC-route-group, and trigger sections in
/// canonical order, each opened by a `<` delimiter line.
pub fn serialize_mis(doc: &MissionDocument) -> String {
    let header = &doc.header;
    let mut out = String::with_capacity(4096);
    let mut push_line = |text: String| {
        out.push_str(&text);
        out.push('\n');
    };
    // String header lanes are order-significant and the oracle parser skips
    // empty lines, so a hand-built document must emit the `-` placeholder
    // the retail files use rather than a blank line. (Parsed documents can
    // never carry "" here — the parser skips those lines entirely.)
    let nonempty = |text: &String| if text.trim().is_empty() { "-".to_string() } else { text.clone() };
    for header_line in [
        &header.terrain_camo,
        &header.color_map,
        &header.elevation_map,
        &header.character_map,
        &header.char_displacement,
        &header.char_shader,
        &header.char_color,
        &header.cloud_layer,
        &header.sky_gradient,
        &header.sun_object,
        &header.star_field,
    ] {
        push_line(nonempty(header_line));
    }
    push_line(header.sun_slope.to_string());
    push_line(header.lowest_elevation.to_string());
    push_line(header.cloud_layer_feet.to_string());
    push_line(header.terrain_scale_bits.to_string());
    push_line(format!("{},{}", header.gamma, header.saturation));
    push_line(format!("{},{},{}", header.rgb[0], header.rgb[1], header.rgb[2]));
    push_line(header.cannon_rounds.to_string());
    push_line(header.rockets.to_string());
    push_line(header.stingers.to_string());
    push_line(header.hellfire.to_string());
    push_line(header.artillery.to_string());
    push_line(header.wingmen.to_string());
    push_line(header.sidewinders.to_string());
    push_line(header.line_of_sight.to_string());
    push_line((header.show_efams as i32).to_string());
    push_line(nonempty(&header.music));
    push_line(header.mission_type.to_string());
    push_line(header.copilot.to_string());
    push_line(header.ideal_altitude.to_string());
    push_line(header.magic_pal.to_string());
    push_line(header.obj_weight.to_string());
    push_line(header.snowfall.to_string());
    push_line(header.fixed_loadout_suppression.to_string());

    push_line("<".into());
    for type_name in &doc.ai_types {
        push_line(type_name.clone());
    }

    push_line("<".into());
    for segment in &doc.wind_segments {
        push_line(format!("W,{},{},{},{}", segment.start, segment.stop, segment.heading, segment.speed));
    }

    // The player-waypoint section must exist whenever NPC route sections
    // follow: the canonical parser only begins assigning B..P group letters
    // after it has seen a named-waypoint section. Retail missions always
    // carry player waypoints, so the empty-edge case degenerates to
    // emitting the section with no lines — harmless and unambiguous.
    push_line("<".into());
    for waypoint in &doc.player_waypoints {
        push_line(format!("{}, {}, {}", waypoint.name, waypoint.x, waypoint.y));
    }

    // NPC route groups in stored order — the B..P letters are positional
    // in the file, so every group (including empties) gets its own section.
    for group in &doc.npc_routes {
        push_line("<".into());
        for (x, y) in &group.points {
            push_line(format!("{}, {}", x, y));
        }
    }

    for section in &doc.trigger_sections {
        push_line("<".into());
        for line_text in section {
            push_line(line_text.clone());
        }
    }
    out
}

/// Serialize the `.MIS` byte stream using the one-byte-per-scalar oracle
/// text encoding rather than UTF-8.
pub fn serialize_mis_bytes(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    encode_oracle_text_bytes(&serialize_mis(doc), ".MIS")
}

/// Serialize the `.POS` binary stream (delegates to the canonical
/// `cg_mission` serializer so record bytes are oracle-exact).
pub fn serialize_pos(doc: &MissionDocument) -> Vec<u8> {
    cg_mission::serialize_pos(&doc.pos_items())
}

/// Serialize the `.INF` resource text: the `>TEXT` loading block first
/// (when present), then `>RMnn` records in ascending order, each terminated
/// by a `<` line.
pub fn serialize_inf(doc: &MissionDocument) -> String {
    let mut out = String::new();
    if !doc.briefing.loading_text.is_empty() {
        out.push_str(">TEXT\n");
        for line in &doc.briefing.loading_text {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("<\n");
    }
    for (id, text) in &doc.briefing.rm_text {
        out.push_str(&format!(">RM{id:02}\n"));
        out.push_str(text);
        out.push_str("\n<\n");
    }
    out
}

/// Serialize the `.INF` byte stream using the one-byte-per-scalar oracle
/// text encoding rather than UTF-8.
pub fn serialize_inf_bytes(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    encode_oracle_text_bytes(&serialize_inf(doc), ".INF")
}

/// Serialize the `.ORD` preflight text: briefing, `>>>>`, objective names,
/// `<<<<`, map image filename, then waypoint captions.
pub fn serialize_ord(doc: &MissionDocument) -> Result<String, SerializeError> {
    let overview = &doc.overview;
    if overview.map_image.trim().is_empty() && !overview.objectives.is_empty() {
        return Err(SerializeError::MissingField("overview.map_image".into()));
    }
    let mut out = String::new();
    out.push_str(&overview.ord_briefing);
    // The `>>>>` delimiter always starts on its own line. A briefing that
    // ends with `\n` already encoded a blank separator line in the
    // original — emitting one more newline preserves it through re-parse.
    out.push('\n');
    out.push_str(">>>>\n");
    for objective in &overview.objectives {
        out.push_str(objective);
        out.push('\n');
    }
    out.push_str("<<<<\n");
    out.push_str(&overview.map_image);
    out.push('\n');
    for caption in &overview.waypoint_captions {
        out.push_str(caption);
        out.push('\n');
    }
    Ok(out)
}

/// Serialize the `.ORD` byte stream using the one-byte-per-scalar oracle
/// text encoding rather than UTF-8.
pub fn serialize_ord_bytes(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    encode_oracle_text_bytes(&serialize_ord(doc)?, ".ORD")
}

/// Serialize the binary `.JIM` overview file: first-group records, a
/// nine-byte zero sentinel stride, objective records, a single zero
/// terminator byte, then one 16-byte caption slot per first-group record.
pub fn serialize_jim(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    let overview = &doc.overview;
    let mut out = Vec::with_capacity(18 + overview.jim_waypoint_records.len() * 25);
    fn push_record(out: &mut Vec<u8>, record: &crate::document::JimRecordDoc) {
        out.push(record.class);
        out.extend_from_slice(&record.x.to_le_bytes());
        out.extend_from_slice(&record.y.to_le_bytes());
        out.extend_from_slice(&record.ordinal.to_le_bytes());
    }
    for record in &overview.jim_waypoint_records {
        push_record(&mut out, record);
    }
    out.extend_from_slice(&[0u8; 9]);
    for record in &overview.jim_objective_records {
        push_record(&mut out, record);
    }
    out.push(0);
    for caption_index in 0..overview.jim_waypoint_records.len() {
        let caption = overview.jim_fallback_captions.get(caption_index).map(String::as_str).unwrap_or("");
        let mut slot = [0u8; 16];
        let caption_bytes = encode_oracle_text_bytes(
            caption,
            &format!("overview.jim_fallback_captions[{caption_index}]"),
        )?;
        let copy_len = caption_bytes.len().min(15);
        slot[..copy_len].copy_from_slice(&caption_bytes[..copy_len]);
        out.extend_from_slice(&slot);
    }
    out.push(0);
    Ok(out)
}

/// The complete set of serialized bundle files for a mission.
#[derive(Debug, Clone)]
pub struct MissionBundle {
    /// (filename, bytes) pairs in canonical order:
    /// `.MIS`, `.POS`, `.INF`, `.JIM`, `.ORD`.
    pub files: Vec<(String, Vec<u8>)>,
}

/// Serialize every present member of the mission bundle. `.INF`, `.JIM`,
/// and `.ORD` are optional in the oracle load path and are only emitted
/// when the document carries content for them.
pub fn bundle_files(doc: &MissionDocument) -> Result<MissionBundle, SerializeError> {
    validate_document_bounds(doc)?;
    let stem = check_stem(&doc.stem)?;
    let mut files = vec![
        (format!("{stem}.MIS"), serialize_mis_bytes(doc)?),
        (format!("{stem}.POS"), serialize_pos(doc)),
    ];
    if !doc.briefing.loading_text.is_empty() || !doc.briefing.rm_text.is_empty() {
        files.push((format!("{stem}.INF"), serialize_inf_bytes(doc)?));
    }
    if !doc.overview.jim_waypoint_records.is_empty()
        || !doc.overview.jim_objective_records.is_empty()
    {
        files.push((format!("{stem}.JIM"), serialize_jim(doc)?));
    }
    if !doc.overview.ord_briefing.is_empty()
        || !doc.overview.objectives.is_empty()
        || !doc.overview.map_image.is_empty()
    {
        files.push((format!("{stem}.ORD"), serialize_ord_bytes(doc)?));
    }
    Ok(MissionBundle { files })
}

/// Write the loose mission directory `<dir>/<stem>.{MIS,POS,INF,JIM,ORD}`.
pub fn export_dir(
    doc: &MissionDocument,
    dir: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>, SerializeError> {
    let bundle = bundle_files(doc)?;
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for (name, bytes) in &bundle.files {
        let path = dir.join(name);
        std::fs::write(&path, bytes)?;
        written.push(path);
    }
    Ok(written)
}

/// Export the bundle as a stored `.zip` with a small JSON manifest.
pub fn export_zip(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    export_zip_with_extra(doc, &[])
}

/// `export_zip` plus caller-supplied extra files (e.g. an injected
/// `<STEM>_PAL.PCX` palette carrier for custom mission stems).
pub fn export_zip_with_extra(
    doc: &MissionDocument,
    extra_files: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, SerializeError> {
    let mut bundle = bundle_files(doc)?;
    for (name, bytes) in extra_files {
        bundle.files.push((name.clone(), bytes.clone()));
    }
    let manifest = serde_json::json!({
        "format": "comanche-gold-mission-bundle",
        "stem": check_stem(&doc.stem)?,
        "title": doc.title,
        "files": bundle.files.iter().map(|(name, bytes)| {
            serde_json::json!({"name": name, "size": bytes.len()})
        }).collect::<Vec<_>>(),
    });
    bundle
        .files
        .push(("manifest.json".into(), serde_json::to_vec_pretty(&manifest).unwrap_or_default()));
    Ok(zip::store_zip(&bundle.files))
}

/// Export the bundle packed into a `PFF2` archive matching the
/// `cg-asset::pff` header/entry layout.
pub fn export_pff(doc: &MissionDocument) -> Result<Vec<u8>, SerializeError> {
    let bundle = bundle_files(doc)?;
    let entries: Vec<(&str, &[u8])> = bundle
        .files
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    pff_write::build_pff(&entries)
        .map_err(|err| SerializeError::MissingField(format!("pff pack: {err}")))
}
