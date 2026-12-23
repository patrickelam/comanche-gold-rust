use crate::json::{push_string, push_u8_counts};
use crate::pff::open_pff;
use cg_mission::{parse_pos, parse_pos_report, PosError, PosItem, PosPlacement};
use std::collections::BTreeMap;

pub fn pos_inspect_json(data: &[u8]) -> Result<String, String> {
    let (items, error) = match parse_pos(data) {
        Ok(items) => (items, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };

    let mut placements = 0usize;
    let mut separators = 0usize;
    let mut type_counts = BTreeMap::<u8, usize>::new();
    let mut unit_counts = BTreeMap::<u8, usize>::new();
    for item in &items {
        match item {
            PosItem::Placement(placement) => {
                placements += 1;
                *type_counts.entry(placement.type_index).or_insert(0) += 1;
                *unit_counts.entry(placement.unit()).or_insert(0) += 1;
            }
            PosItem::Separator => separators += 1,
        }
    }

    let mut out = format!(
        "{{\"total_items\":{},\"placements\":{},\"separators\":{},\"type_index_counts\":",
        items.len(),
        placements,
        separators
    );
    push_u8_counts(&mut out, &type_counts, "type_index");
    out.push_str(",\"unit_counts\":");
    push_u8_counts(&mut out, &unit_counts, "unit");
    out.push_str(",\"parses_cleanly\":");
    out.push_str(if error.is_none() { "true" } else { "false" });
    out.push_str(",\"error\":");
    push_optional_string(&mut out, error.as_deref());
    out.push('}');
    Ok(out)
}

pub fn pos_export_json(data: &[u8]) -> Result<String, String> {
    let report = parse_pos_report(data);
    let mut out = format!(
        "{{\"byte_size\":{},\"parsed_end\":{},\"error\":",
        data.len(),
        report.parsed_end
    );
    push_error_string(&mut out, &report.error);
    out.push_str(",\"items\":[");
    for (item_index, located) in report.items.iter().enumerate() {
        if item_index != 0 {
            out.push(',');
        }
        out.push_str("{\"kind\":");
        match located.item {
            PosItem::Separator => {
                out.push_str("\"separator\",\"item_index\":");
                out.push_str(&item_index.to_string());
                out.push_str(",\"offset\":");
                out.push_str(&located.offset.to_string());
                out.push('}');
            }
            PosItem::Placement(placement) => {
                out.push_str("\"placement\",\"item_index\":");
                out.push_str(&item_index.to_string());
                out.push_str(",\"offset\":");
                out.push_str(&located.offset.to_string());
                push_placement_fields(&mut out, &placement);
                out.push('}');
            }
        }
    }
    out.push_str("]}");
    Ok(out)
}

pub fn pos_census_json(
    data: &[u8],
    ai_files: Option<&[String]>,
    type_name_error: Option<&str>,
) -> Result<String, String> {
    let report = parse_pos_report(data);
    let placements = placement_list(&report.items);
    let segments = placement_segments(&report.items);
    let separator_offsets: Vec<usize> = report
        .items
        .iter()
        .filter_map(|located| matches!(located.item, PosItem::Separator).then_some(located.offset))
        .collect();

    let mut type_counts = BTreeMap::<u8, usize>::new();
    let mut byte1_counts = BTreeMap::<u8, usize>::new();
    let mut byte2_counts = BTreeMap::<u8, usize>::new();
    let mut byte3_counts = BTreeMap::<u8, usize>::new();
    let mut type_byte_counts = BTreeMap::<(u8, u8, u8, u8), usize>::new();
    for placement in &placements {
        *type_counts.entry(placement.type_index).or_insert(0) += 1;
        *byte1_counts.entry(placement.raw_byte1).or_insert(0) += 1;
        *byte2_counts.entry(placement.field2).or_insert(0) += 1;
        *byte3_counts.entry(placement.field3).or_insert(0) += 1;
        *type_byte_counts
            .entry((
                placement.type_index,
                placement.raw_byte1,
                placement.field2,
                placement.field3,
            ))
            .or_insert(0) += 1;
    }

    let mut out = format!(
        "{{\"byte_size\":{},\"parsed_end\":{},\"error\":",
        data.len(),
        report.parsed_end
    );
    push_error_string(&mut out, &report.error);
    out.push_str(",\"total_items\":");
    out.push_str(&report.items.len().to_string());
    out.push_str(",\"placements\":");
    out.push_str(&placements.len().to_string());
    out.push_str(",\"separators\":");
    out.push_str(&separator_offsets.len().to_string());
    out.push_str(",\"separator_offsets\":");
    push_usize_array(&mut out, &separator_offsets);
    out.push_str(",\"byte_size_mod_28\":");
    out.push_str(&(data.len() % 28).to_string());
    out.push_str(",\"trailing_bytes\":");
    out.push_str(&(data.len() - report.parsed_end).to_string());
    out.push_str(",\"truncated\":");
    push_truncated(&mut out, &report.error);
    out.push_str(",\"type_index_counts\":");
    push_u8_counts(&mut out, &type_counts, "type_index");
    out.push_str(",\"raw_byte1_counts\":");
    push_u8_counts(&mut out, &byte1_counts, "raw_byte1");
    out.push_str(",\"raw_byte2_counts\":");
    push_u8_counts(&mut out, &byte2_counts, "raw_byte2");
    out.push_str(",\"raw_byte3_counts\":");
    push_u8_counts(&mut out, &byte3_counts, "raw_byte3");
    out.push_str(",\"type_raw_byte_counts\":");
    push_type_raw_byte_counts(&mut out, &type_byte_counts);
    out.push_str(",\"segments\":");
    push_census_segments(&mut out, &segments);
    push_coordinate_range(&mut out, &placements);
    out.push_str(",\"zero_altitude_count\":");
    out.push_str(
        &placements
            .iter()
            .filter(|placement| placement.alt == 0)
            .count()
            .to_string(),
    );
    out.push_str(",\"zero_altitude_placements\":");
    out.push_str(&placements.len().to_string());
    out.push_str(",\"type_names\":");
    push_type_names(&mut out, &type_counts, ai_files);
    out.push_str(",\"type_name_error\":");
    push_optional_string(&mut out, type_name_error);
    out.push('}');
    Ok(out)
}

pub fn pos_census_pff_json(archive: &str, entry: &str) -> Result<String, String> {
    let mut pff = open_pff(archive)?;
    let data = extract_required(&mut pff, archive, entry)?;
    let mission_entry = mission_entry_name(entry);
    let (ai_files, type_name_error) = match pff.extract(&mission_entry) {
        Ok(Some(bytes)) => {
            let text = String::from_utf8_lossy(&bytes);
            match cg_mission::parse(&text) {
                Ok(mission) => (mission.ai_files, None),
                Err(error) => (Vec::new(), Some(format!("{mission_entry}: {error}"))),
            }
        }
        Ok(None) => (
            Vec::new(),
            Some(format!("{archive}: entry not found: {mission_entry}")),
        ),
        Err(error) => (Vec::new(), Some(format!("{archive}: {error}"))),
    };
    let ai_files = if type_name_error.is_none() {
        Some(ai_files.as_slice())
    } else {
        None
    };
    pos_census_json(&data, ai_files, type_name_error.as_deref())
}

pub fn pos_segments_json(data: &[u8]) -> Result<String, String> {
    let report = parse_pos_report(data);
    let segments = placement_segments(&report.items);
    let total_placement_records = segments.iter().map(Vec::len).sum::<usize>();

    let mut cross = BTreeMap::<(u8, i32, i32), Vec<usize>>::new();
    for (segment_index, segment) in segments.iter().enumerate() {
        for placement in segment {
            cross
                .entry((placement.type_index, placement.x, placement.z))
                .or_default()
                .push(segment_index);
        }
    }
    let repeated: Vec<((u8, i32, i32), Vec<usize>)> = cross
        .into_iter()
        .filter(|(_, segment_indices)| segment_indices.len() > 1)
        .collect();

    let mut out = format!(
        "{{\"byte_size\":{},\"parsed_end\":{},\"error\":",
        data.len(),
        report.parsed_end
    );
    push_error_string(&mut out, &report.error);
    out.push_str(",\"total_placement_records\":");
    out.push_str(&total_placement_records.to_string());
    out.push_str(",\"segment_count\":");
    out.push_str(&segments.len().to_string());
    out.push_str(",\"segments\":[");
    for (index, segment) in segments.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        push_segment_detail(&mut out, index, segment);
    }
    out.push_str("],\"cross_segment_duplicate_count\":");
    out.push_str(&repeated.len().to_string());
    out.push_str(",\"cross_segment_duplicates\":[");
    for (index, ((type_index, x, z), segment_indices)) in repeated.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"type_index\":");
        out.push_str(&type_index.to_string());
        out.push_str(",\"x\":");
        out.push_str(&x.to_string());
        out.push_str(",\"z\":");
        out.push_str(&z.to_string());
        out.push_str(",\"segments\":");
        push_usize_array(&mut out, segment_indices);
        out.push('}');
    }
    out.push_str("]}");
    Ok(out)
}

