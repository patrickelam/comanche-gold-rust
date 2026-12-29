use crate::fontmgr;
use crate::input;
use cg_core::{Keybinds, MISSION_END};
use cg_shell::InputState;

/// Oracle mission-end terminal cause. cg-core exposes the trigger latches as
/// its compact `mission_state`; this host-side flow keeps the first terminal
/// cause because the oracle's win/lose latches are first-terminal-wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MissionEndKind {
    Win,
    Lose,
    /// Trigger END or injected command 0x0f: end-of-mission sequencing begins
    /// directly, without requiring the objective banner's E key.
    End,
    /// Single-player hull < 1. The oracle enters the death/crash sequence and
    /// does not require the E command used by objective win/loss banners.
    PlayerDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MissionEndPhase {
    Running,
    /// WIN/LOSE banner: `Objectives Complete - Press "E" to End` or the
    /// corresponding objectives-lost text.
    ObjectiveBanner,
    /// Player death sequencing. MDOA appears after 0xb3 ticks; the full
    /// debrief is reached only after the oracle's low-wreck/late-time gate.
    DeathSequence,
    /// The oracle's `>STAT` input context. Digit 1 restarts, digit 2 emits
    /// exit command 0x0e, digit 3 is playback.
    Debrief,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MissionEndCommand {
    None,
    Restart,
    Exit,
    /// Debrief digit 3: rebuild the mission and replay the recording that
    /// was captured during the just-finished run.
    Playback,
}

/// Host-side model of the byte-decoded mission-end input flow. This is not
/// sim state: it is the input/debrief shell around the terminal trigger
/// latches, matching the oracle separation between DAT_00462c16/17 and the
/// DAT_004b3ba0/004b3ba1 end/debrief activation bytes.
pub(super) struct MissionEndFlow {
    pub(super) phase: MissionEndPhase,
    kind: Option<MissionEndKind>,
    start_tick: i64,
    pub(super) command: MissionEndCommand,
}

impl MissionEndFlow {
    pub(super) fn new() -> Self {
        Self {
            phase: MissionEndPhase::Running,
            kind: None,
            start_tick: 0,
            command: MissionEndCommand::None,
        }
    }

    /// Latch the first terminal cause. END maps straight to the debrief
    /// context; WIN/LOSE first present the interactive press-E banner.
    pub(super) fn observe_terminal(&mut self, kind: MissionEndKind, tick: i64) {
        if self.kind.is_some() {
            return;
        }
        self.kind = Some(kind);
        self.start_tick = tick;
        self.phase = match kind {
            MissionEndKind::Win | MissionEndKind::Lose => MissionEndPhase::ObjectiveBanner,
            MissionEndKind::End => MissionEndPhase::Debrief,
            MissionEndKind::PlayerDown => MissionEndPhase::DeathSequence,
        };
    }

    /// Advance the input context by one fixed tick. `end_pressed` must already
    /// be gated by the caller to the oracle's unmodified-E path.
    pub(super) fn advance(
        &mut self,
        end_pressed: bool,
        restart_pressed: bool,
        exit_pressed: bool,
        playback_pressed: bool,
        tick: i64,
        player_agl: i32,
    ) {
        if self.phase == MissionEndPhase::DeathSequence {
            // 004b4538: the death camera/death sequencer reaches the full
            // debrief when the wreck is low (`< 0xd5552` raw units) and more
            // than 0x167 ticks have elapsed since hull death was latched.
            if player_agl < cg_mission::position_units_for_feet(10) as i32 && tick - self.start_tick > 359 {
                self.phase = MissionEndPhase::Debrief;
            }
        }
        if self.phase == MissionEndPhase::ObjectiveBanner && end_pressed {
            // Unmodified E with either objective latch set is pending command
            // 0x0f. caseD consumes 0x0f by starting end-of-mission sequencing;
            // the render/input state then enters the debrief context.
            self.phase = MissionEndPhase::Debrief;
        }
        if self.phase != MissionEndPhase::Debrief {
            return;
        }
        if restart_pressed {
            self.command = MissionEndCommand::Restart;
        } else if exit_pressed {
            self.command = MissionEndCommand::Exit;
        } else if playback_pressed {
            self.command = MissionEndCommand::Playback;
        }
    }

    pub(super) fn take_command(&mut self) -> MissionEndCommand {
        std::mem::replace(&mut self.command, MissionEndCommand::None)
    }

    /// BAR0 End Mission (`ABRT`): the oracle injects command tag 0x0f through
    /// the control frame and returns to the mission so the normal
    /// end-of-mission sequencing runs - it is not an immediate teardown.
    /// Command 0x0f is the trigger-END path, which enters the debrief context
    /// directly. First-terminal-wins is preserved: when a terminal cause is
    /// already latched (0x0e territory in the oracle) the existing flow owns
    /// the remaining input.
    pub(super) fn inject_end_mission(&mut self, tick: i64) {
        self.observe_terminal(MissionEndKind::End, tick);
    }

    /// Exact menu-resource banner text for the current phase. Once the debrief
    /// is active the oracle uses the MWIZ/LOSZ variants without the press-E
    /// suffix; death keeps MDOA. Trigger END alone has no objective banner.
    pub(super) fn banner_text(&self, tick: i64) -> Option<&'static str> {
        match (self.phase, self.kind) {
            (MissionEndPhase::ObjectiveBanner, Some(MissionEndKind::Win)) => {
                Some("Objectives Complete - Press \"E\" to End")
            }
            (MissionEndPhase::ObjectiveBanner, Some(MissionEndKind::Lose)) => {
                Some("Mission Objectives Lost - Press \"E\" to End")
            }
            (MissionEndPhase::DeathSequence, Some(MissionEndKind::PlayerDown))
                if tick - self.start_tick > 179 =>
            {
                Some("Comanche Down, Mission Failed")
            }
            (MissionEndPhase::Debrief, Some(MissionEndKind::Win)) => Some("Objectives Complete"),
            (MissionEndPhase::Debrief, Some(MissionEndKind::Lose)) => {
                Some("Mission Objectives Lost")
            }
            (MissionEndPhase::Debrief, Some(MissionEndKind::PlayerDown)) => {
                Some("Comanche Down, Mission Failed")
            }
            _ => None,
        }
    }

    pub(super) fn in_debrief(&self) -> bool {
        self.phase == MissionEndPhase::Debrief
    }

    /// The first latched terminal cause, consumed by the career/persistence
    /// write when the mission session unwinds.
    pub(super) fn terminal_kind(&self) -> Option<MissionEndKind> {
        self.kind
    }
}

