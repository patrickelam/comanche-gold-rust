use cg_harness::replay_compare::{CheckpointComparison, FieldMismatch};
use cg_harness::rng::RngDerivation;
use serde_json::{json, Value};

fn push_u32_array(out: &mut String, values: &[u32]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
}

pub fn rng_derivation_json(derivation: &RngDerivation) -> String {
    let mut out = String::from("{\"seed\":");
    out.push_str(&derivation.seed.to_string());
    out.push_str(",\"seed_hex\":\"0x");
    out.push_str(&format!("{:08x}", derivation.seed));
    out.push_str("\",\"wind_jitter\":");
    out.push_str(&derivation.wind_jitter.to_string());
    out.push_str(",\"max_frame\":");
    out.push_str(&derivation.max_frame.to_string());
    out.push_str(",\"bump_frames\":");
    push_u32_array(&mut out, &derivation.bump_frames);
    out.push_str(",\"unique_bump_frames\":");
    push_u32_array(&mut out, &derivation.unique_bump_frames());
    out.push_str(",\"unresolved_transition_count\":");
    out.push_str(&derivation.unresolved_transition_count.to_string());
    out.push_str(",\"consumptions\":[");
    for (index, consumption) in derivation.consumptions.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"frame\":");
        out.push_str(&consumption.frame.to_string());
        out.push_str(",\"steps\":");
        out.push_str(&consumption.steps.to_string());
        out.push_str(",\"baseline\":");
        out.push_str(&consumption.baseline.to_string());
        out.push_str(",\"excess\":");
        out.push_str(&consumption.excess.to_string());
        out.push('}');
    }
    out.push_str("]}");
    out
}

fn mismatch_json(mismatch: &FieldMismatch) -> Value {
    json!({
        "tick": mismatch.tick,
        "oracle": mismatch.oracle,
        "rust": mismatch.rust,
        "delta": mismatch.delta,
    })
}

pub fn checkpoint_comparison_json(report: &CheckpointComparison) -> String {
    let fields: Vec<Value> = report
        .fields
        .iter()
        .map(|field| {
            json!({
                "field": field.field,
                "compared_count": field.compared_count,
                "exact_count": field.exact_count,
                "mismatch_count": field.mismatch_count,
                "first": field.first.as_ref().map(mismatch_json),
                "worst": field.worst.as_ref().map(mismatch_json),
                "samples": field.samples.iter().map(mismatch_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    let detail_frames: Vec<Value> = report
        .detail_frames
        .iter()
        .map(|frame| {
            json!({
                "tick": frame.tick,
                "oracle_present": frame.oracle_present,
                "rust_present": frame.rust_present,
                "entries": frame.entries.iter().map(|entry| json!({
                    "field": entry.field,
                    "oracle": entry.oracle,
                    "rust": entry.rust,
                    "delta": entry.delta,
                    "mismatch": entry.mismatch,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::to_string(&json!({
        "compared_checkpoint_count": report.compared_checkpoint_count,
        "first_tick": report.first_tick,
        "last_tick": report.last_tick,
        "mismatching_field_count": report.mismatching_field_count,
        "field_count": report.field_count,
        "fields": fields,
        "detail_frames": detail_frames,
    }))
    .expect("checkpoint comparison JSON serialization cannot fail")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_harness::rng::RngConsumption;

    #[test]
    fn rng_derivation_json_includes_seed_bumps_and_consumption_rows() {
        let derivation = RngDerivation {
            seed: 0x1234,
            wind_jitter: 17,
            bump_frames: vec![5, 5, 8],
            consumptions: vec![RngConsumption {
                frame: 5,
                steps: 4,
                baseline: 2,
                excess: 2,
            }],
            unresolved_transition_count: 1,
            max_frame: 9,
        };
        let json = rng_derivation_json(&derivation);
        assert!(json.contains("\"seed_hex\":\"0x00001234\""));
        assert!(json.contains("\"wind_jitter\":17"));
        assert!(json.contains("\"bump_frames\":[5,5,8]"));
        assert!(json.contains("\"unique_bump_frames\":[5,8]"));
        assert!(json.contains("\"frame\":5,\"steps\":4,\"baseline\":2,\"excess\":2"));
    }
}
