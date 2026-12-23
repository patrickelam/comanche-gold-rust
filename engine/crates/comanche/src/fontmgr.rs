//! FONTMGR skeleton - the oracle-shaped data-driven menu presentation layer.
//!
//! Byte-decoded context (docs/specs/menu-flow-spec.md): the entire frontend,
//! the in-mission escape menu, the debrief screens, and most in-flight text
//! overlays are rendered and driven by one system - the FONTMGR/MNU
//! formatted-text engine. `WC3.MNU` is a plaintext menu-definition script;
//! menus are `>NAME` records of text lines, items carry `~TOKEN` actions, and
//! activation returns the token as a big-endian dword (`'_ESC'` = 0x5f455343).
//! Dispatchers compare the token dword against their handler tables.
//!
//! This module implements the engine's script/data half: table loading, the
//! menu variable bank, pipe-escape expansion for visibility, variables,
//! coloring, markers, statistics, and campaign-grid state, plus the
//! oracle-shaped vertical/horizontal layout, frame-style, control-table, and
//! token-dispatch structures consumed by the frontend and BAR0 shell. Pixel-
//! exact font-bank metrics, PCX image compositing, and page scrolling remain
//! presentation-layer approximations in the host renderer.

// The skeleton API surface is consumed incrementally: the BAR0 overlay uses
// the horizontal layout, shadow stipple, token dwords, and dispatch table
// today; the variable bank, escape evaluation, vertical layout, and control
// tables are the oracle-shaped interfaces the campaign-menu and preflight
// milestones plug into. Unit tests exercise each surface even where the
// shell does not yet.
#![allow(dead_code)]

/// Convert a menu token (up to 4 significant characters) into the oracle's
/// big-endian activation dword. `'MIS1'` = 0x4d495331, `'_ESC'` = 0x5f455343.
/// Shorter tokens are zero-padded in the low bytes; the retail script uses
/// exactly-four-character tokens for every dispatcher entry.
pub fn token_dword(token: &str) -> u32 {
    let mut value = 0u32;
    for &byte in token.as_bytes().iter().take(4) {
        value = (value << 8) | byte as u32;
    }
    for _ in token.len().min(4)..4 {
        value <<= 8;
    }
    value
}

/// The menu variable bank at oracle DAT_0041262b: one byte per letter index
/// (`letter & 0x1f`, A=1 … Z=26), plus a second bank for two-letter names
/// whose second letter is 'A' at index `first + 0x20` (AA=33, BA=34, GA=39,
/// KA=43, MA=45, NA=46). Values in use include video/detail/flight-model
/// options, bit-flag bytes B/Y, and the menu-music variable GA.
#[derive(Clone)]
pub struct MenuVars {
    bytes: [u8; 64],
}

impl Default for MenuVars {
    fn default() -> Self {
        // Startup defaults observed in menu_shell init: idx3(D)=1, idx4(E)=2,
        // idx7(G)=5, idx12(L)=2, idx13(M)=2, idx15(O)=2, idx26(Z)=3,
        // idx39(GA)=3.
        let mut vars = Self { bytes: [0; 64] };
        vars.bytes[3] = 1;
        vars.bytes[4] = 2;
        vars.bytes[7] = 5;
        vars.bytes[12] = 2;
        vars.bytes[13] = 2;
        vars.bytes[15] = 2;
        vars.bytes[26] = 3;
        vars.bytes[39] = 3;
        vars
    }
}

impl MenuVars {
    /// Construct the variable bank directly from the 64-byte `C3.SAV`
    /// preference image. The image is already the oracle memory array, so no
    /// translation or re-ordering occurs at this seam.
    pub fn from_bytes(bytes: [u8; 64]) -> Self {
        Self { bytes }
    }

    /// Export the 64-byte variable image for `C3.SAV` persistence.
    pub fn bytes(&self) -> [u8; 64] {
        self.bytes
    }

    /// Oracle index computation: single letters mask with 0x1f; a name whose
    /// second letter is 'A' uses the second bank at first-index + 0x20.
    pub fn index(name: &str) -> Option<usize> {
        let bytes = name.as_bytes();
        let first = *bytes.first()?;
        if !first.is_ascii_alphabetic() {
            return None;
        }
        let base = (first.to_ascii_uppercase() & 31) as usize;
        if bytes.get(1) == Some(&b'A') {
            Some(base + 32)
        } else {
            Some(base)
        }
    }

    pub fn get(&self, name: &str) -> u8 {
        Self::index(name)
            .map(|byte_index| self.bytes[byte_index])
            .unwrap_or(0)
    }

    pub fn set(&mut self, name: &str, value: u8) {
        if let Some(byte_index) = Self::index(name) {
            self.bytes[byte_index] = value;
        }
    }

    /// The bit-flag test/set helpers operate on the oracle's byte-wide
    /// variables; bit numbers are the little-endian bit positions used by the
    /// `|X.n` / `|X:n` escapes.
    pub fn bit(&self, name: &str, bit: u8) -> bool {
        self.get(name) & (1 << bit) != 0
    }

    /// Evaluate one conditional test escape. The operator byte meanings are
    /// byte-decoded from `font_variable_parse` 00412d16:
    /// `=` equal, `!` not-equal, `<` less, `>` greater, `.` bit set,
    /// `:` bit clear, `+` nonzero.
    pub fn eval_test(&self, name: &str, operator: u8, operand: u8) -> bool {
        let value = self.get(name);
        match operator {
            b'=' => value == operand,
            b'!' => value != operand,
            b'<' => value < operand,
            b'>' => value > operand,
            b'.' => value & (1 << operand) != 0,
            b':' => value & (1 << operand) == 0,
            b'+' => value != 0,
            _ => false,
        }
    }

    /// Apply one activation write escape (executed on item activation in the
    /// oracle input core FUN_00458911):
    /// `|X=n` assign, `|X.n` toggle bit n, `|X+n` increment cyclically 0..=n,
    /// `|X-n` decrement cyclically (wrap to n), bare `|X` toggle xor 1.
    /// `decrement` selects the cyclic direction for `+`/`-` forms, matching
    /// the oracle's DAT_00458894 == '-' mouse-button/key channel.
    pub fn apply_write(&mut self, name: &str, operator: Option<(u8, u8)>, decrement: bool) {
        let Some(byte_index) = Self::index(name) else {
            return;
        };
        match operator {
            None => self.bytes[byte_index] ^= 1,
            Some((b'=', n)) => self.bytes[byte_index] = n,
            Some((b'.', n)) => self.bytes[byte_index] ^= 1 << n,
            Some((b'+', n)) => {
                if decrement {
                    self.bytes[byte_index] = if self.bytes[byte_index] == 0 {
                        n
                    } else {
                        self.bytes[byte_index] - 1
                    };
                } else {
                    self.bytes[byte_index] = if self.bytes[byte_index] >= n {
                        0
                    } else {
                        self.bytes[byte_index] + 1
                    };
                }
            }
            Some((b'-', n)) => {
                // Unlike '+', whose direction is selected by the activation
                // button/key channel, the explicit '-' operator is always the
                // decrementing form in the oracle input core.
                self.bytes[byte_index] = if self.bytes[byte_index] == 0 {
                    n
                } else {
                    self.bytes[byte_index] - 1
                };
            }
            _ => {}
        }
    }
}

/// Decode one hexadecimal-style operand digit using the oracle scanner's
/// conversion: byte values above ASCII '9' are first reduced by seven, so
/// A/a encode ten and following letters continue the hexadecimal sequence.
fn operand_digit(byte: u8) -> Option<u8> {
    let adjusted = if byte > b'9' {
        byte.wrapping_sub(7)
    } else {
        byte
    };
    adjusted.checked_sub(b'0').filter(|value| *value <= 15)
}

