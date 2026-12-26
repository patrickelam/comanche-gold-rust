use crate::input::{read_source, BytesSource};
use crate::json::push_string;
use crate::CliError;
use cg_asset::{Pff, PffEntry};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Write};

pub fn open_pff(path: &str) -> Result<Pff<BufReader<File>>, String> {
    let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    Pff::open(BufReader::new(file)).map_err(|e| format!("{path}: {e}"))
}

pub fn pff_info_json(path: &str) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let byte_size = file.metadata().ok().map(|metadata| metadata.len());
    let byte_size_json = byte_size
        .map(|size| size.to_string())
        .unwrap_or_else(|| "null".to_string());

    match Pff::open(BufReader::new(file)) {
        Ok(pff) => Ok(format!(
            "{{\"entry_count\":{},\"byte_size\":{},\"valid\":true,\"error\":null}}",
            pff.entries().len(),
            byte_size_json
        )),
        Err(error) => {
            let message = error.to_string();
            let mut out = format!(
                "{{\"entry_count\":0,\"byte_size\":{},\"valid\":false,\"error\":",
                byte_size_json
            );
            push_string(&mut out, &message);
            out.push('}');
            Ok(out)
        }
    }
}

pub fn pff_list_json(path: &str, filter: Option<&str>) -> Result<String, String> {
    let pff = open_pff(path)?;
    Ok(entries_json(pff.entries(), filter))
}

fn entries_json(entries: &[PffEntry], filter: Option<&str>) -> String {
    let filter = filter.map(str::to_lowercase);
    let mut out = String::from("[");
    let mut first = true;
    for entry in entries.iter().filter(|entry| {
        filter
            .as_ref()
            .map(|needle| entry.name.to_lowercase().contains(needle))
            .unwrap_or(true)
    }) {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"name\":");
        push_string(&mut out, &entry.name);
        out.push_str(",\"data_offset\":");
        out.push_str(&entry.data_offset.to_string());
        out.push_str(",\"size\":");
        out.push_str(&entry.size.to_string());
        out.push('}');
    }
    out.push(']');
    out
}

pub fn write_entry_bytes(archive: &str, entry: &str) -> Result<(), CliError> {
    let bytes = read_source(BytesSource::PffEntry { archive, entry })?;
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(&bytes)
        .and_then(|()| stdout.flush())
        .map_err(|e| CliError::runtime(format!("stdout: {e}")))
}

pub fn extract_entry_json(archive: &str, entry_name: &str, output: &str) -> Result<String, String> {
    let mut pff = open_pff(archive)?;
    let entry = pff
        .lookup(entry_name)
        .cloned()
        .ok_or_else(|| format!("{archive}: entry not found: {entry_name}"))?;
    let bytes = pff
        .extract(entry_name)
        .map_err(|e| format!("{archive}: {e}"))?
        .ok_or_else(|| format!("{archive}: entry not found: {entry_name}"))?;
    fs::write(output, &bytes).map_err(|e| format!("{output}: {e}"))?;

    let mut out = String::from("{\"entry\":");
    push_string(&mut out, &entry.name);
    out.push_str(",\"output\":");
    push_string(&mut out, output);
    out.push_str(",\"data_offset\":");
    out.push_str(&entry.data_offset.to_string());
    out.push_str(",\"size\":");
    out.push_str(&entry.size.to_string());
    out.push_str(",\"bytes_written\":");
    out.push_str(&bytes.len().to_string());
    out.push('}');
    Ok(out)
}

/// Decode one mission header entry from an archive and report the fields
/// driving presentation adaptation: gamma/brightness, saturation, and the
/// RGB channel gains, plus the terrain trio for orientation. This exists so
/// cockpit/palette tooling can measure the exact adaptation a mission
/// applies instead of guessing from rendered output.
pub fn mission_info_json(archive: &str, stem: &str) -> Result<String, String> {
    let mut pff = open_pff(archive)?;
    let entry = format!("{stem}.MIS");
    let bytes = pff
        .extract(&entry)
        .map_err(|e| format!("{archive}: {e}"))?
        .ok_or_else(|| format!("{archive}: entry not found: {entry}"))?;
    let text = cg_mission::decode_oracle_text_bytes(&bytes);
    let mission = cg_mission::parse(&text).map_err(|e| format!("{entry}: {e}"))?;
    let header = &mission.header;
    Ok(format!(
        "{{\"stem\":{},\"gamma\":{},\"saturation\":{},\"rgb\":[{},{},{}],\"terrain_camo\":{},\"color_map\":{}}}",
        crate::json::string(&stem.to_uppercase()),
        header.gamma,
        header.saturation,
        header.rgb[0],
        header.rgb[1],
        header.rgb[2],
        crate::json::string(&header.terrain_camo),
        crate::json::string(&header.color_map),
    ))
}

