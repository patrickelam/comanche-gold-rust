use cg_harness::replay_compare::compare_replay_checkpoints_jsonl;
use cg_harness::trace_compare::{
    compare_audio_jsonl, compare_objects_jsonl, compare_render_metadata, event_comparison_json,
    render_comparison_json,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn read_text(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("{path}: {err}"))
}

fn state_comparison(left: &str, right: &str) -> Result<String, String> {
    let left_text = read_text(left)?;
    let right_text = read_text(right)?;
    let report = compare_replay_checkpoints_jsonl(&left_text, &right_text, usize::MAX, &[], 0)?;
    let mut field_summaries = Map::new();
    let mut divergences = Vec::new();
    for field in &report.fields {
        field_summaries.insert(
            field.field.clone(),
            json!({
                "exact": field.exact_count,
                "mismatches": field.mismatch_count,
                "first": field.first.as_ref().map(|item| json!({
                    "tick": item.tick,
                    "oracle": item.oracle,
                    "rust": item.rust,
                    "delta": item.delta,
                })),
                "worst": field.worst.as_ref().map(|item| json!({
                    "tick": item.tick,
                    "oracle": item.oracle,
                    "rust": item.rust,
                    "delta": item.delta,
                })),
            }),
        );
        for item in &field.samples {
            divergences.push(json!({
                "field": field.field,
                "tick": item.tick,
                "oracle": item.oracle,
                "rust": item.rust,
                "delta": item.delta,
            }));
        }
    }
    divergences.sort_by(|a, b| {
        (
            a["tick"].as_i64().unwrap_or(0),
            a["field"].as_str().unwrap_or(""),
        )
            .cmp(&(
                b["tick"].as_i64().unwrap_or(0),
                b["field"].as_str().unwrap_or(""),
            ))
    });
    let exact_fields = report
        .fields
        .iter()
        .filter(|field| field.mismatch_count == 0)
        .count();
    let first = divergences.first().cloned().unwrap_or(Value::Null);
    let first_tick = divergences.first().and_then(|item| item["tick"].as_i64());
    let at_first: Vec<Value> = divergences
        .iter()
        .filter(|item| Some(item["tick"].as_i64().unwrap_or(-1)) == first_tick)
        .cloned()
        .collect();
    Ok(serde_json::to_string(&json!({
        "schema": "comanche-gold-scenario-comparison-v1",
        "profile": "state",
        "oracle": left,
        "rust": right,
        "compared_ticks": report.compared_checkpoint_count,
        "tick_range": if report.compared_checkpoint_count == 0 {
            Value::Null
        } else {
            json!([report.first_tick, report.last_tick])
        },
        "exact_fields": exact_fields,
        "total_fields": report.field_count,
        "first_divergence": first,
        "divergences_at_first_tick": at_first,
        "field_summaries": Value::Object(field_summaries),
    }))
    .expect("scenario state comparison JSON serialization cannot fail"))
}

fn render_metadata_rows(path: &str) -> Result<BTreeMap<i64, (Value, String)>, String> {
    let input = PathBuf::from(path);
    let mut files = Vec::new();
    if input.is_dir() {
        for entry in fs::read_dir(&input).map_err(|err| format!("{}: {err}", input.display()))? {
            let entry = entry.map_err(|err| format!("{}: {err}", input.display()))?;
            if entry.file_name().to_string_lossy().ends_with(".json") {
                files.push(entry.path());
            }
        }
        files.sort();
    } else {
        files.push(input);
    }
    let mut rows = BTreeMap::new();
    for file in files {
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let row: Value = match serde_json::from_str(&text) {
            Ok(row) => row,
            Err(_) => continue,
        };
        if row.get("format").and_then(Value::as_str) != Some("comanche-gold-framebuffer-capture-v1")
        {
            continue;
        }
        if let Some(frame) = row.get("recording_frame").and_then(Value::as_i64) {
            rows.insert(frame, (row, file.display().to_string()));
        }
    }
    Ok(rows)
}

fn render_comparison(left: &str, right: &str) -> Result<String, String> {
    let left_rows = render_metadata_rows(left)?;
    let right_rows = render_metadata_rows(right)?;
    let report = compare_render_metadata(&left_rows, &right_rows);
    Ok(render_comparison_json(left, right, &report))
}

pub fn scenario_compare_command(args: &[&str]) -> Result<String, String> {
    if args.len() != 4 || args[0] != "--profile" {
        return Err(
            "usage: cg-tools scenario compare --profile <state|audio|objects|render> <left> <right>"
                .to_string(),
        );
    }
    let profile = args[1];
    let left = args[2];
    let right = args[3];
    match profile {
        "state" => state_comparison(left, right),
        "audio" => {
            let report = compare_audio_jsonl(&read_text(left)?, &read_text(right)?)?;
            Ok(event_comparison_json("audio", left, right, &report))
        }
        "objects" => {
            let report = compare_objects_jsonl(&read_text(left)?, &read_text(right)?)?;
            Ok(event_comparison_json("objects", left, right, &report))
        }
        "render" => render_comparison(left, right),
        other => Err(format!("unknown scenario comparison profile: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_profile_compares_event_streams() {
        let root =
            std::env::temp_dir().join(format!("cg-tools-scenario-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let left = root.join("left.jsonl");
        let right = root.join("right.jsonl");
        fs::write(&left, "{\"kind\":\"audio_event\",\"site\":\"positional_one_shot_x\",\"sound_number\":4,\"mission_tick\":2,\"eip\":1}\n").unwrap();
        fs::write(&right, "{\"kind\":\"audio_event\",\"site\":\"positional_one_shot\",\"sound_number\":4,\"mission_tick\":2}\n").unwrap();
        let json = scenario_compare_command(&[
            "--profile",
            "audio",
            left.to_str().unwrap(),
            right.to_str().unwrap(),
        ])
        .unwrap();
        assert!(json.contains("\"matching_prefix_events\":1"));
        assert!(json.contains("\"first_divergence\":null"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_profile_is_usage_error() {
        assert!(scenario_compare_command(&["state", "a", "b"]).is_err());
    }
}