/// Parse one activation write escape of the form `|X`, `|X=n`, `|X.n`,
/// `|X+n`, or `|X-n`. Two-letter variables use the oracle's second-letter-A
/// bank (`|GA+7`, `|AA=0`). Returns the canonical uppercase variable name
/// and optional operator/operand pair.
pub fn parse_variable_write(text: &str) -> Option<(String, Option<(u8, u8)>)> {
    let bytes = text.strip_prefix('|')?.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let two_letter = bytes.get(1) == Some(&b'A');
    let name_len = if two_letter { 2 } else { 1 };
    let name = text[1..1 + name_len].to_ascii_uppercase();
    let rest = &bytes[name_len..];
    if rest.is_empty() {
        return Some((name, None));
    }
    let op = rest[0];
    if !matches!(op, b'=' | b'.' | b'+' | b'-') {
        return None;
    }
    let operand = operand_digit(*rest.get(1)?)?;
    Some((name, Some((op, operand))))
}

/// Activation payload after an item's `~`. Ordinary dispatcher tokens are
/// uppercase or lowercase ASCII; option items instead carry a variable-write
/// escape executed by the oracle input core before the dispatcher result is
/// examined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    Token(String),
    Write { name: String, op: Option<(u8, u8)> },
}

/// One parsed content line of a menu record. The raw line is kept verbatim;
/// the item split at `~` is precomputed. Tokens are up to 8 chars in the
/// oracle scanner; the dispatcher consumes their leading dword. Variable-write
/// activations are preserved in full rather than truncated as token text.
#[derive(Debug, Clone)]
pub struct MenuLine {
    pub raw: String,
    pub label: String,
    pub token: Option<String>,
    pub action: Option<MenuAction>,
}

impl MenuLine {
    fn parse(raw: &str) -> Self {
        if let Some(tilde) = raw.find('~') {
            let label = raw[..tilde].to_string();
            let action_text = raw[tilde + 1..].trim_end();
            let action = if action_text.starts_with('|') {
                parse_variable_write(action_text).map(|(name, op)| MenuAction::Write { name, op })
            } else {
                let token: String = action_text
                    .chars()
                    .take(8)
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if token.is_empty() {
                    None
                } else {
                    Some(MenuAction::Token(token))
                }
            };
            let token = match &action {
                Some(MenuAction::Token(token)) => Some(token.clone()),
                _ => None,
            };
            Self {
                raw: raw.to_string(),
                label,
                token,
                action,
            }
        } else {
            Self {
                raw: raw.to_string(),
                label: raw.to_string(),
                token: None,
                action: None,
            }
        }
    }
}

/// A `>NAME` menu record: the name, the flags text after `<`/`v` on the
/// header line, and the content lines up to the record terminator.
#[derive(Debug, Clone)]
pub struct MenuRecord {
    pub name: String,
    pub flags: String,
    /// Raw first two bytes following the fixed four-byte oracle record token.
    /// These control frame anchoring (`<` left-docks, `v` vertical-shifts).
    pub layout_flags: [u8; 2],
    pub lines: Vec<MenuLine>,
}

impl MenuRecord {
    /// Item lines are those carrying a `~` activation - either a dispatcher
    /// token or a variable-write escape. Non-item lines are titles,
    /// separators, and conditional text.
    pub fn items(&self) -> impl Iterator<Item = &MenuLine> {
        self.lines.iter().filter(|line| line.action.is_some())
    }
}

/// The parsed MNU table set. Besides the menu records, the oracle parser
/// (`mnu_tables_load_parse` 004c0e20) extracts three fixed tables: the
/// `>NAME` block's ten pilot-name slots, the `>CMAC` block's nine chat-macro
/// slots, and the `>PHON` block's five phonebook slots.
#[derive(Debug, Default)]
pub struct MnuTables {
    pub records: Vec<MenuRecord>,
    pub pilot_slots: Vec<String>,
    pub chat_macros: Vec<String>,
    pub phonebook: Vec<String>,
}

impl MnuTables {
    /// Parse the plaintext MNU script. Grammar skeleton (spec §2.1): a line
    /// beginning with `>` starts a record - the name is the alphanumeric run
    /// after `>`; an optional `<` plus flag letters (e.g. `<v`) follows on the
    /// header line. Content lines continue until a line whose first non-blank
    /// character is `<` or until the next `>` header. Validation in the oracle
    /// is a CR terminator within 255 bytes per line ("FONTMGR Invalid Menu");
    /// this skeleton accepts any line length but keeps the record structure.
    pub fn parse(text: &str) -> Self {
        let mut tables = MnuTables::default();
        let mut current: Option<MenuRecord> = None;
        for raw_line in text.lines() {
            let mut line = raw_line.trim_end_matches(['\r', '\n']);
            // Most records end with `<` on its own line. The circulating
            // plaintext variants occasionally carry the next header on the
            // same physical line (`<>BAR6`), so terminators are reprocessed
            // rather than discarding that trailing header.
            loop {
                if let Some(rest) = line.strip_prefix('>') {
                    if let Some(record) = current.take() {
                        tables.finish_record(record);
                    }
                    let name_len = rest
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .unwrap_or(rest.len());
                    let name = rest[..name_len].to_string();
                    let flags = rest[name_len..].trim_start_matches('<').trim().to_string();
                    // Oracle record tokens are fixed four-byte names; layout
                    // flags begin at byte four even when the plaintext parser
                    // accepts a longer alphanumeric name (`LOADv`).
                    let oracle_tail = rest.as_bytes().get(4..).unwrap_or(&[]);
                    let layout_flags = [
                        oracle_tail.first().copied().unwrap_or(0),
                        oracle_tail.get(1).copied().unwrap_or(0),
                    ];
                    current = Some(MenuRecord {
                        name,
                        flags,
                        layout_flags,
                        lines: Vec::new(),
                    });
                    break;
                }

                let trimmed = line.trim_start();
                if current.is_some() && trimmed.starts_with('<') {
                    if let Some(done) = current.take() {
                        tables.finish_record(done);
                    }
                    let remainder = trimmed[1..].trim_start();
                    if remainder.starts_with('>') {
                        line = remainder;
                        continue;
                    }
                    break;
                }

                if let Some(record) = current.as_mut() {
                    // Empty lines are content too: the retail service record
                    // uses conditional empty lines as vertical spacers, and
                    // the oracle renderer still advances a line position for
                    // them even though no pixels are emitted.
                    record.lines.push(MenuLine::parse(line));
                }
                break;
            }
        }
        if let Some(record) = current.take() {
            tables.finish_record(record);
        }
        tables
    }

    fn finish_record(&mut self, record: MenuRecord) {
        // The fixed tables: NAME pilot slots, CMAC chat macros, PHON
        // phonebook. The oracle copies fixed line counts out of these blocks;
        // the x-filler characters are placeholders overwritten at runtime.
        let fixed_slot_lines = |count: usize| {
            record
                .lines
                .iter()
                .filter(|line| {
                    line.token
                        .as_deref()
                        .is_some_and(|token| token.len() == 4 && token.starts_with("PL"))
                })
                .take(count)
                .map(|line| line.label.trim_end().to_string())
                .collect::<Vec<_>>()
        };
        match record.name.as_str() {
            "NAME" => self.pilot_slots = fixed_slot_lines(10),
            "CMAC" => self.chat_macros = fixed_slot_lines(9),
            "PHON" => self.phonebook = fixed_slot_lines(5),
            _ => {}
        }
        self.records.push(record);
    }

