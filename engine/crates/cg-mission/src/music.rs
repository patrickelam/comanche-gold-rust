//! Adaptive mission music: .MPL playlist parsing, row sequencing, and the
//! six-state adaptive controller. Byte-verified semantics from
//! `docs/specs/music-spec.md` (callback 004d92c0, queue API 004d82f0,
//! state machine 0040e7d6).
//!
//! This module is pure logic: it decides which MIDI slot plays with which
//! channel-disable mask, and when. MIDI synthesis is deliberately not part
//! of this module - the oracle delegates synthesis to the OS MIDI device,
//! while the executable crate binds these logical activations to a soundfont
//! synthesizer rendering the SMF events into the music bus.

/// Semantic row numbers used by the adaptive state machine.
pub const ROW_PAD: usize = 0;
pub const ROW_FLIGHT: usize = 1;
pub const ROW_COMBAT: usize = 2;
pub const ROW_LITTLE_WIN: usize = 3;
pub const ROW_DIRE: usize = 4;
pub const ROW_SCARY: usize = 5;
pub const ROW_LOSE: usize = 6;
pub const ROW_WIN: usize = 7;

const MUSIC_QUEUE_REPLACE: u32 = 1 << 31;
const ADAPTIVE_TRANSITION_MODE: u32 = 2;
const HIGH_PRIORITY_FLAG: u32 = 32;

/// One playlist row: control pair plus musical slot/mask entries.
///
/// Oracle row memory layout: +0x00 entry count, +0x04 loop restart index
/// (-1 disables looping), then slot/mask pairs. The control pair occupies
/// pair 0 of the fixed sixteen-pair allocation and is not a musical entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub entry_count: u32,
    /// Loop restart index; -1 means no loop.
    pub loop_index: i32,
    /// Musical entries as (slot, channel-disable mask) pairs.
    pub entries: Vec<(u32, u32)>,
}

/// A parsed .MPL playlist.
#[derive(Debug, Clone)]
pub struct Playlist {
    /// MIDI filename (uppercased 8.3 as written) per music slot index.
    pub slots: Vec<(u32, String)>,
    /// Eight rows in semantic order: 0 pad, 1 flight, 2 combat,
    /// 3 little-win, 4 dire, 5 scary, 6 lose, 7 win. The file/parse order
    /// swaps the middle two: parse section 3 is dire and parse section 4
    /// is little-win.
    pub rows: [Row; 8],
}

#[derive(Debug)]
pub struct MplError(pub String);

impl std::fmt::Display for MplError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MPL parse error: {}", self.0)
    }
}
impl std::error::Error for MplError {}

