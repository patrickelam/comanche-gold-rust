//! `.INF` mission resource text parser.
//!
//! Trigger `TEXT,n` actions name resources `RM00`..`RM99` in the mission's
//! INF stream. The full format is a menu-resource markup language; this
//! parser extracts the plain text payload of those RM records.

use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct InfResources {
    pub rm_text: HashMap<i64, String>,
    /// Raw lines of the `>TEXT` block - the mission-loading screen text
    /// shown while assets load (spec §4: "Welcome to Fort Rucker…
    /// Downloading Mission Parameters…"). Pipe escapes are preserved
    /// verbatim for the FONTMGR renderer.
    pub loading_text: Vec<String>,
}

pub fn parse_inf(text: &str) -> InfResources {
    let mut resources = InfResources::default();
    let mut current_id: Option<i64> = None;
    let mut current = String::new();
    let mut in_loading_block = false;

    fn finish(resources: &mut InfResources, pending_id: &mut Option<i64>, current: &mut String) {
        if let Some(record_id) = pending_id.take() {
            let payload = current.trim();
            if !payload.is_empty() {
                resources.rm_text.insert(record_id, payload.to_string());
            }
        }
        current.clear();
    }

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('>') {
            finish(&mut resources, &mut current_id, &mut current);
            in_loading_block = rest.trim_end().starts_with("TEXT");
            if let Some(record_id) = rest.strip_prefix("RM").and_then(|suffix| suffix.parse::<i64>().ok()) {
                current_id = Some(record_id);
            }
            continue;
        }
        if line.starts_with('<') {
            finish(&mut resources, &mut current_id, &mut current);
            in_loading_block = false;
            continue;
        }
        if in_loading_block {
            resources.loading_text.push(line.trim_end().to_string());
        }
        if current_id.is_some() {
            let clean = line
                .split('|')
                .filter(|fragment| !fragment.is_empty() && !fragment.chars().all(|character| character.is_ascii_alphanumeric() || character == ':' || character == '=' || character == '.' || character == ','))
                .collect::<Vec<_>>()
                .join(" ");
            if !current.is_empty() && !clean.trim().is_empty() {
                current.push(' ');
            }
            current.push_str(clean.trim());
        }
    }
    finish(&mut resources, &mut current_id, &mut current);
    resources
}

impl InfResources {
    pub fn text(&self, id: i64) -> Option<&str> {
        self.rm_text.get(&id).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rm_records() {
        let inf = parse_inf(">RM01\nWelcome to Ft. Rucker\n<\n>RM02\nLet's Get Started\n<\n");
        assert_eq!(inf.text(1), Some("Welcome to Ft. Rucker"));
        assert_eq!(inf.text(2), Some("Let's Get Started"));
    }

    #[test]
    fn parses_text_block_as_loading_lines() {
        let inf = parse_inf(
            ">TEXT\n|0|g|.Welcome to Fort Rucker\nDownloading Mission Parameters\n<\n>RM01\nradio message\n<\n",
        );
        assert_eq!(
            inf.loading_text,
            ["|0|g|.Welcome to Fort Rucker", "Downloading Mission Parameters"]
        );
        assert_eq!(inf.text(1), Some("radio message"));
    }

    #[test]
    fn non_text_blocks_do_not_feed_loading_lines() {
        let inf = parse_inf(">RM01\nradio line\n<\n");
        assert!(inf.loading_text.is_empty());
    }
}