    pub fn record(&self, name: &str) -> Option<&MenuRecord> {
        self.records.iter().find(|record| record.name == name)
    }
}

/// Host extension: prepend a `Rust server` item to the retail
/// `>MULT<` war-games record, token `CGSV`, ahead of the NovaWorld row -
/// the cg-server connect tops the multiplayer list instead of sitting
/// behind a transport submenu. The dispatcher routes `CGSV` to the
/// cg-server lane. Idempotent.
pub fn inject_multiplayer_server_row(tables: &mut MnuTables) {
    const TOKEN: &str = "CGSV";
    let Some(record) = tables.records.iter_mut().find(|r| r.name == "MULT") else {
        return;
    };
    if record
        .lines
        .iter()
        .any(|line| line.token.as_deref() == Some(TOKEN))
    {
        return;
    }
    let line = MenuLine {
        raw: "  |gRust server  ~CGSV".to_string(),
        label: "  |gRust server  ".to_string(),
        token: Some(TOKEN.to_string()),
        action: Some(MenuAction::Token(TOKEN.to_string())),
    };
    // First transport row wins the top slot; the Serial anchor remains
    // the fallback for record variants that lack the earlier rows.
    let at = record
        .lines
        .iter()
        .position(|line| line.token.as_deref() == Some("NOV0"))
        .or_else(|| {
            record
                .lines
                .iter()
                .position(|line| line.token.as_deref() == Some("SER4"))
                .map(|index| index + 1)
        })
        .unwrap_or(record.lines.len());
    record.lines.insert(at, line);
}

/// Host extension: insert an `Options` item into the retail `>MAIN<`
/// post-callsign top-level record, token `OPTS`, directly before
/// `Comanche Overview` - below Multi-Player War Games, above the
/// overview loop. The host Options screen holds the settings the oracle
/// only exposes through the in-flight escape menu. The dispatcher routes
/// `OPTS` to that screen. WC3.MNU itself is never modified; the row
/// exists only in the parsed table image. Idempotent.
pub fn inject_options_row(tables: &mut MnuTables) {
    const TOKEN: &str = "OPTS";
    let Some(record) = tables.records.iter_mut().find(|r| r.name == "MAIN") else {
        return;
    };
    if record
        .lines
        .iter()
        .any(|line| line.token.as_deref() == Some(TOKEN))
    {
        return;
    }
    let line = MenuLine {
        raw: "  |gOptions  ~OPTS".to_string(),
        label: "  |gOptions  ".to_string(),
        token: Some(TOKEN.to_string()),
        action: Some(MenuAction::Token(TOKEN.to_string())),
    };
    // Anchor on the Comanche Overview row; fall back to before Request
    // Leave, then to the record tail, so a trimmed record still gains
    // the row at a sane spot.
    let at = record
        .lines
        .iter()
        .position(|line| line.token.as_deref() == Some("OVER"))
        .or_else(|| {
            record
                .lines
                .iter()
                .position(|line| line.token.as_deref() == Some("EXIT"))
        })
        .unwrap_or(record.lines.len());
    record.lines.insert(at, line);
}

/// Decode the retail plaintext script without lossy UTF-8 replacement. The
/// file is byte-oriented rather than Unicode: ASCII occupies the low range,
/// while byte 0x80/0x81 and 0x1c/0x1d are FONTMGR checkbox/radio glyph pairs.
/// Mapping each byte to the same Unicode scalar value preserves those byte
/// identities one-for-one inside Rust strings.
pub fn decode_script_bytes(bytes: &[u8]) -> String {
    cg_mission::decode_oracle_text_bytes(bytes)
}

/// FONTMGR color/weight selector. The oracle selects one of its shade-ramp
/// records; the host palette maps these semantic classes at presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextColor {
    White,
    Light,
    X,
    Dim,
    Red,
    Green,
    Blue,
    Yellow,
    Orange,
}

impl TextColor {
    pub(crate) fn from_escape(escape: char) -> Option<Self> {
        Some(match escape {
            'w' => Self::White,
            'l' => Self::Light,
            'x' => Self::X,
            'd' => Self::Dim,
            'r' => Self::Red,
            'g' => Self::Green,
            'b' => Self::Blue,
            'y' => Self::Yellow,
            'o' => Self::Orange,
            _ => return None,
        })
    }
}

/// One monochrome run inside an expanded line. Structural escapes are already
/// resolved, so presentation can render spans without understanding the DSL.
/// `font_digit` is the numeric font-bank selector most recently emitted by a
/// `|0`..`|9` escape; presentation adds the resolution-class offset exactly as
/// the oracle does when selecting the loaded-font table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    pub text: String,
    pub color: TextColor,
    pub font_digit: u8,
}

/// An inline `|{file.pcx}` image block encountered while expanding a line.
/// `char_offset` is the number of printable text cells before the image in the
/// expanded line. Presentation measures that prefix with the active FNT font,
/// draws the image at the resulting pen position, and advances following text
/// by the image width (halved in the oracle low-resolution path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImageRef {
    pub name: String,
    pub char_offset: usize,
}

/// Numeric stat slots addressed by `|#x0`. Letters a/b/c/d/g/s/t are the
/// oracle slot names; `time_seconds` backs the `|##` hh:mm:ss form. The
/// meaning of a slot is screen-dependent in the oracle, so the caller fills
/// this value for the active screen (service record, debrief, or about box).
/// The oracle slots are consecutive dwords starting at letter 'a'
/// (DAT_0041259c): the co-op debrief row's `|#c0` is the third slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatSlots {
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub d: u32,
    pub g: u32,
    pub s: u32,
    pub t: u32,
    pub time_seconds: u32,
}

impl StatSlots {
    pub(crate) fn value(self, letter: char) -> u32 {
        match letter.to_ascii_lowercase() {
            'a' => self.a,
            'b' => self.b,
            'c' => self.c,
            'd' => self.d,
            'g' => self.g,
            's' => self.s,
            't' => self.t,
            _ => 0,
        }
    }
}

/// Inputs needed to expand the pipe-escape language. String variables are
/// screen/session values: `$@` is the pilot name, `$a`/`$b` are the player
/// names in kill messages, and `$z` is the network wait target. The campaign
/// grid slice is the active pilot's 100 state bytes; `|cXY` reads it exactly
/// as the oracle's color string at 0041286c.
pub struct EscapeContext<'a> {
    pub vars: &'a MenuVars,
    pub grid: Option<&'a [u8]>,
    pub pilot_name: &'a str,
    pub string_a: &'a str,
    pub string_b: &'a str,
    pub string_z: &'a str,
    pub stats: StatSlots,
}

impl<'a> EscapeContext<'a> {
    pub fn new(vars: &'a MenuVars) -> Self {
        Self {
            vars,
            grid: None,
            pilot_name: "",
            string_a: "",
            string_b: "",
            string_z: "",
            stats: StatSlots::default(),
        }
    }

    fn string_variable(&self, selector: char) -> &'a str {
        match (selector as u32 as u8) & 31 {
            0 => self.pilot_name,
            1 => self.string_a,
            2 => self.string_b,
            26 => self.string_z,
            _ => "",
        }
    }
}

/// Expansion result for one content line. `visible=false` is the whole-line
/// conditional-visibility result of the `!` suffix or the remainder-cutting
/// `<` suffix. `grid_state` records the last campaign-grid byte consumed by a
/// `|cXY` escape, useful for tests and launcher cross-checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedLine {
    pub spans: Vec<TextSpan>,
    pub visible: bool,
    pub separator: bool,
    pub grid_state: Option<u8>,
    /// Inline PCX blocks in encounter order. They are intentionally outside
    /// the text spans because their advance is measured in pixels, not glyph
    /// cells.
    pub inline_images: Vec<InlineImageRef>,
    /// A `<` test suffix cut off the remainder of the line. Prefix text
    /// emitted before that test remains renderable; this is distinct from
    /// the whole-line visibility effect of the `!` suffix.
    pub truncated: bool,
}

