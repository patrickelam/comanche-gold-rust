//! Oracle full-capture to Rust semantic-state bridge.
//!
//! This module is the canonical Rust reader/comparator for the binary capture
//! emitted by the maintainer oracle full-capture tooling. It deliberately consumes the
//! manifest-declared region layout instead of hard-coding payload offsets.

use flate2::read::GzDecoder;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const RECORD_HEADER_LEN: usize = 24;

#[derive(Debug, Clone)]
struct Region {
    name: String,
    va: u32,
    byte_len: usize,
    payload_offset: usize,
}

#[derive(Debug, Clone)]
struct CaptureRow {
    tick: i64,
    input_generation: i64,
    chunk_file: String,
    byte_offset: u64,
    payload_len: usize,
}

#[derive(Debug)]
pub struct OracleCapture {
    root: PathBuf,
    pub layout_version: String,
    regions: Vec<Region>,
    rows: Vec<CaptureRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDifference {
    pub tick: i64,
    pub input_generation: i64,
    pub slot: Option<usize>,
    pub field: String,
    pub oracle: i64,
    pub rust: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionCoverage {
    pub name: String,
    pub va: u32,
    pub byte_len: usize,
    pub mapped_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageSummary {
    pub mapped_fields: usize,
    pub captured_but_unknown_fields: usize,
    pub oracle_only_fields: usize,
    pub rust_missing_fields: usize,
    pub intentionally_excluded_fields: usize,
    pub mapped_ranges: usize,
    pub partially_mapped_ranges: usize,
    pub captured_but_unknown_ranges: usize,
    pub oracle_only_ranges: usize,
    pub rust_missing_ranges: usize,
    pub intentionally_excluded_ranges: usize,
    /// Total payload bytes captured per simulation record by the manifest
    /// layout. `mapped_bytes` is always a strict subset: only bytes covered
    /// by crosswalk fields classified `mapped` are ever compared.
    pub payload_bytes: usize,
    pub mapped_bytes: usize,
    pub regions: Vec<RegionCoverage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeReport {
    /// `MAPPED-MATCH` or `MAPPED-MISMATCH`. This status covers only the
    /// crosswalk fields classified `mapped`; it is never a claim of
    /// all-state parity (see `coverage`).
    pub status: String,
    pub ticks_compared: usize,
    /// Total simulation records declared by the capture index and the total
    /// non-empty rows present in the Rust semantic trace, so a bounded or
    /// prefix comparison cannot be mistaken for a full-run comparison.
    pub oracle_records_total: usize,
    pub rust_rows_total: usize,
    /// Explicit tick bound applied to the comparison, if any.
    pub max_ticks: Option<usize>,
    pub first_difference: Option<FieldDifference>,
    pub coverage: CoverageSummary,
}

fn parse_u32_hex_or_decimal(value: &Value, context: &str) -> Result<u32, String> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .and_then(|raw| u32::try_from(raw).ok())
            .ok_or_else(|| format!("{context} is not a u32")),
        Value::String(text) => {
            let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
            if let Some(hex) = digits {
                u32::from_str_radix(hex, 16).map_err(|e| format!("{context} hex parse: {e}"))
            } else {
                text.parse::<u32>().map_err(|e| format!("{context} parse: {e}"))
            }
        }
        _ => Err(format!("{context} is not a number/string")),
    }
}

fn json_i64(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_u64().and_then(|raw| i64::try_from(raw).ok()))
}

fn value_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

pub fn load_oracle_capture(root: &Path) -> Result<OracleCapture, String> {
    let manifest_text = std::fs::read_to_string(root.join("manifest.json"))
        .map_err(|e| format!("read capture manifest: {e}"))?;
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|e| format!("parse capture manifest: {e}"))?;
    let manifest_schema = manifest.get("schema").and_then(Value::as_str).unwrap_or("");
    if !matches!(manifest_schema, "comanche-gold-oracle-capture-manifest-v3" | "comanche-gold-oracle-capture-manifest-v4") {
        return Err(format!("unsupported oracle capture manifest schema {manifest_schema}"));
    }
    let layout = manifest
        .get("simulation_layout")
        .ok_or_else(|| "manifest lacks simulation_layout".to_string())?;
    let layout_version = layout
        .get("layout_version")
        .and_then(Value::as_str)
        .ok_or_else(|| "manifest lacks simulation_layout.layout_version".to_string())?
        .to_string();
    let mut regions = Vec::new();
    let mut payload_offset = 0usize;
    for region in layout
        .get("regions")
        .and_then(Value::as_array)
        .ok_or_else(|| "manifest lacks simulation_layout.regions".to_string())?
    {
        let byte_len = region
            .get("byte_len")
            .and_then(Value::as_u64)
            .and_then(|raw| usize::try_from(raw).ok())
            .ok_or_else(|| "capture region has invalid byte_len".to_string())?;
        regions.push(Region {
            name: region.get("name").and_then(Value::as_str).unwrap_or("unnamed").to_string(),
            va: parse_u32_hex_or_decimal(region.get("va").ok_or_else(|| "capture region lacks va".to_string())?, "capture region va")?,
            byte_len,
            payload_offset,
        });
        payload_offset += byte_len;
    }