/// Parse a plaintext .MPL playlist. Format: `;` comments, spaces/commas
/// separate fields, `<` terminates sections. First section is the MIDI load
/// list `<midifile>,<slot>`; then exactly eight row sections in parse order
/// pad, flight, combat, dire, little-win, scary, lose, win.
pub fn parse_mpl(text: &str) -> Result<Playlist, MplError> {
    let fail = |message: &str| MplError(message.to_string());
    let mut sections: Vec<Vec<Vec<String>>> = vec![vec![]];
    for source_line in text.lines() {
        let line = match source_line.find(';') {
            Some(comment_index) => &source_line[..comment_index],
            None => source_line,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('<') {
            sections.push(vec![]);
            continue;
        }
        let fields: Vec<String> = line
            .split([',', ' ', '\t'])
            .filter(|token| !token.is_empty())
            .map(|token| token.to_string())
            .collect();
        if !fields.is_empty() {
            sections.last_mut().unwrap().push(fields);
        }
    }
    // Drop a trailing empty section created by the final `<`.
    while sections.last().is_some_and(|section| section.is_empty()) {
        sections.pop();
    }
    if sections.len() < 9 {
        return Err(fail(&format!(
            "expected load list plus eight rows, got {} sections",
            sections.len()
        )));
    }
    let mut slots = Vec::new();
    for fields in &sections[0] {
        if fields.len() < 2 {
            return Err(fail("load-list line needs file and slot"));
        }
        let slot: u32 = fields[1]
            .parse()
            .map_err(|_| fail(&format!("bad slot index {:?}", fields[1])))?;
        slots.push((slot, fields[0].to_ascii_uppercase()));
    }
    // Parse order to semantic row mapping: dire and little-win are swapped.
    const PARSE_TO_SEMANTIC: [usize; 8] = [0, 1, 2, 4, 3, 5, 6, 7];
    let mut rows: Vec<Row> = Vec::new();
    for section_lines in sections[1..9].iter() {
        if section_lines.is_empty() {
            return Err(fail("row section missing control pair"));
        }
        let control = &section_lines[0];
        if control.len() < 2 {
            return Err(fail("control pair needs entries,loop"));
        }
        let entry_count: u32 = control[0]
            .parse()
            .map_err(|_| fail(&format!("bad entry count {:?}", control[0])))?;
        let loop_index: i32 = control[1]
            .parse()
            .map_err(|_| fail(&format!("bad loop index {:?}", control[1])))?;
        let mut entries = Vec::new();
        for pair in section_lines.iter().skip(1) {
            if pair.len() < 2 {
                return Err(fail("row entry needs slot,mask"));
            }
            let slot: u32 = pair[0]
                .parse()
                .map_err(|_| fail(&format!("bad slot {:?}", pair[0])))?;
            let mask: u32 = pair[1]
                .parse()
                .map_err(|_| fail(&format!("bad mask {:?}", pair[1])))?;
            entries.push((slot, mask));
        }
        if entries.len() != entry_count as usize {
            return Err(fail(&format!(
                "entry count {entry_count} but {} entries present",
                entries.len()
            )));
        }
        rows.push(Row { entry_count, loop_index, entries });
    }
    // Reorder into semantic row order.
    let mut semantic: Vec<Option<Row>> = (0..8).map(|_| None).collect();
    for (parse_index, row) in rows.into_iter().enumerate() {
        semantic[PARSE_TO_SEMANTIC[parse_index]] = Some(row);
    }
    let rows: [Row; 8] = semantic
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|ordered| ordered.try_into().ok())
        .ok_or_else(|| fail("missing row sections"))?;
    Ok(Playlist { slots, rows })
}

/// Resolve the mission header `Music` field to a playlist filename.
/// First significant character is the playlist letter; aliases `0`→`D`
/// and `1`→`N`; the character patches the template `A.MPL`.
pub fn playlist_name(music_field: &str) -> String {
    let mut chars = music_field.trim().chars();
    let letter = match chars.next().unwrap_or('A') {
        '0' => 'D',
        '1' => 'N',
        other => other.to_ascii_uppercase(),
    };
    format!("{letter}.MPL")
}

/// Row sequencer implementing the exact continuation/queue semantics of
/// the oracle's midiStream callback 004d92c0 and queue API 004d82f0.
///
/// The sequencer reports which (slot, channel mask) becomes active through
/// `active_slot`; a synthesizer binding consumes those changes. Events are
/// `end_of_track()` (natural slot end) and `cue()` (controller-63 cue
/// reached musically).
#[derive(Debug)]
pub struct Sequencer {
    pub playlist: Playlist,
    active_row: Option<usize>,
    continuation_index: u32,
    loop_index: i32,
    transition_mode: u32,
    queue: std::collections::VecDeque<usize>,
    /// Currently sounding (slot, channel-disable mask), if playing.
    pub active_slot: Option<(u32, u32)>,
    /// Monotonic activation generation. It changes for every slot start,
    /// restart, and stop so a synthesizer binding can distinguish a looping
    /// row replaying the same slot from music that merely continues unchanged.
    generation: u64,
}

impl Sequencer {
    pub fn new(playlist: Playlist) -> Self {
        Sequencer {
            playlist,
            active_row: None,
            continuation_index: 0,
            loop_index: -1,
            transition_mode: 0,
            queue: std::collections::VecDeque::new(),
            active_slot: None,
            generation: 0,
        }
    }

    pub fn playing(&self) -> bool {
        self.active_slot.is_some()
    }

    /// Activation generation consumed by synthesizer bindings.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn set_active_slot(&mut self, slot: Option<(u32, u32)>) {
        self.active_slot = slot;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn active_row(&self) -> Option<usize> {
        self.active_row
    }

    pub fn continuation_index(&self) -> u32 {
        self.continuation_index
    }

    /// Activate a row: continuation index zero, slot/mask pair 0, loop
    /// control recorded, transition mode reset to zero (004d8480 behavior).
    fn start_row(&mut self, row: usize) {
        self.active_row = Some(row);
        self.continuation_index = 0;
        let (loop_index, first) = {
            let row_data = &self.playlist.rows[row];
            (row_data.loop_index, row_data.entries.first().copied())
        };
        self.loop_index = loop_index;
        self.transition_mode = 0;
        self.set_active_slot(first);
    }

