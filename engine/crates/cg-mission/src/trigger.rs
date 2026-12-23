//! Trigger script compiler - text to typed IR.
//!
//! The oracle compiles to threaded bytecode; we compile to a typed IR per
//! the architecture decision (structural independence, behavioral
//! equivalence). What must match exactly, per `docs/fn-db/trigger-system.md`:
//!
//! - operand scaling at compile time: TIME/COUN seconds ×60 → ticks,
//!   NEAR/FART distance ×0x15555, ABOV/BELO (int+8)×0x15555, SPEE ×0x4cc
//! - unit addressing: separate group and positional decoders. Both are the
//!   oracle's non-validating mask arithmetic, not alphabetic grammars;
//!   positional digit forms are zero-based grid entries, and the positional
//!   fallback strips a leading W/w and adds the +0xa0 object namespace offset.
//! - connective semantics: opcodes 4/5 (ORN/ANDN) invert; edge-trigger
//!   firing is a runtime property (see runtime.rs)

/// Seconds-to-ticks scaling at 60hz.
pub const SECONDS_TO_TICKS: i64 = 60;
/// Fixed-point distance/altitude unit: one foot in object-position units.
pub const DIST_UNIT: i64 = crate::fixed_math::POSITION_UNITS_PER_FOOT;
/// Speed scaling unit.
pub const SPEED_UNIT: i64 = 1_228;

/// Byte-exact text of the oracle's built-in wingman/alert trigger stream at
/// executable VA 00462c1d (file offset 0x6201d). The stream is 499 bytes and
/// ends immediately before the `<` terminator at VA 00462e10. Its mixed CR
/// and CRLF line endings are part of the stored bytes; compilation treats
/// both as whitespace exactly like the oracle lexer.
pub const EMBEDDED_WINGMAN_ALERT_SCRIPT: &str =
    "\r\nIF\r\nWING, 1\rTHEN\rSQUAK, CPLT731.WAV, 15\rIF\r\nWING, 2\rTHEN\rSQUAK, CPLT732.WAV, 15\rIF\r\nWING, 3\rTHEN\rSQUAK, CPLT733.WAV, 15\rIF\r\nWING, 4\rTHEN\rSQUAK, CPLT734.WAV, 15\rIF\r\nWING, 5\rTHEN\rSQUAK, CPLT735.WAV, 15\rIF\r\nWING, 6\rTHEN\rSQUAK, CPLT736.WAV, 15\rIF\r\nWING, 7\rTHEN\rSQUAK, CPLT737.WAV, 15\rIF\r\nWING, 8\rTHEN\rSQUAK, CPLT738.WAV, 15\rIF\r\nSPEED, 22\rAND\rTIME, 20\rAND\rGEAR\rTHEN\rPLAY, OCV017.WAV\rIF\r\nSPEED, 167\rTHEN\rSQUAK, OCV038.WAV, 150\rIF\r\nTGND\rTHEN\rSQUAK, WING057.WAV, 300\rIF\r\nTAIR\rTHEN\rSQUAK, WING056.WAV, 300\r";

/// Number of rules in [`EMBEDDED_WINGMAN_ALERT_SCRIPT`].
pub const EMBEDDED_WINGMAN_ALERT_RULES: usize = 12;

/// Fixed-width DOS 8.3 sound name stored inline in trigger bytecode.
/// Twelve bytes are exactly enough for `12345678.123`; unused bytes are zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundName(pub [u8; 12]);

impl SoundName {
    pub fn parse(text: &str) -> Result<Self, CompileError> {
        let bytes = text.as_bytes();
        if bytes.is_empty() || bytes.len() > 12 {
            return Err(CompileError(format!("bad sound filename {text:?}")));
        }
        if bytes.iter().any(|&b| b < 32 || b == b',' || b == b';') {
            return Err(CompileError(format!("bad sound filename {text:?}")));
        }
        let mut out = [0u8; 12];
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(SoundName(out))
    }

    pub fn as_str_lossy(&self) -> String {
        let end = self.0.iter().position(|&byte| byte == 0).unwrap_or(self.0.len());
        String::from_utf8_lossy(&self.0[..end]).into_owned()
    }
}

