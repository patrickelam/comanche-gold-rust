//! Binary mission object-placement stream (`.POS`).
//!
//! Oracle anchors: mission placement loader `00437b19` and object-section
//! writer `00437a18`. The stream has no header or count. Normal placements
//! are fixed 28-byte records; four `0xff` bytes are separator sentinels.
//! Coordinates and angles are already in internal fixed-point units.

/// Byte length of one serialized placement record.
pub const POS_RECORD_LEN: usize = 28;
/// Byte length of one player-count separator sentinel.
pub const POS_SEPARATOR_LEN: usize = 4;
/// Separator sentinel dword, stored little-endian as four `0xff` bytes.
pub const POS_SEPARATOR_DWORD: u32 = u32::MAX;

const POS_UNIT_MASK: u8 = (1 << 6) - 1;
const POS_TEAM_MASK: u8 = !POS_UNIT_MASK;

/// One fixed-size `.POS` placement record. `field2` is the oracle route
/// waypoint byte (`DAT_0046bd80`); `field3` is the mutable object
/// control/state byte (`DAT_0046c580`). They retain their byte-number names
/// because reports and historical diagnostics expose them as raw byte lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PosPlacement {
    pub type_index: u8,
    pub raw_byte1: u8,
    pub field2: u8,
    pub field3: u8,
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    /// Oracle array assignment verified in the POS loader (00437b19) and
    /// common object init (0043711d): record +0x10 lands in scratch
    /// DAT_0042e1c0 which the init stores into the yaw array DAT_0047ed80,
    /// +0x14 through DAT_0042e1c4 into the pitch array DAT_00480d80, and
    /// +0x18 through DAT_0042e1c8 into the roll array DAT_00482d80.
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
}

impl PosPlacement {
    /// Mission-unit group in the low six bits of packed byte 1.
    pub fn unit(self) -> u8 {
        self.raw_byte1 & POS_UNIT_MASK
    }

    /// Flag override bits in the high two bits of packed byte 1.
    pub fn team_bits(self) -> u8 {
        self.raw_byte1 & POS_TEAM_MASK
    }

    /// Initial/current route waypoint byte written to `DAT_0046bd80`.
    pub fn route_waypoint(self) -> u8 {
        self.field2
    }

    /// Initial/current object control/state byte written to `DAT_0046c580`.
    pub fn control_state(self) -> u8 {
        self.field3
    }

    /// Serialize this placement as its exact 28-byte little-endian record.
    pub fn to_bytes(self) -> [u8; POS_RECORD_LEN] {
        let mut bytes = [0u8; POS_RECORD_LEN];
        bytes[0] = self.type_index;
        bytes[1] = self.raw_byte1;
        bytes[2] = self.field2;
        bytes[3] = self.field3;
        bytes[4..8].copy_from_slice(&self.x.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.z.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.alt.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.yaw.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.pitch.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.roll.to_le_bytes());
        bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosItem {
    Placement(PosPlacement),
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PosError {
    TruncatedRecord { offset: usize, remaining: usize },
}

impl std::fmt::Display for PosError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PosError::TruncatedRecord { offset, remaining } => write!(
                f,
                "truncated POS record at offset {offset}: {remaining} byte(s) remain"
            ),
        }
    }
}

impl std::error::Error for PosError {}

/// A decoded POS stream item tagged with the byte offset where its encoding
/// starts. Placement offsets are 28-byte record starts; separator offsets are
/// sentinel starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PosLocatedItem {
    pub offset: usize,
    pub item: PosItem,
}

/// Loss-tolerant POS parse report. Unlike [`parse`], a truncated final record
/// does not discard the successfully decoded prefix. `parsed_end` is the first
/// byte not consumed by a complete item: the input length for a clean parse,
/// or the truncated record offset when `error` is present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosParseReport {
    pub items: Vec<PosLocatedItem>,
    pub error: Option<PosError>,
    pub parsed_end: usize,
}

/// Runtime object state needed by the oracle object-section writer. Position
/// fields use the host's widened object lanes and are truncated to their low
/// dword on serialization, matching the oracle parallel arrays. `unit` is the
/// oracle unit-byte lane (`DAT_0046b580`), not packed byte 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PosObjectState {
    pub type_index: u32,
    pub flags: u32,
    pub unit: u8,
    pub route_waypoint: u8,
    pub control_state: u8,
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
}

