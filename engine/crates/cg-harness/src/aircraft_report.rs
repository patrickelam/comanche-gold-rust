//! Aircraft-lane replay trace summaries and oracle/Rust comparison.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const COMPARE_FIELDS: [&str; 19] = [
    "x",
    "z",
    "altitude",
    "vx",
    "vz",
    "vy",
    "yaw",
    "pitch",
    "roll",
    "rotor_rail",
    "rotor_moving",
    "ground_contact",
    "gear_offset",
    "lift",
    "c0",
    "c1",
    "c2",
    "c3",
    "c6",
];

fn load_jsonl(text: &str) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        rows.push(
            serde_json::from_str(line).map_err(|err| format!("JSONL line {}: {err}", index + 1))?,
        );
    }
    Ok(rows)
}

fn int_value(value: Option<&Value>) -> Option<i64> {
    value.and_then(|value| value.as_i64().or_else(|| value.as_u64().map(|v| v as i64)))
}

fn rust_aircraft(row: &Value) -> BTreeMap<i64, Map<String, Value>> {
    let mut result = BTreeMap::new();
    for item in row
        .get("aircraft")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let mut mapped = Map::new();
        for (target, source) in [
            ("x", "x"),
            ("z", "z"),
            ("altitude", "alt"),
            ("vx", "vx"),
            ("vz", "vz"),
            ("vy", "vy"),
            ("yaw", "yaw"),
            ("pitch", "pitch"),
            ("roll", "roll"),
            ("rotor_rail", "rr"),
            ("rotor_moving", "rm"),
            ("ground_contact", "gc"),
        ] {
            if let Some(value) = item.get(source) {
                mapped.insert(target.to_string(), value.clone());
            }
        }
        if let Some(value) = item.get("go") {
            mapped.insert("gear_offset".to_string(), value.clone());
        }
        for field in ["lift", "c0", "c1", "c2", "c3", "c6"] {
            if let Some(value) = item.get(field) {
                mapped.insert(field.to_string(), value.clone());
            }
        }
        if let Some(index) = int_value(item.get("i")) {
            result.insert(index, mapped);
        }
    }
    result
}

fn oracle_aircraft(row: &Value) -> BTreeMap<i64, Map<String, Value>> {
    let mut result = BTreeMap::new();
    for item in row
        .get("aircraft")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let (Some(index), Some(object)) = (int_value(item.get("index")), item.as_object()) {
            result.insert(index, object.clone());
        }
    }
    result
}

fn normalized(field: &str, value: &Value) -> Option<i64> {
    let value = int_value(Some(value))?;
    if matches!(field, "yaw" | "pitch" | "roll") {
        Some((value as u32) as i64)
    } else {
        Some(value)
    }
}

fn rows_by_tick(
    text: &str,
    key: &str,
    start: i64,
    stop: i64,
    stride: i64,
) -> Result<BTreeMap<i64, Value>, String> {
    let mut rows = BTreeMap::new();
    for row in load_jsonl(text)? {
        if let Some(tick) = int_value(row.get(key)) {
            if tick >= start && tick <= stop && stride != 0 && tick % stride == 0 {
                rows.insert(tick, row);
            }
        }
    }
    Ok(rows)
}

fn transitions(
    rows: &BTreeMap<i64, Value>,
    ticks: &[i64],
    rust: bool,
    index: i64,
    field: &str,
) -> Vec<Value> {
    let mut out = Vec::new();
    let mut previous: Option<i64> = None;
    for tick in ticks {
        let row = &rows[tick];
        let aircraft = if rust {
            rust_aircraft(row)
        } else {
            oracle_aircraft(row)
        };
        let Some(item) = aircraft.get(&index) else {
            continue;
        };
        let Some(value) = item.get(field).and_then(|value| int_value(Some(value))) else {
            continue;
        };
        if previous != Some(value) {
            out.push(json!({"tick": tick, "value": value}));
            previous = Some(value);
        }
    }
    out.truncate(10);
    out
}