/// Connective between consecutive conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connective {
    And,
    Or,
    Nor,
    Nand,
    Orn,  // inverted variant: result XOR 1
    Andn, // inverted variant: result XOR 1
}

impl Connective {
    /// Oracle bytecode opcode emitted between condition records. The
    /// interpreter dispatches on this byte; 4/5 are the XOR-1 variants.
    pub fn opcode(self) -> u32 {
        match self {
            Connective::And => 0,
            Connective::Or => 1,
            Connective::Nor => 2,
            Connective::Nand => 3,
            Connective::Orn => 4,
            Connective::Andn => 5,
        }
    }

    /// Combine an accumulated value with the next condition's value.
    /// Oracle semantics per the interpreter: opcodes 4/5 XOR with 1.
    pub fn apply(self, accumulated: bool, next_value: bool) -> bool {
        match self {
            Connective::And => accumulated && next_value,
            Connective::Or => accumulated || next_value,
            Connective::Nor => !(accumulated || next_value),
            Connective::Nand => !(accumulated && next_value),
            Connective::Orn => accumulated || !next_value,
            Connective::Andn => accumulated && !next_value,
        }
    }
}

/// Oracle byte-valued unit/position operand. The value's meaning depends on
/// the verb operand that produced it: group operands are object-group bytes,
/// while positional operands are unified position-table indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitRef(pub u32);

/// The oracle lexer leaves the carriage return immediately after a token in
/// memory. `compile_section` receives line strings with that terminator
/// removed, so bytes beyond the retained token are modeled as CR. For the
/// stock malformed operands this distinction matters: the byte following a
/// one-character operand is the line terminator, not a NUL terminator.
const ORACLE_LINE_END: u8 = b'\r';

fn operand_byte(line_bytes: &[u8], byte_index: usize) -> u8 {
    line_bytes.get(byte_index).copied().unwrap_or(ORACLE_LINE_END)
}

/// Mask arithmetic in oracle helper 004644e4. There is deliberately no
/// alphabetic validation: every byte is reduced with `(byte - 1) & 0x1f`.
/// ASCII case folding falls out of the mask, so A/a are both zero. A second
/// byte at or above ASCII `A` adds 32; its identity does not participate.
fn oracle_group_decode(first_byte: u8, second_byte: u8) -> u32 {
    let group_base = (first_byte.wrapping_sub(1) & 31) as u32;
    let pair_extension = u32::from(second_byte >= b'A');
    group_base + pair_extension * 32
}

fn oracle_byte(value: u32) -> UnitRef {
    UnitRef((value as u8) as u32)
}

/// Decode a group/unit operand with oracle helper 004644e4. The helper is
/// total byte arithmetic rather than a validating grammar.
pub fn decode_group_unit(name: &str) -> Option<UnitRef> {
    let bytes = name.trim().as_bytes();
    Some(oracle_byte(oracle_group_decode(
        operand_byte(bytes, 0),
        operand_byte(bytes, 1),
    )))
}

/// Decode a positional/grid operand with oracle helper 004644fb. Digit forms
/// are zero-based ten-per-letter grid entries (`A1`=0, `J1`=90, `J:`=99).
/// The first-byte grid test uses the oracle's masked arithmetic, not an
/// alphabetic-character test. Non-digit forms consume one leading ASCII W/w
/// before the base decode, then add the +0xa0 object-position namespace
/// (`WW`=182, `WC`=162, `WO`=174).
pub fn decode_position_unit(name: &str) -> Option<UnitRef> {
    let bytes = name.trim().as_bytes();
    let first_byte = operand_byte(bytes, 0);
    let second_byte = operand_byte(bytes, 1);
    let grid_base = (first_byte.wrapping_sub(1) & 31) as u32;

    // The digit-grid fast path is selected only when byte 1 is inclusive
    // ASCII '0'..=':' and the masked first-byte value is below 0x10. '1' is
    // slot zero and ':' is slot nine (digit ten). For '0', the oracle
    // decrements the low digit nibble to 0xff and its sign test skips the
    // digit addition, yielding the ten-base without wrapping to slot -1.
    if (b'0'..=b':').contains(&second_byte) && grid_base < 16 {
        let ten_base = grid_base * 10;
        let digit_value = (second_byte & 15).wrapping_sub(1);
        let decoded = if (digit_value as i8) >= 0 {
            ten_base + digit_value as u32
        } else {
            ten_base
        };
        return Some(oracle_byte(decoded));
    }

    // Fallback path: a leading W/w is consumed by an explicit INC EDI in the
    // oracle helper before calling 004644e4, then 0xa0 is added with byte
    // wraparound. This path is also arithmetic-only; punctuation, digits,
    // NULs, and control bytes all produce a bytecode value.
    let cursor = usize::from(matches!(first_byte, b'W' | b'w'));
    let decoded_base = oracle_group_decode(
        operand_byte(bytes, cursor),
        operand_byte(bytes, cursor + 1),
    );
    Some(oracle_byte(decoded_base + 160))
}