/// Oracle POS separator threshold selection at `00437b19`. `active_players`
/// is `DAT_0040eb48`; `mission_file_mode` is the host's best representation
/// of the oracle `DAT_0040cae4 != -1` mission-load branch. In that branch a
/// count below two is raised to the ten-slot solo/default tier count.
pub fn separator_threshold(active_players: u32, mission_file_mode: bool) -> u32 {
    if mission_file_mode && active_players < 2 {
        10
    } else {
        active_players
    }
}

/// Length of the item prefix the oracle placement loop reaches before its
/// terminating separator test. The separator counter increments before the
/// comparison, so when the count reaches `threshold` the separator itself
/// and every later byte are outside the loaded prefix.
pub fn gated_len(items: &[PosItem], threshold: u32) -> usize {
    let mut separators = 0u32;
    for (index, item) in items.iter().enumerate() {
        if matches!(item, PosItem::Separator) {
            separators += 1;
            if threshold <= separators {
                return index;
            }
        }
    }
    items.len()
}

/// The prefix of parsed POS items instantiated by the oracle loader for a
/// separator threshold selected with [`separator_threshold`].
pub fn gated_items(items: &[PosItem], threshold: u32) -> &[PosItem] {
    &items[..gated_len(items, threshold)]
}

fn u32_from_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn parse_record(data: &[u8], offset: usize) -> PosPlacement {
    PosPlacement {
        type_index: data[offset],
        raw_byte1: data[offset + 1],
        field2: data[offset + 2],
        field3: data[offset + 3],
        x: u32_from_le(data, offset + 4) as i32,
        z: u32_from_le(data, offset + 8) as i32,
        alt: u32_from_le(data, offset + 12) as i32,
        yaw: u32_from_le(data, offset + 16),
        pitch: u32_from_le(data, offset + 20),
        roll: u32_from_le(data, offset + 24),
    }
}

/// Parse a complete POS byte stream. Any trailing bytes that cannot form a
/// full separator or placement record are a structural error.
pub fn parse(data: &[u8]) -> Result<Vec<PosItem>, PosError> {
    let report = parse_report(data);
    if let Some(error) = report.error {
        return Err(error);
    }
    Ok(report
        .items
        .into_iter()
        .map(|located_item| located_item.item)
        .collect())
}

/// Decode a POS byte stream into offset-tagged items while preserving the
/// successfully parsed prefix when the final record is truncated.
pub fn parse_report(data: &[u8]) -> PosParseReport {
    let mut items = Vec::new();
    let mut offset = 0;
    let mut error = None;
    while offset < data.len() {
        let remaining = data.len() - offset;
        if remaining >= POS_SEPARATOR_LEN && u32_from_le(data, offset) == POS_SEPARATOR_DWORD {
            items.push(PosLocatedItem {
                offset,
                item: PosItem::Separator,
            });
            offset += POS_SEPARATOR_LEN;
            continue;
        }
        if remaining < POS_RECORD_LEN {
            error = Some(PosError::TruncatedRecord { offset, remaining });
            break;
        }
        items.push(PosLocatedItem {
            offset,
            item: PosItem::Placement(parse_record(data, offset)),
        });
        offset += POS_RECORD_LEN;
    }
    PosParseReport {
        items,
        error,
        parsed_end: offset,
    }
}

/// Loader-shaped POS parse: separators increment the tier count before the
/// threshold comparison, and reaching `threshold` terminates the entire byte
/// load immediately. Bytes after that separator are never inspected, so even
/// a truncated or malformed later record cannot affect the mission load.
/// Nonterminating separators remain in the item stream for diagnostic parity
/// with [`parse`]; the terminating separator itself is not retained.
pub fn parse_gated(data: &[u8], threshold: u32) -> Result<Vec<PosItem>, PosError> {
    let mut items = Vec::new();
    let mut offset = 0;
    let mut separators = 0u32;
    while offset < data.len() {
        let remaining = data.len() - offset;
        if remaining >= POS_SEPARATOR_LEN && u32_from_le(data, offset) == POS_SEPARATOR_DWORD {
            separators += 1;
            if threshold <= separators {
                break;
            }
            items.push(PosItem::Separator);
            offset += POS_SEPARATOR_LEN;
            continue;
        }
        if remaining < POS_RECORD_LEN {
            return Err(PosError::TruncatedRecord { offset, remaining });
        }
        items.push(PosItem::Placement(parse_record(data, offset)));
        offset += POS_RECORD_LEN;
    }
    Ok(items)
}