pub fn compare_aircraft_jsonl(
    rust_text: &str,
    oracle_text: &str,
    start: i64,
    stop: i64,
    stride: i64,
) -> Result<String, String> {
    let rust_rows = rows_by_tick(rust_text, "tick", start, stop, stride)?;
    let oracle_rows = rows_by_tick(oracle_text, "mission_tick", start, stop, stride)?;
    let ticks: Vec<i64> = rust_rows
        .keys()
        .filter(|tick| oracle_rows.contains_key(*tick))
        .copied()
        .collect();
    if ticks.is_empty() {
        return Err("no overlapping aircraft trace ticks".to_string());
    }
    let mut object_indices = BTreeSet::new();
    for tick in &ticks {
        object_indices.extend(rust_aircraft(&rust_rows[tick]).keys().copied());
        object_indices.extend(oracle_aircraft(&oracle_rows[tick]).keys().copied());
    }

    let mut transition_reports = Vec::new();
    let mut object_reports = Vec::new();
    let mut any_mismatch = false;
    for index in object_indices {
        let oracle_gc = transitions(&oracle_rows, &ticks, false, index, "ground_contact");
        let rust_gc = transitions(&rust_rows, &ticks, true, index, "ground_contact");
        transition_reports.push(json!({
            "object": index,
            "oracle": oracle_gc,
            "rust": rust_gc,
        }));

        let mut fields = Vec::new();
        for field in COMPARE_FIELDS {
            let mut mismatches = Vec::new();
            let mut exact = 0usize;
            let mut compared = 0usize;
            for tick in &ticks {
                let oracle_item = oracle_aircraft(&oracle_rows[tick]);
                let rust_item = rust_aircraft(&rust_rows[tick]);
                let (Some(oracle_item), Some(rust_item)) =
                    (oracle_item.get(&index), rust_item.get(&index))
                else {
                    continue;
                };
                let Some(rust_value) = rust_item.get(field) else {
                    continue;
                };
                let control_name = format!("control{}", &field[1..]);
                let oracle_value =
                    if field.starts_with('c') && oracle_item.contains_key(&control_name) {
                        oracle_item.get(&control_name)
                    } else {
                        oracle_item.get(field)
                    };
                let Some(oracle_value) = oracle_value else {
                    continue;
                };
                let (Some(oracle_value), Some(rust_value)) = (
                    normalized(field, oracle_value),
                    normalized(field, rust_value),
                ) else {
                    continue;
                };
                compared += 1;
                if oracle_value == rust_value {
                    exact += 1;
                } else {
                    mismatches.push(json!({
                        "tick": tick,
                        "oracle": oracle_value,
                        "rust": rust_value,
                        "delta": rust_value - oracle_value,
                    }));
                }
            }
            let first = mismatches.first().cloned().unwrap_or(Value::Null);
            let mut worst = Value::Null;
            let mut worst_abs = -1i64;
            for mismatch in &mismatches {
                let delta = mismatch["delta"].as_i64().unwrap_or(0);
                if delta.abs() > worst_abs {
                    worst_abs = delta.abs();
                    worst = mismatch.clone();
                }
            }
            if !mismatches.is_empty() {
                any_mismatch = true;
            }
            fields.push(json!({
                "field": field,
                "compared": compared,
                "exact": exact,
                "mismatch_count": mismatches.len(),
                "first": first,
                "worst": worst,
                "samples": mismatches.into_iter().take(8).collect::<Vec<_>>(),
            }));
        }
        object_reports.push(json!({"object": index, "fields": fields}));
    }

    Ok(serde_json::to_string(&json!({
        "compared_checkpoints": ticks.len(),
        "first_tick": ticks[0],
        "last_tick": ticks[ticks.len() - 1],
        "ground_contact_transitions": transition_reports,
        "objects": object_reports,
        "any_mismatch": any_mismatch,
    }))
    .expect("aircraft comparison JSON serialization cannot fail"))
}

pub fn aircraft_summary_jsonl(
    trace_text: &str,
    start: i64,
    stop: i64,
    stride: i64,
) -> Result<String, String> {
    let rows = rows_by_tick(trace_text, "tick", start, stop, stride)?;
    let ticks: Vec<Value> = rows
        .iter()
        .map(|(tick, row)| {
            json!({
                "tick": tick,
                "count": row.get("aircraft").and_then(Value::as_array).map_or(0, Vec::len),
                "aircraft": row.get("aircraft").cloned().unwrap_or_else(|| json!([])),
            })
        })
        .collect();
    Ok(serde_json::to_string(&json!({"ticks": ticks}))
        .expect("aircraft summary JSON serialization cannot fail"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aircraft_comparison_maps_rust_fields() {
        let rust = "{\"tick\":12,\"aircraft\":[{\"i\":3,\"x\":1,\"z\":2,\"alt\":3,\"vx\":0,\"vz\":0,\"vy\":0,\"yaw\":0,\"pitch\":0,\"roll\":0,\"rr\":4,\"rm\":1,\"gc\":0}]}\n";
        let oracle = "{\"mission_tick\":12,\"aircraft\":[{\"index\":3,\"x\":1,\"z\":2,\"altitude\":3,\"vx\":0,\"vz\":0,\"vy\":0,\"yaw\":0,\"pitch\":0,\"roll\":0,\"rotor_rail\":4,\"rotor_moving\":1,\"ground_contact\":0}]}\n";
        let report = compare_aircraft_jsonl(rust, oracle, 0, 12, 12).unwrap();
        assert!(report.contains("\"any_mismatch\":false"));
        assert!(report.contains("\"compared_checkpoints\":1"));
    }

    #[test]
    fn aircraft_summary_counts_rows() {
        let trace = "{\"tick\":12,\"aircraft\":[{\"i\":1}]}\n";
        let report = aircraft_summary_jsonl(trace, 0, 12, 12).unwrap();
        assert!(report.contains("\"count\":1"));
    }
}
