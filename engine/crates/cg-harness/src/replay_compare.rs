//! Oracle/Rust replay checkpoint comparison.
//!
//! Rows join by mission tick rather than capture index. Oracle traces expose
//! flat checkpoint fields; Rust traces expose the nested player/wind state
//! emitted by the replay runner.

use serde_json::Value;
use std::collections::BTreeMap;

pub const COMPARISON_FIELDS: [&str; 31] = [
    "mission_tick",
    "rng",
    "x",
    "z",
    "altitude",
    "vx",
    "vz",
    "vy",
    "yaw",
    "pitch",
    "roll",
    "yaw_rate",
    "rotor_rail",
    "gear_rail",
    "stores_rail",
    "lift",
    "rotor_output",
    "collective",
    "airspeed",
    "sideslip",
    "gear_offset",
    "clearance",
    "previous_clearance",
    "altitude_target",
    "descent",
    "stress",
    "wind_x",
    "wind_z",
    "wind_direction",
    "wind_strength",
    "wind_jitter",
];

fn rust_field_path(field: &str) -> Option<&'static [&'static str]> {
    match field {
        "mission_tick" => Some(&["tick"]),
        "rng" => Some(&["wind_rng"]),
        "x" => Some(&["player", "x"]),
        "z" => Some(&["player", "z"]),
        "altitude" => Some(&["player", "altitude"]),
        "vx" => Some(&["player", "vx"]),
        "vz" => Some(&["player", "vz"]),
        "vy" => Some(&["player", "vy"]),
        "yaw" => Some(&["player", "yaw"]),
        "pitch" => Some(&["player", "pitch"]),
        "roll" => Some(&["player", "roll"]),
        "yaw_rate" => Some(&["player", "yaw_rate"]),
        "rotor_rail" => Some(&["player", "rotor_rail"]),
        "gear_rail" => Some(&["player", "gear_channel"]),
        "stores_rail" => Some(&["stores_channel"]),
        "lift" => Some(&["player", "lift"]),
        "rotor_output" => Some(&["player", "rotor_output"]),
        "collective" => Some(&["player", "collective_accum"]),
        "airspeed" => Some(&["player", "airspeed"]),
        "sideslip" => Some(&["player", "sideslip"]),
        "gear_offset" => Some(&["player", "gear_offset"]),
        "clearance" => Some(&["player", "agl"]),
        "previous_clearance" => Some(&["player", "previous_clearance"]),
        "altitude_target" => Some(&["player", "target"]),
        "descent" => Some(&["player", "descent"]),
        "stress" => Some(&["player", "stress"]),
        "wind_x" => Some(&["wind_x"]),
        "wind_z" => Some(&["wind_z"]),
        "wind_direction" => Some(&["wind_direction"]),
        "wind_strength" => Some(&["wind_strength"]),
        "wind_jitter" => Some(&["wind_jitter"]),
        _ => None,
    }
}

fn wrapping_field(field: &str) -> bool {
    matches!(field, "yaw" | "pitch" | "roll")
}

fn signed32(value: i64) -> i64 {
    let value = value as u32;
    if value & (1 << 31) != 0 {
        value as i64 - (1_i64 << 32)
    } else {
        value as i64
    }
}

fn numeric_value(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().map(|v| v as i64))
        .or_else(|| value.as_f64().map(|v| v as i64))
}

fn normalize(field: &str, value: Option<&Value>) -> Option<i64> {
    let value = numeric_value(value?)?;
    if wrapping_field(field) {
        Some(signed32(value))
    } else {
        Some(value)
    }
}

fn delta(field: &str, oracle: i64, rust: i64) -> i64 {
    if wrapping_field(field) {
        signed32(oracle - rust)
    } else {
        rust - oracle
    }
}

fn rust_value<'a>(row: &'a Value, field: &str) -> Option<&'a Value> {
    let mut value = row;
    let mut nested = true;
    for part in rust_field_path(field)? {
        match value.get(*part) {
            Some(next) => value = next,
            None => {
                nested = false;
                break;
            }
        }
    }
    if nested {
        Some(value)
    } else {
        // Oracle-format captures are flat. Supporting them on the right side
        // lets the same canonical comparator perform oracle/oracle baseline
        // comparisons without a second field-mapping implementation.
        row.get(field)
    }
}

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