    let index_path = ["simulation-ticks.index.jsonl", "simulation-index.jsonl"]
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.exists())
        .ok_or_else(|| "capture lacks simulation-ticks.index.jsonl".to_string())?;
    let index_file = File::open(&index_path)
        .map_err(|e| format!("open {}: {e}", index_path.display()))?;
    let mut rows = Vec::new();
    for (line_index, line) in BufReader::new(index_file).lines().enumerate() {
        let line = line.map_err(|e| format!("read simulation index line {}: {e}", line_index + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(&line)
            .map_err(|e| format!("parse simulation index line {}: {e}", line_index + 1))?;
        let chunk = row.get("chunk").ok_or_else(|| format!("simulation index line {} lacks chunk", line_index + 1))?;
        rows.push(CaptureRow {
            tick: row.get("tick").and_then(json_i64).ok_or_else(|| format!("simulation index line {} lacks tick", line_index + 1))?,
            input_generation: row.get("input_generation").and_then(json_i64).unwrap_or(-1),
            chunk_file: chunk.get("chunk_file").and_then(Value::as_str).ok_or_else(|| format!("simulation index line {} lacks chunk_file", line_index + 1))?.to_string(),
            byte_offset: chunk.get("byte_offset").and_then(Value::as_u64).ok_or_else(|| format!("simulation index line {} lacks byte_offset", line_index + 1))?,
            payload_len: row.get("payload_len").and_then(Value::as_u64).and_then(|raw| usize::try_from(raw).ok()).ok_or_else(|| format!("simulation index line {} lacks payload_len", line_index + 1))?,
        });
    }
    if rows.is_empty() {
        return Err("capture has no simulation records".to_string());
    }
    for pair in rows.windows(2) {
        if pair[1].tick <= pair[0].tick {
            return Err(format!(
                "capture simulation index ticks are not strictly increasing ({} then {})",
                pair[0].tick, pair[1].tick
            ));
        }
    }
    for row in &rows {
        if row.payload_len != payload_offset {
            return Err(format!(
                "capture record payload length {} does not match manifest layout {}",
                row.payload_len, payload_offset
            ));
        }
    }
    Ok(OracleCapture { root: root.to_path_buf(), layout_version, regions, rows })
}

impl OracleCapture {
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn read_chunk(&self, row: &CaptureRow) -> Result<Vec<u8>, String> {
        let path = self.root.join(&row.chunk_file);
        if path.extension().and_then(|ext| ext.to_str()) == Some("gz") {
            let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
            let mut decoded = Vec::new();
            GzDecoder::new(file)
                .read_to_end(&mut decoded)
                .map_err(|e| format!("decode {}: {e}", path.display()))?;
            Ok(decoded)
        } else {
            std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))
        }
    }

    fn read_payload(&self, ordinal: usize) -> Result<Vec<u8>, String> {
        let row = self.rows.get(ordinal).ok_or_else(|| format!("missing capture ordinal {ordinal}"))?;
        let start = usize::try_from(row.byte_offset).map_err(|_| "chunk offset does not fit usize".to_string())?;
        let path = self.root.join(&row.chunk_file);
        let record_len = RECORD_HEADER_LEN + row.payload_len;
        let record = if path.extension().and_then(|ext| ext.to_str()) == Some("gz") {
            let chunk = self.read_chunk(row)?;
            let end = start + record_len;
            if end > chunk.len() {
                return Err(format!("truncated simulation record at ordinal {ordinal}"));
            }
            chunk[start..end].to_vec()
        } else {
            let mut file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
            file.seek(SeekFrom::Start(row.byte_offset)).map_err(|e| format!("seek {}: {e}", path.display()))?;
            let mut record = vec![0u8; record_len];
            file.read_exact(&mut record).map_err(|e| format!("read simulation record at ordinal {ordinal}: {e}"))?;
            record
        };
        if &record[..4] != b"CGST" {
            return Err(format!("simulation record at ordinal {ordinal} has wrong magic"));
        }
        Ok(record[RECORD_HEADER_LEN..].to_vec())
    }

    fn va_offset(&self, va: u32, width: usize) -> Option<usize> {
        self.regions.iter().find_map(|region| {
            let offset = va.checked_sub(region.va)? as usize;
            (offset + width <= region.byte_len).then_some(region.payload_offset + offset)
        })
    }

    fn read_unsigned(&self, payload: &[u8], va: u32, width: usize) -> Result<u64, String> {
        let offset = self.va_offset(va, width).ok_or_else(|| format!("oracle VA 0x{va:08x} width {width} is outside the declared capture layout"))?;
        let bytes = &payload[offset..offset + width];
        let mut value = 0u64;
        for (shift, byte) in bytes.iter().enumerate() {
            value |= u64::from(*byte) << (shift * 8);
        }
        Ok(value)
    }

    fn read_field_value(&self, payload: &[u8], spec: &Value, slot: Option<usize>) -> Result<i64, String> {
        let oracle = spec.get("oracle").ok_or_else(|| "crosswalk field lacks oracle spec".to_string())?;
        let base = parse_u32_hex_or_decimal(oracle.get("va").ok_or_else(|| "oracle spec lacks va".to_string())?, "oracle va")?;
        let width = oracle.get("width").and_then(Value::as_u64).unwrap_or(4) as usize;
        let stride = oracle.get("stride").and_then(Value::as_u64).unwrap_or(width as u64) as usize;
        let va = match slot {
            Some(slot) => base.wrapping_add((slot * stride) as u32),
            None => base,
        };
        let raw = self.read_unsigned(payload, va, width)?;
        let signed = oracle.get("signed").and_then(Value::as_bool).unwrap_or(false);
        if signed {
            Ok(match width {
                1 => i64::from(raw as u8 as i8),
                2 => i64::from(raw as u16 as i16),
                4 => i64::from(raw as u32 as i32),
                _ => raw as i64,
            })
        } else {
            i64::try_from(raw).map_err(|_| "unsigned oracle value does not fit i64".to_string())
        }
    }
}