/// Serialize parsed POS items in stream form. Separators are encoded as the
/// four-byte sentinel; placements are exact fixed 28-byte records.
pub fn serialize(items: &[PosItem]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(items.len() * POS_RECORD_LEN);
    for item in items {
        match item {
            PosItem::Placement(placement) => bytes.extend_from_slice(&placement.to_bytes()),
            PosItem::Separator => bytes.extend_from_slice(&POS_SEPARATOR_DWORD.to_le_bytes()),
        }
    }
    bytes
}

/// Serialize placement records without separators. This is the shape emitted
/// by the oracle object-section writer: a concatenation of active qualifying
/// object records in object-table order.
pub fn serialize_placements(placements: &[PosPlacement]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(placements.len() * POS_RECORD_LEN);
    for placement in placements {
        bytes.extend_from_slice(&placement.to_bytes());
    }
    bytes
}

/// Type-index predicate in writer `00437a18`: index zero is never written;
/// among the low indices only index ten is written; indices sixteen and
/// above are written. The predicate intentionally preserves those otherwise
/// opaque oracle boundaries rather than inventing a semantic class name.
pub fn savegame_type_index_qualifies(type_index: u32) -> bool {
    type_index != 0 && (type_index == 10 || type_index >= 16)
}

/// Construct the writer's output record for one object when it qualifies.
/// Writer `00437a18` tests the low object-flags byte for activity, filters
/// the current type index, reconstructs byte 1 as
/// `(obj_flags & 0xc0) | obj_unit_byte`, and copies the mutable route/control
/// bytes back verbatim.
pub fn savegame_placement(state: &PosObjectState) -> Option<PosPlacement> {
    if state.flags & (u8::MAX as u32) == 0 || !savegame_type_index_qualifies(state.type_index) {
        return None;
    }
    Some(PosPlacement {
        type_index: state.type_index as u8,
        raw_byte1: ((state.flags as u8) & POS_TEAM_MASK) | state.unit,
        field2: state.route_waypoint,
        field3: state.control_state,
        x: state.x as i32,
        z: state.z as i32,
        alt: state.alt as i32,
        yaw: state.yaw,
        pitch: state.pitch,
        roll: state.roll,
    })
}

