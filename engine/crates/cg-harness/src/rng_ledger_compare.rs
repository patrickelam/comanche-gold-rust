//! Per-draw shared-RNG consumer ledger comparison between oracle and Rust.
//!
//! Compares oracle master-RNG draw logs (`oracle_rng_draw`, captured from
//! `0x00450876`, `0x00455d47`, and `0x004a89db`) against Rust `--rng-ledger`
//! event logs (`rng_draw`). Identifies the exact first diverging draw ordinal,
//! mission tick, oracle caller address, and Rust call site.

use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleRngDraw {
    pub ordinal: usize,
    pub tick: i64,
    pub caller_va: String,
    pub site: String,
    pub pre_rng: u32,
    pub post_rng: u32,
    pub edi: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustRngDraw {
    pub ordinal: usize,
    pub tick: i64,
    pub object: i64,
    pub value: u32,
    pub oracle_va: Option<String>,
    pub site: String,
}

fn parse_u32_field(row: &Value, key: &str) -> Option<u32> {
    if let Some(n) = row.get(key).and_then(Value::as_u64) {
        return u32::try_from(n).ok();
    }
    let s = row.get(key)?.as_str()?;
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u32::from_str_radix(hex, 16).ok()
}

pub fn parse_oracle_rng_draws(text: &str, max_tick: Option<i64>) -> Result<Vec<OracleRngDraw>, String> {
    let mut out = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(trimmed)
            .map_err(|err| format!("oracle rng line {}: {err}", line_no + 1))?;
        if row.get("kind").and_then(Value::as_str) != Some("oracle_rng_draw") {
            continue;
        }
        let tick = row
            .get("tick")
            .or_else(|| row.get("mission_tick"))
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("oracle rng line {}: missing tick", line_no + 1))?;
        if let Some(limit) = max_tick {
            if tick > limit {
                continue;
            }
        }
        let pre_rng = parse_u32_field(&row, "pre_rng")
            .ok_or_else(|| format!("oracle rng line {}: missing pre_rng", line_no + 1))?;
        let post_rng = parse_u32_field(&row, "post_rng")
            .ok_or_else(|| format!("oracle rng line {}: missing post_rng", line_no + 1))?;
        let caller_va = row
            .get("caller_va")
            .and_then(Value::as_str)
            .unwrap_or("0x00000000")
            .to_string();
        let site = row
            .get("site")
            .and_then(Value::as_str)
            .unwrap_or("rng_step")
            .to_string();
        let edi = row.get("edi").and_then(Value::as_i64);
        out.push(OracleRngDraw {
            ordinal: out.len(),
            tick,
            caller_va,
            site,
            pre_rng,
            post_rng,
            edi,
        });
    }
    Ok(out)
}

pub fn parse_rust_rng_draws(text: &str, max_tick: Option<i64>) -> Result<Vec<RustRngDraw>, String> {
    let mut out = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(trimmed)
            .map_err(|err| format!("rust rng line {}: {err}", line_no + 1))?;
        if row.get("kind").and_then(Value::as_str) != Some("rng_draw") {
            continue;
        }
        let tick = row
            .get("mission_tick")
            .or_else(|| row.get("tick"))
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("rust rng line {}: missing mission_tick", line_no + 1))?;
        if let Some(limit) = max_tick {
            if tick > limit {
                continue;
            }
        }
        let value = parse_u32_field(&row, "value")
            .ok_or_else(|| format!("rust rng line {}: missing value", line_no + 1))?;
        let object = row.get("object").and_then(Value::as_i64).unwrap_or(-1);
        let oracle_va = row.get("oracle_va").and_then(Value::as_str).map(ToOwned::to_owned);
        let site = row
            .get("site")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(RustRngDraw {
            ordinal: out.len(),
            tick,
            object,
            value,
            oracle_va,
            site,
        });
    }
    Ok(out)
}

fn oracle_draw_json(draw: &OracleRngDraw) -> Value {
    json!({
        "ordinal": draw.ordinal,
        "tick": draw.tick,
        "site": draw.site,
        "caller_va": draw.caller_va,
        "pre_rng": draw.pre_rng,
        "pre_rng_hex": format!("0x{:08x}", draw.pre_rng),
        "post_rng": draw.post_rng,
        "post_rng_hex": format!("0x{:08x}", draw.post_rng),
        "edi": draw.edi,
    })
}

fn rust_draw_json(draw: &RustRngDraw) -> Value {
    json!({
        "ordinal": draw.ordinal,
        "tick": draw.tick,
        "object": draw.object,
        "value": draw.value,
        "value_hex": format!("0x{:08x}", draw.value),
        "oracle_va": draw.oracle_va,
        "site": draw.site,
    })
}