fn coverage_summary(crosswalk: &Value, capture: &OracleCapture) -> CoverageSummary {
    let mut out = CoverageSummary {
        mapped_fields: 0,
        captured_but_unknown_fields: 0,
        oracle_only_fields: 0,
        rust_missing_fields: 0,
        intentionally_excluded_fields: 0,
        mapped_ranges: 0,
        partially_mapped_ranges: 0,
        captured_but_unknown_ranges: 0,
        oracle_only_ranges: 0,
        rust_missing_ranges: 0,
        intentionally_excluded_ranges: 0,
        payload_bytes: capture.regions.iter().map(|region| region.byte_len).sum(),
        mapped_bytes: 0,
        regions: capture
            .regions
            .iter()
            .map(|region| RegionCoverage {
                name: region.name.clone(),
                va: region.va,
                byte_len: region.byte_len,
                mapped_bytes: 0,
            })
            .collect(),
    };
    let fields = crosswalk.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();
    for field in &fields {
        match field.get("classification").and_then(Value::as_str).unwrap_or("") {
            "mapped" => out.mapped_fields += 1,
            "captured-but-unknown" => out.captured_but_unknown_fields += 1,
            "oracle-only" => out.oracle_only_fields += 1,
            "rust-missing" => out.rust_missing_fields += 1,
            "intentionally-excluded" => out.intentionally_excluded_fields += 1,
            _ => {}
        }
    }
    for range in crosswalk.get("coverage").and_then(Value::as_array).cloned().unwrap_or_default() {
        match range.get("classification").and_then(Value::as_str).unwrap_or("") {
            "mapped" => out.mapped_ranges += 1,
            "partially-mapped" => out.partially_mapped_ranges += 1,
            "captured-but-unknown" => out.captured_but_unknown_ranges += 1,
            "oracle-only" => out.oracle_only_ranges += 1,
            "rust-missing" => out.rust_missing_ranges += 1,
            "intentionally-excluded" => out.intentionally_excluded_ranges += 1,
            _ => {}
        }
    }
    // Byte-level mapped coverage: attribute every element byte of every
    // mapped field to its containing capture region. Fields whose oracle
    // spec is malformed contribute zero mapped bytes; the comparison itself
    // fails closed on those fields before any report can be emitted.
    for field in &fields {
        if field.get("classification").and_then(Value::as_str) != Some("mapped") {
            continue;
        }
        let Some(oracle) = field.get("oracle") else { continue };
        let Some(base) = oracle.get("va").and_then(|va| parse_u32_hex_or_decimal(va, "oracle va").ok()) else { continue };
        let width = oracle.get("width").and_then(Value::as_u64).unwrap_or(4) as usize;
        let stride = oracle.get("stride").and_then(Value::as_u64).unwrap_or(width as u64) as usize;
        let elements = match oracle.get("kind").and_then(Value::as_str).unwrap_or("scalar") {
            "object_array" => 2048usize,
            "byte_table" => oracle.get("entries").and_then(Value::as_u64).unwrap_or(0) as usize,
            _ => 1usize,
        };
        for element in 0..elements {
            let va = base.wrapping_add((element * stride) as u32);
            if let Some(region_index) = capture.regions.iter().position(|region| {
                va.checked_sub(region.va)
                    .map(|offset| offset as usize + width <= region.byte_len)
                    .unwrap_or(false)
            }) {
                out.regions[region_index].mapped_bytes += width;
                out.mapped_bytes += width;
            }
        }
    }
    out
}

fn compare_scalar_or_table(
    capture: &OracleCapture,
    payload: &[u8],
    rust: &Value,
    field: &Value,
    tick: i64,
    input_generation: i64,
) -> Result<Option<FieldDifference>, String> {
    let id = field.get("id").and_then(Value::as_str).unwrap_or("unnamed").to_string();
    let rust_path = field.pointer("/rust/path").and_then(Value::as_str).ok_or_else(|| format!("mapped field {id} lacks rust.path"))?;
    let rust_value = value_path(rust, rust_path).ok_or_else(|| format!("required mapped field {id} missing at rust path {rust_path}"))?;
    let oracle = field.get("oracle").ok_or_else(|| format!("mapped field {id} lacks oracle spec"))?;
    let kind = oracle.get("kind").and_then(Value::as_str).unwrap_or("scalar");
    match kind {
        "scalar" => {
            let expected = capture.read_field_value(payload, field, None)?;
            let actual = json_i64(rust_value).ok_or_else(|| format!("rust field {id} is not an integer"))?;
            if expected != actual {
                return Ok(Some(FieldDifference { tick, input_generation, slot: None, field: id, oracle: expected, rust: actual }));
            }
        }
        "byte_table" => {
            let entries = oracle.get("entries").and_then(Value::as_u64).ok_or_else(|| format!("field {id} byte_table lacks entries"))? as usize;
            let rust_array = rust_value.as_array().ok_or_else(|| format!("rust field {id} is not an array"))?;
            if rust_array.len() < entries {
                return Err(format!("required mapped field {id} has {} rust entries, expected {entries}", rust_array.len()));
            }
            for index in 0..entries {
                let expected = capture.read_field_value(payload, field, Some(index))?;
                let actual = json_i64(&rust_array[index]).ok_or_else(|| format!("rust field {id}[{index}] is not an integer"))?;
                if expected != actual {
                    return Ok(Some(FieldDifference { tick, input_generation, slot: Some(index), field: id, oracle: expected, rust: actual }));
                }
            }
        }
        _ => return Err(format!("field {id} kind {kind} is not valid for scalar/table comparison")),
    }
    Ok(None)
}