    /// Queue API 004d82f0. `flags` bit 31 set discards and replaces the
    /// pending queue; clear appends. Low 31 bits are the transition mode -
    /// the game uses 2 for adaptive changes, 0 for simple appends.
    pub fn queue_row(&mut self, row: usize, flags: u32) {
        if !self.playing() {
            // mus_play_now is an immediate activation, not an append: the
            // oracle tears down any stale queue state before starting the row.
            self.queue.clear();
            self.start_row(row);
            return;
        }
        if flags & MUSIC_QUEUE_REPLACE != 0 {
            self.queue.clear();
        }
        self.queue.push_back(row);
        self.transition_mode = flags & !MUSIC_QUEUE_REPLACE;
    }

    /// Mission startup: row 0 started, row 1 appended. Row 0 is a one-shot
    /// lead-in in practice because the queued flight row preempts the pad
    /// loop at row 0's first end-of-track.
    pub fn start_mission(&mut self) {
        self.start_row(ROW_PAD);
        self.queue_row(ROW_FLIGHT, 0);
    }

    /// continue_current_row(i): copy slot/mask pair i into the active slot
    /// and restart it.
    fn continue_current_row(&mut self, index: u32) {
        let slot_mask = self.active_row.and_then(|row| {
            self.playlist.rows[row].entries.get(index as usize).copied()
        });
        if let Some(slot_mask) = slot_mask {
            self.set_active_slot(Some(slot_mask));
        } else {
            self.stop();
        }
    }

    fn pop_next_queued_row(&mut self) {
        if let Some(row) = self.queue.pop_front() {
            self.start_row(row);
        } else {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.set_active_slot(None);
        self.active_row = None;
        self.queue.clear();
    }

    /// Natural end-of-track selection, exactly the callback's order:
    /// transition modes 1/2 pop the queue immediately; otherwise natural
    /// continuation, then (mode 0 only) the queue, then the row loop,
    /// then stop.
    pub fn end_of_track(&mut self) {
        if self.active_row.is_none() {
            return;
        }
        if self.transition_mode == 1 || self.transition_mode == 2 {
            self.pop_next_queued_row();
            return;
        }
        self.continuation_index += 1;
        let entry_count = self
            .active_row
            .map(|row| self.playlist.rows[row].entry_count)
            .unwrap_or(0);
        if self.continuation_index < entry_count {
            self.continue_current_row(self.continuation_index);
        } else if self.transition_mode == 0 && !self.queue.is_empty() {
            self.pop_next_queued_row();
        } else if self.loop_index != -1 {
            self.continue_current_row(self.loop_index as u32);
        } else {
            self.stop();
        }
    }

    /// The low-level stream callback tests this condition when it recognizes
    /// a cue-bearing buffer frontier, before that cue becomes audible. When
    /// true, the stream enters end-of-row drain and the cue is committed as a
    /// transition even though the row changes only once the cue is reached
    /// musically.
    pub fn cue_transition_available(&self) -> bool {
        self.transition_mode == 2 && !self.queue.is_empty()
    }

    /// Controller-63 cue reached musically. In transition mode 2 with a
    /// nonempty queue this is the adaptive fast-transition path: the cue
    /// is a musical bar/phrase boundary where the queued row takes over.
    pub fn cue(&mut self) {
        if self.cue_transition_available() {
            self.end_of_track();
        }
    }
}

/// Oracle combat-timer reload value: 0x1a4 ticks, seven seconds at 60 Hz.
pub const COMBAT_TIMER_RELOAD: i32 = 420;
/// Oracle alert-timer reload value: 300 ticks, five seconds at 60 Hz.
pub const ALERT_TIMER_RELOAD: i32 = 300;
/// Special aircraft own low object slots 0-9 in the oracle object table.
pub const SPECIAL_AIRCRAFT_SLOTS: u32 = 10;

/// Owners of the oracle scan-written music timers.
///
/// The two write paths are deliberately separate: the weighted
/// threat-acquisition helper writes the combat timer before its hold-fire
/// branch when the selected target occupies a low special-aircraft slot,
/// while the scan visibility/awareness path writes the alert timer when the
/// selected object carries high-priority flag 0x20. The caller invokes the
/// write methods at the oracle scan point and the decrement methods at the
/// oracle timer-update point; keeping those phases separate avoids encoding
/// an approximation about same-tick ordering into the primitive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MusicScanTimers {
    pub combat_timer: i32,
    pub alert_timer: i32,
}

