//! Shared-RNG stream position comparison for replay diagnostics.

use crate::rng::{rng_invert_step, rng_step};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn load_rows(text: &str, tick_key: &str, rng_key: &str) -> Result<BTreeMap<i64, u32>, String> {
    let mut rows = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: Value =
            serde_json::from_str(line).map_err(|err| format!("JSONL line {}: {err}", index + 1))?;
        let tick = row.get(tick_key).and_then(Value::as_i64);
        let rng = row
            .get(rng_key)
            .and_then(|value| value.as_u64().or_else(|| value.as_i64().map(|v| v as u64)));
        if let (Some(tick), Some(rng)) = (tick, rng) {
            rows.insert(tick, rng as u32);
        }
    }
    Ok(rows)
}

fn count_positions(seed: u32, targets: &BTreeMap<i64, u32>, limit: usize) -> BTreeMap<i64, usize> {
    let mut positions = BTreeMap::new();
    let mut by_state: BTreeMap<u32, Vec<i64>> = BTreeMap::new();
    for (&tick, &state) in targets {
        by_state.entry(state).or_default().push(tick);
    }
    let mut pending: BTreeMap<i64, u32> = targets.clone();
    let mut state = seed;
    for count in 0..=limit {
        if let Some(ticks) = by_state.get(&state) {
            for &tick in ticks {
                if pending.remove(&tick).is_some() {
                    positions.insert(tick, count);
                }
            }
            if pending.is_empty() {
                break;
            }
        }
        state = rng_step(state);
    }
    positions
}

fn deltas(positions: &BTreeMap<i64, usize>) -> BTreeMap<i64, i64> {
    let mut out = BTreeMap::new();
    let mut previous_count = None;
    for (&tick, &count) in positions {
        if let Some(previous) = previous_count {
            out.insert(tick, count as i64 - previous);
        }
        previous_count = Some(count as i64);
    }
    out
}

fn histogram(values: impl Iterator<Item = i64>) -> BTreeMap<i64, usize> {
    let mut out = BTreeMap::new();
    for value in values {
        *out.entry(value).or_insert(0) += 1;
    }
    out
}

/// Compare oracle and Rust shared-RNG stream positions. `rust_seed_back`
/// reproduces the diagnostic workflow of starting Rust a fixed number of
/// stream steps before the oracle seed.
pub fn compare_rng_streams_jsonl(
    oracle_text: &str,
    rust_text: &str,
    seed: u32,
    rust_seed_back: usize,
    limit: usize,
    row_limit: usize,
) -> Result<String, String> {
    let oracle_values = load_rows(oracle_text, "mission_tick", "rng")?;
    let rust_values = load_rows(rust_text, "tick", "wind_rng")?;
    let oracle = count_positions(seed, &oracle_values, limit);
    let mut rust_seed = seed;
    for _ in 0..rust_seed_back {
        rust_seed = rng_invert_step(rust_seed);
    }
    let rust_positions = count_positions(rust_seed, &rust_values, limit + rust_seed_back);
    let rust: BTreeMap<i64, usize> = rust_positions
        .into_iter()
        .map(|(tick, position)| (tick, position.saturating_sub(rust_seed_back)))
        .collect();

    let oracle_missing: Vec<i64> = oracle_values
        .keys()
        .filter(|tick| !oracle.contains_key(*tick))
        .take(8)
        .copied()
        .collect();
    let rust_missing: Vec<i64> = rust_values
        .keys()
        .filter(|tick| !rust.contains_key(*tick))
        .take(8)
        .copied()
        .collect();
    let oracle_deltas = deltas(&oracle);
    let rust_at_oracle_ticks: BTreeMap<i64, usize> = rust
        .iter()
        .filter(|(tick, _)| oracle.contains_key(*tick))
        .map(|(&tick, &position)| (tick, position))
        .collect();
    let rust_deltas = deltas(&rust_at_oracle_ticks);
    let common: Vec<i64> = oracle
        .keys()
        .filter(|tick| rust.contains_key(*tick))
        .copied()
        .collect();

    let rows: Vec<Value> = common
        .iter()
        .take(row_limit)
        .map(|&tick| {
            let oracle_count = oracle[&tick] as i64;
            let rust_count = rust[&tick] as i64;
            let oracle_delta = oracle_deltas.get(&tick).copied();
            let rust_delta = rust_deltas.get(&tick).copied();
            json!({
                "tick": tick,
                "oracle_count": oracle_count,
                "rust_count": rust_count,
                "rust_minus_oracle": rust_count - oracle_count,
                "oracle_delta": oracle_delta,
                "rust_delta": rust_delta,
                "delta_diff": match (oracle_delta, rust_delta) {
                    (Some(oracle), Some(rust)) => json!(oracle - rust),
                    _ => Value::Null,
                },
            })
        })
        .collect();

    let mut required = Vec::new();
    let mut negative = Vec::new();
    let mut decreases = Vec::new();
    let mut previous_required: Option<(i64, i64)> = None;
    for &tick in &common {
        let need = oracle[&tick] as i64 - rust[&tick] as i64;
        required.push(json!({"tick": tick, "required": need}));
        if need < 0 {
            negative.push(json!({"tick": tick, "required": need}));
        }
        if let Some((_, previous)) = previous_required {
            if need < previous {
                decreases.push(json!({"tick": tick, "previous": previous, "required": need}));
            }
        }
        previous_required = Some((tick, need));
    }

    let exact_positive_fit = negative.is_empty() && decreases.is_empty();
    let mut bump_frames = Vec::new();
    if exact_positive_fit {
        let mut previous_need = 0i64;
        for &tick in &common {
            let need = oracle[&tick] as i64 - rust[&tick] as i64;
            let additional = need - previous_need;
            if additional > 0 {
                for _ in 0..additional {
                    bump_frames.push(tick / 12);
                }
            }
            previous_need = need;
        }
    }

    Ok(serde_json::to_string(&json!({
        "seed": seed,
        "seed_hex": format!("0x{seed:08x}"),
        "rust_seed": rust_seed,
        "rust_seed_hex": format!("0x{rust_seed:08x}"),
        "rust_seed_back": rust_seed_back,
        "oracle_row_count": oracle_values.len(),
        "rust_row_count": rust_values.len(),
        "oracle_positions_resolved": oracle.len(),
        "rust_positions_resolved": rust.len(),
        "oracle_missing_first": oracle_missing,
        "rust_missing_first": rust_missing,
        "rows": rows,
        "oracle_delta_histogram": histogram(oracle_deltas.values().copied()),
        "rust_delta_histogram": histogram(rust_deltas.values().copied()),
        "required_curve": required,
        "negative_required_entries": negative,
        "required_curve_decreases": decreases,
        "exact_positive_fit": exact_positive_fit,
        "bump_frames": bump_frames,
    }))
    .expect("RNG stream report JSON serialization cannot fail"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::rng_step;

    #[test]
    fn rng_stream_report_positions_rows() {
        let seed = 0x1234u32;
        let first = rng_step(seed);
        let second = rng_step(first);
        let oracle = format!(
            "{{\"mission_tick\":12,\"rng\":{first}}}\n{{\"mission_tick\":24,\"rng\":{second}}}\n"
        );
        let rust = format!(
            "{{\"tick\":12,\"wind_rng\":{first}}}\n{{\"tick\":24,\"wind_rng\":{second}}}\n"
        );
        let report = compare_rng_streams_jsonl(&oracle, &rust, seed, 0, 64, 10).unwrap();
        assert!(report.contains("\"rust_minus_oracle\":0"));
        assert!(report.contains("\"exact_positive_fit\":true"));
    }
}