fn compare_object_array(
    capture: &OracleCapture,
    payload: &[u8],
    rust: &Value,
    field: &Value,
    tick: i64,
    input_generation: i64,
) -> Result<Option<FieldDifference>, String> {
    let id = field.get("id").and_then(Value::as_str).unwrap_or("unnamed").to_string();
    let rust_path = field.pointer("/rust/path").and_then(Value::as_str).ok_or_else(|| format!("mapped field {id} lacks rust.path"))?;
    let rust_array = value_path(rust, rust_path)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("required mapped field {id} missing or not an array at rust path {rust_path}"))?;
    if rust_array.len() < 2048 {
        return Err(format!("required mapped field {id} has {} rust slots, expected 2048", rust_array.len()));
    }
    for slot in 0..2048usize {
        let expected = capture.read_field_value(payload, field, Some(slot))?;
        let actual = json_i64(&rust_array[slot]).ok_or_else(|| format!("rust field {id} slot {slot} is not an integer"))?;
        if expected != actual {
            return Ok(Some(FieldDifference { tick, input_generation, slot: Some(slot), field: id, oracle: expected, rust: actual }));
        }
    }
    Ok(None)
}

/// Compare the mapped fields in an oracle capture against the streaming Rust
/// semantic export. Tick order must be exact; a missing or out-of-order tick is
/// a fail-closed structural error rather than a semantic mismatch.
///
/// `max_ticks` bounds the comparison to the first N capture records, allowing
/// an explicitly scoped prefix comparison. Without a bound the comparison is
/// length-exact: a Rust semantic trace that contains extra rows beyond the
/// capture fails closed, because the two artifacts then cover different tick
/// spans and a clean result would misrepresent the compared span.
pub fn compare_oracle_capture_to_rust(
    capture_root: &Path,
    rust_semantic_jsonl: &Path,
    crosswalk_path: &Path,
    max_ticks: Option<usize>,
) -> Result<BridgeReport, String> {
    let capture = load_oracle_capture(capture_root)?;
    let crosswalk_text = std::fs::read_to_string(crosswalk_path)
        .map_err(|e| format!("read crosswalk {}: {e}", crosswalk_path.display()))?;
    let crosswalk: Value = serde_json::from_str(&crosswalk_text)
        .map_err(|e| format!("parse crosswalk {}: {e}", crosswalk_path.display()))?;
    if crosswalk.get("schema").and_then(Value::as_str) != Some("comanche-gold-oracle-rust-state-crosswalk-v1") {
        return Err("unsupported oracle/Rust crosswalk schema".to_string());
    }
    let supported = crosswalk
        .get("layout_versions")
        .and_then(Value::as_array)
        .map(|versions| versions.iter().filter_map(Value::as_str).any(|version| version == capture.layout_version))
        .unwrap_or(false);
    if !supported {
        return Err(format!("unsupported capture layout {}", capture.layout_version));
    }
    let fields = crosswalk
        .get("fields")
        .and_then(Value::as_array)
        .ok_or_else(|| "crosswalk lacks fields array".to_string())?;
    let mut seen_ids = std::collections::HashSet::new();
    for field in fields {
        let required = field.get("required").and_then(Value::as_bool).unwrap_or(false);
        let classification = field.get("classification").and_then(Value::as_str).unwrap_or("");
        let id = field.get("id").and_then(Value::as_str).unwrap_or("unnamed");
        if required && classification != "mapped" {
            return Err(format!(
                "required crosswalk field {id} is classification {classification}, not mapped"
            ));
        }
        if classification == "mapped" && !seen_ids.insert(id.to_string()) {
            return Err(format!("crosswalk field id {id} is duplicated"));
        }
    }

    let rust_file = File::open(rust_semantic_jsonl)
        .map_err(|e| format!("open Rust semantic trace {}: {e}", rust_semantic_jsonl.display()))?;
    let mut rust_lines = BufReader::new(rust_file).lines();
    let mut ticks_compared = 0usize;
    let mut rust_rows_total = 0usize;
    let oracle_records_total = capture.row_count();
    let compare_rows = max_ticks.map_or(oracle_records_total, |bound| bound.min(oracle_records_total));
    for ordinal in 0..compare_rows {
        let line = loop {
            let Some(line) = rust_lines.next() else {
                return Err(format!("missing Rust semantic tick for oracle ordinal {ordinal}"));
            };
            let line = line.map_err(|e| format!("read Rust semantic trace: {e}"))?;
            if !line.trim().is_empty() {
                break line;
            }
        };
        rust_rows_total += 1;
        let rust: Value = serde_json::from_str(&line).map_err(|e| format!("parse Rust semantic line for ordinal {ordinal}: {e}"))?;
        if rust.get("schema").and_then(Value::as_str) != Some("comanche-gold-rust-semantic-state-v1") {
            return Err(format!("unsupported Rust semantic schema at oracle ordinal {ordinal}"));
        }
        let rust_tick = rust.get("tick").and_then(json_i64).ok_or_else(|| format!("Rust semantic line at ordinal {ordinal} lacks tick"))?;
        let oracle_tick = capture.rows[ordinal].tick;
        if rust_tick != oracle_tick {
            return Err(format!("missing/out-of-order tick: oracle tick {oracle_tick}, Rust tick {rust_tick}"));
        }
        let payload = capture.read_payload(ordinal)?;
        let input_generation = capture.rows[ordinal].input_generation;
        for field in fields {
            if field.get("classification").and_then(Value::as_str) != Some("mapped") {
                continue;
            }
            let kind = field.pointer("/oracle/kind").and_then(Value::as_str).unwrap_or("scalar");
            let difference = match kind {
                "object_array" => compare_object_array(&capture, &payload, &rust, field, oracle_tick, input_generation)?,
                "scalar" | "byte_table" => compare_scalar_or_table(&capture, &payload, &rust, field, oracle_tick, input_generation)?,
                other => return Err(format!("unsupported oracle field kind {other}")),
            };
            if let Some(first) = difference {
                // Drain the remaining trace only to report the true row total;
                // unconsumed rows after an early-exit difference are not
                // "extra" and the length-exactness check does not apply to a
                // comparison that stopped mid-span.
                for line in rust_lines.by_ref() {
                    let line = line.map_err(|e| format!("read Rust semantic trace: {e}"))?;
                    if !line.trim().is_empty() {
                        rust_rows_total += 1;
                    }
                }
                return Ok(BridgeReport {
                    status: "MAPPED-MISMATCH".to_string(),
                    ticks_compared,
                    oracle_records_total,
                    rust_rows_total,
                    max_ticks,
                    first_difference: Some(first),
                    coverage: coverage_summary(&crosswalk, &capture),
                });
            }
        }
        ticks_compared += 1;
    }
    let mut extra_rust_rows = 0usize;
    for line in rust_lines.by_ref() {
        let line = line.map_err(|e| format!("read Rust semantic trace: {e}"))?;
        if !line.trim().is_empty() {
            extra_rust_rows += 1;
        }
    }
    rust_rows_total += extra_rust_rows;
    if max_ticks.is_none() && extra_rust_rows != 0 {
        return Err(format!(
            "Rust semantic trace has {extra_rust_rows} rows beyond the {oracle_records_total} oracle capture records; an unbounded comparison is length-exact, pass a tick bound for a prefix comparison"
        ));
    }
    Ok(BridgeReport {
        status: "MAPPED-MATCH".to_string(),
        ticks_compared,
        oracle_records_total,
        rust_rows_total,
        max_ticks,
        first_difference: None,
        coverage: coverage_summary(&crosswalk, &capture),
    })
}

