//! Scenario trace event-stream comparison.
//!
//! These comparisons operate on semantic event signatures rather than raw probe
//! addresses. They intentionally ignore debugger-only fields such as EIP.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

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

fn compact_object(value: Option<&Value>) -> Value {
    let mut out = Map::new();
    for key in ["index", "x", "z", "altitude", "yaw", "hit_points"] {
        out.insert(
            key.to_string(),
            value
                .and_then(|object| object.get(key))
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
    Value::Object(out)
}

fn audio_signature(row: &Value) -> Value {
    let mut site = row.get("site").cloned().unwrap_or(Value::Null);
    if site
        .as_str()
        .is_some_and(|site| site.starts_with("positional_one_shot"))
    {
        site = json!("positional_one_shot");
    }
    json!({
        "site": site,
        "sound_number": row.get("sound_number"),
        "range_class": row.get("range_class"),
        "mission_tick": row.get("mission_tick"),
        "source": compact_object(row.get("source")),
    })
}

fn object_signature(row: &Value) -> Value {
    let mut site = row.get("site").cloned().unwrap_or(Value::Null);
    if let Some(text) = site.as_str() {
        if text.ends_with("_allocated") {
            site = json!("object_allocated");
        } else if text.starts_with("object_retire") {
            site = json!("object_retired");
        }
    }
    json!({
        "site": site,
        "mission_tick": row.get("mission_tick"),
        "object": compact_object(row.get("object")),
        "source": compact_object(row.get("source")),
        "other": compact_object(row.get("other")),
    })
}

fn changed_fields(left: &Value, right: &Value) -> Value {
    let mut changed = Map::new();
    if let (Some(left_object), Some(right_object)) = (left.as_object(), right.as_object()) {
        for key in left_object.keys() {
            if left_object.get(key) != right_object.get(key) {
                changed.insert(
                    key.clone(),
                    json!({
                        "left": left_object.get(key).cloned().unwrap_or(Value::Null),
                        "right": right_object.get(key).cloned().unwrap_or(Value::Null),
                    }),
                );
            }
        }
    }
    Value::Object(changed)
}

#[derive(Debug, Clone, PartialEq)]
pub struct EventStreamComparison {
    pub event_count_left: usize,
    pub event_count_right: usize,
    pub matching_prefix_events: usize,
    pub first_divergence: Option<Value>,
}

pub fn compare_event_signatures(left: &[Value], right: &[Value]) -> EventStreamComparison {
    let mut first = None;
    let mut matches = 0usize;
    for (index, (left_row, right_row)) in left.iter().zip(right.iter()).enumerate() {
        if left_row == right_row {
            matches += 1;
            continue;
        }
        first = Some(json!({
            "event_index": index,
            "changed": changed_fields(left_row, right_row),
            "left": left_row,
            "right": right_row,
        }));
        break;
    }
    if first.is_none() && left.len() != right.len() {
        first = Some(json!({
            "event_index": left.len().min(right.len()),
            "changed": {"event_count": {"left": left.len(), "right": right.len()}},
        }));
    }
    EventStreamComparison {
        event_count_left: left.len(),
        event_count_right: right.len(),
        matching_prefix_events: matches,
        first_divergence: first,
    }
}

fn rows_of_kind(text: &str, kind: &str) -> Result<Vec<Value>, String> {
    Ok(load_jsonl(text)?
        .into_iter()
        .filter(|row| row.get("kind").and_then(Value::as_str) == Some(kind))
        .collect())
}

pub fn compare_audio_jsonl(
    left_text: &str,
    right_text: &str,
) -> Result<EventStreamComparison, String> {
    let mut left = rows_of_kind(left_text, "audio_event")?;
    let mut right = rows_of_kind(right_text, "audio_event")?;
    let right_is_rust = right.iter().any(|row| row.get("eip").is_none());
    if right_is_rust {
        left.retain(|row| {
            row.get("site")
                .and_then(Value::as_str)
                .is_some_and(|site| site.starts_with("positional_one_shot"))
        });
        right.retain(|row| {
            row.get("site")
                .and_then(Value::as_str)
                .is_some_and(|site| site.starts_with("positional_one_shot"))
        });
    }
    let left_signatures: Vec<Value> = left.iter().map(audio_signature).collect();
    let right_signatures: Vec<Value> = right.iter().map(audio_signature).collect();
    Ok(compare_event_signatures(
        &left_signatures,
        &right_signatures,
    ))
}

pub fn compare_objects_jsonl(
    left_text: &str,
    right_text: &str,
) -> Result<EventStreamComparison, String> {
    let left = rows_of_kind(left_text, "object_event")?;
    let right = rows_of_kind(right_text, "object_event")?;
    let left_signatures: Vec<Value> = left.iter().map(object_signature).collect();
    let right_signatures: Vec<Value> = right.iter().map(object_signature).collect();
    Ok(compare_event_signatures(
        &left_signatures,
        &right_signatures,
    ))
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderComparison {
    pub capture_count_left: usize,
    pub capture_count_right: usize,
    pub compared_frames: usize,
    pub exact_frames: usize,
    pub compared_hashes: usize,
    pub exact_hashes: usize,
    pub first_divergence: Option<Value>,
}

/// Compare canonical framebuffer capture metadata rows keyed by recording
/// frame. `path` values are used only for diagnostics in the divergence.
pub fn compare_render_metadata(
    left_rows: &BTreeMap<i64, (Value, String)>,
    right_rows: &BTreeMap<i64, (Value, String)>,
) -> RenderComparison {
    let frames: Vec<i64> = left_rows
        .keys()
        .filter(|frame| right_rows.contains_key(*frame))
        .copied()
        .collect();
    let lanes = ["framebuffer_sha256", "depth_sha256", "palette_sha256"];
    let mut first = None;
    let mut exact_frames = 0usize;
    let mut compared_hashes = 0usize;
    let mut exact_hashes = 0usize;
    for frame in &frames {
        let (left, left_path) = &left_rows[frame];
        let (right, right_path) = &right_rows[frame];
        let mut changed = Map::new();
        for lane in lanes {
            let lv = left.get("hashes").and_then(|hashes| hashes.get(lane));
            let rv = right.get("hashes").and_then(|hashes| hashes.get(lane));
            let (Some(lv), Some(rv)) = (lv, rv) else {
                continue;
            };
            compared_hashes += 1;
            if lv == rv {
                exact_hashes += 1;
            } else {
                changed.insert(lane.to_string(), json!({"left": lv, "right": rv}));
            }
        }
        if left.get("mission_tick") != right.get("mission_tick") {
            changed.insert(
                "mission_tick".to_string(),
                json!({"left": left.get("mission_tick"), "right": right.get("mission_tick")}),
            );
        }
        if changed.is_empty() {
            exact_frames += 1;
        } else if first.is_none() {
            first = Some(json!({
                "recording_frame": frame,
                "changed": Value::Object(changed),
                "left_metadata": left_path,
                "right_metadata": right_path,
            }));
        }
    }
    if first.is_none() && left_rows.len() != right_rows.len() {
        first = Some(json!({
            "recording_frame": Value::Null,
            "changed": {"capture_count": {"left": left_rows.len(), "right": right_rows.len()}},
        }));
    }
    RenderComparison {
        capture_count_left: left_rows.len(),
        capture_count_right: right_rows.len(),
        compared_frames: frames.len(),
        exact_frames,
        compared_hashes,
        exact_hashes,
        first_divergence: first,
    }
}

pub fn event_comparison_json(
    profile: &str,
    left_name: &str,
    right_name: &str,
    report: &EventStreamComparison,
) -> String {
    serde_json::to_string(&json!({
        "schema": "comanche-gold-scenario-comparison-v1",
        "profile": profile,
        "oracle": left_name,
        "rust": right_name,
        "event_counts": {"left": report.event_count_left, "right": report.event_count_right},
        "matching_prefix_events": report.matching_prefix_events,
        "first_divergence": report.first_divergence,
    }))
    .expect("event comparison JSON serialization cannot fail")
}

pub fn render_comparison_json(
    left_name: &str,
    right_name: &str,
    report: &RenderComparison,
) -> String {
    serde_json::to_string(&json!({
        "schema": "comanche-gold-scenario-comparison-v1",
        "profile": "render",
        "oracle": left_name,
        "rust": right_name,
        "capture_counts": {"left": report.capture_count_left, "right": report.capture_count_right},
        "compared_frames": report.compared_frames,
        "exact_frames": report.exact_frames,
        "compared_hashes": report.compared_hashes,
        "exact_hashes": report.exact_hashes,
        "first_divergence": report.first_divergence,
    }))
    .expect("render comparison JSON serialization cannot fail")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_comparison_normalizes_positional_sites() {
        let left = "{\"kind\":\"audio_event\",\"site\":\"positional_one_shot_x\",\"sound_number\":4,\"mission_tick\":2,\"eip\":1}\n";
        let right = "{\"kind\":\"audio_event\",\"site\":\"positional_one_shot\",\"sound_number\":4,\"mission_tick\":2}\n";
        let report = compare_audio_jsonl(left, right).unwrap();
        assert_eq!(report.matching_prefix_events, 1);
        assert!(report.first_divergence.is_none());
    }

    #[test]
    fn object_comparison_reports_first_changed_event() {
        let left = "{\"kind\":\"object_event\",\"site\":\"x_allocated\",\"mission_tick\":1,\"object\":{\"index\":2,\"x\":1}}\n";
        let right = "{\"kind\":\"object_event\",\"site\":\"x_allocated\",\"mission_tick\":1,\"object\":{\"index\":2,\"x\":2}}\n";
        let report = compare_objects_jsonl(left, right).unwrap();
        assert_eq!(report.matching_prefix_events, 0);
        let first = report.first_divergence.unwrap();
        assert_eq!(first["event_index"], 0);
        assert!(first["changed"].get("object").is_some());
    }

    #[test]
    fn render_comparison_compares_hash_lanes() {
        let left =
            json!({"recording_frame":20,"mission_tick":10,"hashes":{"framebuffer_sha256":"a"}});
        let right =
            json!({"recording_frame":20,"mission_tick":10,"hashes":{"framebuffer_sha256":"b"}});
        let left_rows = BTreeMap::from([(20, (left, "l".to_string()))]);
        let right_rows = BTreeMap::from([(20, (right, "r".to_string()))]);
        let report = compare_render_metadata(&left_rows, &right_rows);
        assert_eq!(report.compared_frames, 1);
        assert_eq!(report.exact_frames, 0);
        assert!(report.first_divergence.is_some());
    }
}