/// Backwards-compatible name for the positional decoder. New code should
/// select `decode_group_unit` or `decode_position_unit` explicitly.
pub fn decode_unit(name: &str) -> Option<UnitRef> {
    decode_position_unit(name)
}

/// A compiled condition or action. Operands are pre-scaled compile-time
/// constants matching the oracle's transformations.
#[derive(Debug, Clone, PartialEq)]
pub enum Verb {
    // conditions
    Time { ticks: i64 },
    Count { ticks: i64 },
    Near { dist: i64, unit: UnitRef },
    Far { dist: i64, unit: UnitRef },
    Above { alt: i64 },
    Below { alt: i64 },
    Speed { speed: i64 },
    Elim { unit: UnitRef },
    Alive { unit: UnitRef },
    Intact { unit: UnitRef },
    Destroyed { unit: UnitRef },
    /// SEES has one group operand in the oracle: it reads that group's
    /// sticky target-acquisition byte. The two-operand relational bitmap
    /// belongs to ENCO.
    Sees { unit: UnitRef },
    Enco { a: UnitRef, b: UnitRef },
    Waypoint { unit: UnitRef, target: UnitRef },
    Face { target: UnitRef },
    NotFace { target: UnitRef },
    /// TAIR: current validated target is an air/goal object. Despite the
    /// script token's appearance in isolation, this is not a player-airborne
    /// predicate.
    TargetAir,
    /// TGND: current validated target is not an air/goal object after the
    /// shared oracle targetability gates.
    TargetGround,
    GearDeployed,
    RocketsLe { n: i64 },
    HellfireLe { n: i64 },
    StingerLe { n: i64 },
    ArtilleryLe { n: i64 },
    WeaponState { n: i64 },
    DamageLe { n: i64 },
    WingmanEvent { id: i64 },
    // actions
    Win,
    Lose,
    End,
    Text { id: i64 },
    Play { asset: SoundName },
    Squa { cooldown_ticks: i64, asset: SoundName },
    Pend { delay_ticks: i64, asset: SoundName },
    Flash { slot: i64, duration_ticks: i64 },
    Kill { unit: UnitRef, count: i64 },
    Vaporize { unit: UnitRef },
    Route { unit: UnitRef, route: i64 },
    SetAi { unit: UnitRef, ai: i64 },
    ClearCounter,
    Alert { level: i64 },
    Attack { unit: UnitRef },
}

/// One compiled rule: conditions joined by connectives, then actions.
/// Edge-gated actions use the oracle's once-only per-rule state byte: the
/// byte is written when the action fires and is not re-armed when the
/// combined condition later becomes false. SQUA-type repeating behavior is
/// a runtime concern.
#[derive(Debug)]
pub struct Rule {
    /// (connective-to-previous, verb); first connective is meaningless.
    pub conditions: Vec<(Connective, Verb)>,
    pub actions: Vec<Verb>,
}

#[derive(Debug)]
pub struct CompileError(pub String);

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "trigger compile error: {}", self.0)
    }
}
impl std::error::Error for CompileError {}

fn operands(line: &str) -> (String, Vec<String>) {
    let mut segments = line.splitn(2, ',');
    let verb = segments.next().unwrap_or("").trim().to_lowercase();
    let operand_list = segments
        .next()
        .map(|remainder| remainder.split(',').map(|token| token.trim().to_string()).collect())
        .unwrap_or_default();
    (verb, operand_list)
}