fn extract_required<R: std::io::Read + std::io::Seek>(
    pff: &mut cg_asset::Pff<R>,
    archive: &str,
    entry: &str,
) -> Result<Vec<u8>, String> {
    pff.extract(entry)
        .map_err(|error| format!("{archive}: {error}"))?
        .ok_or_else(|| format!("{archive}: entry not found: {entry}"))
}

fn mission_entry_name(entry: &str) -> String {
    match entry.rfind('.') {
        Some(dot) => format!("{}.MIS", &entry[..dot]),
        None => format!("{entry}.MIS"),
    }
}

fn placement_list(items: &[cg_mission::PosLocatedItem]) -> Vec<PosPlacement> {
    items
        .iter()
        .filter_map(|located| match located.item {
            PosItem::Placement(placement) => Some(placement),
            PosItem::Separator => None,
        })
        .collect()
}

fn placement_segments(items: &[cg_mission::PosLocatedItem]) -> Vec<Vec<PosPlacement>> {
    let mut segments = vec![Vec::new()];
    for located in items {
        match located.item {
            PosItem::Placement(placement) => segments.last_mut().unwrap().push(placement),
            PosItem::Separator => segments.push(Vec::new()),
        }
    }
    segments
}

fn type_histogram(segment: &[PosPlacement]) -> BTreeMap<u8, usize> {
    let mut counts = BTreeMap::new();
    for placement in segment {
        *counts.entry(placement.type_index).or_insert(0) += 1;
    }
    counts
}

