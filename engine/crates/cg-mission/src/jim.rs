//! `.JIM` preflight overview-map record parser.
//!
//! Oracle anchor: `loadout_screen_run` 004bc380. Records are nine bytes:
//! class byte, little-endian i16 map x/y, then a little-endian u32 ordinal.
//! The first group is terminated by a zero class byte inside a full nine-byte
//! sentinel stride. Objective records follow that stride and run to a single
//! zero class byte; one 16-byte fallback caption slot per first-group record
//! then follows.

use crate::ord::OrdFile;

/// One nine-byte `.JIM` map record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JimRecord {
    /// Oracle class/flags byte. Observed retail classes include 0x01 player,
    /// 0x7f waypoint, and objective classes 0x03/0x05/0x06/0x07/0x08/0x09/
    /// 0x12/0x13/0x14.
    pub class: u8,
    /// X coordinate on the overview map.
    pub x: i16,
    /// Y coordinate on the overview map.
    pub y: i16,
    /// Caption/objective ordinal. First-group retail records use ascending
    /// waypoint ordinals; objective records use indices into the `.ORD`
    /// objective-name list and may repeat.
    pub ordinal: u32,
}

/// Parsed `.JIM` data. The first group contains the player marker followed
/// by waypoint markers; the post-sentinel group contains objective markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JimFile {
    pub waypoint_records: Vec<JimRecord>,
    pub objective_records: Vec<JimRecord>,
    /// Fixed 16-byte fallback caption slots, one per first-group record.
    /// `.ORD` waypoint captions take precedence over these strings.
    pub fallback_captions: Vec<String>,
}

/// Parse error with structural context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JimError(pub String);

impl std::fmt::Display for JimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JIM parse error: {}", self.0)
    }
}
impl std::error::Error for JimError {}

fn parse_record(bytes: &[u8], offset: usize) -> JimRecord {
    JimRecord {
        class: bytes[offset],
        x: i16::from_le_bytes([bytes[offset + 1], bytes[offset + 2]]),
        y: i16::from_le_bytes([bytes[offset + 3], bytes[offset + 4]]),
        ordinal: u32::from_le_bytes([
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
            bytes[offset + 8],
        ]),
    }
}

fn fixed_caption(slot_bytes: &[u8]) -> String {
    let text_end = slot_bytes.iter().position(|byte| *byte == 0).unwrap_or(slot_bytes.len());
    String::from_utf8_lossy(&slot_bytes[..text_end]).to_string()
}

fn parse_record_group(
    bytes: &[u8],
    mut offset: usize,
    group_name: &str,
) -> Result<(Vec<JimRecord>, usize), JimError> {
    let mut records = Vec::new();
    loop {
        if offset >= bytes.len() {
            return Err(JimError(format!("missing {group_name} zero terminator")));
        }
        if bytes[offset] == 0 {
            return Ok((records, offset));
        }
        if offset + 9 > bytes.len() {
            return Err(JimError(format!("truncated {group_name} record")));
        }
        records.push(parse_record(bytes, offset));
        offset += 9;
    }
}

/// Parse a binary `.JIM` stream. The first sentinel occupies a complete
/// nine-byte stride because the oracle loader advances that far before
/// reading objective records. The objective group terminator is one zero
/// byte immediately before the fixed caption-slot area.
pub fn parse_jim(bytes: &[u8]) -> Result<JimFile, JimError> {
    let (waypoint_records, sentinel_offset) = parse_record_group(bytes, 0, "first-group")?;
    if sentinel_offset + 9 > bytes.len() {
        return Err(JimError("truncated first-group sentinel stride".to_string()));
    }

    let objective_start = sentinel_offset + 9;
    let (objective_records, objective_end) =
        parse_record_group(bytes, objective_start, "objective-group")?;
    let captions_start = objective_end + 1;
    let captions_len = waypoint_records.len() * 16;
    if captions_start + captions_len > bytes.len() {
        return Err(JimError("truncated fixed caption slots".to_string()));
    }
    let fallback_captions = (0..waypoint_records.len())
        .map(|slot_index| {
            let start = captions_start + slot_index * 16;
            fixed_caption(&bytes[start..start + 16])
        })
        .collect();

    Ok(JimFile {
        waypoint_records,
        objective_records,
        fallback_captions,
    })
}