fn parse_int_value(text: &str) -> Option<i64> {
    // hex H suffix support per the mission lexer
    if let Some(hex) = text.strip_suffix(['h', 'H']) {
        i64::from_str_radix(hex, 16).ok()
    } else {
        text.parse::<i64>().ok()
    }
}

fn int_op(operands: &[String], operand_index: usize) -> Result<i64, CompileError> {
    operands.get(operand_index)
        .and_then(|text| parse_int_value(text))
        .ok_or_else(|| CompileError(format!("bad integer operand: {:?}", operands.get(operand_index))))
}

/// Integer operands stored as one zero-extended byte in oracle bytecode.
fn byte_op(operands: &[String], operand_index: usize) -> Result<i64, CompileError> {
    Ok((int_op(operands, operand_index)? as u8) as i64)
}

fn sound_op(operands: &[String], operand_index: usize) -> Result<SoundName, CompileError> {
    operands.get(operand_index)
        .ok_or_else(|| CompileError(format!("missing sound operand {operand_index}")))
        .and_then(|text| SoundName::parse(text))
}

/// Sound actions in retail missions normally write the filename first and
/// the timing parameter second (`pend, BASE001.wav, 0`). Some oracle notes
/// describe bytecode in numeric-first order, so accept either textual order
/// and return (sound, numeric parameter).
fn sound_and_number(operands: &[String]) -> Result<(SoundName, i64), CompileError> {
    if operands.len() < 2 {
        return Err(CompileError("sound action needs filename and timing operand".into()));
    }
    if parse_int_value(&operands[0]).is_some() {
        Ok((sound_op(operands, 1)?, int_op(operands, 0)?))
    } else {
        Ok((sound_op(operands, 0)?, int_op(operands, 1)?))
    }
}

fn group_unit_op(operands: &[String], operand_index: usize) -> Result<UnitRef, CompileError> {
    operands.get(operand_index)
        .and_then(|text| decode_group_unit(text))
        .ok_or_else(|| CompileError(format!("bad group unit operand: {:?}", operands.get(operand_index))))
}

fn position_unit_op(operands: &[String], operand_index: usize) -> Result<UnitRef, CompileError> {
    operands.get(operand_index)
        .and_then(|text| decode_position_unit(text))
        .ok_or_else(|| CompileError(format!("bad position unit operand: {:?}", operands.get(operand_index))))
}