fn push_placement_fields(out: &mut String, placement: &PosPlacement) {
    out.push_str(",\"type_index\":");
    out.push_str(&placement.type_index.to_string());
    out.push_str(",\"raw_byte1\":");
    out.push_str(&placement.raw_byte1.to_string());
    out.push_str(",\"unit\":");
    out.push_str(&placement.unit().to_string());
    out.push_str(",\"team_bits\":");
    out.push_str(&placement.team_bits().to_string());
    out.push_str(",\"field2\":");
    out.push_str(&placement.field2.to_string());
    out.push_str(",\"field3\":");
    out.push_str(&placement.field3.to_string());
    out.push_str(",\"x\":");
    out.push_str(&placement.x.to_string());
    out.push_str(",\"z\":");
    out.push_str(&placement.z.to_string());
    out.push_str(",\"alt\":");
    out.push_str(&placement.alt.to_string());
    out.push_str(",\"yaw\":");
    out.push_str(&placement.yaw.to_string());
    out.push_str(",\"pitch\":");
    out.push_str(&placement.pitch.to_string());
    out.push_str(",\"roll\":");
    out.push_str(&placement.roll.to_string());
}

fn push_optional_string(out: &mut String, value: Option<&str>) {
    match value {
        Some(value) => push_string(out, value),
        None => out.push_str("null"),
    }
}