impl ExpandedLine {
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

fn push_span_text(spans: &mut Vec<TextSpan>, color: TextColor, font_digit: u8, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.color == color && last.font_digit == font_digit {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(TextSpan {
        text: text.to_string(),
        color,
        font_digit,
    });
}

fn spans_char_len(spans: &[TextSpan]) -> usize {
    spans.iter().map(|span| span.text.chars().count()).sum()
}

fn marker_substitute(base: char, state: bool) -> char {
    // Retail bytes 0x80/0x81 and 0x1c/0x1d are adjacent glyph pairs in the
    // oracle fonts. The host bitmap-font presentation uses ASCII stand-ins:
    // '-' for the empty/off member and X/*/+/for the filled/on member.
    match base as u32 {
        128 => {
            if state {
                'X'
            } else {
                '-'
            }
        }
        28 => {
            if state {
                '*'
            } else {
                '-'
            }
        }
        0..=31 | 127..=255 => {
            if state {
                '+'
            } else {
                '-'
            }
        }
        _ => {
            if state {
                '+'
            } else {
                '-'
            }
        }
    }
}

/// Expand one line of the FONTMGR pipe-escape language. This implements the
/// render/measure semantics needed by the menu driver: color/weight escapes,
/// campaign-grid `|cXY` coloring, string and numeric variables, variable
/// conditional tests and their color/visibility suffixes, separators, inline
/// PCX skipping, and the basic column/layout whitespace escapes. Font-bank
/// selection and pixel-exact justification remain presentation metadata and
/// are intentionally consumed without output here.
pub fn expand_line(raw: &str, context: &EscapeContext<'_>) -> ExpandedLine {
    expand_line_with_initial_font(raw, context, 0).0
}

/// Expand one line with the oracle's persistent font-bank state. FONTMGR font
/// selection is global rather than line-local: a `|1` title leaves bank 1
/// active for following item lines until another digit escape selects a bank.
/// The returned digit is the bank active after this line.
pub fn expand_line_with_initial_font(
    raw: &str,
    context: &EscapeContext<'_>,
    initial_font_digit: u8,
) -> (ExpandedLine, u8) {
    let (expanded, next_font, _) =
        expand_line_with_state(raw, context, initial_font_digit, TextColor::White);
    (expanded, next_font)
}

/// Expand one line carrying both persistent FONTMGR states: the font bank
/// digit and the active text color. Color selection is global across the
/// record exactly like font selection - a `|b` at the end of a title line
/// leaves following item lines blue until another color escape.
pub fn expand_line_with_state(
    raw: &str,
    context: &EscapeContext<'_>,
    initial_font_digit: u8,
    initial_color: TextColor,
) -> (ExpandedLine, u8, TextColor) {
    let chars: Vec<char> = raw.chars().collect();
    let mut spans = Vec::new();
    let mut color = initial_color;
    let mut visible = true;
    let mut truncated = false;
    let mut separator = false;
    let mut grid_state = None;
    let mut inline_images = Vec::new();
    let mut font_digit = initial_font_digit;
    let mut char_index = 0usize;

    while char_index < chars.len() {
        let ch = chars[char_index];
        if ch != '|' {
            push_span_text(&mut spans, color, font_digit, &ch.to_string());
            char_index += 1;
            continue;
        }
        if char_index + 1 >= chars.len() {
            break;
        }
        let escape = chars[char_index + 1];
        char_index += 2;
        match escape {
            'w' | 'l' | 'x' | 'd' | 'r' | 'g' | 'b' | 'y' | 'o' => {
                if let Some(next) = TextColor::from_escape(escape) {
                    color = next;
                }
            }
            'c' => {
                if chars.get(char_index).is_some() && chars.get(char_index + 1).is_some() {
                    let grid_x = (chars[char_index] as u32 & 15) as usize;
                    let grid_y = (chars[char_index + 1] as u32 & 15) as usize;
                    let grid_index = grid_x * 10 + grid_y;
                    if let Some(state) = context
                        .grid
                        .and_then(|grid| grid.get(grid_index))
                        .copied()
                    {
                        grid_state = Some(state);
                        if let Some(next) = TextColor::from_escape(state as char) {
                            color = next;
                        }
                    }
                    char_index += 2;
                }
            }
            '-' => {
                separator = true;
            }
            '.' | '<' | '>' | '=' | '/' => {}
            '0'..='9' => {
                font_digit = escape as u8 - b'0';
            }
            '&' | ',' => push_span_text(&mut spans, color, font_digit, "  "),
            ';' => {
                if chars.get(char_index).is_some() {
                    char_index += 1;
                }
                push_span_text(&mut spans, color, font_digit, "  ");
            }
            '{' => {
                let char_offset = spans_char_len(&spans);
                let name_start = char_index;
                while char_index < chars.len() && chars[char_index] != '}' {
                    char_index += 1;
                }
                let name: String = chars[name_start..char_index].iter().collect();
                if !name.is_empty() {
                    inline_images.push(InlineImageRef { name, char_offset });
                }
                if char_index < chars.len() {
                    char_index += 1;
                }
            }
            '$' => {
                if let Some(selector) = chars.get(char_index).copied() {
                    let value: String =
                        context.string_variable(selector).chars().take(16).collect();
                    push_span_text(&mut spans, color, font_digit, &value);
                    char_index += 1;
                }
            }
            '#' => {
                if chars.get(char_index) == Some(&'#') {
                    let seconds = context.stats.time_seconds;
                    let text = format!(
                        "{:02}:{:02}:{:02}",
                        seconds / 3600,
                        (seconds / 60) % 60,
                        seconds % 60
                    );
                    push_span_text(&mut spans, color, font_digit, &text);
                    char_index += 1;
                } else if chars.get(char_index).is_some() && chars.get(char_index + 1).is_some() {
                    let slot = chars[char_index];
                    let field_width =
                        chars[char_index + 1].to_digit(10).unwrap_or(0) as usize;
                    let value = context.stats.value(slot);
                    let text = if field_width == 0 {
                        value.to_string()
                    } else {
                        format!("{value:field_width$}")
                    };
                    push_span_text(&mut spans, color, font_digit, &text);
                    char_index += 2;
                }
            }
            '|' => push_span_text(&mut spans, color, font_digit, "|"),
            first if first.is_ascii_uppercase() => {
                let mut name = first.to_string();
                let mut operator_pos = char_index;
                if chars.get(char_index) == Some(&'A')
                    && chars
                        .get(char_index + 1)
                        .is_some_and(|op| matches!(op, '=' | '!' | '<' | '>' | '.' | ':' | '+'))
                {
                    name.push('A');
                    operator_pos = char_index + 1;
                }
                let Some(&operator) = chars.get(operator_pos) else {
                    continue;
                };
                if !matches!(operator, '=' | '!' | '<' | '>' | '.' | ':' | '+') {
                    continue;
                }
                let Some(operand_char) = chars.get(operator_pos + 1).copied() else {
                    break;
                };
                if !operand_char.is_ascii_alphanumeric() {
                    continue;
                }
                let operand_byte = if operand_char.is_ascii() {
                    operand_char as u8
                } else {
                    0
                };
                let Some(operand) = operand_digit(operand_byte) else {
                    continue;
                };
                let result = context.vars.eval_test(&name, operator as u8, operand);
                let suffix_position = operator_pos + 2;
                match chars.get(suffix_position).copied() {
                    Some(suffix) if suffix.is_ascii_lowercase() => {
                        if result {
                            if let Some(next) = TextColor::from_escape(suffix) {
                                color = next;
                            }
                        }
                        char_index = suffix_position + 1;
                    }
                    Some('<') => {
                        if result {
                            truncated = true;
                            break;
                        }
                        char_index = suffix_position + 1;
                    }
                    Some('!') => {
                        if result {
                            visible = false;
                            break;
                        }
                        char_index = suffix_position + 1;
                    }
                    Some(suffix) => {
                        // Non-ASCII/control suffixes are the oracle's adjacent
                        // glyph-pair markers: the parser conceptually adds the
                        // boolean result to the base glyph byte. Presentation
                        // substitutes ASCII because the host prototype font is
                        // alphanumeric-only.
                        let marker = marker_substitute(suffix, result);
                        push_span_text(&mut spans, color, font_digit, &marker.to_string());
                        char_index = suffix_position + 1;
                    }
                    None => {
                        char_index = suffix_position;
                    }
                }
            }
            _ => {}
        }
    }

    (
        ExpandedLine {
            spans,
            visible,
            separator,
            grid_state,
            inline_images,
            truncated,
        },
        font_digit,
        color,
    )
}

/// Oracle line-justification mode. Vertical layout initializes this to Left;
/// `|.` selects centered, `|<` left, and `|>` right. The mode is persistent
/// across lines and a mode escape anywhere in a line positions that whole
/// line when the renderer restarts at the line start.
pub mod justification {
    pub const RIGHT: u8 = 0;
    pub const CENTER: u8 = 1;
    pub const LEFT: u8 = 2;
}

/// Scan the persistent justification state for one raw label. Returns the
/// mode used to position this line and the mode carried into the next line;
/// in the oracle these are the same because escape processing completes
/// before the line's starting x is chosen.
pub fn scan_justification(raw: &str, initial: u8) -> (u8, u8) {
    let bytes = raw.as_bytes();
    let mut mode = initial;
    let mut byte_index = 0usize;
    while byte_index + 1 < bytes.len() {
        if bytes[byte_index] == b'|' {
            match bytes[byte_index + 1] {
                b'.' => mode = justification::CENTER,
                b'<' => mode = justification::LEFT,
                b'>' => mode = justification::RIGHT,
                b'|' => {
                    // Doubled pipe terminates the text record scan.
                    break;
                }
                _ => {}
            }
            byte_index += 2;
        } else {
            byte_index += 1;
        }
    }
    (mode, mode)
}

/// Evaluate whole-line conditional visibility with the same escape
/// interpreter used for rendering. A test escape `|X<op><digit>` followed by
/// `!` suppresses the line when the test is TRUE. Thus `|A:0!` hides an
/// unavailable video mode when its availability bit is clear, while the
/// service-record rank idiom `|W!0!` hides every rank except the one whose
/// index fails the not-equal test.
pub fn line_visible(raw: &str, vars: &MenuVars) -> bool {
    // Keep this legacy convenience predicate byte-identical to the renderer's
    // interpretation instead of maintaining a second conditional scanner.
    let context = EscapeContext::new(vars);
    expand_line(raw, &context).visible
}

/// Strip pipe escapes from a label for the prototype bitmap-font renderer.
/// The full interpreter expands variables, color ramps, tab stops, and
/// justification; the skeleton keeps the printable text only. `~TOKEN`
/// tails are already excluded by the caller through `MenuLine::label`.
pub fn strip_escapes(raw: &str) -> String {
    // Convenience wrapper for legacy prototype callers. Full menu rendering
    // uses `expand_line` so it can retain colors, visibility, separators,
    // variables, and grid state; this returns only the printable text.
    let vars = MenuVars::default();
    let context = EscapeContext::new(&vars);
    expand_line(raw, &context).plain_text()
}

/// Integer rectangle in framebuffer pixels, the skeleton's counterpart of the
/// oracle layout output array DAT_004135d0–004137d4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ItemRect {
    pub fn contains(&self, point_x: i32, point_y: i32) -> bool {
        point_x >= self.x0 && point_x < self.x1 && point_y >= self.y0 && point_y < self.y1
    }
}

/// Vertical menu layout (`menu_layout_vertical` 004138f9 in the oracle):
/// items stacked on `line_height` centers, vertically centered in the frame,
/// each rect spanning the centered content width. All integer arithmetic -
/// deterministic across hosts.
pub fn layout_vertical(
    item_count: usize,
    frame_width: i32,
    frame_height: i32,
    content_width: i32,
    line_height: i32,
) -> Vec<ItemRect> {
    if item_count == 0 {
        return Vec::new();
    }
    let total = item_count as i32 * line_height;
    let top = (frame_height - total) / 2;
    let x0 = (frame_width - content_width) / 2;
    (0..item_count)
        .map(|item_index| {
            let item_top = top + item_index as i32 * line_height;
            ItemRect {
                x0,
                y0: item_top,
                x1: x0 + content_width,
                y1: item_top + line_height,
            }
        })
        .collect()
}

/// Horizontal menu-bar layout (`menu_layout_horizontal` 00413af7). The
/// oracle measures each item line, places its highlight at `cumulative+2`,
/// gives that highlight `measured+4` pixels of width, then advances the
/// cumulative cursor by `measured + horizontal_spacing + 2`. Because the
/// measurement epilogue has already removed one trailing spacing unit, this
/// cumulative step exactly matches the renderer's raw glyph advance plus the
/// two-pixel horizontal-line separator. Item rows begin at y=2 and occupy
/// `cell_height+2` pixels inside the full-width frame whose height is
/// `cell_height+6`.
///
/// `measured_widths` must use the oracle measurement convention: sum all
/// glyph advances, then subtract one trailing horizontal-spacing unit. The
/// returned rectangle coordinates follow the host's half-open convention.
pub fn layout_horizontal(
    measured_widths: &[i32],
    horizontal_spacing: i32,
    cell_height: i32,
) -> Vec<ItemRect> {
    let mut cumulative = 0i32;
    measured_widths
        .iter()
        .map(|measured| {
            let x0 = cumulative + 2;
            let width = measured + 4;
            cumulative += measured + horizontal_spacing + 2;
            ItemRect {
                x0,
                y0: 2,
                x1: x0 + width,
                y1: 2 + cell_height + 2,
            }
        })
        .collect()
}

/// Menu chrome styles installed by the oracle's function-pointer triplets
/// (frame draw / item highlight / title underline).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameStyle {
    /// Raised-bevel panel - frontend chrome (00411e9d).
    Boxed,
    /// Translucent drop-shadow over the terrain - the in-mission escape
    /// menu (00411e77). The oracle shades through the framebuffer
    /// read-modify-write shading table; the skeleton stipples dark pixels
    /// because the shading-table interface is not yet exported by cg-render.
    Shadow,
    /// Bare text with font-metric underline (00411e51).
    None,
}