/// Compare oracle and Rust shared-RNG consumer ledgers.
///
/// `skip_tick_zero` excludes pre-tick mission-init draws (tick 0) when
/// comparing against a mid-mission playback capture that starts at tick 1.
pub fn compare_rng_ledgers_jsonl(
    oracle_text: &str,
    rust_text: &str,
    max_tick: Option<i64>,
    min_tick: Option<i64>,
) -> Result<String, String> {
    let mut oracle = parse_oracle_rng_draws(oracle_text, max_tick)?;
    let mut rust = parse_rust_rng_draws(rust_text, max_tick)?;

    if let Some(floor) = min_tick {
        oracle.retain(|d| d.tick >= floor);
        rust.retain(|d| d.tick >= floor);
    } else if let Some(first_oracle_tick) = oracle.first().map(|d| d.tick) {
        // Align Rust's starting tick window to the oracle capture's first tick
        // when the oracle capture begins after mission-load initialization.
        if first_oracle_tick > 0 {
            rust.retain(|d| d.tick >= first_oracle_tick);
        }
    }

    for (idx, draw) in oracle.iter_mut().enumerate() {
        draw.ordinal = idx;
    }
    for (idx, draw) in rust.iter_mut().enumerate() {
        draw.ordinal = idx;
    }

    let mut oracle_per_tick: BTreeMap<i64, usize> = BTreeMap::new();
    for draw in &oracle {
        *oracle_per_tick.entry(draw.tick).or_insert(0) += 1;
    }
    let mut rust_per_tick: BTreeMap<i64, usize> = BTreeMap::new();
    for draw in &rust {
        *rust_per_tick.entry(draw.tick).or_insert(0) += 1;
    }

    let mut all_ticks: BTreeMap<i64, (usize, usize)> = BTreeMap::new();
    for (&tick, &count) in &oracle_per_tick {
        all_ticks.entry(tick).or_insert((0, 0)).0 = count;
    }
    for (&tick, &count) in &rust_per_tick {
        all_ticks.entry(tick).or_insert((0, 0)).1 = count;
    }

    let first_tick_count_mismatch = all_ticks
        .iter()
        .find(|(_, &(o, r))| o != r)
        .map(|(&tick, &(o, r))| {
            let oracle_all: Vec<&OracleRngDraw> = oracle.iter().filter(|d| d.tick == tick).collect();
            let rust_all: Vec<&RustRngDraw> = rust.iter().filter(|d| d.tick == tick).collect();
            let oracle_tail: Vec<Value> = oracle_all
                .iter()
                .rev()
                .take(8)
                .rev()
                .map(|d| oracle_draw_json(d))
                .collect();
            let rust_tail: Vec<Value> = rust_all
                .iter()
                .rev()
                .take(8)
                .rev()
                .map(|d| rust_draw_json(d))
                .collect();
            json!({
                "tick": tick,
                "oracle_count": o,
                "rust_count": r,
                "delta": r as i64 - o as i64,
                "oracle_draws_tail": oracle_tail,
                "rust_draws_tail": rust_tail,
            })
        });

    let compared_len = oracle.len().min(rust.len());
    let mut matching_prefix_draws = 0usize;
    let mut matching_prefix_values = 0usize;
    for idx in 0..compared_len {
        if oracle[idx].post_rng == rust[idx].value {
            matching_prefix_values += 1;
        } else {
            break;
        }
    }
    let va_matches = |o: &OracleRngDraw, r: &RustRngDraw| -> bool {
        match r.oracle_va.as_deref() {
            Some(va) => va.eq_ignore_ascii_case(&o.caller_va),
            None => true,
        }
    };
    for idx in 0..compared_len {
        if oracle[idx].tick == rust[idx].tick
            && oracle[idx].post_rng == rust[idx].value
            && va_matches(&oracle[idx], &rust[idx])
        {
            matching_prefix_draws += 1;
        } else {
            break;
        }
    }

    let first_divergence = if matching_prefix_draws < oracle.len().max(rust.len()) {
        let idx = matching_prefix_draws;
        let o = oracle.get(idx);
        let r = rust.get(idx);
        let reason = match (o, r) {
            (Some(o), Some(r)) if o.tick != r.tick && o.post_rng != r.value => "tick_and_value_mismatch",
            (Some(o), Some(r)) if o.tick != r.tick => "tick_mismatch",
            (Some(o), Some(r)) if o.post_rng != r.value => "value_mismatch",
            (Some(o), Some(r)) if !va_matches(o, r) => "caller_va_mismatch",
            (Some(_), Some(_)) => "mismatch",
            (Some(_), None) => "rust_ended_early",
            (None, Some(_)) => "oracle_ended_early",
            (None, None) => "none",
        };
        Some(json!({
            "ordinal": idx,
            "reason": reason,
            "tick": o.map(|d| d.tick).or_else(|| r.map(|d| d.tick)),
            "oracle": o.map(oracle_draw_json),
            "rust": r.map(rust_draw_json),
        }))
    } else {
        None
    };

    let ctx_start = matching_prefix_draws.saturating_sub(5);
    let context_before: Vec<Value> = (ctx_start..matching_prefix_draws)
        .map(|idx| {
            json!({
                "ordinal": idx,
                "tick": oracle[idx].tick,
                "post_rng_hex": format!("0x{:08x}", oracle[idx].post_rng),
                "oracle_caller_va": oracle[idx].caller_va,
                "rust_site": rust[idx].site,
                "rust_object": rust[idx].object,
            })
        })
        .collect();

    let per_tick_counts: Vec<Value> = all_ticks
        .iter()
        .take(30)
        .map(|(&tick, &(o, r))| {
            json!({
                "tick": tick,
                "oracle": o,
                "rust": r,
                "delta": r as i64 - o as i64,
            })
        })
        .collect();

    let first_matching_tick_count_prefix = all_ticks
        .iter()
        .take_while(|(_, &(o, r))| o == r)
        .count();

    serde_json::to_string(&json!({
        "schema": "comanche-gold-rng-ledger-comparison-v1",
        "oracle_draw_count": oracle.len(),
        "rust_draw_count": rust.len(),
        "matching_prefix_draws": matching_prefix_draws,
        "matching_prefix_values": matching_prefix_values,
        "matching_tick_count_prefix": first_matching_tick_count_prefix,
        "first_divergence": first_divergence,
        "first_tick_count_mismatch": first_tick_count_mismatch,
        "context_before": context_before,
        "per_tick_counts": per_tick_counts,
    }))
    .map_err(|err| format!("serialize rng ledger comparison: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_rng_ledgers_finds_exact_first_divergence_and_tick_counts() {
        let oracle = concat!(
            "{\"kind\":\"oracle_rng_draw\",\"ordinal\":0,\"tick\":1,\"site\":\"wind_inlined\",\"caller_va\":\"0x00455d47\",\"pre_rng\":100,\"post_rng\":200}\n",
            "{\"kind\":\"oracle_rng_draw\",\"ordinal\":1,\"tick\":1,\"site\":\"rng_helper\",\"caller_va\":\"0x0040db62\",\"pre_rng\":200,\"post_rng\":300}\n",
            "{\"kind\":\"oracle_rng_draw\",\"ordinal\":2,\"tick\":2,\"site\":\"wind_inlined\",\"caller_va\":\"0x00455d47\",\"pre_rng\":300,\"post_rng\":400}\n",
        );
        let rust = concat!(
            "{\"kind\":\"rng_draw\",\"mission_tick\":0,\"ordinal\":0,\"object\":-1,\"value\":50,\"site\":\"setup.rs:10\"}\n",
            "{\"kind\":\"rng_draw\",\"mission_tick\":1,\"ordinal\":1,\"object\":-1,\"value\":200,\"oracle_va\":\"0x00455d47\",\"site\":\"ai.rs:677\"}\n",
            "{\"kind\":\"rng_draw\",\"mission_tick\":2,\"ordinal\":2,\"object\":-1,\"value\":300,\"oracle_va\":\"0x00455d47\",\"site\":\"ai.rs:677\"}\n",
        );
        let out: Value = serde_json::from_str(
            &compare_rng_ledgers_jsonl(oracle, rust, None, None).unwrap(),
        )
        .unwrap();
        assert_eq!(out["matching_prefix_draws"], 1);
        assert_eq!(out["matching_prefix_values"], 2);
        assert_eq!(out["first_divergence"]["ordinal"], 1);
        assert_eq!(out["first_divergence"]["reason"], "tick_mismatch");
        assert_eq!(out["first_divergence"]["oracle"]["caller_va"], "0x0040db62");
        assert_eq!(out["first_tick_count_mismatch"]["tick"], 1);
        assert_eq!(out["first_tick_count_mismatch"]["oracle_count"], 2);
        assert_eq!(out["first_tick_count_mismatch"]["rust_count"], 1);
    }
}