fn push_error_string(out: &mut String, error: &Option<PosError>) {
    match error {
        Some(error) => push_string(out, &error.to_string()),
        None => out.push_str("null"),
    }
}

fn push_truncated(out: &mut String, error: &Option<PosError>) {
    match error {
        Some(PosError::TruncatedRecord { offset, remaining }) => {
            out.push_str("{\"offset\":");
            out.push_str(&offset.to_string());
            out.push_str(",\"remaining\":");
            out.push_str(&remaining.to_string());
            out.push('}');
        }
        None => out.push_str("null"),
    }
}

fn push_usize_array(out: &mut String, values: &[usize]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
}

fn push_type_raw_byte_counts(out: &mut String, counts: &BTreeMap<(u8, u8, u8, u8), usize>) {
    out.push('[');
    for (index, ((type_index, raw_byte1, raw_byte2, raw_byte3), count)) in counts.iter().enumerate()
    {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"type_index\":");
        out.push_str(&type_index.to_string());
        out.push_str(",\"raw_byte1\":");
        out.push_str(&raw_byte1.to_string());
        out.push_str(",\"raw_byte2\":");
        out.push_str(&raw_byte2.to_string());
        out.push_str(",\"raw_byte3\":");
        out.push_str(&raw_byte3.to_string());
        out.push_str(",\"count\":");
        out.push_str(&count.to_string());
        out.push('}');
    }
    out.push(']');
}

fn push_census_segments(out: &mut String, segments: &[Vec<PosPlacement>]) {
    out.push('[');
    for (index, segment) in segments.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let histogram = type_histogram(segment);
        let type_ids: Vec<usize> = histogram
            .keys()
            .map(|type_index| usize::from(*type_index))
            .collect();
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"placement_count\":");
        out.push_str(&segment.len().to_string());
        out.push_str(",\"startpos_count\":");
        out.push_str(
            &segment
                .iter()
                .filter(|placement| placement.type_index == 10)
                .count()
                .to_string(),
        );
        out.push_str(",\"type_ids\":");
        push_usize_array(out, &type_ids);
        out.push_str(",\"type_histogram\":");
        push_u8_counts(out, &histogram, "type_index");
        out.push('}');
    }
    out.push(']');
}

fn push_coordinate_range(out: &mut String, placements: &[PosPlacement]) {
    out.push_str(",\"x_min\":");
    push_optional_i32(out, placements.iter().map(|placement| placement.x).min());
    out.push_str(",\"x_max\":");
    push_optional_i32(out, placements.iter().map(|placement| placement.x).max());
    out.push_str(",\"z_min\":");
    push_optional_i32(out, placements.iter().map(|placement| placement.z).min());
    out.push_str(",\"z_max\":");
    push_optional_i32(out, placements.iter().map(|placement| placement.z).max());
}

fn push_optional_i32(out: &mut String, value: Option<i32>) {
    match value {
        Some(value) => out.push_str(&value.to_string()),
        None => out.push_str("null"),
    }
}

fn push_type_names(
    out: &mut String,
    type_counts: &BTreeMap<u8, usize>,
    ai_files: Option<&[String]>,
) {
    out.push('[');
    if let Some(ai_files) = ai_files {
        for (index, (type_index, count)) in type_counts.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            let name = ai_files
                .get(usize::from(*type_index))
                .map(String::as_str)
                .unwrap_or("<out of range>");
            out.push_str("{\"type_index\":");
            out.push_str(&type_index.to_string());
            out.push_str(",\"count\":");
            out.push_str(&count.to_string());
            out.push_str(",\"name\":");
            push_string(out, name);
            out.push('}');
        }
    }
    out.push(']');
}