impl JimFile {
    /// Caption for a first-group record. `.ORD` text wins when a caption line
    /// exists at the same record ordinal; the fixed `.JIM` string slot is the
    /// legacy fallback.
    pub fn waypoint_caption<'a>(&'a self, ord: &'a OrdFile, record_index: usize) -> Option<&'a str> {
        ord.waypoint_captions
            .get(record_index)
            .map(String::as_str)
            .or_else(|| {
                self.fallback_captions
                    .get(record_index)
                    .map(String::as_str)
            })
    }

    /// Objective caption for a post-sentinel marker. The marker's ordinal is
    /// an index into the `.ORD` objective-name block. Repeated ordinals
    /// intentionally produce repeated captions.
    pub fn objective_caption<'a>(&'a self, ord: &'a OrdFile, record_index: usize) -> Option<&'a str> {
        let record = self.objective_records.get(record_index)?;
        ord.objectives
            .get(record.ordinal as usize)
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ord::parse_ord;

    fn push_record(records: &mut Vec<u8>, class: u8, map_x: i16, map_y: i16, ordinal: u32) {
        records.push(class);
        records.extend_from_slice(&map_x.to_le_bytes());
        records.extend_from_slice(&map_y.to_le_bytes());
        records.extend_from_slice(&ordinal.to_le_bytes());
    }

    fn synthetic_jim() -> Vec<u8> {
        let mut bytes = Vec::new();
        push_record(&mut bytes, 0x01, 100, 200, 0);
        push_record(&mut bytes, 0x7f, 110, 210, 1);
        bytes.extend_from_slice(&[0; 9]);
        push_record(&mut bytes, 0x09, 300, 400, 1);
        push_record(&mut bytes, 0x14, 320, 420, 0);
        bytes.push(0);
        for caption_text in ["Player", "1-Start Point"] {
            let mut slot = [0u8; 16];
            slot[..caption_text.len()].copy_from_slice(caption_text.as_bytes());
            bytes.extend_from_slice(&slot);
        }
        bytes.push(0);
        bytes
    }

    #[test]
    fn parses_two_record_groups_and_fallback_captions() {
        let jim = parse_jim(&synthetic_jim()).expect("synthetic JIM parses");
        assert_eq!(jim.waypoint_records.len(), 2);
        assert_eq!(jim.waypoint_records[0].class, 0x01);
        assert_eq!(jim.waypoint_records[1].x, 110);
        assert_eq!(jim.waypoint_records[1].y, 210);
        assert_eq!(jim.waypoint_records[1].ordinal, 1);
        assert_eq!(jim.objective_records.len(), 2);
        assert_eq!(jim.objective_records[0].ordinal, 1);
        assert_eq!(jim.fallback_captions, ["Player", "1-Start Point"]);
    }

    #[test]
    fn ord_captions_win_over_fixed_slots_and_objectives_use_ordinals() {
        let jim = parse_jim(&synthetic_jim()).expect("synthetic JIM parses");
        let ord = parse_ord(
            "briefing\n>>>>\nObjective Zero\nObjective One\n<<<<\nmap.pcx\nORD Player\nORD Waypoint\n",
        )
        .expect("synthetic ORD parses");
        assert_eq!(jim.waypoint_caption(&ord, 0), Some("ORD Player"));
        assert_eq!(jim.waypoint_caption(&ord, 1), Some("ORD Waypoint"));
        assert_eq!(jim.objective_caption(&ord, 0), Some("Objective One"));
        assert_eq!(jim.objective_caption(&ord, 1), Some("Objective Zero"));
    }

    #[test]
    fn missing_ord_caption_falls_back_to_fixed_slot() {
        let jim = parse_jim(&synthetic_jim()).expect("synthetic JIM parses");
        let ord = parse_ord("briefing\n>>>>\nobjective\n<<<<\nmap.pcx\nOnly First\n")
            .expect("synthetic ORD parses");
        assert_eq!(jim.waypoint_caption(&ord, 0), Some("Only First"));
        assert_eq!(jim.waypoint_caption(&ord, 1), Some("1-Start Point"));
    }

    #[test]
    fn malformed_groups_are_errors() {
        assert!(parse_jim(&[]).is_err());
        assert!(parse_jim(&[1, 0, 0]).is_err());
        let mut no_captions = Vec::new();
        push_record(&mut no_captions, 1, 0, 0, 0);
        no_captions.extend_from_slice(&[0; 9]);
        no_captions.push(0);
        assert!(parse_jim(&no_captions).is_err());
    }
}