impl MusicScanTimers {
    /// Weighted threat-acquisition selection event. Only unsigned object
    /// slots 0-9 reload DAT_00460d34.
    pub fn threat_acquisition_selected(&mut self, target_slot: u32) {
        if target_slot < SPECIAL_AIRCRAFT_SLOTS {
            self.combat_timer = COMBAT_TIMER_RELOAD;
        }
    }

    /// Scan visibility/awareness selection event. High-priority flag 0x20
    /// reloads DAT_00460d38.
    pub fn alert_scan_selected(&mut self, target_flags: u32) {
        if target_flags & HIGH_PRIORITY_FLAG != 0 {
            self.alert_timer = ALERT_TIMER_RELOAD;
        }
    }

    pub fn decrement_combat(&mut self) {
        if self.combat_timer > 0 {
            self.combat_timer -= 1;
        }
    }

    pub fn decrement_alert(&mut self) {
        if self.alert_timer > 0 {
            self.alert_timer -= 1;
        }
    }

    /// One timer-update phase when neither timer was reloaded by a scan in
    /// the host's selected ordering for this tick.
    pub fn tick(&mut self) {
        self.decrement_combat();
        self.decrement_alert();
    }
}

/// Inputs to the adaptive music state machine (0040e7d6).
#[derive(Debug, Clone, Copy, Default)]
pub struct MusicInput {
    pub player_hp: i64,
    pub initial_hp: i64,
    /// DAT_00460d34: set to 420 ticks (7 s at 60 Hz) when the weighted
    /// threat-acquisition path selects a low-slot special aircraft.
    pub combat_timer: i32,
    /// DAT_00460d38: set to 300 ticks when a scanned threat has flag 0x20.
    pub alert_timer: i32,
    pub mission_win: bool,
    pub mission_lose: bool,
    /// DAT_00462c19: player-caused kill since the last update.
    pub player_kill: bool,
}

/// Adaptive state numbers cached in DAT_0040e378. The state value is the
/// oracle's; rows differ from state numbers for the terminal states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicState {
    Startup = 0,
    Flight = 1,
    Combat = 2,
    Lose = 3,
    Win = 4,
    Dire = 5,
    Alert = 6,
}

impl MusicState {
    /// Row used by each state: lose state 3 uses row 6, win state 4 uses
    /// row 7, dire state 5 uses row 4, alert state 6 uses row 5.
    pub fn row(self) -> Option<usize> {
        match self {
            MusicState::Startup => None,
            MusicState::Flight => Some(ROW_FLIGHT),
            MusicState::Combat => Some(ROW_COMBAT),
            MusicState::Lose => Some(ROW_LOSE),
            MusicState::Win => Some(ROW_WIN),
            MusicState::Dire => Some(ROW_DIRE),
            MusicState::Alert => Some(ROW_SCARY),
        }
    }
}

/// Exact state selection of music_state_update 0040e7d6.
pub fn select_state(input: &MusicInput) -> MusicState {
    if input.mission_lose || input.player_hp <= 0 {
        MusicState::Lose
    } else if input.mission_win {
        MusicState::Win
    } else if input.player_hp > 0 {
        if input.combat_timer != 0 {
            // Low health = below two thirds of initial: (hp*3)>>1 < initial.
            if ((input.player_hp * 3) >> 1) < input.initial_hp {
                MusicState::Dire
            } else {
                MusicState::Combat
            }
        } else if input.alert_timer != 0 {
            MusicState::Alert
        } else {
            MusicState::Flight
        }
    } else {
        MusicState::Flight
    }
}

/// Adaptive driver: applies state changes to the sequencer with
/// queue_replace(row, transition=2), inserting the little-win row ahead of
/// flight/alert targets after player-caused kills.
pub struct AdaptiveMusic {
    /// Cached state - oracle DAT_0040e378. Startup means no adaptive row
    /// has been queued yet; the first update leaves the object-init
    /// row 0 → row 1 startup sequence undisturbed when the target is
    /// flight, because the startup rows already satisfy it.
    pub state: MusicState,
    started: bool,
}

impl Default for AdaptiveMusic {
    fn default() -> Self {
        Self::new()
    }
}

