//! .MIS mission file parser - plaintext, `;` comments, `<`/`<<` section
//! delimiters. Format spec: `docs/specs/mission-format.md`.

/// Parsed mission header - order-significant lines before the first `<`.
#[derive(Debug, Clone)]
pub struct MissionHeader {
    pub terrain_camo: String,
    pub color_map: String,
    pub elevation_map: String,
    pub character_map: String,
    pub char_displacement: String,
    pub char_shader: String,
    pub char_color: String,
    pub cloud_layer: String,
    pub sky_gradient: String,
    pub sun_object: String,
    pub star_field: String,
    pub sun_slope: i32,
    pub lowest_elevation: i32,
    pub cloud_layer_feet: i32,
    pub terrain_scale_bits: i32,
    pub gamma: i32,
    pub saturation: i32,
    pub rgb: [i32; 3],
    pub cannon_rounds: i32,
    pub rockets: i32,
    pub stingers: i32,
    pub hellfire: i32,
    pub artillery: i32,
    pub wingmen: i32,
    pub sidewinders: i32,
    pub line_of_sight: bool,
    /// Header line 25 truncated to the oracle loader's `DAT_0043621e` byte.
    /// Nonzero enables terrain occlusion of radar and moving-map object blips.
    pub line_of_sight_byte: u8,
    pub show_efams: bool,
    pub music: String,
    pub mission_type: i32,
    pub copilot: bool,
    /// Header line 29 truncated to the oracle loader's `DAT_00436222` byte.
    /// Zero means copilot present/enabled; nonzero suppresses copilot voice
    /// reports. This raw lane differs from `copilot` for out-of-range header
    /// integers whose low byte wraps to zero.
    pub copilot_byte: u8,
    pub ideal_altitude: i32,
    pub magic_pal: i32,
    pub obj_weight: i32,
    /// Header line 33 as a raw integer, copied by the oracle loader into the
    /// precipitation mode dword `DAT_00436228`: exactly 1 = snow, exactly
    /// 2 = rain, any other value = no precipitation.
    pub snowfall: i32,
    /// Header line 34 as a raw integer. The preflight loader byte-truncates
    /// this value; nonzero suppresses adjustable-loadout initialization in
    /// training missions.
    pub fixed_loadout_suppression: i32,
}

/// A player or NPC waypoint. Coordinates in mission script units (0-8191,
/// one unit per terrain cell spanning the full 8192-cell position torus;
/// the oracle converts them with <<19 into object-position units - see
/// position-units-spec).
#[derive(Debug, Clone)]
pub struct Waypoint {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// A fully parsed mission file.
#[derive(Debug)]
pub struct Mission {
    pub header: MissionHeader,
    /// .AI behavior files to load (bare names).
    pub ai_files: Vec<String>,
    /// Player waypoints.
    pub waypoints: Vec<Waypoint>,
    /// Wind timeline entries from the fixed second section. Headings are
    /// stored in the oracle's shifted full-circle form (`byte << 0x18`).
    pub wind_segments: Vec<crate::ai::WindSegment>,
    /// NPC waypoint groups B through P in mission order. Coordinates use
    /// the same whole-cell script units as player waypoints; group entries
    /// are unnamed in the file and are referenced externally as B1..P9.
    pub npc_waypoints: Vec<(u8, Vec<(i32, i32)>)>,
    /// Raw trigger script lines per section. Retail missions contain one
    /// mission trigger section; the vector shape preserves the parser's
    /// structural detection. The oracle's second compile pass is a built-in
    /// wingman/alert script embedded in the executable, not another mission
    /// section. Lines have comments and whitespace already stripped,
    /// lowercase verbs preserved as-written.
    pub trigger_sections: Vec<Vec<String>>,
}

fn strip_comment(line: &str) -> &str {
    match line.find(';') {
        Some(comment_index) => &line[..comment_index],
        None => line,
    }
}

fn parse_int_list(text: &str) -> Vec<i32> {
    text.split(',')
        .filter_map(|token| token.trim().parse::<i32>().ok())
        .collect()
}

/// Parse error with line context.
#[derive(Debug)]
pub struct MisError(pub String);

impl std::fmt::Display for MisError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "mission parse error: {}", self.0)
    }
}
impl std::error::Error for MisError {}