fn row_tick(row: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|key| row.get(*key))
        .and_then(numeric_value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldMismatch {
    pub tick: i64,
    pub oracle: i64,
    pub rust: i64,
    pub delta: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldComparison {
    pub field: String,
    pub compared_count: usize,
    pub exact_count: usize,
    pub mismatch_count: usize,
    pub first: Option<FieldMismatch>,
    pub worst: Option<FieldMismatch>,
    pub samples: Vec<FieldMismatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameDetail {
    pub tick: i64,
    pub oracle_present: bool,
    pub rust_present: bool,
    pub entries: Vec<FrameDetailEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameDetailEntry {
    pub field: String,
    pub oracle: i64,
    pub rust: i64,
    pub delta: i64,
    pub mismatch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointComparison {
    pub compared_checkpoint_count: usize,
    pub first_tick: i64,
    pub last_tick: i64,
    pub mismatching_field_count: usize,
    pub field_count: usize,
    pub fields: Vec<FieldComparison>,
    pub detail_frames: Vec<FrameDetail>,
}

pub fn compare_replay_checkpoints_jsonl(
    oracle_text: &str,
    rust_text: &str,
    sample_limit: usize,
    detail_ticks: &[i64],
    rust_tick_offset: i64,
) -> Result<CheckpointComparison, String> {
    let mut oracle_rows = BTreeMap::<i64, Value>::new();
    for row in load_jsonl(oracle_text)? {
        if let Some(tick) = row_tick(&row, &["mission_tick", "frame"]) {
            oracle_rows.insert(tick, row);
        }
    }
    let mut rust_rows = BTreeMap::<i64, Value>::new();
    for row in load_jsonl(rust_text)? {
        if let Some(tick) = row_tick(&row, &["tick", "mission_tick", "frame"]) {
            rust_rows.insert(tick + rust_tick_offset, row);
        }
    }
    let ticks: Vec<i64> = oracle_rows
        .keys()
        .filter(|tick| rust_rows.contains_key(*tick))
        .copied()
        .collect();
    if ticks.is_empty() {
        return Err(
            "no matching mission ticks; regenerate traces with the same checkpoint stride"
                .to_string(),
        );
    }

    let mut detail_frames = Vec::new();
    for &tick in detail_ticks {
        let oracle = oracle_rows.get(&tick);
        let rust = rust_rows.get(&tick);
        let mut entries = Vec::new();
        if let (Some(oracle), Some(rust)) = (oracle, rust) {
            for field in COMPARISON_FIELDS {
                let (Some(ov), Some(rv)) = (
                    normalize(field, oracle.get(field)),
                    normalize(field, rust_value(rust, field)),
                ) else {
                    continue;
                };
                let difference = delta(field, ov, rv);
                entries.push(FrameDetailEntry {
                    field: field.to_string(),
                    oracle: ov,
                    rust: rv,
                    delta: difference,
                    mismatch: difference != 0,
                });
            }
        }
        detail_frames.push(FrameDetail {
            tick,
            oracle_present: oracle.is_some(),
            rust_present: rust.is_some(),
            entries,
        });
    }

    let mut fields = Vec::new();
    for field in COMPARISON_FIELDS {
        let mut compared_count = 0usize;
        let mut exact_count = 0usize;
        let mut mismatches = Vec::new();
        for &tick in &ticks {
            let oracle = &oracle_rows[&tick];
            let rust = &rust_rows[&tick];
            let (Some(ov), Some(rv)) = (
                normalize(field, oracle.get(field)),
                normalize(field, rust_value(rust, field)),
            ) else {
                continue;
            };
            compared_count += 1;
            let difference = delta(field, ov, rv);
            if difference == 0 {
                exact_count += 1;
            } else {
                mismatches.push(FieldMismatch {
                    tick,
                    oracle: ov,
                    rust: rv,
                    delta: difference,
                });
            }
        }
        let first = mismatches.first().cloned();
        let mut worst: Option<FieldMismatch> = None;
        for mismatch in &mismatches {
            if worst
                .as_ref()
                .is_none_or(|current| mismatch.delta.abs() > current.delta.abs())
            {
                worst = Some(mismatch.clone());
            }
        }
        fields.push(FieldComparison {
            field: field.to_string(),
            compared_count,
            exact_count,
            mismatch_count: mismatches.len(),
            first,
            worst,
            samples: mismatches.into_iter().take(sample_limit).collect(),
        });
    }
    let mismatching_field_count = fields
        .iter()
        .filter(|field| field.mismatch_count != 0)
        .count();

    Ok(CheckpointComparison {
        compared_checkpoint_count: ticks.len(),
        first_tick: ticks[0],
        last_tick: *ticks.last().unwrap(),
        mismatching_field_count,
        field_count: fields.len(),
        fields,
        detail_frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oracle_row(tick: i64, x: i64, yaw: i64, rng: i64) -> String {
        format!(
            "{{\"mission_tick\":{tick},\"rng\":{rng},\"x\":{x},\"yaw\":{yaw},\"wind_jitter\":1}}\n"
        )
    }

    fn rust_row(tick: i64, x: i64, yaw: i64, rng: i64) -> String {
        format!(
            "{{\"tick\":{tick},\"wind_rng\":{rng},\"player\":{{\"x\":{x},\"yaw\":{yaw}}},\"wind_jitter\":1}}\n"
        )
    }

    #[test]
    fn comparison_joins_by_tick_and_reports_wrapping_yaw() {
        let oracle = oracle_row(1, 10, -1, 7) + &oracle_row(2, 12, 5, 8);
        let rust = rust_row(1, 10, 0xffff_ffffu32 as i64, 7) + &rust_row(2, 13, 5, 8);
        let report = compare_replay_checkpoints_jsonl(&oracle, &rust, 4, &[2], 0).unwrap();
        assert_eq!(report.compared_checkpoint_count, 2);
        let yaw = report
            .fields
            .iter()
            .find(|field| field.field == "yaw")
            .unwrap();
        assert_eq!(yaw.mismatch_count, 0);
        let x = report
            .fields
            .iter()
            .find(|field| field.field == "x")
            .unwrap();
        assert_eq!(x.mismatch_count, 1);
        assert_eq!(x.first.as_ref().unwrap().tick, 2);
        assert_eq!(x.first.as_ref().unwrap().delta, 1);
        assert_eq!(report.detail_frames.len(), 1);
    }

    #[test]
    fn comparison_rejects_disjoint_ticks() {
        let err = compare_replay_checkpoints_jsonl(
            &oracle_row(1, 0, 0, 0),
            &rust_row(2, 0, 0, 0),
            4,
            &[],
            0,
        )
        .unwrap_err();
        assert!(err.contains("no matching mission ticks"));
    }
}