/// The debrief MNU records the oracle renders inside the boxed mission-end
/// panel: `>STAT` for single player, `>MPS1`/`>MPS2` for melee multiplayer,
/// `>COP1`/`>COP2` for co-op (menu-flow-spec §5.2). Lines are kept in raw
/// FONTMGR pipe-escape form exactly as the script carries them; expansion
/// against live stat slots happens per frame in the renderer.
#[derive(Debug, Clone)]
pub(crate) struct DebriefPages {
    pub stat: Vec<String>,
    pub melee_title: Vec<String>,
    pub melee_row: Vec<String>,
    pub coop_title: Vec<String>,
    pub coop_row: Vec<String>,
}

impl DebriefPages {
    /// Collect the five debrief records out of parsed WC3.MNU tables. Any
    /// missing record disables the scripted page so the host falls back to
    /// its plain-text debrief; partial pages would diverge further from the
    /// oracle than the fallback does.
    pub(crate) fn from_tables(tables: &fontmgr::MnuTables) -> Option<Self> {
        let lines = |name: &str| -> Option<Vec<String>> {
            let record = tables.record(name)?;
            if record.lines.is_empty() {
                return None;
            }
            Some(
                record
                    .lines
                    .iter()
                    .map(|line| line.label.trim_end().to_string())
                    .collect(),
            )
        };
        Some(Self {
            stat: lines("STAT")?,
            melee_title: lines("MPS1")?,
            melee_row: lines("MPS2")?,
            coop_title: lines("COP1")?,
            coop_row: lines("COP2")?,
        })
    }
}

/// Oracle line-justification mode at DAT_00412625. The mode is persistent
/// across lines: `|.` centers, `|<` left-justifies, `|>` right-justifies,
/// and a line with no mode escape inherits the previous line's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebriefJustify {
    Right,
    Center,
    Left,
}