/// Parse a .MIS file. Sections are delimited by lines consisting of `<`
/// or `<<`; mission trigger sections are identified structurally by their
/// leading `if` line.
pub fn parse(text: &str) -> Result<Mission, MisError> {
    let fail = |message: &str| MisError(message.to_string());
    // Split into sections on delimiter lines.
    let mut sections: Vec<Vec<String>> = vec![vec![]];
    for source_line in text.lines() {
        let line = strip_comment(source_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('<') {
            sections.push(vec![]);
            continue;
        }
        sections.last_mut().unwrap().push(line.to_string());
    }
    if sections.len() < 2 {
        return Err(fail("no sections found"));
    }
    let header_fields = &sections[0];
    if header_fields.len() < 34 {
        return Err(fail("header too short"));
    }
    let int_at = |field_index: usize| -> Result<i32, MisError> {
        header_fields[field_index].trim()
            .parse::<i32>()
            .map_err(|_| fail(&format!("header line {} not an int: {:?}", field_index + 1, header_fields[field_index])))
    };
    let pair = |field_index: usize| -> Vec<i32> { parse_int_list(&header_fields[field_index]) };
    let rgbv = pair(16);
    let gamma_sat = pair(15);
    let line_of_sight_byte = int_at(24)? as u8;
    let copilot_byte = int_at(28)? as u8;
    let header = MissionHeader {
        terrain_camo: header_fields[0].clone(),
        color_map: header_fields[1].clone(),
        elevation_map: header_fields[2].clone(),
        character_map: header_fields[3].clone(),
        char_displacement: header_fields[4].clone(),
        char_shader: header_fields[5].clone(),
        char_color: header_fields[6].clone(),
        cloud_layer: header_fields[7].clone(),
        sky_gradient: header_fields[8].clone(),
        sun_object: header_fields[9].clone(),
        star_field: header_fields[10].clone(),
        sun_slope: int_at(11)?,
        lowest_elevation: int_at(12)?,
        cloud_layer_feet: int_at(13)?,
        terrain_scale_bits: int_at(14)?,
        gamma: gamma_sat.first().copied().unwrap_or(128),
        saturation: gamma_sat.get(1).copied().unwrap_or(128),
        rgb: [
            rgbv.first().copied().unwrap_or(128),
            rgbv.get(1).copied().unwrap_or(128),
            rgbv.get(2).copied().unwrap_or(128),
        ],
        cannon_rounds: int_at(17)?,
        rockets: int_at(18)?,
        stingers: int_at(19)?,
        hellfire: int_at(20)?,
        artillery: int_at(21)?,
        wingmen: int_at(22)?,
        sidewinders: int_at(23)?,
        line_of_sight: line_of_sight_byte != 0,
        line_of_sight_byte,
        show_efams: int_at(25)? != 0,
        music: header_fields[26].clone(),
        mission_type: int_at(27)?,
        copilot: copilot_byte == 0,
        copilot_byte,
        ideal_altitude: int_at(29)?,
        magic_pal: int_at(30)?,
        obj_weight: int_at(31)?,
        snowfall: int_at(32)?,
        fixed_loadout_suppression: int_at(33)?,
    };

    // Middle sections: 1 = AI list, 2 = wind, 3 = waypoints, then NPC
    // groups, last two = triggers. Positions after the AI list are not
    // rigidly fixed across missions, so identify triggers structurally:
    // trigger sections start with the `if` keyword.
    let remaining_sections = &sections[1..];
    let ai_files = remaining_sections.first().cloned().unwrap_or_default();

    let mut waypoints = Vec::new();
    let mut wind_segments = Vec::new();
    let mut npc_waypoints = Vec::new();
    let mut trigger_sections = Vec::new();
    let mut player_waypoint_block_seen = false;
    let mut npc_group_letter = b'b';
    for (section_index, section_lines) in remaining_sections.iter().enumerate().skip(1) {
        // Section two in the oracle parser is the W-entry wind timeline:
        // W,start,stop,heading[,speed]. Speed defaults to 10; heading is
        // shifted left 0x18 into the full-circle angle representation.
        if section_index == 1 {
            for line in section_lines {
                let fields: Vec<&str> = line.split(',').map(|token| token.trim()).collect();
                if fields.len() < 4 || !fields[0].eq_ignore_ascii_case("w") {
                    continue;
                }
                let (Ok(start), Ok(stop), Ok(heading)) = (
                    fields[1].parse::<i64>(),
                    fields[2].parse::<i64>(),
                    fields[3].parse::<i32>(),
                ) else {
                    continue;
                };
                let speed = fields
                    .get(4)
                    .and_then(|field| field.parse::<u32>().ok())
                    .unwrap_or(10);
                wind_segments.push(crate::ai::WindSegment {
                    start,
                    stop,
                    heading: (heading as u32) << 24,
                    speed,
                });
            }
            continue;
        }
        let first = section_lines.first().map(|line| line.to_lowercase());
        if first.as_deref() == Some("if") {
            trigger_sections.push(section_lines.clone());
            continue;
        }

        // Player waypoint lines are `NAME, x, y`. NPC group lines are only
        // `x, y`; the group letter labels live in comments and therefore do
        // not survive comment stripping. Their order is fixed B through P,
        // including empty groups, so positional section order is the format.
        let mut unnamed_coords = Vec::new();
        for line in section_lines {
            let fields: Vec<&str> = line.split(',').map(|token| token.trim()).collect();
            // Player waypoint rows have exactly the structural form
            // `NAME,x,y`. Wind rows are `W,start,stop,heading[,speed]`; even
            // if a mission's delimiter layout places them outside the fixed
            // wind section, their arity and W label exclude them here.
            if fields.len() == 3 && !fields[0].eq_ignore_ascii_case("w") {
                if let (Ok(x), Ok(y)) = (fields[1].parse::<i32>(), fields[2].parse::<i32>()) {
                    waypoints.push(Waypoint {
                        name: fields[0].to_string(),
                        x,
                        y,
                    });
                }
            } else if fields.len() == 2 {
                if let (Ok(x), Ok(y)) = (fields[0].parse::<i32>(), fields[1].parse::<i32>()) {
                    unnamed_coords.push((x, y));
                }
            }
        }

        if !player_waypoint_block_seen {
            // The first waypoint-data section is the player waypoint block.
            // Missions without a player route still emit its (empty) section
            // delimiter, so the B..P groups are positional successors rather
            // than being gated on the block containing named rows.
            player_waypoint_block_seen = true;
        } else if npc_group_letter <= b'p' {
            npc_waypoints.push((npc_group_letter, unnamed_coords));
            npc_group_letter += 1;
        }
    }

    // The oracle mission compiler starts at the first trigger stream and
    // stops at its closing section delimiter. Its second compile pass is the
    // executable's built-in wingman/alert script, not a later mission
    // section, so later IF-led mission sections are unreachable.
    trigger_sections.truncate(1);

    Ok(Mission {
        header,
        ai_files,
        waypoints,
        wind_segments,
        npc_waypoints,
        trigger_sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_c1m1_shape() -> String {
        let mut lines = vec![
            "green".to_string(),
            "c1m1_c.pcx".to_string(),
            "c1m1_d.pcx".to_string(),
            "c1m1_m.pcx".to_string(),
            "teramapd.pcx".to_string(),
            "teramaps.pcx".to_string(),
            "teramapc.pcx".to_string(),
            "clouds01.pcx".to_string(),
            "skygrad1.pcx".to_string(),
            "SUN.3DO".to_string(),
            "-".to_string(),
            "25".to_string(),
            "600".to_string(),
            "1250".to_string(),
            "20".to_string(),
            "128,105".to_string(),
            "128,115,110".to_string(),
            "500".to_string(),
            "56".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "1".to_string(),
            "1".to_string(),
            "A".to_string(),
            "1".to_string(),
            "0".to_string(),
            "40".to_string(),
            "425".to_string(),
            "19".to_string(),
            "0".to_string(),
            "1".to_string(),
            "<".to_string(),
            "player".to_string(),
            "<".to_string(),
            "W,0,90,203,7".to_string(),
            "W,90,150,203,5".to_string(),
            "W,150,210,203,6".to_string(),
            "W,210,270,203,7".to_string(),
            "W,270,330,203,8".to_string(),
            "W,330,390,203,9".to_string(),
            "<".to_string(),
        ];
        for index in 0..10 {
            lines.push(format!("WP{}, {}, {}", index + 1, 1000 + index, 2000 + index));
        }
        // B through I are empty positional sections; J carries ten entries.
        // Nine delimiters end the player section plus those eight groups.
        for _ in 0..9 {
            lines.push("<".to_string());
        }
        for index in 0..10 {
            lines.push(format!("{}, {}", 5824 + index, 3490 + index));
        }
        lines.extend(["<", "if", "time, 1", "then", "end"].into_iter().map(str::to_string));
        lines.join("\n")
    }

    #[test]
    fn wind_rows_never_become_player_waypoints() {
        let mission = parse(&synthetic_c1m1_shape()).expect("synthetic mission parses");
        assert_eq!(mission.wind_segments.len(), 6);
        assert_eq!(mission.waypoints.len(), 10);
        assert!(mission.waypoints.iter().all(|waypoint| !waypoint.name.eq_ignore_ascii_case("w")));
        assert_eq!((mission.waypoints[0].x, mission.waypoints[0].y), (1000, 2000));
        assert_eq!((mission.waypoints[9].x, mission.waypoints[9].y), (1009, 2009));
        assert_eq!(mission.header.fixed_loadout_suppression, 1);
        assert_eq!(mission.header.snowfall, 0);
        for mode in [1, 2] {
            let text = synthetic_c1m1_shape().replacen(
                "\n19\n0\n1\n<",
                &format!("\n19\n{mode}\n1\n<"),
                1,
            );
            assert_eq!(parse(&text).unwrap().header.snowfall, mode);
        }
        assert_eq!(mission.header.copilot_byte, 0);
        assert!(mission.header.copilot);
        assert_eq!(mission.header.line_of_sight_byte, 1);
        assert!(mission.header.line_of_sight);

        let los_wrapped = synthetic_c1m1_shape().replacen("\n1\n1\nA\n", "\n256\n1\nA\n", 1);
        let mission = parse(&los_wrapped).expect("line-of-sight-wrapped mission parses");
        assert_eq!(
            mission.header.line_of_sight_byte, 0,
            "the oracle loader truncates the header integer to a byte"
        );
        assert!(!mission.header.line_of_sight);

        let copilot_disabled = synthetic_c1m1_shape().replacen("\n0\n40\n", "\n1\n40\n", 1);
        let mission = parse(&copilot_disabled).expect("copilot-disabled mission parses");
        assert_eq!(mission.header.copilot_byte, 1);
        assert!(!mission.header.copilot);

        let copilot_wrapped = synthetic_c1m1_shape().replacen("\n0\n40\n", "\n256\n40\n", 1);
        let mission = parse(&copilot_wrapped).expect("copilot-wrapped mission parses");
        assert_eq!(
            mission.header.copilot_byte, 0,
            "the oracle loader truncates the header integer to a byte"
        );
        assert!(mission.header.copilot);
    }

    #[test]
    fn empty_player_waypoint_block_still_opens_npc_groups() {
        // Missions without a player route (for example C8M6 Border Guard)
        // emit an empty player waypoint section. The B..P group sections
        // that follow are positional successors of that block, so dropping
        // them would leave every compiled NPC route unresolved.
        let text = synthetic_c1m1_shape()
            .lines()
            .filter(|line| !line.starts_with("WP"))
            .collect::<Vec<_>>()
            .join("\n");
        let mission = parse(&text).expect("synthetic mission parses");
        assert!(mission.waypoints.is_empty());
        let j_group = mission
            .npc_waypoints
            .iter()
            .find(|(letter, _)| *letter == b'j')
            .expect("J group parsed after an empty player waypoint block");
        assert_eq!(j_group.1.len(), 10);
        assert_eq!(j_group.1[0], (5824, 3490));
    }

    #[test]
    fn npc_waypoint_sections_keep_zero_based_positional_order() {
        let mission = parse(&synthetic_c1m1_shape()).expect("synthetic mission parses");
        let j_group = mission
            .npc_waypoints
            .iter()
            .find(|(letter, _)| *letter == b'j')
            .expect("J group parsed in B-through-P positional order");
        assert_eq!(j_group.1.len(), 10);
        assert_eq!(j_group.1[0], (5824, 3490));
        assert_eq!(j_group.1[9], (5833, 3499));
    }

    #[test]
    fn later_if_led_sections_are_unreachable_after_the_first_trigger_stream() {
        let mut text = synthetic_c1m1_shape();
        text.push_str("\n<\nif\ntime, 2\nthen\nwin\n");
        let mission = parse(&text).expect("synthetic mission parses");
        assert_eq!(mission.trigger_sections.len(), 1);
        assert_eq!(mission.trigger_sections[0], ["if", "time, 1", "then", "end"]);
    }
}