fn compile_verb(
    verb: &str,
    operands: &[String],
    in_conditions: bool,
) -> Result<Verb, CompileError> {
    let bad = || CompileError(format!("unknown trigger verb {verb:?}"));
    match verb {
        // conditions with compile-time scaling
        "time" => Ok(Verb::Time { ticks: int_op(operands, 0)? * SECONDS_TO_TICKS }),
        "coun" | "counter" => Ok(Verb::Count { ticks: int_op(operands, 0)? * SECONDS_TO_TICKS }),
        "near" | "nearer" => Ok(Verb::Near { dist: int_op(operands, 0)? * DIST_UNIT, unit: position_unit_op(operands, 1)? }),
        "fart" | "farther" => Ok(Verb::Far { dist: int_op(operands, 0)? * DIST_UNIT, unit: position_unit_op(operands, 1)? }),
        "abov" | "above" => Ok(Verb::Above { alt: (int_op(operands, 0)? + 8) * DIST_UNIT }),
        "belo" | "below" => Ok(Verb::Below { alt: (int_op(operands, 0)? + 8) * DIST_UNIT }),
        "spee" | "speed" => Ok(Verb::Speed { speed: int_op(operands, 0)? * SPEED_UNIT }),
        "aliv" | "alive" if in_conditions => Ok(Verb::Alive { unit: group_unit_op(operands, 0)? }),
        "inta" | "intact" if in_conditions => Ok(Verb::Intact { unit: group_unit_op(operands, 0)? }),
        "dest" | "destroyed" if in_conditions => Ok(Verb::Destroyed { unit: group_unit_op(operands, 0)? }),
        "kill" | "killed" if in_conditions => Ok(Verb::Kill { unit: group_unit_op(operands, 0)?, count: byte_op(operands, 1)? }),
        "atta" | "attacked" if in_conditions => Ok(Verb::Attack { unit: group_unit_op(operands, 0)? }),
        "sees" => Ok(Verb::Sees { unit: group_unit_op(operands, 0)? }),
        "enco" | "encounter" => Ok(Verb::Enco { a: group_unit_op(operands, 0)?, b: group_unit_op(operands, 1)? }),
        "wayp" | "waypoint" => Ok(Verb::Waypoint { unit: group_unit_op(operands, 0)?, target: position_unit_op(operands, 1)? }),
        "face" | "faces" => Ok(Verb::Face { target: position_unit_op(operands, 0)? }),
        "notf" | "notfaces" => Ok(Verb::NotFace { target: position_unit_op(operands, 0)? }),
        "tair" | "airborne" => Ok(Verb::TargetAir),
        "tgnd" | "onground" => Ok(Verb::TargetGround),
        "gear" => Ok(Verb::GearDeployed),
        "rock" | "rocket" | "rockets" => Ok(Verb::RocketsLe { n: byte_op(operands, 0)? }),
        "hell" | "hellfire" => Ok(Verb::HellfireLe { n: byte_op(operands, 0)? }),
        "stin" | "stinger" => Ok(Verb::StingerLe { n: byte_op(operands, 0)? }),
        "arti" | "artillery" => Ok(Verb::ArtilleryLe { n: int_op(operands, 0)? }),
        "weap" | "weapon" => Ok(Verb::WeaponState { n: int_op(operands, 0)? }),
        "dama" | "damage" => Ok(Verb::DamageLe { n: byte_op(operands, 0)? }),
        "wing" | "wingman" => Ok(Verb::WingmanEvent { id: byte_op(operands, 0)? }),
        // actions
        "win" if !in_conditions => Ok(Verb::Win),
        "lose" if !in_conditions => Ok(Verb::Lose),
        "end" if !in_conditions => Ok(Verb::End),
        "text" if !in_conditions => Ok(Verb::Text { id: byte_op(operands, 0)? }),
        "play" if !in_conditions => Ok(Verb::Play { asset: sound_op(operands, 0)? }),
        "elim" | "eliminate" if !in_conditions => Ok(Verb::Elim { unit: group_unit_op(operands, 0)? }),
        "vapo" | "vaporize" if !in_conditions => Ok(Verb::Vaporize { unit: group_unit_op(operands, 0)? }),
        "rout" | "route" if !in_conditions => Ok(Verb::Route {
            unit: group_unit_op(operands, 0)?,
            route: position_unit_op(operands, 1)?.0 as i64,
        }),
        "seta" | "setai" if !in_conditions => Ok(Verb::SetAi { unit: group_unit_op(operands, 0)?, ai: byte_op(operands, 1)? }),
        "clea" | "clearcounter" if !in_conditions => Ok(Verb::ClearCounter),
        "aler" | "alert" if !in_conditions => Ok(Verb::Alert { level: byte_op(operands, 0)? }),
        "flas" | "flash" if !in_conditions => Ok(Verb::Flash {
            slot: byte_op(operands, 0)?,
            duration_ticks: int_op(operands, 1).unwrap_or(0) * SECONDS_TO_TICKS,
        }),
        "squa" | "squak" if !in_conditions => {
            let (asset, seconds) = sound_and_number(operands)?;
            Ok(Verb::Squa {
                cooldown_ticks: seconds * SECONDS_TO_TICKS,
                asset,
            })
        }
        "pend" if !in_conditions => {
            let (asset, half_seconds) = sound_and_number(operands)?;
            Ok(Verb::Pend {
                delay_ticks: half_seconds * 30,
                asset,
            })
        }
        _ => Err(bad()),
    }
}