/// Serialize the oracle object-section writer's record sequence. The input
/// order is significant and must be the fixed object-table scan order; this
/// function only applies the oracle activity/type qualification and byte
/// reconstruction.
pub fn serialize_savegame_objects(states: &[PosObjectState]) -> Vec<u8> {
    let placements: Vec<PosPlacement> = states.iter().filter_map(savegame_placement).collect();
    serialize_placements(&placements)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement(type_index: u8) -> PosPlacement {
        PosPlacement {
            type_index,
            raw_byte1: 0,
            field2: 0,
            field3: 0,
            x: 0,
            z: 0,
            alt: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
        }
    }

    #[test]
    fn parses_record_and_short_separator() {
        let mut data = vec![0xff; 4];
        data.extend_from_slice(&[
            16, 0xc7, 2, 3, 0, 0, 8, 0, 0, 0, 0x10, 0, 0, 0, 0x20, 0, 0, 0, 0, 0x40, 1, 0, 0, 0, 2,
            0, 0, 0,
        ]);
        let items = parse(&data).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], PosItem::Separator);
        let PosItem::Placement(decoded) = items[1] else {
            panic!("expected placement")
        };
        assert_eq!(decoded.type_index, 16);
        assert_eq!(decoded.unit(), 7);
        assert_eq!(decoded.team_bits(), 0xc0);
        assert_eq!(decoded.route_waypoint(), 2);
        assert_eq!(decoded.control_state(), 3);
        assert_eq!(decoded.x, 0x00080000);
        assert_eq!(decoded.z, 0x00100000);
        assert_eq!(decoded.alt, 0x00200000);
        assert_eq!(decoded.yaw, 0x40000000);
        assert_eq!(decoded.pitch, 1);
        assert_eq!(decoded.roll, 2);
    }

    #[test]
    fn placement_serializes_exact_oracle_byte_layout() {
        let placement = PosPlacement {
            type_index: 0x12,
            raw_byte1: 0xc7,
            field2: 0x34,
            field3: 0xab,
            x: -2,
            z: 0x0010_0000,
            alt: -0x1200,
            yaw: 0x4000_0001,
            pitch: 0xf000_0002,
            roll: 3,
        };
        let bytes = placement.to_bytes();
        assert_eq!(bytes.len(), POS_RECORD_LEN);
        assert_eq!(&bytes[0..4], &[0x12, 0xc7, 0x34, 0xab]);
        assert_eq!(&bytes[4..8], &(-2i32).to_le_bytes());
        assert_eq!(&bytes[8..12], &0x0010_0000i32.to_le_bytes());
        assert_eq!(&bytes[12..16], &(-0x1200i32).to_le_bytes());
        assert_eq!(&bytes[16..20], &0x4000_0001u32.to_le_bytes());
        assert_eq!(&bytes[20..24], &0xf000_0002u32.to_le_bytes());
        assert_eq!(&bytes[24..28], &3u32.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap(), vec![PosItem::Placement(placement)]);
    }

    #[test]
    fn clean_stream_round_trips_byte_exactly() {
        let first_record = PosPlacement {
            type_index: 16,
            raw_byte1: 0xc7,
            field2: 2,
            field3: 3,
            x: -100,
            z: 200,
            alt: 300,
            yaw: 0x4000_0000,
            pitch: 0xffff_0000,
            roll: 7,
        };
        let second_record = PosPlacement {
            type_index: 31,
            raw_byte1: 0x42,
            field2: 9,
            field3: 0x80,
            x: 0x0102_0304,
            z: -0x0102_0304,
            alt: 0,
            yaw: 1,
            pitch: 2,
            roll: 3,
        };
        let items = vec![
            PosItem::Placement(first_record),
            PosItem::Separator,
            PosItem::Placement(second_record),
        ];
        let bytes = serialize(&items);
        assert_eq!(
            bytes.len(),
            POS_RECORD_LEN + POS_SEPARATOR_LEN + POS_RECORD_LEN
        );
        assert_eq!(parse(&bytes).unwrap(), items);
        assert_eq!(serialize(&parse(&bytes).unwrap()), bytes);
    }

    #[test]
    fn rejects_truncated_record() {
        let parse_error = parse(&[1, 2, 3]).unwrap_err();
        assert_eq!(
            parse_error,
            PosError::TruncatedRecord {
                offset: 0,
                remaining: 3
            }
        );
    }

    #[test]
    fn parse_report_records_offsets_and_clean_end() {
        let mut data = vec![0xff; 4];
        data.extend_from_slice(&[9, 0, 0, 0]);
        data.extend_from_slice(&[0u8; 24]);
        data.extend_from_slice(&[0xff; 4]);

        let report = parse_report(&data);
        assert_eq!(report.error, None);
        assert_eq!(report.parsed_end, data.len());
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.items[0].offset, 0);
        assert_eq!(report.items[0].item, PosItem::Separator);
        assert_eq!(report.items[1].offset, 4);
        assert!(matches!(report.items[1].item, PosItem::Placement(_)));
        assert_eq!(report.items[2].offset, 32);
        assert_eq!(report.items[2].item, PosItem::Separator);
    }

    #[test]
    fn parse_report_preserves_prefix_before_truncated_record() {
        let mut data = vec![0xff; 4];
        data.extend_from_slice(&[7, 0, 0, 0]);
        data.extend_from_slice(&[0u8; 24]);
        data.extend_from_slice(&[1, 2, 3]);

        let report = parse_report(&data);
        assert_eq!(
            report.error,
            Some(PosError::TruncatedRecord {
                offset: 32,
                remaining: 3
            })
        );
        assert_eq!(report.parsed_end, 32);
        assert_eq!(report.items.len(), 2);
        assert_eq!(report.items[0].item, PosItem::Separator);
        assert!(matches!(
            report.items[1].item,
            PosItem::Placement(placement) if placement.type_index == 7
        ));
        assert!(matches!(
            parse(&data),
            Err(PosError::TruncatedRecord {
                offset: 32,
                remaining: 3
            })
        ));
    }

    #[test]
    fn separator_threshold_preserves_oracle_solo_and_multiplayer_shape() {
        assert_eq!(separator_threshold(1, true), 10);
        assert_eq!(separator_threshold(0, true), 10);
        assert_eq!(separator_threshold(2, true), 2);
        assert_eq!(separator_threshold(8, true), 8);
        assert_eq!(separator_threshold(1, false), 1);
    }

    #[test]
    fn separator_gate_terminates_entire_load_at_threshold() {
        let items = vec![
            PosItem::Placement(placement(1)),
            PosItem::Separator,
            PosItem::Placement(placement(2)),
            PosItem::Separator,
            PosItem::Placement(placement(3)),
        ];
        assert_eq!(gated_items(&items, 1), &items[..1]);
        assert_eq!(gated_items(&items, 2), &items[..3]);
        assert_eq!(gated_items(&items, 3), &items[..]);
        assert_eq!(gated_items(&items, 10), &items[..]);
    }

    #[test]
    fn gated_parse_never_inspects_bytes_after_terminating_separator() {
        let mut data = vec![7, 0, 0, 0];
        data.extend_from_slice(&[0u8; 24]);
        data.extend_from_slice(&[0xff; 4]);
        data.extend_from_slice(&[1, 2, 3]);

        let ungated = parse(&data);
        assert!(matches!(ungated, Err(PosError::TruncatedRecord { .. })));
        let gated = parse_gated(&data, 1).unwrap();
        assert_eq!(gated.len(), 1);
        assert!(matches!(gated[0], PosItem::Placement(ref placement) if placement.type_index == 7));
    }

    #[test]
    fn writer_type_filter_uses_oracle_boundary_shape() {
        for type_index in [0, 1, 2, 9, 11, 15] {
            assert!(!savegame_type_index_qualifies(type_index), "{type_index}");
        }
        for type_index in [10, 16, 17, 255] {
            assert!(savegame_type_index_qualifies(type_index), "{type_index}");
        }
    }

    #[test]
    fn savegame_writer_reconstructs_packed_byte_and_copies_mutable_state() {
        let state = PosObjectState {
            type_index: 16,
            flags: 0x143,
            unit: 7,
            route_waypoint: 0x34,
            control_state: 0xab,
            x: -5,
            z: 0x0010_0000,
            alt: 1234,
            yaw: 0x4000_0000,
            pitch: 0xffff_0000,
            roll: 9,
        };
        let placement = savegame_placement(&state).expect("qualifying active object");
        assert_eq!(placement.type_index, 16);
        assert_eq!(placement.raw_byte1, 0x47);
        assert_eq!(placement.field2, 0x34);
        assert_eq!(placement.field3, 0xab);
        assert_eq!(placement.x, -5);
        assert_eq!(placement.z, 0x0010_0000);
        assert_eq!(placement.alt, 1234);
        assert_eq!(placement.yaw, 0x4000_0000);
        assert_eq!(placement.pitch, 0xffff_0000);
        assert_eq!(placement.roll, 9);
    }

    #[test]
    fn savegame_writer_omits_inactive_and_unqualified_objects() {
        let make = |type_index, flags| PosObjectState {
            type_index,
            flags,
            unit: 1,
            route_waypoint: 2,
            control_state: 3,
            x: type_index as i64 * 10,
            z: 20,
            alt: 30,
            yaw: 40,
            pitch: 50,
            roll: 60,
        };
        let states = vec![
            make(0, 1),
            make(1, 1),
            make(10, 1),
            make(15, 1),
            make(16, 0x100), // high host bits do not make the low flags byte active
            make(16, 1),
        ];
        let bytes = serialize_savegame_objects(&states);
        assert_eq!(bytes.len(), POS_RECORD_LEN * 2);
        let items = parse(&bytes).unwrap();
        let type_indices: Vec<u8> = items
            .iter()
            .filter_map(|item| match item {
                PosItem::Placement(placement) => Some(placement.type_index),
                PosItem::Separator => None,
            })
            .collect();
        assert_eq!(type_indices, [10, 16]);
    }

    #[test]
    fn widened_positions_are_truncated_to_oracle_dword_lanes() {
        let state = PosObjectState {
            type_index: 16,
            flags: 1,
            unit: 0,
            route_waypoint: 0,
            control_state: 0,
            x: 0x1_0000_0001,
            z: -0x1_0000_0001,
            alt: 0x1_0000_0002,
            yaw: 0,
            pitch: 0,
            roll: 0,
        };
        let placement = savegame_placement(&state).unwrap();
        assert_eq!(placement.x, 1);
        assert_eq!(placement.z, -1);
        assert_eq!(placement.alt, 2);
    }
}