/// Horizontal positioning of one text run inside a line, resolved against
/// the FONTMGR clip rectangle exactly like the oracle column escapes:
/// `|,` advances to the next strict 1/8 stop after the current pen, `|&`
/// jumps to the clip midpoint, and `|;X` jumps to X/16 of the clip width
/// (for X in `0`..`9` the digit value; `a`..`f` continue 10..15 through the
/// oracle's +9 uppercase fold). `Flow` continues from the previous pen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebriefX {
    Flow,
    Eighth,
    Center,
    Sixteenth(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebriefRun {
    pub x: DebriefX,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebriefLine {
    pub runs: Vec<DebriefRun>,
    pub justify: DebriefJustify,
}

/// Values consumed by the debrief pipe escapes. `stats` is the screen-filled
/// stat slot bank; `pilot_name` backs `|$@`, `string_a` the per-row player
/// name `|$a` of the multiplayer pages.
pub(crate) struct DebriefText<'a> {
    pub stats: fontmgr::StatSlots,
    pub pilot_name: &'a str,
    pub string_a: &'a str,
}

/// Expand one raw debrief record line into positioned text runs. This is
/// the layout-relevant subset of the FONTMGR pipe language
/// (`font_escape_render` 00412985): justification and column escapes are
/// structural here rather than flattened to spaces, because the boxed
/// debrief page's two-column stat rows only line up when the stops are
/// pixel-resolved. Returns the line plus the justification state to carry
/// into the next line.
pub(crate) fn expand_debrief_line(
    raw: &str,
    context: &DebriefText<'_>,
    justify_in: DebriefJustify,
) -> (DebriefLine, DebriefJustify) {
    let chars: Vec<char> = raw.chars().collect();
    let mut runs: Vec<DebriefRun> = Vec::new();
    let mut justify = justify_in;
    let mut pending_x = DebriefX::Flow;
    let mut text = String::new();
    let mut index = 0usize;

    fn flush(runs: &mut Vec<DebriefRun>, x: DebriefX, text: &mut String) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = runs.last_mut() {
            if last.x == x && x == DebriefX::Flow {
                last.text.push_str(text);
                text.clear();
                return;
            }
        }
        runs.push(DebriefRun {
            x,
            text: std::mem::take(text),
        });
    }

    while index < chars.len() {
        let ch = chars[index];
        if ch != '|' {
            text.push(ch);
            index += 1;
            continue;
        }
        if index + 1 >= chars.len() {
            break;
        }
        let escape = chars[index + 1];
        index += 2;
        match escape {
            '.' => justify = DebriefJustify::Center,
            '<' => justify = DebriefJustify::Left,
            '>' => justify = DebriefJustify::Right,
            ',' => {
                flush(&mut runs, pending_x, &mut text);
                pending_x = DebriefX::Eighth;
            }
            '&' => {
                flush(&mut runs, pending_x, &mut text);
                pending_x = DebriefX::Center;
            }
            ';' => {
                flush(&mut runs, pending_x, &mut text);
                // Oracle tab-stop operand: characters above 0x40 are folded
                // up by nine before the low nibble is taken, so 'a'..'f'
                // continue the digit stops at 10..15 sixteenths.
                let operand = chars.get(index).copied().unwrap_or('0') as u32;
                let adjusted = if operand > u32::from(b'@') {
                    operand.wrapping_add(9)
                } else {
                    operand
                };
                pending_x = DebriefX::Sixteenth((adjusted & 15) as u8);
                if chars.get(index).is_some() {
                    index += 1;
                }
            }
            '#' => {
                if chars.get(index) == Some(&'#') {
                    let seconds = context.stats.time_seconds;
                    text.push_str(&format!(
                        "{:02}:{:02}:{:02}",
                        seconds / 3600,
                        (seconds / 60) % 60,
                        seconds % 60
                    ));
                    index += 1;
                } else if chars.get(index).is_some() && chars.get(index + 1).is_some() {
                    let slot = chars[index];
                    // Oracle width operand: the low nibble of the byte after
                    // the slot letter. Width zero emits the bare digits - the
                    // formatter's 0x1e blank padding bytes are control codes
                    // the text scanner never advances over. Nonzero widths
                    // zero-pad to that digit count (oracle format_decimal_field).
                    let width = (chars[index + 1] as u32) & 15;
                    let value = context.stats.value(slot);
                    if width == 0 {
                        text.push_str(&value.to_string());
                    } else {
                        text.push_str(&format!("{:0width$}", value, width = width as usize));
                    }
                    index += 2;
                }
            }
            '$' => {
                if let Some(selector) = chars.get(index).copied() {
                    let value = match (selector as u32 as u8) & 31 {
                        0 => context.pilot_name,
                        1 => context.string_a,
                        _ => "",
                    };
                    text.push_str(&value.chars().take(16).collect::<String>());
                    index += 1;
                }
            }
            '|' => text.push('|'),
            '{' => {
                while index < chars.len() && chars[index] != '}' {
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
            }
            'c' => {
                index = (index + 2).min(chars.len());
            }
            first if first.is_ascii_uppercase() => {
                // Variable test/write escapes: the debrief records carry none,
                // but consume the oracle operand/suffix shape so a stray test
                // cannot leak literal characters into the page.
                let mut operand_pos = index;
                if chars.get(index) == Some(&'A')
                    && chars
                        .get(index + 1)
                        .is_some_and(|op| matches!(op, '=' | '!' | '<' | '>' | '.' | ':' | '+'))
                {
                    operand_pos = index + 1;
                }
                if chars
                    .get(operand_pos)
                    .is_some_and(|op| matches!(op, '=' | '!' | '<' | '>' | '.' | ':' | '+'))
                {
                    if chars
                        .get(operand_pos + 1)
                        .is_some_and(|digit| digit.is_ascii_alphanumeric())
                    {
                        index = operand_pos + 2;
                        if chars
                            .get(index)
                            .is_some_and(|suffix| !matches!(suffix, '|'))
                        {
                            index += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut runs, pending_x, &mut text);
    (DebriefLine { runs, justify }, justify)
}

/// Oracle objective-end key semantics: scan 0x12 (E) is the mission-end
/// command only on the path that is not the Alt+E rotor-rail actuator. The
/// binding table remains authoritative for both actions; when the rotor
/// chord overlaps the mission-end chord, the more specific actuator chord
/// wins for that keypress.
pub(super) fn objective_end_key_pressed(input: &InputState, keybinds: &Keybinds) -> bool {
    input::action_edge(input, keybinds, MISSION_END)
        && !input::action_edge(input, keybinds, "rotor_engine")
}

/// Map cg-core's compact terminal state to the oracle terminal cause. State 3
/// is the trigger LOSE latch when the player is alive; hull < 1 is the
/// separate single-player death path (MDOA), which the oracle does not gate
/// on the press-E objective command.
pub(super) fn mission_end_kind(sim: &cg_core::Sim) -> Option<MissionEndKind> {
    match sim.mission_state {
        1 => Some(MissionEndKind::Win),
        2 => Some(MissionEndKind::End),
        3 => {
            let player_hull = sim
                .player
                .and_then(|object_id| sim.objects.get(object_id))
                .map(|player| player.hull)
                .unwrap_or(0);
            if player_hull < 1 {
                Some(MissionEndKind::PlayerDown)
            } else {
                Some(MissionEndKind::Lose)
            }
        }
        // `mission_state` 0 with the oracle end latch set is the packed
        // command-0x0f path: `note_end_mission_command` flips
        // `DAT_004b3ba0` without writing the compact state, and in
        // multiplayer a lane's 0x0f is input to the server-owned epoch; the
        // replicated server outcome opens this client's debrief rather than
        // the host flow's local `inject_end_mission` call.
        _ if sim.mission_ended() => Some(MissionEndKind::End),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> fontmgr::StatSlots {
        fontmgr::StatSlots {
            a: 7,
            b: 13,
            c: 2,
            d: 1,
            g: 3,
            t: 12,
            s: 2340,
            time_seconds: 26,
        }
    }

    fn expand(raw: &str) -> DebriefLine {
        let (line, _) = expand_debrief_line(
            raw,
            &DebriefText {
                stats: slots(),
                pilot_name: "STINGER",
                string_a: "VIPER",
            },
            DebriefJustify::Center,
        );
        line
    }

    #[test]
    fn stat_title_centers_and_expands_pilot_name() {
        let line = expand("|.DeBriefing for |$@");
        assert_eq!(line.justify, DebriefJustify::Center);
        assert_eq!(line.runs.len(), 1);
        assert_eq!(line.runs[0].x, DebriefX::Flow);
        assert_eq!(line.runs[0].text, "DeBriefing for STINGER");
    }

    #[test]
    fn stat_row_splits_at_column_stops() {
        let line = expand("|,Mission Targets: |#g0 of |#t0|&Flight Time: |##");
        assert_eq!(line.runs.len(), 2);
        assert_eq!(line.runs[0].x, DebriefX::Eighth);
        assert_eq!(line.runs[0].text, "Mission Targets: 3 of 12");
        assert_eq!(line.runs[1].x, DebriefX::Center);
        assert_eq!(line.runs[1].text, "Flight Time: 00:00:26");
    }

    #[test]
    fn stat_numbers_are_unpadded_at_width_zero() {
        let line = expand("|,Fratricide: |#d0|&Mission Score: |#s0");
        assert_eq!(line.runs[0].text, "Fratricide: 1");
        assert_eq!(line.runs[1].text, "Mission Score: 2340");
    }

    #[test]
    fn nonzero_width_numbers_zero_pad() {
        let line = expand("|#a3");
        assert_eq!(line.runs[0].text, "007");
    }

    #[test]
    fn debrief_digit_three_latches_playback_command() {
        let mut flow = MissionEndFlow::new();
        flow.observe_terminal(MissionEndKind::End, 10);
        assert!(flow.in_debrief());
        flow.advance(false, false, false, true, 11, 0);
        assert_eq!(flow.take_command(), MissionEndCommand::Playback);
        assert_eq!(flow.take_command(), MissionEndCommand::None);
    }

    #[test]
    fn coop_row_positions_and_player_name() {
        let line = expand("|,|$a|;7Targets |#a0|;aOther |#b0|;dDeaths |#c0");
        assert_eq!(line.runs.len(), 4);
        assert_eq!(line.runs[0].x, DebriefX::Eighth);
        assert_eq!(line.runs[0].text, "VIPER");
        assert_eq!(line.runs[1].x, DebriefX::Sixteenth(7));
        assert_eq!(line.runs[1].text, "Targets 7");
        assert_eq!(line.runs[2].x, DebriefX::Sixteenth(10));
        assert_eq!(line.runs[2].text, "Other 13");
        assert_eq!(line.runs[3].x, DebriefX::Sixteenth(13));
        assert_eq!(line.runs[3].text, "Deaths 2");
    }

    #[test]
    fn melee_row_positions() {
        let line = expand("|,|$a|;8Kills |#a0|;cDeaths |#b0");
        assert_eq!(line.runs.len(), 3);
        assert_eq!(line.runs[1].x, DebriefX::Sixteenth(8));
        assert_eq!(line.runs[1].text, "Kills 7");
        assert_eq!(line.runs[2].x, DebriefX::Sixteenth(12));
        assert_eq!(line.runs[2].text, "Deaths 13");
    }

    #[test]
    fn justification_persists_across_lines() {
        let context = DebriefText {
            stats: slots(),
            pilot_name: "",
            string_a: "",
        };
        let (_, justify) = expand_debrief_line("|<", &context, DebriefJustify::Center);
        assert_eq!(justify, DebriefJustify::Left);
        let (line, justify) = expand_debrief_line("|,x", &context, justify);
        assert_eq!(line.justify, DebriefJustify::Left);
        assert_eq!(justify, DebriefJustify::Left);
    }

    #[test]
    fn pages_collect_from_script() {
        let script = ">STAT\n|.DeBriefing for |$@\n|<\n|,row\n<\n>MPS1\n|.Melee Ranking - Press 2 to Exit Mission\n|<\n<\n>MPS2\n|,|$a|;8Kills |#a0|;cDeaths |#b0\n<\n>COP1\n|.Comanche Team DeBriefing - Press 2 to Exit Mission\n|<\n<\n>COP2\n|,|$a|;7Targets |#a0|;aOther |#b0|;dDeaths |#c0\n<\n";
        let tables = fontmgr::MnuTables::parse(script);
        let pages = DebriefPages::from_tables(&tables).expect("all five records present");
        assert_eq!(pages.stat.len(), 3);
        assert_eq!(pages.stat[0], "|.DeBriefing for |$@");
        assert_eq!(pages.melee_row.len(), 1);
        assert_eq!(pages.coop_row[0], "|,|$a|;7Targets |#a0|;aOther |#b0|;dDeaths |#c0");
        // Missing any one record disables the scripted page.
        let partial = fontmgr::MnuTables::parse(">STAT\n|.x\n<\n");
        assert!(DebriefPages::from_tables(&partial).is_none());
    }
}