impl BridgeReport {
    pub fn to_json(&self) -> String {
        let first = self.first_difference.as_ref().map(|diff| {
            format!(
                "{{\"tick\":{},\"input_generation\":{},\"slot\":{},\"field\":\"{}\",\"oracle\":{},\"rust\":{}}}",
                diff.tick,
                diff.input_generation,
                diff.slot.map(|slot| slot.to_string()).unwrap_or_else(|| "null".to_string()),
                diff.field,
                diff.oracle,
                diff.rust,
            )
        }).unwrap_or_else(|| "null".to_string());
        let max_ticks = self
            .max_ticks
            .map(|bound| bound.to_string())
            .unwrap_or_else(|| "null".to_string());
        let regions = self
            .coverage
            .regions
            .iter()
            .map(|region| {
                format!(
                    "{{\"name\":\"{}\",\"va\":\"0x{:08x}\",\"byte_len\":{},\"mapped_bytes\":{}}}",
                    region.name, region.va, region.byte_len, region.mapped_bytes
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"schema\":\"comanche-gold-oracle-rust-bridge-report-v2\",\"status\":\"{}\",\"scope\":\"compares only crosswalk fields classified mapped; captured-but-unknown, oracle-only, rust-missing, and intentionally-excluded lanes are reported in coverage and are never compared\",\"ticks_compared\":{},\"oracle_records_total\":{},\"rust_rows_total\":{},\"max_ticks\":{},\"first_difference\":{},\"coverage\":{{\"mapped_fields\":{},\"captured_but_unknown_fields\":{},\"oracle_only_fields\":{},\"rust_missing_fields\":{},\"intentionally_excluded_fields\":{},\"mapped_ranges\":{},\"partially_mapped_ranges\":{},\"captured_but_unknown_ranges\":{},\"oracle_only_ranges\":{},\"rust_missing_ranges\":{},\"intentionally_excluded_ranges\":{},\"payload_bytes\":{},\"mapped_bytes\":{},\"regions\":[{}]}}}}",
            self.status,
            self.ticks_compared,
            self.oracle_records_total,
            self.rust_rows_total,
            max_ticks,
            first,
            self.coverage.mapped_fields,
            self.coverage.captured_but_unknown_fields,
            self.coverage.oracle_only_fields,
            self.coverage.rust_missing_fields,
            self.coverage.intentionally_excluded_fields,
            self.coverage.mapped_ranges,
            self.coverage.partially_mapped_ranges,
            self.coverage.captured_but_unknown_ranges,
            self.coverage.oracle_only_ranges,
            self.coverage.rust_missing_ranges,
            self.coverage.intentionally_excluded_ranges,
            self.coverage.payload_bytes,
            self.coverage.mapped_bytes,
            regions,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn regions() -> Vec<(&'static str, u32, usize)> {
        vec![
            ("kill_score_bookkeeping", 0x0043a6b0, 0x118),
            ("object_core_arrays", 0x0043b2e0, 0xe800),
            ("neighbor_xsort_tables", 0x00449b70, 0x6038),
            ("object_visibility_ai_arrays", 0x00464580, 0xa800),
            ("object_control_dynamics_arrays", 0x0046ed80, 0x39000),
            ("player_link_slot", 0x004a7d80, 4),
            ("player_tracked_object_index", 0x004a7d8c, 4),
            ("player_object_mapping_table", 0x004a7d90, 0x28),
            ("player_control_scalars", 0x004a7ed0, 8),
            ("radio_voice_cooldowns", 0x004ac9f0, 8),
            ("flight_model_state", 0x004aa190, 0x6c0),
            ("input_control_state", 0x004acd08, 0x18),
            ("target_memory_state", 0x004adb14, 0x694),
            ("active_message_countdown", 0x004aedbc, 4),
            ("active_message_token", 0x004aee14, 4),
            ("sim_core_globals", 0x00449aec, 0x84),
            ("wind_state", 0x00455c2c, 0x14),
            ("trigger_runtime", 0x00460b20, 0x2100),
            ("playback_clocks", 0x004b7f78, 9),
        ]
    }

    fn payload_len() -> usize {
        regions().iter().map(|(_, _, len)| *len).sum()
    }

    fn set_u32(payload: &mut Vec<u8>, va: u32, value: u32) {
        let mut offset = 0usize;
        for (_, base, len) in regions() {
            if va >= base && va + 4 <= base + len as u32 {
                let at = offset + (va - base) as usize;
                payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
                return;
            }
            offset += len;
        }
        panic!("va outside test layout");
    }

    fn write_test_capture(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        let mut offset = 0usize;
        let region_json = regions().iter().map(|(name, va, len)| {
            let row = format!("{{\"name\":\"{name}\",\"va\":\"0x{va:08x}\",\"byte_len\":{len}}}");
            offset += len;
            row
        }).collect::<Vec<_>>().join(",");
        let manifest = format!(
            "{{\"schema\":\"comanche-gold-oracle-capture-manifest-v4\",\"simulation_layout\":{{\"layout_version\":\"oracle-simulation-layout-v4\",\"regions\":[{}]}}}}",
            region_json
        );
        std::fs::write(root.join("manifest.json"), manifest).unwrap();
        let mut chunk = Vec::new();
        let mut index = String::new();
        for ordinal in 0..2u32 {
            let mut payload = vec![0u8; payload_len()];
            for va in [0x0048ad80, 0x0048cd80] {
                for slot in 0..2048u32 {
                    set_u32(&mut payload, va + slot * 4, u32::MAX);
                }
            }
            let byte_offset = chunk.len();
            chunk.extend_from_slice(b"CGST");
            chunk.extend_from_slice(&1u32.to_le_bytes());
            chunk.extend_from_slice(&ordinal.to_le_bytes());
            chunk.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            chunk.extend_from_slice(&ordinal.to_le_bytes());
            chunk.extend_from_slice(&0u32.to_le_bytes());
            chunk.extend_from_slice(&payload);
            index.push_str(&format!(
                "{{\"ordinal\":{},\"tick\":{},\"input_generation\":0,\"payload_len\":{},\"chunk\":{{\"chunk_file\":\"simulation-000000.bin\",\"byte_offset\":{}}}}}\n",
                ordinal, ordinal, payload.len(), byte_offset
            ));
        }
        std::fs::write(root.join("simulation-000000.bin"), chunk).unwrap();
        std::fs::write(root.join("simulation-ticks.index.jsonl"), index).unwrap();
    }

    fn rust_line_filtered(tick: i64, omit: &[&str]) -> String {
        let mut object = String::new();
        for name in [
            "active_flags", "x", "z", "altitude", "hit_points", "vx", "vz", "vy", "pitch", "yaw", "roll",
            "route_waypoint", "control_state", "rotor_rail", "descent", "yaw_rate", "gear_channel", "lift",
            "control0", "control1", "control2", "control3", "control4", "control5", "control6", "control7",
        ] {
            if omit.contains(&name) {
                continue;
            }
            object.push_str(&format!("\"{}\":{},", name, serde_json::json!(vec![0i64; 2048])));
        }
        for name in ["target_link", "previous_target_link"] {
            if omit.contains(&name) {
                continue;
            }
            object.push_str(&format!("\"{}\":{},", name, serde_json::json!(vec![-1i64; 2048])));
        }
        object.pop();
        format!(
            "{{\"schema\":\"comanche-gold-rust-semantic-state-v1\",\"tick\":{},\"input_generation\":0,\"objects\":{{{}}},\"globals\":{{\"shared_rng\":0,\"wind_x\":0,\"wind_z\":0,\"wind_direction\":0,\"wind_strength\":0,\"wind_jitter\":0,\"trigger_pend_arming_timer\":0,\"trigger_target_slot_cache\":0,\"trigger_edge_fired\":{}}}}}\n",
            tick,
            object,
            serde_json::json!(vec![0i64; 128]),
        )
    }

    fn rust_line(tick: i64) -> String {
        rust_line_filtered(tick, &[])
    }

    fn fixture() -> PathBuf {
        std::env::temp_dir().join(format!("cg-oracle-bridge-test-{}", std::process::id()))
    }

    fn crosswalk_json() -> String {
        let mut fields = String::new();
        fields.push_str(r#"{"id":"object.x","classification":"mapped","required":true,"oracle":{"kind":"object_array","va":"0x0043f2e0","stride":4,"width":4,"signed":true},"rust":{"path":"objects.x"},"encoding":"fixed_q16_i32"},"#);
        fields.push_str(r#"{"id":"object.z","classification":"mapped","required":true,"oracle":{"kind":"object_array","va":"0x004412e0","stride":4,"width":4,"signed":true},"rust":{"path":"objects.z"},"encoding":"fixed_q16_i32"},"#);
        fields.push_str(r#"{"id":"object.lift","classification":"mapped","required":true,"oracle":{"kind":"object_array","va":"0x00494d80","stride":4,"width":4,"signed":true},"rust":{"path":"objects.lift"},"encoding":"i32_lift_or_forward_speed"},"#);
        for index in 0..8 {
            fields.push_str(&format!(
                "{{\"id\":\"object.control{index}\",\"classification\":\"mapped\",\"required\":true,\"oracle\":{{\"kind\":\"object_array\",\"va\":\"0x{:08x}\",\"stride\":8,\"width\":1,\"signed\":false}},\"rust\":{{\"path\":\"objects.control{index}\"}},\"encoding\":\"u8_control_record_byte{index}\"}},",
                0x0046ed80 + index,
            ));
        }
        fields.push_str(r#"{"id":"object.owner_link","classification":"rust-missing","required":false,"oracle":{"kind":"object_array","va":"0x0049ed80","stride":4,"width":4,"signed":true},"encoding":"raw_slot_or_minus_one_i32"}"#);
        format!(
            "{{\"schema\":\"comanche-gold-oracle-rust-state-crosswalk-v1\",\"layout_versions\":[\"oracle-simulation-layout-v4\"],\"fields\":[{fields}],\"coverage\":[]}}"
        )
    }

    fn write_fixture(name: &str, trace_lines: &[String]) -> (PathBuf, PathBuf, PathBuf) {
        let root = fixture().join(name);
        let _ = std::fs::remove_dir_all(&root);
        let capture = root.join("capture");
        write_test_capture(&capture);
        let trace = root.join("rust.jsonl");
        let mut file = File::create(&trace).unwrap();
        for line in trace_lines {
            file.write_all(line.as_bytes()).unwrap();
        }
        let crosswalk = root.join("crosswalk.json");
        std::fs::write(&crosswalk, crosswalk_json()).unwrap();
        (capture, trace, crosswalk)
    }

    #[test]
    fn zeroed_fixture_matches() {
        let (capture, trace, crosswalk) = write_fixture("match", &[rust_line(0), rust_line(1)]);
        let report = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap();
        assert_eq!(report.status, "MAPPED-MATCH");
        assert_eq!(report.ticks_compared, 2);
        assert_eq!(report.oracle_records_total, 2);
        assert_eq!(report.rust_rows_total, 2);
        assert_eq!(report.max_ticks, None);
    }

    #[test]
    fn missing_tick_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture("missing-tick", &[rust_line(0)]);
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("missing Rust semantic tick"), "{error}");
    }

    #[test]
    fn altered_entity_field_locates_slot_and_tick() {
        let mut line0 = rust_line(0);
        let mut line1 = rust_line(1);
        line1 = line1.replacen("\"x\":[0", "\"x\":[1", 1);
        let (capture, trace, crosswalk) = write_fixture("altered-entity", &[std::mem::take(&mut line0), line1]);
        let report = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap();
        let first = report.first_difference.expect("difference");
        assert_eq!(report.status, "MAPPED-MISMATCH");
        assert_eq!(first.tick, 1);
        assert_eq!(first.slot, Some(0));
        assert_eq!(first.field, "object.x");
        assert_eq!(first.oracle, 0);
        assert_eq!(first.rust, 1);
    }

    #[test]
    fn slot_reuse_residue_difference_reports_raw_slot() {
        let line0 = rust_line(0);
        let mut line1 = rust_line(1);
        let needle = "\"x\":[0,0,0,0,0,0,0,0";
        line1 = line1.replacen(needle, "\"x\":[0,0,0,0,0,0,0,9", 1);
        let (capture, trace, crosswalk) = write_fixture("slot-reuse", &[line0, line1]);
        let report = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap();
        let first = report.first_difference.expect("difference");
        assert_eq!(first.tick, 1);
        assert_eq!(first.slot, Some(7));
        assert_eq!(first.field, "object.x");
        assert_eq!(first.oracle, 0);
        assert_eq!(first.rust, 9);
    }

    #[test]
    fn required_unmapped_field_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture("required-unmapped", &[rust_line(0), rust_line(1)]);
        let mut text = std::fs::read_to_string(&crosswalk).unwrap();
        text = text.replacen(
            "{\"id\":\"object.owner_link\",\"classification\":\"rust-missing\",\"required\":false",
            "{\"id\":\"object.owner_link\",\"classification\":\"rust-missing\",\"required\":true",
            1,
        );
        std::fs::write(&crosswalk, text).unwrap();
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("required crosswalk field object.owner_link"), "{error}");
    }

    #[test]
    fn extra_rust_rows_fail_closed_unbounded() {
        let (capture, trace, crosswalk) =
            write_fixture("extra-rows", &[rust_line(0), rust_line(1), rust_line(2)]);
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("beyond the 2 oracle capture records"), "{error}");
    }

    #[test]
    fn bounded_prefix_comparison_allows_extra_rust_rows() {
        let (capture, trace, crosswalk) =
            write_fixture("bounded-prefix", &[rust_line(0), rust_line(1), rust_line(2)]);
        let report =
            compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, Some(1)).unwrap();
        assert_eq!(report.status, "MAPPED-MATCH");
        assert_eq!(report.ticks_compared, 1);
        assert_eq!(report.oracle_records_total, 2);
        assert_eq!(report.rust_rows_total, 3);
        assert_eq!(report.max_ticks, Some(1));
    }

    #[test]
    fn bounded_comparison_still_reports_first_difference() {
        let line0 = rust_line(0);
        let mut line1 = rust_line(1);
        line1 = line1.replacen("\"lift\":[0", "\"lift\":[5", 1);
        let (capture, trace, crosswalk) = write_fixture("bounded-mismatch", &[line0, line1]);
        let report =
            compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, Some(2)).unwrap();
        let first = report.first_difference.expect("difference");
        assert_eq!(report.status, "MAPPED-MISMATCH");
        assert_eq!(first.tick, 1);
        assert_eq!(first.field, "object.lift");
    }

    #[test]
    fn missing_mapped_rust_field_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture(
            "missing-rust-field",
            &[rust_line_filtered(0, &["lift"]), rust_line(1)],
        );
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("required mapped field object.lift missing"), "{error}");
    }

    #[test]
    fn crosswalk_va_outside_capture_layout_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture("va-outside", &[rust_line(0), rust_line(1)]);
        let text = std::fs::read_to_string(&crosswalk).unwrap();
        let text = text.replacen("\"va\":\"0x0043f2e0\"", "\"va\":\"0x00000010\"", 1);
        std::fs::write(&crosswalk, text).unwrap();
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("outside the declared capture layout"), "{error}");
    }

    #[test]
    fn unknown_oracle_field_kind_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture("unknown-kind", &[rust_line(0), rust_line(1)]);
        let text = std::fs::read_to_string(&crosswalk).unwrap();
        let text = text.replacen(
            "\"id\":\"object.x\",\"classification\":\"mapped\",\"required\":true,\"oracle\":{\"kind\":\"object_array\"",
            "\"id\":\"object.x\",\"classification\":\"mapped\",\"required\":true,\"oracle\":{\"kind\":\"mystery\"",
            1,
        );
        std::fs::write(&crosswalk, text).unwrap();
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("unsupported oracle field kind mystery"), "{error}");
    }

    #[test]
    fn duplicate_mapped_field_id_fails_closed() {
        let (capture, trace, crosswalk) = write_fixture("dup-id", &[rust_line(0), rust_line(1)]);
        let text = std::fs::read_to_string(&crosswalk).unwrap();
        let text = text.replacen("\"id\":\"object.z\"", "\"id\":\"object.x\"", 1);
        std::fs::write(&crosswalk, text).unwrap();
        let error = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap_err();
        assert!(error.contains("crosswalk field id object.x is duplicated"), "{error}");
    }

    #[test]
    fn nonmonotonic_capture_index_fails_closed() {
        let (capture, _trace, _crosswalk) = write_fixture("nonmonotonic", &[rust_line(0), rust_line(1)]);
        let index_path = capture.join("simulation-ticks.index.jsonl");
        let text = std::fs::read_to_string(&index_path).unwrap();
        let text = text.replacen("\"tick\":1", "\"tick\":0", 1);
        std::fs::write(&index_path, text).unwrap();
        let error = load_oracle_capture(&capture).unwrap_err();
        assert!(error.contains("not strictly increasing"), "{error}");
    }

    #[test]
    fn coverage_reports_mapped_bytes_per_region() {
        let (capture, trace, crosswalk) = write_fixture("coverage", &[rust_line(0), rust_line(1)]);
        let report = compare_oracle_capture_to_rust(&capture, &trace, &crosswalk, None).unwrap();
        let coverage = &report.coverage;
        let payload: usize = coverage.regions.iter().map(|region| region.byte_len).sum();
        assert_eq!(coverage.payload_bytes, payload);
        assert!(coverage.mapped_bytes > 0);
        assert!(coverage.mapped_bytes < coverage.payload_bytes);
        let region_mapped: usize = coverage.regions.iter().map(|region| region.mapped_bytes).sum();
        assert_eq!(region_mapped, coverage.mapped_bytes);
        // Every mapped field lives inside exactly one captured region, so the
        // per-region byte accounting must equal the mapped total.
        let core = coverage
            .regions
            .iter()
            .find(|region| region.name == "object_control_dynamics_arrays")
            .expect("control dynamics region");
        // control0..7 (8x2048) + 13 i32 lanes + descent/yaw_rate + links + rails
        assert!(core.mapped_bytes > 8 * 2048);
    }
}
