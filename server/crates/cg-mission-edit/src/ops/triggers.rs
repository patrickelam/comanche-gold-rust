//! Trigger-rule edit ops (`AddTrigger`/`UpdateTrigger`/`DeleteTrigger`)
//! and the trigger-section helpers they share: `if`-delimited rule
//! splitting, compile validation, and section rebuild. Split from
//! `ops.rs`; the match arms in `apply_op_inner` delegate here.

use super::{diff, split_trigger_rules, EditDiff, OpError};
use crate::document::MissionDocument;

fn compile_check(lines: &[String]) -> Result<(), OpError> {
    let probe_sections: Vec<Vec<String>> = vec![lines.to_vec()];
    for section in &probe_sections {
        cg_mission::compile_section(section).map_err(|err| OpError::CompileError(err.to_string()))?;
    }
    Ok(())
}

fn rebuild_trigger_section(doc: &MissionDocument, rules: &[Vec<String>]) -> Vec<String> {
    let mut merged_lines = Vec::new();
    for rule in rules {
        merged_lines.extend(rule.iter().cloned());
    }
    let _ = doc;
    merged_lines
}

/// Write the rebuilt rule list back into the first trigger section,
/// creating it when the document has none.
fn store_trigger_rules(doc: &mut MissionDocument, rules: &[Vec<String>]) {
    let merged = rebuild_trigger_section(doc, rules);
    if doc.trigger_sections.is_empty() {
        doc.trigger_sections.push(merged);
    } else {
        doc.trigger_sections[0] = merged;
    }
}

pub(super) fn add_trigger(doc: &mut MissionDocument, lines: &[String]) -> Result<EditDiff, OpError> {
    compile_check(lines)?;
    let rules = {
        let section = doc.trigger_sections.first().cloned().unwrap_or_default();
        let mut rules = split_trigger_rules(&section);
        rules.push(lines.to_vec());
        rules
    };
    store_trigger_rules(doc, &rules);
    Ok(diff(
        "add_trigger",
        format!("added trigger rule {} ", rules.len() - 1),
        serde_json::json!({"rule_index": rules.len() - 1, "rules": rules.len()}),
    ))
}

pub(super) fn update_trigger(
    doc: &mut MissionDocument,
    rule_index: usize,
    lines: &[String],
) -> Result<EditDiff, OpError> {
    compile_check(lines)?;
    let section = doc.trigger_sections.first().cloned().unwrap_or_default();
    let mut rules = split_trigger_rules(&section);
    if rule_index >= rules.len() {
        return Err(OpError::UnknownTrigger(rule_index));
    }
    rules[rule_index] = lines.to_vec();
    store_trigger_rules(doc, &rules);
    Ok(diff(
        "update_trigger",
        format!("updated trigger rule {rule_index}"),
        serde_json::json!({"rule_index": rule_index}),
    ))
}

pub(super) fn delete_trigger(doc: &mut MissionDocument, rule_index: usize) -> Result<EditDiff, OpError> {
    let section = doc.trigger_sections.first().cloned().unwrap_or_default();
    let mut rules = split_trigger_rules(&section);
    if rule_index >= rules.len() {
        return Err(OpError::UnknownTrigger(rule_index));
    }
    rules.remove(rule_index);
    store_trigger_rules(doc, &rules);
    Ok(diff(
        "delete_trigger",
        format!("deleted trigger rule {rule_index}"),
        serde_json::json!({"rule_index": rule_index}),
    ))
}