fn push_segment_detail(out: &mut String, index: usize, segment: &[PosPlacement]) {
    let histogram = type_histogram(segment);
    let mut coordinates = BTreeMap::<(u8, i32, i32), usize>::new();
    for placement in segment {
        *coordinates
            .entry((placement.type_index, placement.x, placement.z))
            .or_insert(0) += 1;
    }
    let duplicate_type_coordinate_count = coordinates.values().filter(|count| **count > 1).count();

    out.push_str("{\"index\":");
    out.push_str(&index.to_string());
    out.push_str(",\"record_count\":");
    out.push_str(&segment.len().to_string());
    out.push_str(",\"distinct_type_count\":");
    out.push_str(&histogram.len().to_string());
    out.push_str(",\"duplicate_type_coordinate_count\":");
    out.push_str(&duplicate_type_coordinate_count.to_string());
    out.push_str(",\"type_histogram\":");
    push_u8_counts(out, &histogram, "type_index");
    out.push('}');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement_bytes(
        type_index: u8,
        raw_byte1: u8,
        field2: u8,
        field3: u8,
        x: i32,
        z: i32,
        alt: i32,
    ) -> [u8; 28] {
        let mut out = [0u8; 28];
        out[0] = type_index;
        out[1] = raw_byte1;
        out[2] = field2;
        out[3] = field3;
        out[4..8].copy_from_slice(&x.to_le_bytes());
        out[8..12].copy_from_slice(&z.to_le_bytes());
        out[12..16].copy_from_slice(&alt.to_le_bytes());
        out[16..20].copy_from_slice(&1u32.to_le_bytes());
        out[20..24].copy_from_slice(&2u32.to_le_bytes());
        out[24..28].copy_from_slice(&3u32.to_le_bytes());
        out
    }

    fn segmented_fixture() -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&placement_bytes(7, 0xc7, 1, 2, 100, 200, 0));
        data.extend_from_slice(&[0xff; 4]);
        data.extend_from_slice(&placement_bytes(7, 0xc7, 1, 2, 100, 200, 5));
        data.extend_from_slice(&placement_bytes(10, 1, 3, 4, -20, 30, 0));
        data
    }

    #[test]
    fn pos_inspect_counts_items_types_and_units() {
        let mut data = vec![0xff; 4];
        data.extend_from_slice(&[
            16, 0xc7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        assert_eq!(
            pos_inspect_json(&data).unwrap(),
            "{\"total_items\":2,\"placements\":1,\"separators\":1,\"type_index_counts\":[{\"type_index\":16,\"count\":1}],\"unit_counts\":[{\"unit\":7,\"count\":1}],\"parses_cleanly\":true,\"error\":null}"
        );

        let malformed = pos_inspect_json(&[1, 2, 3]).unwrap();
        assert!(malformed.contains("\"parses_cleanly\":false"));
        assert!(malformed.contains("\"error\":\"truncated POS record"));
    }

    #[test]
    fn pos_export_emits_located_placement_fields() {
        let data = placement_bytes(16, 0xc7, 2, 3, 0x00080000, -4, 9);
        assert_eq!(
            pos_export_json(&data).unwrap(),
            "{\"byte_size\":28,\"parsed_end\":28,\"error\":null,\"items\":[{\"kind\":\"placement\",\"item_index\":0,\"offset\":0,\"type_index\":16,\"raw_byte1\":199,\"unit\":7,\"team_bits\":192,\"field2\":2,\"field3\":3,\"x\":524288,\"z\":-4,\"alt\":9,\"yaw\":1,\"pitch\":2,\"roll\":3}]}"
        );
    }

    #[test]
    fn pos_export_preserves_prefix_and_reports_truncation() {
        let mut data = placement_bytes(5, 0, 0, 0, 1, 2, 3).to_vec();
        data.extend_from_slice(&[9, 9]);
        let json = pos_export_json(&data).unwrap();
        assert!(json.contains("\"byte_size\":30,\"parsed_end\":28"));
        assert!(json.contains("\"error\":\"truncated POS record at offset 28: 2 byte(s) remain\""));
        assert!(json.contains("\"items\":[{\"kind\":\"placement\""));
    }

    #[test]
    fn census_reports_histograms_ranges_segments_and_type_names() {
        let data = segmented_fixture();
        let ai_files = vec![
            "zero.ai".to_string(),
            "one.ai".to_string(),
            "two.ai".to_string(),
            "three.ai".to_string(),
            "four.ai".to_string(),
            "five.ai".to_string(),
            "six.ai".to_string(),
            "seven.ai".to_string(),
        ];
        let json = pos_census_json(&data, Some(&ai_files), None).unwrap();
        assert!(json.contains("\"byte_size\":88,\"parsed_end\":88,\"error\":null"));
        assert!(json.contains("\"total_items\":4,\"placements\":3,\"separators\":1"));
        assert!(json.contains("\"separator_offsets\":[28]"));
        assert!(json.contains("\"trailing_bytes\":0,\"truncated\":null"));
        assert!(json.contains("\"type_index_counts\":[{\"type_index\":7,\"count\":2},{\"type_index\":10,\"count\":1}]"));
        assert!(json.contains("\"type_raw_byte_counts\":[{\"type_index\":7,\"raw_byte1\":199,\"raw_byte2\":1,\"raw_byte3\":2,\"count\":2},{\"type_index\":10,\"raw_byte1\":1,\"raw_byte2\":3,\"raw_byte3\":4,\"count\":1}]"));
        assert!(json.contains("\"segments\":[{\"index\":0,\"placement_count\":1,\"startpos_count\":0,\"type_ids\":[7],\"type_histogram\":[{\"type_index\":7,\"count\":1}]},{\"index\":1,\"placement_count\":2,\"startpos_count\":1,\"type_ids\":[7,10],\"type_histogram\":[{\"type_index\":7,\"count\":1},{\"type_index\":10,\"count\":1}]}]"));
        assert!(json.contains("\"x_min\":-20,\"x_max\":100,\"z_min\":30,\"z_max\":200"));
        assert!(json.contains("\"zero_altitude_count\":2,\"zero_altitude_placements\":3"));
        assert!(json.contains("\"type_names\":[{\"type_index\":7,\"count\":2,\"name\":\"seven.ai\"},{\"type_index\":10,\"count\":1,\"name\":\"<out of range>\"}]"));
        assert!(json.contains("\"type_name_error\":null"));
    }

    #[test]
    fn census_reports_truncated_trailing_bytes() {
        let mut data = placement_bytes(5, 0, 0, 0, 1, 2, 3).to_vec();
        data.extend_from_slice(&[9, 9]);
        let json = pos_census_json(&data, None, Some("mission missing")).unwrap();
        assert!(json.contains("\"parsed_end\":28"));
        assert!(json.contains("\"trailing_bytes\":2"));
        assert!(json.contains("\"truncated\":{\"offset\":28,\"remaining\":2}"));
        assert!(json.contains("\"type_names\":[],\"type_name_error\":\"mission missing\""));
    }

    #[test]
    fn segments_reports_duplicate_coordinates_across_segments() {
        let data = segmented_fixture();
        let json = pos_segments_json(&data).unwrap();
        assert!(json.contains("\"total_placement_records\":3,\"segment_count\":2"));
        assert!(json.contains("{\"index\":0,\"record_count\":1,\"distinct_type_count\":1,\"duplicate_type_coordinate_count\":0,\"type_histogram\":[{\"type_index\":7,\"count\":1}]}"));
        assert!(json.contains("{\"index\":1,\"record_count\":2,\"distinct_type_count\":2,\"duplicate_type_coordinate_count\":0,\"type_histogram\":[{\"type_index\":7,\"count\":1},{\"type_index\":10,\"count\":1}]}"));
        assert!(json.contains("\"cross_segment_duplicate_count\":1"));
        assert!(json.contains("\"cross_segment_duplicates\":[{\"type_index\":7,\"x\":100,\"z\":200,\"segments\":[0,1]}]"));
    }

    #[test]
    fn mission_entry_name_replaces_the_pos_extension() {
        assert_eq!(mission_entry_name("C1M4.POS"), "C1M4.MIS");
        assert_eq!(mission_entry_name("c1m4.pos"), "c1m4.MIS");
    }
}