/// Darken one indexed pixel toward the shadow color with a 50% checkerboard
/// stipple - deterministic placeholder for the oracle's shading-table blend.
pub fn stipple_shadow(out: &mut [u8], width: i32, height: i32, rect: ItemRect, dark: u8) {
    for row in rect.y0.max(0)..rect.y1.min(height) {
        for col in rect.x0.max(0)..rect.x1.min(width) {
            if (col + row) & 1 == 0 {
                let pixel_index = row as usize * width as usize + col as usize;
                if pixel_index < out.len() {
                    out[pixel_index] = dark;
                }
            }
        }
    }
}

/// Preflight/menu control-table record: fixed records of ten dwords,
/// terminated by a -1 first dword (spec §4.3). The first four dwords are the
/// hit rectangle `(x0,y0,x1,y1)`; the fifth is the key/scancode word; the
/// sixth is the callback pointer; the remaining four carry auxiliary
/// state/flags. `loadout_input_dispatch` uses the sign bit of record flag
/// fields as an enable/visible bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlRecord {
    pub rect: ItemRect,
    pub key: u32,
    /// Callback table index in the host; a pointer in the oracle.
    pub callback: u32,
    pub aux: [u32; 4],
}

pub const CONTROL_RECORD_DWORDS: usize = 10;
pub const CONTROL_TABLE_TERMINATOR: i32 = -1;