impl AdaptiveMusic {
    pub fn new() -> Self {
        AdaptiveMusic { state: MusicState::Startup, started: false }
    }

    /// One sim tick of the adaptive controller. Returns true when this tick
    /// consumed the player-kill latch - the oracle's DAT_00462c19 is a latch
    /// persisting until a qualifying flight/alert transition uses it for the
    /// little-win insertion, so the input owner must clear it exactly when
    /// the insertion runs, not when the kill happens and not when entering
    /// combat/dire.
    pub fn update(&mut self, sequencer: &mut Sequencer, input: &MusicInput) -> bool {
        if !self.started {
            // Mission object initialization normally started rows 0/1 before
            // this controller's first scan. Headless uses may construct the
            // adaptive machine without that host step, so only install the
            // startup sequence when nothing is playing yet.
            if !sequencer.playing() {
                sequencer.start_mission();
            }
            self.started = true;
            self.state = MusicState::Flight;
            // Object init starts row 0 and queues row 1; a flight target
            // needs no adaptive action on the first tick.
            let target = select_state(input);
            if target == MusicState::Flight {
                return false;
            }
        }
        let target = select_state(input);
        if target == self.state {
            return false;
        }
        let kill = input.player_kill;
        let target_row = match target.row() {
            Some(row) => row,
            None => return false,
        };
        // Player-caused kill: when the next target is normal flight or
        // alert, row 3 queues first, then the target row - not inserted
        // when entering combat/dire.
        if kill && matches!(target, MusicState::Flight | MusicState::Alert) {
            sequencer.queue_row(ROW_LITTLE_WIN, MUSIC_QUEUE_REPLACE | ADAPTIVE_TRANSITION_MODE);
            // Oracle 0040e7d6 queues the target row with mode 0 here, not 2:
            // the transition mode is one global overwritten per call, so the
            // mode-0 call cancels cue-based early takeover - the little-win
            // insert starts at the next end-of-track opportunity, matching
            // the oracle's deliberately later success transition.
            sequencer.queue_row(target_row, 0);
            self.state = target;
            return true;
        }
        sequencer.queue_row(target_row, MUSIC_QUEUE_REPLACE | ADAPTIVE_TRANSITION_MODE);
        self.state = target;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENERIC_MPL: &str = ";midi play list
GAPAD.MID,1
GAFLIGHT.MID,2
GACOMBAT.MID,3
GADIRE.MID,4
GALWIN.MID,5
GASCARY.MID,6
GLOSE.MID,7
GWIN.MID,8
<
;pad
1,0
1,0
<
;flight
1,0
2,0
<
;combat
1,0
3,0
<
;dire
1,0
4,0
<
;little win
1,0
5,0
<
;scary
1,0
6,0
<
;lose
1,0
7,0
<
;win
1,0
8,0
<
";

    fn generic() -> Playlist {
        parse_mpl(GENERIC_MPL).expect("generic MPL parses")
    }

    #[test]
    fn mpl_parses_rows_in_semantic_order() {
        let playlist = generic();
        assert_eq!(playlist.slots.len(), 8);
        assert_eq!(playlist.slots[0], (1, "GAPAD.MID".to_string()));
        // Parse section 3 is dire (semantic row 4), parse section 4 is
        // little-win (semantic row 3): slot 5 must land on row 3 and
        // slot 4 on row 4.
        assert_eq!(playlist.rows[ROW_LITTLE_WIN].entries, vec![(5, 0)]);
        assert_eq!(playlist.rows[ROW_DIRE].entries, vec![(4, 0)]);
        assert_eq!(playlist.rows[ROW_FLIGHT].entries, vec![(2, 0)]);
        for row in &playlist.rows {
            assert_eq!(row.entry_count, 1);
            assert_eq!(row.loop_index, 0);
        }
    }

    #[test]
    fn playlist_name_aliases() {
        assert_eq!(playlist_name("A"), "A.MPL");
        assert_eq!(playlist_name("0"), "D.MPL");
        assert_eq!(playlist_name("1"), "N.MPL");
        assert_eq!(playlist_name("w"), "W.MPL");
    }

    #[test]
    fn startup_pad_is_preempted_by_flight() {
        // Row 0 control is (1,0) so it would loop forever alone; the
        // queued flight row wins because the mode-0 queue test precedes
        // the loop test.
        let mut sequencer = Sequencer::new(generic());
        sequencer.start_mission();
        assert_eq!(sequencer.active_slot, Some((1, 0)));
        assert_eq!(sequencer.active_row(), Some(ROW_PAD));
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_FLIGHT));
        assert_eq!(sequencer.active_slot, Some((2, 0)));
        // Flight loops indefinitely on its own entry.
        for _ in 0..8 {
            sequencer.end_of_track();
            assert_eq!(sequencer.active_slot, Some((2, 0)));
            assert_eq!(sequencer.active_row(), Some(ROW_FLIGHT));
        }
    }

    #[test]
    fn generation_marks_same_slot_restarts() {
        let mut sequencer = Sequencer::new(generic());
        assert_eq!(sequencer.generation(), 0);
        sequencer.queue_row(ROW_FLIGHT, 0);
        assert_eq!(sequencer.active_slot, Some((2, 0)));
        let first = sequencer.generation();
        assert_ne!(first, 0);
        sequencer.end_of_track();
        assert_eq!(sequencer.active_slot, Some((2, 0)), "flight loops the same MIDI slot");
        let second = sequencer.generation();
        assert_ne!(second, first, "same-slot loop restart is observable");
        sequencer.end_of_track();
        assert_ne!(sequencer.generation(), second, "every repeat gets a new generation");
    }

    #[test]
    fn loop_index_examples() {
        // (1,-1) plays entry 0 once and stops.
        let mut playlist = generic();
        playlist.rows[ROW_FLIGHT].loop_index = -1;
        let mut sequencer = Sequencer::new(playlist);
        sequencer.queue_row(ROW_FLIGHT, 0);
        assert!(sequencer.playing());
        sequencer.end_of_track();
        assert!(!sequencer.playing(), "(1,-1) stops after one play");

        // (2,1) plays entry 0 once then loops entry 1.
        let mut playlist = generic();
        playlist.rows[ROW_COMBAT].entry_count = 2;
        playlist.rows[ROW_COMBAT].loop_index = 1;
        playlist.rows[ROW_COMBAT].entries.push((9, 0));
        let mut sequencer = Sequencer::new(playlist);
        sequencer.queue_row(ROW_COMBAT, 0);
        assert_eq!(sequencer.active_slot, Some((3, 0)));
        sequencer.end_of_track();
        assert_eq!(sequencer.active_slot, Some((9, 0)), "continuation advances to entry 1");
        for _ in 0..4 {
            sequencer.end_of_track();
            assert_eq!(sequencer.active_slot, Some((9, 0)), "entry 1 loops");
        }
    }

    #[test]
    fn mode0_queue_test_precedes_loop() {
        let mut sequencer = Sequencer::new(generic());
        sequencer.queue_row(ROW_FLIGHT, 0);
        sequencer.queue_row(ROW_COMBAT, 0); // simple append, mode 0
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_COMBAT), "queued row preempts flight loop");
    }

    #[test]
    fn mode2_cue_takeover_is_early() {
        let mut sequencer = Sequencer::new(generic());
        sequencer.start_mission();
        // Adaptive change to combat: replace queue, transition mode 2.
        sequencer.queue_row(ROW_COMBAT, 0x8000_0002);
        // Before any cue or end-of-track the pad/flight music continues.
        assert_eq!(sequencer.active_row(), Some(ROW_PAD));
        // A controller-63 cue is a phrase boundary: the queued row takes
        // over immediately, bypassing natural continuation.
        sequencer.cue();
        assert_eq!(sequencer.active_row(), Some(ROW_COMBAT));
        assert_eq!(sequencer.active_slot, Some((3, 0)));
    }

    #[test]
    fn mode2_end_of_track_pops_queue() {
        let mut sequencer = Sequencer::new(generic());
        sequencer.queue_row(ROW_FLIGHT, 0);
        sequencer.queue_row(ROW_DIRE, 0x8000_0002);
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_DIRE));
    }

    #[test]
    fn queue_replace_discards_pending() {
        let mut sequencer = Sequencer::new(generic());
        sequencer.queue_row(ROW_FLIGHT, 0);
        sequencer.queue_row(ROW_COMBAT, 0);
        sequencer.queue_row(ROW_DIRE, 0x8000_0002); // replaces queue
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_DIRE), "replace dropped combat");
    }

    #[test]
    fn scan_timer_writes_use_low_slot_and_priority_gates() {
        let mut timers = MusicScanTimers::default();
        timers.threat_acquisition_selected(10);
        assert_eq!(timers.combat_timer, 0, "slot 10 is outside the special-aircraft range");
        timers.threat_acquisition_selected(9);
        assert_eq!(timers.combat_timer, COMBAT_TIMER_RELOAD);

        timers.alert_scan_selected(0x40);
        assert_eq!(timers.alert_timer, 0, "team bits alone do not write the alert timer");
        timers.alert_scan_selected(0x20);
        assert_eq!(timers.alert_timer, ALERT_TIMER_RELOAD);
    }

    #[test]
    fn scan_timer_decrement_phase_saturates_at_zero() {
        let mut timers = MusicScanTimers { combat_timer: 2, alert_timer: 1 };
        timers.tick();
        assert_eq!(timers, MusicScanTimers { combat_timer: 1, alert_timer: 0 });
        timers.tick();
        assert_eq!(timers, MusicScanTimers { combat_timer: 0, alert_timer: 0 });
        timers.tick();
        assert_eq!(timers, MusicScanTimers { combat_timer: 0, alert_timer: 0 });
    }

    #[test]
    fn select_state_truth_table() {
        let base_input = MusicInput { player_hp: 500, initial_hp: 500, ..Default::default() };
        assert_eq!(select_state(&base_input), MusicState::Flight);
        assert_eq!(
            select_state(&MusicInput { combat_timer: 420, ..base_input }),
            MusicState::Combat
        );
        // Two-thirds threshold: (hp*3)>>1 < initial - hp 333: 999>>1=499 < 500 dire.
        assert_eq!(
            select_state(&MusicInput { combat_timer: 1, player_hp: 333, ..base_input }),
            MusicState::Dire
        );
        // hp 334: 1002>>1=501 not < 500 - combat.
        assert_eq!(
            select_state(&MusicInput { combat_timer: 1, player_hp: 334, ..base_input }),
            MusicState::Combat
        );
        assert_eq!(
            select_state(&MusicInput { alert_timer: 300, ..base_input }),
            MusicState::Alert
        );
        // combat dominates alert
        assert_eq!(
            select_state(&MusicInput { combat_timer: 5, alert_timer: 300, ..base_input }),
            MusicState::Combat
        );
        assert_eq!(
            select_state(&MusicInput { mission_win: true, ..base_input }),
            MusicState::Win
        );
        assert_eq!(
            select_state(&MusicInput { mission_lose: true, mission_win: true, ..base_input }),
            MusicState::Lose,
            "lose/hp0 dominates win"
        );
        assert_eq!(
            select_state(&MusicInput { player_hp: 0, ..base_input }),
            MusicState::Lose
        );
    }

    #[test]
    fn adaptive_insert_little_win_after_kill() {
        let mut sequencer = Sequencer::new(generic());
        let mut adaptive = AdaptiveMusic::new();
        let base_input = MusicInput { player_hp: 500, initial_hp: 500, ..Default::default() };
        adaptive.update(&mut sequencer, &base_input);
        assert_eq!(sequencer.active_row(), Some(ROW_PAD));
        // Enter combat: no little-win insertion even with a kill.
        adaptive.update(&mut sequencer, &MusicInput { combat_timer: 420, player_kill: true, ..base_input });
        assert_eq!(adaptive.state, MusicState::Combat);
        sequencer.cue();
        assert_eq!(sequencer.active_row(), Some(ROW_COMBAT));
        // Combat ends with a player kill: little-win queues ahead of flight.
        adaptive.update(&mut sequencer, &MusicInput { player_kill: true, ..base_input });
        assert_eq!(adaptive.state, MusicState::Flight);
        // Oracle 0040e7d6 queues the target row with mode 0 after the
        // little-win insert; the single global transition mode is therefore
        // zero and a controller-63 cue does NOT trigger early takeover.
        sequencer.cue();
        assert_eq!(sequencer.active_row(), Some(ROW_COMBAT), "cue must not preempt with mode 0");
        // The little-win insert starts at the next end-of-track opportunity.
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_LITTLE_WIN), "little-win plays first");
        assert_eq!(sequencer.active_slot, Some((5, 0)));
        // Little-win ends naturally; the flight row is behind it in the
        // queue. Mode was reset to zero on row activation, so continuation
        // runs: row 3 is (1,0) - the queue test precedes the loop test.
        sequencer.end_of_track();
        assert_eq!(sequencer.active_row(), Some(ROW_FLIGHT));
    }

    #[test]
    fn adaptive_no_insert_entering_combat() {
        let mut sequencer = Sequencer::new(generic());
        let mut adaptive = AdaptiveMusic::new();
        let base_input = MusicInput { player_hp: 500, initial_hp: 500, ..Default::default() };
        adaptive.update(&mut sequencer, &base_input);
        adaptive.update(&mut sequencer, &MusicInput { combat_timer: 100, player_kill: true, ..base_input });
        sequencer.cue();
        assert_eq!(sequencer.active_row(), Some(ROW_COMBAT), "no little-win entering combat");
    }

    #[test]
    fn update_reports_kill_consumption_only_on_flight_alert_insert() {
        // The player-kill latch (oracle DAT_00462c19) persists until a
        // qualifying flight/alert transition consumes it. `update` reports
        // consumption so the input owner clears the latch exactly then.
        let mut sequencer = Sequencer::new(generic());
        let mut adaptive = AdaptiveMusic::new();
        let base_input = MusicInput { player_hp: 500, initial_hp: 500, ..Default::default() };
        assert!(!adaptive.update(&mut sequencer, &base_input), "startup consumes nothing");
        // Entering combat with a pending kill: not consumed.
        assert!(
            !adaptive.update(&mut sequencer, &MusicInput { combat_timer: 420, player_kill: true, ..base_input }),
            "entering combat must not consume the kill latch"
        );
        // Unchanged state with a pending kill: not consumed.
        assert!(
            !adaptive.update(&mut sequencer, &MusicInput { combat_timer: 420, player_kill: true, ..base_input }),
            "steady combat state consumes nothing"
        );
        // Combat ends with the kill still latched: the flight transition
        // inserts the little-win row and consumes the latch.
        assert!(
            adaptive.update(&mut sequencer, &MusicInput { player_kill: true, ..base_input }),
            "flight transition after a kill consumes the latch"
        );
        // Once consumed, a later identical transition reports false.
        let mut sequencer2 = Sequencer::new(generic());
        let mut adaptive2 = AdaptiveMusic::new();
        adaptive2.update(&mut sequencer2, &base_input);
        adaptive2.update(&mut sequencer2, &MusicInput { combat_timer: 100, ..base_input });
        assert!(
            !adaptive2.update(&mut sequencer2, &MusicInput { player_kill: false, ..base_input }),
            "no kill latched - nothing to consume"
        );
    }

    #[test]
    fn alert_transition_with_kill_consumes_latch() {
        let mut sequencer = Sequencer::new(generic());
        let mut adaptive = AdaptiveMusic::new();
        let base_input = MusicInput { player_hp: 500, initial_hp: 500, ..Default::default() };
        adaptive.update(&mut sequencer, &base_input);
        adaptive.update(&mut sequencer, &MusicInput { combat_timer: 100, ..base_input });
        // Combat ends into alert with a pending kill: little-win queues
        // ahead of the scary row and the latch is consumed.
        assert!(
            adaptive.update(&mut sequencer, &MusicInput { alert_timer: 300, player_kill: true, ..base_input }),
            "alert transition after a kill consumes the latch"
        );
        assert_eq!(adaptive.state, MusicState::Alert);
    }

    #[test]
    fn real_a_mpl_matches_transcription() {
        let path = std::path::Path::new("../../game/install/Cgold.pff");
        if !path.exists() {
            return;
        }
        let file = std::fs::File::open(path).unwrap();
        let mut pff = cg_asset::pff::Pff::open(file).unwrap();
        let raw = pff.extract("A.MPL").unwrap().expect("A.MPL in archive");
        let text = String::from_utf8_lossy(&raw);
        let playlist = parse_mpl(&text).expect("A.MPL parses");
        // Byte-verified transcription: slots 1..8 pad/flight/combat/dire/
        // lwin/scary/lose/win and every row (1,0) single-entry.
        let want = [
            (ROW_PAD, 1), (ROW_FLIGHT, 2), (ROW_COMBAT, 3), (ROW_LITTLE_WIN, 5),
            (ROW_DIRE, 4), (ROW_SCARY, 6), (ROW_LOSE, 7), (ROW_WIN, 8),
        ];
        for (row, slot) in want {
            assert_eq!(playlist.rows[row].entries, vec![(slot, 0)], "row {row}");
            assert_eq!(playlist.rows[row].loop_index, 0);
            assert_eq!(playlist.rows[row].entry_count, 1);
        }
    }
}
