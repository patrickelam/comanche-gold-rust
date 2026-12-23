//! `.ORD` preflight briefing text parser.
//!
//! Oracle anchor: `loadout_screen_run` 004bc380. The file is plaintext with
//! FONTMGR pipe escapes in the briefing. `>>>>` ends the briefing, objective
//! names run to `<<<<`, the next line names the overview-map PCX, and the
//! remaining lines are waypoint captions in first-group `.JIM` record order.

/// Parsed `.ORD` preflight text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdFile {
    /// Briefing text before the `>>>>` delimiter. Line endings are normalized
    /// to `\n`; FONTMGR pipe escapes are preserved verbatim for the renderer.
    pub briefing: String,
    /// Objective names between `>>>>` and `<<<<`, in file order.
    pub objectives: Vec<String>,
    /// Overview map image filename, normally the mission color-map PCX.
    pub map_image: String,
    /// Waypoint captions after the map filename, in first-group `.JIM` order.
    pub waypoint_captions: Vec<String>,
}

/// Parse error with structural context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdError(pub String);

impl std::fmt::Display for OrdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ORD parse error: {}", self.0)
    }
}
impl std::error::Error for OrdError {}

/// Parse a plaintext `.ORD` stream. Delimiters are exact lines, matching the
/// oracle loader's byte scan for `\n>>>>` and a line-leading `<<<<`.
pub fn parse_ord(text: &str) -> Result<OrdFile, OrdError> {
    let fail = |message: &str| OrdError(message.to_string());
    let lines: Vec<&str> = text.lines().collect();
    let briefing_end = lines
        .iter()
        .position(|line| *line == ">>>>")
        .ok_or_else(|| fail("missing >>>> briefing delimiter"))?;
    let objective_end = lines
        .iter()
        .skip(briefing_end + 1)
        .position(|line| *line == "<<<<")
        .map(|relative| briefing_end + 1 + relative)
        .ok_or_else(|| fail("missing <<<< objective delimiter"))?;

    let objectives = lines[briefing_end + 1..objective_end]
        .iter()
        .map(|line| (*line).to_string())
        .collect();
    let map_line = objective_end + 1;
    if map_line >= lines.len() {
        return Err(fail("missing overview map filename"));
    }

    Ok(OrdFile {
        briefing: lines[..briefing_end].join("\n"),
        objectives,
        map_image: lines[map_line].to_string(),
        waypoint_captions: lines[map_line + 1..]
            .iter()
            .map(|line| (*line).to_string())
            .collect(),
    })
}

/// Parse one raw `.ORD` byte stream. Byte-oriented decoding is required
/// because retail briefings can contain direct `.FNT` glyph indices above
/// ASCII; notably C7M2 uses byte 0xe9 for the é in "matériel".
pub fn parse_ord_bytes(bytes: &[u8]) -> Result<OrdFile, OrdError> {
    parse_ord(&crate::text::decode_oracle_text_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_briefing_objectives_map_and_captions() {
        let text = "|0|g|.CAMPAIGN\n|x|-\n|<Briefing body\n>>>>\nBridge\nOil Tanks\n<<<<\nc1m1_c.pcx\nFOB Viper\n1-Start Point\n";
        let ord = parse_ord(text).expect("synthetic ORD parses");
        assert_eq!(ord.briefing, "|0|g|.CAMPAIGN\n|x|-\n|<Briefing body");
        assert_eq!(ord.objectives, ["Bridge", "Oil Tanks"]);
        assert_eq!(ord.map_image, "c1m1_c.pcx");
        assert_eq!(ord.waypoint_captions, ["FOB Viper", "1-Start Point"]);
    }

    #[test]
    fn raw_ord_bytes_preserve_high_font_glyph_bytes() {
        let bytes = b"their mat\xe9riel\n>>>>\nobjective\n<<<<\nmap.pcx\ncaption\n";
        let ord = parse_ord_bytes(bytes).expect("byte-oriented ORD parses");
        assert!(ord.briefing.contains("mat\u{e9}riel"));
        assert!(!ord.briefing.contains('\u{fffd}'));
        assert_eq!(
            ord.briefing
                .chars()
                .find(|ch| *ch as u32 == 0xe9)
                .map(|ch| ch as u32),
            Some(0xe9)
        );
    }

    #[test]
    fn crlf_delimiters_are_lines_after_line_ending_normalization() {
        let text = "briefing\r\n>>>>\r\nobjective\r\n<<<<\r\nmap.pcx\r\ncaption\r\n";
        let ord = parse_ord(text).expect("CRLF ORD parses");
        assert_eq!(ord.briefing, "briefing");
        assert_eq!(ord.objectives, ["objective"]);
        assert_eq!(ord.map_image, "map.pcx");
        assert_eq!(ord.waypoint_captions, ["caption"]);
    }

    #[test]
    fn missing_delimiters_are_structural_errors() {
        assert!(parse_ord("briefing only").is_err());
        assert!(parse_ord("briefing\n>>>>\nobjective\n").is_err());
        assert!(parse_ord("briefing\n>>>>\nobjective\n<<<<\n").is_err());
    }
}