/// Compile one trigger section (lines of one rule sequence) into rules.
/// Structure: `if` starts conditions, `then` starts actions; a new `if`
/// begins the next rule.
pub fn compile_section(lines: &[String]) -> Result<Vec<Rule>, CompileError> {
    let mut rules = Vec::new();
    let mut conditions: Vec<(Connective, Verb)> = Vec::new();
    let mut actions: Vec<Verb> = Vec::new();
    let mut in_conditions = false;
    let mut in_actions = false;
    let mut pending_connective = Connective::And;
    let mut rule_open = false;

    for line in lines {
        let (verb, operands) = operands(line);
        match verb.as_str() {
            "if" => {
                if rule_open {
                    rules.push(Rule { conditions: conditions.clone(), actions: actions.clone() });
                    conditions.clear();
                    actions.clear();
                }
                rule_open = true;
                in_conditions = true;
                in_actions = false;
                pending_connective = Connective::And;
            }
            "then" => {
                in_conditions = false;
                in_actions = true;
            }
            "and" => pending_connective = Connective::And,
            "or" => pending_connective = Connective::Or,
            "nor" => pending_connective = Connective::Nor,
            "nand" => pending_connective = Connective::Nand,
            "orn" => pending_connective = Connective::Orn,
            "andn" => pending_connective = Connective::Andn,
            "" => {}
            token => {
                if !rule_open {
                    return Err(CompileError(format!("verb {token:?} outside any rule")));
                }
                let compiled = compile_verb(token, &operands, in_conditions)?;
                if in_conditions {
                    conditions.push((pending_connective, compiled));
                } else if in_actions {
                    actions.push(compiled);
                } else {
                    return Err(CompileError(format!("verb {token:?} outside if/then clause")));
                }
            }
        }
    }
    if rule_open {
        rules.push(Rule { conditions, actions });
    }
    Ok(rules)
}