impl ControlRecord {
    /// Enable/visible bit: the oracle tests the sign bit of the record's
    /// first flag dword (aux[0]).
    pub fn enabled(&self) -> bool {
        self.aux[0] as i32 >= 0
    }
}

/// Parse a control table from raw dword storage, stopping at the -1
/// terminator or the end of storage. Incomplete trailing records are dropped.
pub fn parse_control_table(dwords: &[i32]) -> Vec<ControlRecord> {
    let mut records = Vec::new();
    let mut dword_index = 0;
    while dword_index + CONTROL_RECORD_DWORDS <= dwords.len() {
        if dwords[dword_index] == CONTROL_TABLE_TERMINATOR {
            break;
        }
        let record = &dwords[dword_index..dword_index + CONTROL_RECORD_DWORDS];
        records.push(ControlRecord {
            rect: ItemRect {
                x0: record[0],
                y0: record[1],
                x1: record[2],
                y1: record[3],
            },
            key: record[4] as u32,
            callback: record[5] as u32,
            aux: [
                record[6] as u32,
                record[7] as u32,
                record[8] as u32,
                record[9] as u32,
            ],
        });
        dword_index += CONTROL_RECORD_DWORDS;
    }
    records
}

/// Hit-test a control table in oracle walk order: the first enabled record
/// whose hit rectangle contains the point wins.
pub fn control_hit_test(
    records: &[ControlRecord],
    point_x: i32,
    point_y: i32,
) -> Option<usize> {
    records
        .iter()
        .enumerate()
        .find(|(_, record)| record.enabled() && record.rect.contains(point_x, point_y))
        .map(|(record_index, _)| record_index)
}

/// Central token dispatch structure matching the oracle organization: the
/// dispatcher compares the activated token's big-endian dword against a
/// handler table and acts. Host callers install one handler enum per dword;
/// lookup misses fall through to the caller's generic path (in the oracle,
/// lowercase mission tokens fall through to the mission launcher).
pub struct DispatchTable<H> {
    entries: Vec<(u32, H)>,
}

impl<H> Default for DispatchTable<H> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<H> DispatchTable<H> {
    pub fn install(&mut self, token: &str, handler: H) {
        let dword = token_dword(token);
        self.entries.retain(|(existing, _)| *existing != dword);
        self.entries.push((dword, handler));
    }