pub fn pff_check_json(path: &str) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let byte_size = file.metadata().ok().map(|metadata| metadata.len());
    let byte_size_json = byte_size
        .map(|size| size.to_string())
        .unwrap_or_else(|| "null".to_string());

    match Pff::open(BufReader::new(file)) {
        Ok(pff) => {
            let entries = pff.entries();
            Ok(format!(
                "{{\"valid\":true,\"error\":null,\"entry_count\":{},\"duplicate_name_count\":{},\"overlapping_entry_range_count\":{},\"out_of_order_offset_count\":{},\"total_entry_bytes\":{},\"byte_size\":{}}}",
                entries.len(),
                duplicate_name_count(entries),
                overlapping_entry_range_count(entries),
                out_of_order_offset_count(entries),
                total_entry_bytes(entries),
                byte_size_json
            ))
        }
        Err(error) => {
            let message = error.to_string();
            let mut out = String::from("{\"valid\":false,\"error\":");
            push_string(&mut out, &message);
            out.push_str(&format!(
                ",\"entry_count\":0,\"duplicate_name_count\":0,\"overlapping_entry_range_count\":0,\"out_of_order_offset_count\":0,\"total_entry_bytes\":0,\"byte_size\":{}}}",
                byte_size_json
            ));
            Ok(out)
        }
    }
}

fn duplicate_name_count(entries: &[PffEntry]) -> usize {
    let mut counts = BTreeMap::<String, usize>::new();
    for entry in entries {
        *counts.entry(entry.name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    counts.values().map(|count| count.saturating_sub(1)).sum()
}

fn overlapping_entry_range_count(entries: &[PffEntry]) -> usize {
    // Ranges are half-open: [data_offset, data_offset + size). Sorting ties
    // deterministically keeps output independent of the archive's table order.
    let mut ranges: Vec<(u64, u64, &str, usize)> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            (
                u64::from(entry.data_offset),
                u64::from(entry.data_offset) + u64::from(entry.size),
                entry.name.as_str(),
                index,
            )
        })
        .collect();
    ranges.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(b.2))
            .then(a.3.cmp(&b.3))
    });

    let mut overlaps = 0usize;
    for left in 0..ranges.len() {
        for right in left + 1..ranges.len() {
            if ranges[right].0 >= ranges[left].1 {
                break;
            }
            overlaps += 1;
        }
    }
    overlaps
}

fn out_of_order_offset_count(entries: &[PffEntry]) -> usize {
    // Count offset inversion pairs relative to ascending sorted offset order.
    // Equal offsets are not inversions.
    let mut count = 0usize;
    for left in 0..entries.len() {
        for right in left + 1..entries.len() {
            if entries[left].data_offset > entries[right].data_offset {
                count += 1;
            }
        }
    }
    count
}