/// Split the byte-exact embedded script into lexer-equivalent rule lines.
/// The stored stream uses both CRLF and lone CR; both are separators here.
pub fn embedded_wingman_alert_lines() -> Vec<String> {
    EMBEDDED_WINGMAN_ALERT_SCRIPT
        .split(|character| character == '\r' || character == '\n')
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Compile the oracle's second, built-in trigger pass. Rule ordinals are not
/// reset by this function; callers append the returned rules after the
/// mission stream so the host vector index is the same continuous ordinal
/// sequence produced by `trigger_compile_all`.
pub fn compile_embedded_wingman_alert_script() -> Result<Vec<Rule>, CompileError> {
    compile_section(&embedded_wingman_alert_lines())
}

/// Compile the complete oracle trigger stream for a mission: the first
/// mission trigger section followed by the executable's built-in wingman and
/// alert rules. `trigger_compile_all` always performs both passes, including
/// missions whose first pass is empty; later IF-led mission sections are not
/// part of the oracle stream.
pub fn compile_mission_trigger_stream(mission: &crate::mis::Mission) -> Result<Vec<Rule>, CompileError> {
    let mut rules = match mission.trigger_sections.first() {
        Some(section) => compile_section(section)?,
        None => Vec::new(),
    };
    rules.extend(compile_embedded_wingman_alert_script()?);
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn time_compiles_seconds_to_ticks() {
        let rules = compile_section(&lines(&["if", "time, 1200", "then", "end"])).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0].conditions[0].1,
            Verb::Time { ticks: 1200 * 60 }
        );
        assert_eq!(rules[0].actions[0], Verb::End);
    }

    #[test]
    fn group_decoder_is_zero_based_and_pair_extension_is_identity_independent() {
        assert_eq!(decode_group_unit("B"), Some(UnitRef(1)));
        assert_eq!(decode_group_unit("C"), Some(UnitRef(2)));
        assert_eq!(decode_group_unit("O"), Some(UnitRef(14)));
        assert_eq!(decode_group_unit("P"), Some(UnitRef(15)));
        assert_eq!(decode_group_unit("W"), Some(UnitRef(22)));
        assert_eq!(decode_group_unit("Y"), Some(UnitRef(24)));
        assert_eq!(decode_group_unit("Z"), Some(UnitRef(25)));
        // Any second character >= ASCII A adds 32; the second letter's
        // identity is not part of the oracle result.
        assert_eq!(decode_group_unit("BA"), Some(UnitRef(33)));
        assert_eq!(decode_group_unit("BZ"), Some(UnitRef(33)));
        // Digits are not pair letters and do not trigger the +32 extension.
        assert_eq!(decode_group_unit("B3"), Some(UnitRef(1)));
    }

    #[test]
    fn position_decoder_digit_forms_are_zero_based_grid_entries() {
        assert_eq!(decode_position_unit("A1"), Some(UnitRef(0)));
        assert_eq!(decode_position_unit("A8"), Some(UnitRef(7)));
        assert_eq!(decode_position_unit("J1"), Some(UnitRef(90)));
        assert_eq!(decode_position_unit("J3"), Some(UnitRef(92)));
        assert_eq!(decode_position_unit("J5"), Some(UnitRef(94)));
        assert_eq!(decode_position_unit("J:"), Some(UnitRef(99)));
    }

    #[test]
    fn position_decoder_digit_zero_uses_ten_base_without_wrap() {
        assert_eq!(decode_position_unit("A0"), Some(UnitRef(0)));
        assert_eq!(decode_position_unit("B0"), Some(UnitRef(10)));
        assert_eq!(decode_position_unit("J0"), Some(UnitRef(90)));
    }

    #[test]
    fn position_decoder_digit_forms_use_the_masked_base_domain() {
        assert_eq!(decode_position_unit("P1"), Some(UnitRef(150)));
        // Q's masked first-byte value is 0x10, outside the digit-grid base
        // range, so the digit does not produce a grid entry; decoding falls
        // through to the ordinary object-position form instead of wrapping
        // into another grid row. Non-letter bytes can conversely enter the
        // digit path when their masked value is below 0x10.
        assert_ne!(decode_position_unit("Q1"), Some(UnitRef(160)));
    }

    #[test]
    fn position_decoder_strips_w_prefix_and_adds_object_namespace() {
        assert_eq!(decode_position_unit("WW"), Some(UnitRef(182)));
        assert_eq!(decode_position_unit("WC"), Some(UnitRef(162)));
        assert_eq!(decode_position_unit("WO"), Some(UnitRef(174)));
        assert_eq!(decode_unit("wc"), Some(UnitRef(162)));
    }

    #[test]
    fn malformed_retail_position_operands_use_oracle_mask_arithmetic() {
        // These are the exact operand forms present in retail RESOURCE.PFF
        // missions. The oracle helper never rejects them as non-letters:
        // control falls out of the digit-grid fast path or into the fallback
        // arithmetic decoder and still emits one byte.
        assert_eq!(decode_position_unit("6"), Some(UnitRef(181))); // C3M1: waypoint, L,  6
        assert_eq!(decode_position_unit("\u{0}0"), Some(UnitRef(191))); // C3M4/C0M7 raw NUL+'0'
        assert_eq!(decode_position_unit("W0"), Some(UnitRef(175))); // C3M7: nearer, 2000, W0
        assert_eq!(decode_position_unit("01"), Some(UnitRef(150))); // C5M6: route, zz, 01
    }

    #[test]
    fn inverted_connectives_negate_next_operand() {
        assert_eq!(Connective::Orn.apply(false, false), true);
        assert_eq!(Connective::Orn.apply(false, true), false);
        assert_eq!(Connective::Andn.apply(true, false), true);
        assert_eq!(Connective::Andn.apply(true, true), false);
        assert_eq!(Connective::Nor.apply(false, false), true);
    }

    #[test]
    fn sound_actions_compile_filenames_not_integers() {
        let rules = compile_section(&lines(&[
            "if", "time, 1", "then", "play, WING009.wav", "pend, BASE001.wav, 3",
        ]))
        .unwrap();
        let actions = &rules[0].actions;
        assert_eq!(actions.len(), 2);
        match &actions[0] {
            Verb::Play { asset } => assert_eq!(asset.as_str_lossy(), "WING009.wav"),
            other => panic!("unexpected action {other:?}"),
        }
        match &actions[1] {
            Verb::Pend { delay_ticks, asset } => {
                assert_eq!(*delay_ticks, 90);
                assert_eq!(asset.as_str_lossy(), "BASE001.wav");
            }
            other => panic!("unexpected action {other:?}"),
        }
    }

    #[test]
    fn sound_action_accepts_numeric_first_compatibility_order() {
        let rules = compile_section(&lines(&[
            "if", "time, 1", "then", "squa, 5, ALERT.wav",
        ]))
        .unwrap();
        match &rules[0].actions[0] {
            Verb::Squa { cooldown_ticks, asset } => {
                assert_eq!(*cooldown_ticks, 300);
                assert_eq!(asset.as_str_lossy(), "ALERT.wav");
            }
            other => panic!("unexpected action {other:?}"),
        }

        let builtin_form = compile_section(&lines(&[
            "if", "wingman, 1", "then", "squak, CPLT731.WAV, 15",
        ]))
        .unwrap();
        match &builtin_form[0].actions[0] {
            Verb::Squa { cooldown_ticks, asset } => {
                assert_eq!(*cooldown_ticks, 900);
                assert_eq!(asset.as_str_lossy(), "CPLT731.WAV");
            }
            other => panic!("unexpected action {other:?}"),
        }
    }

    #[test]
    fn multiple_rules_split_on_if() {
        let rules = compile_section(&lines(&[
            "if", "time, 1200", "then", "end", "if", "time, 900", "then", "text, 1",
        ]))
        .unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1].actions[0], Verb::Text { id: 1 });
    }

    #[test]
    fn embedded_script_constant_is_byte_exact_shape() {
        assert_eq!(EMBEDDED_WINGMAN_ALERT_SCRIPT.len(), 499);
        assert!(EMBEDDED_WINGMAN_ALERT_SCRIPT.starts_with("\r\nIF\r\nWING, 1\rTHEN\r"));
        assert!(EMBEDDED_WINGMAN_ALERT_SCRIPT.ends_with("TAIR\rTHEN\rSQUAK, WING056.WAV, 300\r"));
        assert_eq!(embedded_wingman_alert_lines().len(), 52);
    }

    #[test]
    fn embedded_script_compiles_all_wingman_and_alert_rules() {
        let rules = compile_embedded_wingman_alert_script().unwrap();
        assert_eq!(rules.len(), EMBEDDED_WINGMAN_ALERT_RULES);
        for index in 0..8 {
            assert_eq!(
                rules[index].conditions[0].1,
                Verb::WingmanEvent { id: index as i64 + 1 }
            );
            match &rules[index].actions[0] {
                Verb::Squa { cooldown_ticks, asset } => {
                    assert_eq!(*cooldown_ticks, 15 * SECONDS_TO_TICKS);
                    assert_eq!(asset.as_str_lossy(), format!("CPLT73{}.WAV", index + 1));
                }
                other => panic!("unexpected wingman action {other:?}"),
            }
        }

        let gear_rule = &rules[8];
        assert_eq!(
            gear_rule.conditions.iter().map(|(_, verb)| verb).collect::<Vec<_>>(),
            vec![
                &Verb::Speed { speed: 22 * SPEED_UNIT },
                &Verb::Time { ticks: 20 * SECONDS_TO_TICKS },
                &Verb::GearDeployed,
            ]
        );
        assert!(gear_rule.conditions.iter().all(|(connective, _)| *connective == Connective::And));
        match &gear_rule.actions[0] {
            Verb::Play { asset } => assert_eq!(asset.as_str_lossy(), "OCV017.WAV"),
            other => panic!("unexpected gear action {other:?}"),
        }

        assert_eq!(rules[9].conditions[0].1, Verb::Speed { speed: 167 * SPEED_UNIT });
        match &rules[9].actions[0] {
            Verb::Squa { cooldown_ticks, asset } => {
                assert_eq!(*cooldown_ticks, 150 * SECONDS_TO_TICKS);
                assert_eq!(asset.as_str_lossy(), "OCV038.WAV");
            }
            other => panic!("unexpected overspeed action {other:?}"),
        }
        assert_eq!(rules[10].conditions[0].1, Verb::TargetGround);
        assert_eq!(rules[11].conditions[0].1, Verb::TargetAir);
        for (index, expected) in [(10usize, "WING057.WAV"), (11usize, "WING056.WAV")] {
            match &rules[index].actions[0] {
                Verb::Squa { cooldown_ticks, asset } => {
                    assert_eq!(*cooldown_ticks, 300 * SECONDS_TO_TICKS);
                    assert_eq!(asset.as_str_lossy(), expected);
                }
                other => panic!("unexpected airborne-state action {other:?}"),
            }
        }
    }
}