    pub fn lookup(&self, token: &str) -> Option<&H> {
        let dword = token_dword(token);
        self.entries
            .iter()
            .find(|(existing, _)| *existing == dword)
            .map(|(_, handler)| handler)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_dwords_are_big_endian_fourcc() {
        assert_eq!(token_dword("MIS1"), 0x4d495331);
        assert_eq!(token_dword("_ESC"), 0x5f455343);
        assert_eq!(token_dword("_DEL"), 0x5f44454c);
        assert_eq!(token_dword("BAR0"), 0x42415230);
        assert_eq!(token_dword("RMIS"), 0x524d4953);
    }

    #[test]
    fn variable_bank_indexing_matches_letter_and_two_letter_rules() {
        assert_eq!(MenuVars::index("A"), Some(1));
        assert_eq!(MenuVars::index("Z"), Some(26));
        assert_eq!(MenuVars::index("AA"), Some(33));
        assert_eq!(MenuVars::index("BA"), Some(34));
        assert_eq!(MenuVars::index("GA"), Some(39));
        assert_eq!(MenuVars::index("KA"), Some(43));
        assert_eq!(MenuVars::index("B"), Some(2));
        let mut vars = MenuVars::default();
        vars.set("GA", 7);
        assert_eq!(vars.get("GA"), 7);
        assert_eq!(vars.get("G"), 5, "two-letter bank is disjoint from G");
    }

    #[test]
    fn write_ops_cycle_and_toggle() {
        let mut vars = MenuVars::default();
        vars.set("G", 0);
        for _ in 0..8 {
            vars.apply_write("G", Some((b'+', 7)), false);
        }
        assert_eq!(vars.get("G"), 0, "increment cyclically wraps 0..=7");
        vars.apply_write("G", Some((b'+', 7)), true);
        assert_eq!(vars.get("G"), 7, "decrement direction wraps to n");
        vars.apply_write("Q", None, false);
        assert_eq!(vars.get("Q"), 1, "bare toggle xor 1");
        vars.apply_write("B", Some((b'.', 7)), false);
        assert_eq!(vars.get("B"), 0x80, "toggle bit 7");
        vars.set("L", 0);
        vars.apply_write("L", Some((b'-', 6)), false);
        assert_eq!(vars.get("L"), 6, "explicit decrement wraps to n");
        vars.apply_write("L", Some((b'-', 6)), true);
        assert_eq!(
            vars.get("L"),
            5,
            "explicit decrement ignores activation direction"
        );
    }

    #[test]
    fn conditional_visibility_hides_lines_when_the_test_is_true() {
        let mut vars = MenuVars::default();
        // Retail frontend idiom: `|B:7!` suppresses CD-dependent entries when
        // the CD-present bit is clear; setting the bit exposes them.
        assert!(!line_visible("|B:7!CD-dependent entry", &vars));
        vars.set("B", 0x80);
        assert!(line_visible("|B:7!CD-dependent entry", &vars));
        // `|Y.2!` is the same polarity for a set-bit test.
        assert!(line_visible("|Y.2!Mission Playback", &vars));
        vars.set("Y", 0x04);
        assert!(!line_visible("|Y.2!Mission Playback", &vars));
        // Lines without tests are visible.
        assert!(line_visible(" plain text", &vars));
    }

    #[test]
    fn strip_escapes_keeps_printable_text() {
        assert_eq!(strip_escapes("|wDuty Roster"), "Duty Roster");
        assert_eq!(strip_escapes("|c12Mission Line"), "Mission Line");
        assert_eq!(strip_escapes("|-"), "");
    }

    #[test]
    fn mnu_parse_records_items_and_fixed_tables() {
        // Synthetic script in the oracle grammar - not retail content.
        let script = ">TEST<v\n\
                      Title Line\n\
                      First Item~AAAA\n\
                      Second~BBBB\n\
                      <\n\
                      >NAME<v\n\
                      xxxxxxxxxxxx~PL00\n\
                      xxxxxxxxxxxx~PL01\n\
                      <\n";
        let tables = MnuTables::parse(script);
        let test = tables.record("TEST").expect("TEST record parsed");
        assert_eq!(test.flags, "v");
        let items: Vec<_> = test.items().collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].token.as_deref(), Some("AAAA"));
        assert_eq!(items[1].label, "Second");
        assert_eq!(tables.pilot_slots.len(), 2);
    }

    #[test]
    fn control_table_parses_until_terminator() {
        let mut dwords = vec![
            10, 20, 110, 40, 0x39, 7, 0, 0, 0, 0, // one record
        ];
        dwords.extend_from_slice(&[-1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let records = parse_control_table(&dwords);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].rect,
            ItemRect {
                x0: 10,
                y0: 20,
                x1: 110,
                y1: 40
            }
        );
        assert_eq!(records[0].key, 0x39);
        assert_eq!(records[0].callback, 7);
        assert!(records[0].enabled());
        assert_eq!(control_hit_test(&records, 50, 30), Some(0));
        assert_eq!(control_hit_test(&records, 5, 30), None);
    }

    #[test]
    fn control_table_disabled_sign_bit_is_skipped() {
        // Disabled control: sign bit set in the first aux dword.
        let mut dwords = [0, 0, 100, 10, 0, 0, 0, 0, 0, 0];
        dwords[6] = i32::MIN;
        let records = parse_control_table(&dwords);
        assert_eq!(records.len(), 1);
        assert!(!records[0].enabled());
        assert_eq!(control_hit_test(&records, 5, 5), None);
    }

    #[test]
    fn horizontal_layout_packs_measured_item_widths() {
        let rects = layout_horizontal(&[10, 20, 5], 1, 8);
        assert_eq!(rects.len(), 3);
        assert_eq!(
            rects[0],
            ItemRect {
                x0: 2,
                y0: 2,
                x1: 16,
                y1: 12
            }
        );
        assert_eq!(
            rects[1],
            ItemRect {
                x0: 15,
                y0: 2,
                x1: 39,
                y1: 12
            }
        );
        assert_eq!(
            rects[2],
            ItemRect {
                x0: 38,
                y0: 2,
                x1: 47,
                y1: 12
            }
        );
    }

    #[test]
    fn vertical_layout_centers_items() {
        let rects = layout_vertical(2, 320, 200, 100, 18);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].y0, (200 - 36) / 2);
        assert_eq!(rects[0].x0, (320 - 100) / 2);
    }

    #[test]
    fn dispatch_table_maps_dwords_to_handlers() {
        let mut table = DispatchTable::default();
        table.install("_ESC", 1u8);
        table.install("RMIS", 2u8);
        assert_eq!(table.lookup("_ESC"), Some(&1));
        assert_eq!(table.lookup("RMIS"), Some(&2));
        assert_eq!(table.lookup("c1m1"), None, "mission tokens fall through");
    }

    #[test]
    fn script_bytes_decode_extended_font_bytes_losslessly() {
        let decoded = decode_script_bytes(&[b'|', b'P', b'.', b'3', 0x80, b' ', 0x1c]);
        assert_eq!(decoded.chars().nth(4), Some('\u{80}'));
        assert_eq!(decoded.chars().nth(6), Some('\u{1c}'));
    }

    #[test]
    fn variable_write_actions_parse_bare_assign_toggle_and_cycle() {
        assert_eq!(parse_variable_write("|Q"), Some(("Q".to_string(), None)));
        assert_eq!(
            parse_variable_write("|I=1"),
            Some(("I".to_string(), Some((b'=', 1))))
        );
        assert_eq!(
            parse_variable_write("|Q.3"),
            Some(("Q".to_string(), Some((b'.', 3))))
        );
        assert_eq!(
            parse_variable_write("|GA+7"),
            Some(("GA".to_string(), Some((b'+', 7))))
        );
        assert_eq!(
            parse_variable_write("|L-6"),
            Some(("L".to_string(), Some((b'-', 6))))
        );
        assert_eq!(
            parse_variable_write("|AA=A"),
            Some(("AA".to_string(), Some((b'=', 10))))
        );
        assert_eq!(parse_variable_write("|not-a-var"), None);
    }

    #[test]
    fn item_actions_distinguish_dispatch_tokens_from_variable_writes() {
        let token_line = MenuLine::parse("  Haystack  ~c2m1");
        assert_eq!(token_line.token.as_deref(), Some("c2m1"));
        assert_eq!(
            token_line.action,
            Some(MenuAction::Token("c2m1".to_string()))
        );
        let write_line = MenuLine::parse(" Sound Volume ~|G+7");
        assert_eq!(write_line.token, None);
        assert_eq!(
            write_line.action,
            Some(MenuAction::Write {
                name: "G".to_string(),
                op: Some((b'+', 7)),
            })
        );
    }

    #[test]
    fn multiplayer_server_row_injects_first_once() {
        let script = ">MULT<\n|.|1|oMulti-Player War Games\n|<|-\n  |gNovaWorld  ~NOV0\n  |gIPX Network  ~IPX1\n  |gModem  ~MOD3\n  |gSerial  ~SER4\n|-\n  |rDefine Chat Macros  ~CMAC\n<\n";
        let mut tables = MnuTables::parse(script);
        inject_multiplayer_server_row(&mut tables);
        inject_multiplayer_server_row(&mut tables);
        let record = tables.record("MULT").expect("MULT record");
        let tokens: Vec<Option<&str>> = record
            .lines
            .iter()
            .map(|line| line.token.as_deref())
            .collect();
        let novaworld = tokens.iter().position(|t| *t == Some("NOV0")).unwrap();
        assert_eq!(tokens[novaworld - 1], Some("CGSV"));
        assert_eq!(
            tokens.iter().filter(|t| **t == Some("CGSV")).count(),
            1,
            "injection is idempotent"
        );
        let injected = &record.lines[novaworld - 1];
        assert!(injected.label.contains("Rust server"));
        assert_eq!(injected.action, Some(MenuAction::Token("CGSV".to_string())));
    }

    #[test]
    fn options_row_injects_before_overview_once() {
        let script = ">MAIN<\n\
             |.|1|oDuty Roster\n\
             |<|-\n\
               |gTraining Flights  ~MIS1\n\
               |gMulti-Player War Games  ~MULT\n\
               |gComanche Overview  ~OVER\n\
               |gService Record  ~SERV\n\
               |gRequest Leave  ~EXIT\n\
             <\n";
        let mut tables = MnuTables::parse(script);
        inject_options_row(&mut tables);
        inject_options_row(&mut tables);
        let record = tables.record("MAIN").expect("MAIN record");
        let tokens: Vec<Option<&str>> = record
            .lines
            .iter()
            .map(|line| line.token.as_deref())
            .collect();
        let over = tokens.iter().position(|t| *t == Some("OVER")).unwrap();
        assert_eq!(tokens[over - 1], Some("OPTS"));
        let mult = tokens.iter().position(|t| *t == Some("MULT")).unwrap();
        assert!(mult < over - 1, "Options sits below Multiplayer");
        assert_eq!(
            tokens.iter().filter(|t| **t == Some("OPTS")).count(),
            1,
            "injection is idempotent"
        );
        let injected = &record.lines[over - 1];
        assert!(injected.label.contains("Options"));
        assert_eq!(injected.action, Some(MenuAction::Token("OPTS".to_string())));
    }

    #[test]
    fn expansion_substitutes_string_numeric_and_time_variables() {
        let vars = MenuVars::default();
        let mut context = EscapeContext::new(&vars);
        context.pilot_name = "Stinger";
        context.stats = StatSlots {
            a: 7,
            b: 12,
            time_seconds: 3723,
            ..StatSlots::default()
        };
        let expanded = expand_line("Pilot |$@  Training |#a0  Combat |#b0  Time |##", &context);
        assert_eq!(
            expanded.plain_text(),
            "Pilot Stinger  Training 7  Combat 12  Time 01:02:03"
        );
        assert!(expanded.visible);
    }

    #[test]
    fn expansion_colors_campaign_lines_from_grid_bytes() {
        let vars = MenuVars::default();
        let mut grid = [b'g'; 100];
        grid[1 * 10 + 2] = b'o';
        grid[2 * 10 + 1] = b'b';
        let mut context = EscapeContext::new(&vars);
        context.grid = Some(&grid);
        let locked = expand_line("|c12  Ground Attack", &context);
        assert_eq!(locked.grid_state, Some(b'o'));
        assert_eq!(locked.spans[0].color, TextColor::Orange);
        assert_eq!(locked.plain_text(), "  Ground Attack");
        let beaten = expand_line("|c21  Haystack", &context);
        assert_eq!(beaten.grid_state, Some(b'b'));
        assert_eq!(beaten.spans[0].color, TextColor::Blue);
    }

    #[test]
    fn expansion_applies_conditional_color_and_visibility() {
        let mut vars = MenuVars::default();
        let context = EscapeContext::new(&vars);
        let plain = expand_line("|Y.2gRestart Mission", &context);
        assert_eq!(
            plain.spans[0].color,
            TextColor::White,
            "false test emits no green"
        );
        assert!(plain.visible);
        vars.set("Y", 0x04);
        let context = EscapeContext::new(&vars);
        let colored = expand_line("|Y.2gRestart Mission", &context);
        assert_eq!(colored.spans[0].color, TextColor::Green);
        assert_eq!(colored.plain_text(), "Restart Mission");

        vars.set("B", 0x80);
        let context = EscapeContext::new(&vars);
        let shown = expand_line("|B:7!CD present", &context);
        assert!(shown.visible);
        assert_eq!(shown.plain_text(), "CD present");
        vars.set("B", 0);
        let context = EscapeContext::new(&vars);
        assert!(!expand_line("|B:7!CD absent", &context).visible);
    }

    #[test]
    fn service_record_rank_and_badge_idioms_select_exactly_one_line() {
        let mut vars = MenuVars::default();
        vars.set("W", 2);
        vars.set("U", 1);
        let context = EscapeContext::new(&vars);
        let ranks = [
            "|W!0!Warrant Officer",
            "|W!1!Chief Warrant Officer-2",
            "|W!2!Chief Warrant Officer-3",
            "|W!3!Chief Warrant Officer-4",
            "|W!4!Master Warrant Officer-5",
        ];
        let visible_ranks: Vec<String> = ranks
            .iter()
            .map(|line| expand_line(line, &context))
            .filter(|line| line.visible)
            .map(|line| line.plain_text())
            .collect();
        assert_eq!(visible_ranks, ["Chief Warrant Officer-3"]);
        let badges = [
            "|U!1!Army Aviator",
            "|U!2!Senior Aviator",
            "|U!3!Master Aviator",
        ];
        let visible_badges: Vec<String> = badges
            .iter()
            .map(|line| expand_line(line, &context))
            .filter(|line| line.visible)
            .map(|line| line.plain_text())
            .collect();
        assert_eq!(visible_badges, ["Army Aviator"]);
    }

    #[test]
    fn less_than_suffix_truncates_remainder_when_the_test_is_true() {
        let mut vars = MenuVars::default();
        vars.set("I", 0);
        let context = EscapeContext::new(&vars);
        let expanded = expand_line("prefix |I=0< hidden remainder", &context);
        assert!(expanded.visible);
        assert!(expanded.truncated);
        assert_eq!(expanded.plain_text(), "prefix ");
        vars.set("I", 1);
        let context = EscapeContext::new(&vars);
        let expanded = expand_line("prefix |I=0< shown remainder", &context);
        assert!(!expanded.truncated);
        assert_eq!(expanded.plain_text(), "prefix  shown remainder");
    }

    #[test]
    fn expansion_decodes_checkbox_and_radio_marker_pairs() {
        let mut vars = MenuVars::default();
        vars.set("P", 0);
        let context = EscapeContext::new(&vars);
        let off = expand_line("|P.3\u{80} Allow Screen Shots", &context);
        assert_eq!(off.plain_text(), "- Allow Screen Shots");
        vars.set("P", 0x08);
        let context = EscapeContext::new(&vars);
        let on = expand_line("|P.3\u{80} Allow Screen Shots", &context);
        assert_eq!(on.plain_text(), "X Allow Screen Shots");

        vars.set("J", 1);
        let context = EscapeContext::new(&vars);
        let radio = expand_line("|J=1\u{1c} Windows Primary Joystick", &context);
        assert_eq!(radio.plain_text(), "* Windows Primary Joystick");
    }

    #[test]
    fn expansion_skips_inline_pcx_and_expands_tab_whitespace() {
        let vars = MenuVars::default();
        let context = EscapeContext::new(&vars);
        let expanded = expand_line("Left|{image.pcx}|,Right|;4Far", &context);
        assert_eq!(expanded.plain_text(), "Left  Right  Far");
    }

    #[test]
    fn combined_record_terminator_and_header_are_reprocessed() {
        let script = ">BAR1\nItem~AAAA\n<>BAR2\nOther~BBBB\n<\n";
        let tables = MnuTables::parse(script);
        assert!(tables.record("BAR1").is_some());
        assert!(tables.record("BAR2").is_some());
        assert_eq!(tables.record("BAR2").unwrap().items().count(), 1);
    }

    #[test]
    fn retail_script_parses_frontend_record_tree_when_assets_exist() {
        let path = std::path::Path::new("../../../game/install/Resource.pff");
        if !path.exists() {
            return;
        }
        let file = std::fs::File::open(path).expect("RESOURCE.PFF opens");
        let mut archive =
            cg_asset::Pff::open(std::io::BufReader::new(file)).expect("RESOURCE.PFF parses");
        let bytes = archive
            .extract("WC3.MNU")
            .expect("WC3.MNU extraction succeeds")
            .expect("WC3.MNU exists");
        let tables = MnuTables::parse(&decode_script_bytes(&bytes));
        for name in [
            "NAME", "MAIN", "SERV", "CAM1", "CAM2", "MISA", "MIS1", "MIS2", "MIS3", "MIS4", "MIS5",
            "MIS6", "MIS7", "MIS8", "MIS9", "MIS0", "MULT",
        ] {
            assert!(tables.record(name).is_some(), "{name} record parsed");
        }
        assert_eq!(tables.record("NAME").unwrap().items().count(), 10);
        assert_eq!(tables.pilot_slots.len(), 10);
        assert_eq!(tables.chat_macros.len(), 9);
        assert_eq!(tables.phonebook.len(), 5);
        assert_eq!(tables.record("MIS1").unwrap().items().count(), 6);
        assert_eq!(tables.record("MIS2").unwrap().items().count(), 8);
        assert_eq!(tables.record("MISA").unwrap().items().count(), 6);

        // With the host-mounted campaign assets represented as the oracle's
        // CD-present bit, the retail duty roster exposes exactly its eleven
        // single-player/service/exit entries; the two no-CD warning lines and
        // their separator are suppressed by the `!` visibility idiom.
        let mut vars = MenuVars::default();
        vars.set("B", 0x80);
        let main = tables.record("MAIN").unwrap();
        let visible_tokens: Vec<&str> = main
            .lines
            .iter()
            .filter(|line| {
                let context = EscapeContext::new(&vars);
                expand_line(&line.label, &context).visible
            })
            .filter_map(|line| line.token.as_deref())
            .collect();
        assert_eq!(
            visible_tokens,
            [
                "MIS1", "CAM1", "CAM2", "MISA", "USER", "MULT", "OVER", "SERV", "CRED", "NAME",
                "EXIT"
            ]
        );
    }

    #[test]
    fn menu_vars_round_trip_preference_image_bytes() {
        let mut bytes = [0u8; 64];
        bytes[7] = 3;
        bytes[39] = 6;
        let mut vars = MenuVars::from_bytes(bytes);
        assert_eq!(vars.get("G"), 3);
        assert_eq!(vars.get("GA"), 6);
        vars.apply_write("GA", Some((b'+', 7)), false);
        assert_eq!(vars.bytes()[39], 7);
    }
}