fn total_entry_bytes(entries: &[PffEntry]) -> u64 {
    entries.iter().map(|entry| u64::from(entry.size)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_path(label: &str) -> PathBuf {
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "cg-tools-{label}-{}-{sequence}",
            std::process::id()
        ))
    }

    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut data = vec![0u8; 20];
        let mut entries = Vec::new();
        let mut offset = 20u32;
        for (name, bytes) in files {
            entries.push((*name, offset, bytes.len() as u32));
            data.extend_from_slice(bytes);
            offset += bytes.len() as u32;
        }
        finish_archive(data, entries)
    }

    fn build_sparse_archive(entries: Vec<(&str, u32, u32)>) -> Vec<u8> {
        let data_end = entries
            .iter()
            .map(|(_, offset, size)| offset + size)
            .max()
            .unwrap_or(20)
            .max(20);
        finish_archive(vec![0u8; data_end as usize], entries)
    }

    fn finish_archive(mut data: Vec<u8>, entries: Vec<(&str, u32, u32)>) -> Vec<u8> {
        let table_offset = data.len() as u32;
        for (name, entry_offset, size) in &entries {
            let mut raw = [0u8; 32];
            raw[4..8].copy_from_slice(&entry_offset.to_le_bytes());
            raw[8..12].copy_from_slice(&size.to_le_bytes());
            raw[16..16 + name.len()].copy_from_slice(name.as_bytes());
            data.extend_from_slice(&raw);
        }
        data[0..4].copy_from_slice(&20u32.to_le_bytes());
        data[4..8].copy_from_slice(b"PFF2");
        data[8..12].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        data[12..16].copy_from_slice(&32u32.to_le_bytes());
        data[16..20].copy_from_slice(&table_offset.to_le_bytes());
        data
    }

    #[test]
    fn pff_list_filter_is_case_insensitive() {
        let entries = vec![
            PffEntry {
                name: "FOO.PCX".to_string(),
                data_offset: 20,
                size: 3,
            },
            PffEntry {
                name: "bar.pos".to_string(),
                data_offset: 23,
                size: 4,
            },
        ];
        assert_eq!(
            entries_json(&entries, Some("pcx")),
            "[{\"name\":\"FOO.PCX\",\"data_offset\":20,\"size\":3}]"
        );
        assert_eq!(
            entries_json(&entries, None),
            "[{\"name\":\"FOO.PCX\",\"data_offset\":20,\"size\":3},{\"name\":\"bar.pos\",\"data_offset\":23,\"size\":4}]"
        );
    }

    #[test]
    fn pff_info_reports_valid_archive() {
        let path = temp_path("info.pff");
        fs::write(&path, build_archive(&[("A.BIN", b"abc")])).unwrap();
        let json = pff_info_json(path.to_str().unwrap());
        let size = fs::metadata(&path).map(|m| m.len()).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(
            json.unwrap(),
            format!("{{\"entry_count\":1,\"byte_size\":{size},\"valid\":true,\"error\":null}}")
        );
    }

    #[test]
    fn extract_writes_exact_bytes_without_creating_directories() {
        let archive_path = temp_path("extract.pff");
        let output_path = temp_path("extract.out");
        fs::write(&archive_path, build_archive(&[("A.BIN", b"abc")])).unwrap();
        let json = extract_entry_json(
            archive_path.to_str().unwrap(),
            "a.bin",
            output_path.to_str().unwrap(),
        );
        let bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&archive_path).unwrap();
        fs::remove_file(&output_path).unwrap();
        assert_eq!(bytes, b"abc");
        let json = json.unwrap();
        assert!(json.contains("\"entry\":\"A.BIN\""));
        assert!(json.contains("\"data_offset\":20"));
        assert!(json.contains("\"size\":3"));
        assert!(json.contains("\"bytes_written\":3"));

        let missing_parent = temp_path("missing").join("out.bin");
        let archive_path = temp_path("extract2.pff");
        fs::write(&archive_path, build_archive(&[("A.BIN", b"abc")])).unwrap();
        let result = extract_entry_json(
            archive_path.to_str().unwrap(),
            "A.BIN",
            missing_parent.to_str().unwrap(),
        );
        fs::remove_file(&archive_path).unwrap();
        assert!(result.is_err());
        assert!(!missing_parent.exists());
    }

    #[test]
    fn pff_check_reports_structural_diagnostics() {
        let archive =
            build_sparse_archive(vec![("A.BIN", 20, 10), ("a.bin", 35, 1), ("B.BIN", 25, 10)]);
        let path = temp_path("check.pff");
        fs::write(&path, archive).unwrap();
        let json = pff_check_json(path.to_str().unwrap()).unwrap();
        let size = fs::metadata(&path).map(|m| m.len()).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(
            json,
            format!(
                "{{\"valid\":true,\"error\":null,\"entry_count\":3,\"duplicate_name_count\":1,\"overlapping_entry_range_count\":1,\"out_of_order_offset_count\":1,\"total_entry_bytes\":21,\"byte_size\":{size}}}"
            )
        );
    }

    #[test]
    fn pff_check_treats_ranges_as_half_open() {
        let entries = vec![
            PffEntry {
                name: "A".to_string(),
                data_offset: 20,
                size: 10,
            },
            PffEntry {
                name: "B".to_string(),
                data_offset: 30,
                size: 4,
            },
            PffEntry {
                name: "C".to_string(),
                data_offset: 20,
                size: 0,
            },
        ];
        assert_eq!(overlapping_entry_range_count(&entries), 0);
    }

    #[test]
    fn pff_check_reports_parse_error_with_stable_keys() {
        let path = temp_path("bad.pff");
        fs::write(&path, b"not an archive").unwrap();
        let json = pff_check_json(path.to_str().unwrap()).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(json.contains("\"valid\":false"));
        assert!(json.contains("\"error\":\"io error"));
        assert!(json.contains("\"entry_count\":0"));
        assert!(json.contains("\"duplicate_name_count\":0"));
        assert!(json.contains("\"overlapping_entry_range_count\":0"));
        assert!(json.contains("\"out_of_order_offset_count\":0"));
        assert!(json.contains("\"total_entry_bytes\":0"));
        assert!(json.contains("\"byte_size\":"));
    }
}
