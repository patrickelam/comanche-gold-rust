//! Fixed-width menu text-line editing.
//!
//! Oracle provenance: `menu_text_input_edit` 004c0fa6 and the roster wrapper
//! `pilot_name_edit_commit` 004c122c. The oracle editor operates directly on
//! fixed-width byte fields whose inactive fill byte is 0x1e. It is byte
//! oriented, not UTF-8 oriented: pilot names, modem phonebook entries, and
//! chat macros are all raw byte arrays.
//!
//! Important oracle behavior reproduced here:
//!
//! - entering the editor snapshots the original field, then blanks the active
//!   editing buffer with 0x1e;
//! - printable input overwrites the byte at the cursor and advances, clamped
//!   at the final cell;
//! - the separate insert operation inserts one blank space when the final
//!   cell is inactive, shifting the tail right by one byte;
//! - delete shifts the tail left and backfills 0x1e; backspace first moves
//!   one cell left;
//! - rightward cursor motion cannot enter inactive fill;
//! - Escape restores the original bytes and cancels; Enter accepts the edited
//!   bytes;
//! - `|`, `<`, `>`, and `~` are FONTMGR text-DSL controls and are rejected;
//!   a space in cell zero is also rejected;
//! - accepting a pilot-roster edit commits the bytes and then resets that
//!   pilot's career record.

use crate::savegame::{CareerImage, PILOT_NAME_LEN, STRING_FILL};

/// Semantic inputs understood by the oracle line editor. Host keyboard code
/// maps physical keys onto these operations; this component intentionally has
/// no windowing or key-scanning dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEditorInput {
    /// One input byte. Printable ASCII is the normal case, but the editor is
    /// byte oriented and does not enforce Unicode or UTF-8 validity.
    Character(u8),
    Home,
    End,
    Left,
    Right,
    /// Oracle insert operation: insert one blank space at the cursor when at
    /// least the final cell is still inactive. Typed characters themselves
    /// use overwrite-at-cursor semantics.
    InsertBlank,
    Delete,
    Backspace,
    Escape,
    Enter,
}

/// State of the modal editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEditorState {
    Editing,
    Accepted,
    Cancelled,
}

/// Result returned for one input event.
pub type LineEditorResult = LineEditorState;

/// Fixed-width byte-array line editor matching `menu_text_input_edit`.
///
/// `WIDTH` is the oracle field width: 12 for pilot names, 20 for modem
/// phonebook entries, and 28 for chat macros. The editor owns a working copy;
/// hosts render `bytes()` while editing and commit those bytes only when the
/// state becomes `Accepted`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEditor<const WIDTH: usize> {
    original: [u8; WIDTH],
    bytes: [u8; WIDTH],
    cursor: usize,
    state: LineEditorState,
}

impl<const WIDTH: usize> LineEditor<WIDTH> {
    /// Begin editing a fixed-width field. The oracle snapshots `initial` for
    /// cancel restoration but starts the active editing buffer blank.
    pub fn new(initial: &[u8; WIDTH]) -> Self {
        assert!(WIDTH > 0, "oracle line-edit fields have nonzero width");
        Self {
            original: *initial,
            bytes: [STRING_FILL; WIDTH],
            cursor: 0,
            state: LineEditorState::Editing,
        }
    }

    /// Current live editing bytes. Presentation code should render this fixed
    /// width verbatim, using 0x1e as the inactive/blank cell byte.
    pub fn bytes(&self) -> &[u8; WIDTH] {
        &self.bytes
    }

    /// Bytes captured when the editor was entered. These are restored into
    /// `bytes()` on cancel.
    pub fn original_bytes(&self) -> &[u8; WIDTH] {
        &self.original
    }

    /// Cursor cell in the fixed-width field. Because character input is
    /// overwrite-at-cursor, a full field clamps the cursor at `WIDTH - 1`.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn state(&self) -> LineEditorState {
        self.state
    }

    pub fn is_editing(&self) -> bool {
        self.state == LineEditorState::Editing
    }

    /// Length before trailing 0x1e fill. Interior bytes are significant even
    /// when they are NUL or spaces; this is only a trailing-fill measurement.
    pub fn len_before_trailing_fill(&self) -> usize {
        let mut end = WIDTH;
        while end != 0 && self.bytes[end - 1] == STRING_FILL {
            end -= 1;
        }
        end
    }

    pub fn is_empty(&self) -> bool {
        self.len_before_trailing_fill() == 0
    }

    /// Feed one semantic input. Terminal states are sticky: once Enter or
    /// Escape ends the oracle modal, later input has no effect.
    pub fn handle_input(&mut self, input: LineEditorInput) -> LineEditorResult {
        if self.state != LineEditorState::Editing {
            return self.state;
        }
        match input {
            LineEditorInput::Character(byte) => self.write_character(byte),
            LineEditorInput::Home => self.cursor = 0,
            LineEditorInput::End => self.move_end(),
            LineEditorInput::Left => {
                if self.cursor != 0 {
                    self.cursor -= 1;
                }
            }
            LineEditorInput::Right => {
                if self.cursor != WIDTH - 1 && self.bytes[self.cursor] != STRING_FILL {
                    self.cursor += 1;
                }
            }
            LineEditorInput::InsertBlank => self.insert_blank(),
            LineEditorInput::Delete => self.delete_at_cursor(),
            LineEditorInput::Backspace => {
                if self.cursor != 0 {
                    self.cursor -= 1;
                    self.delete_at_cursor();
                }
            }
            LineEditorInput::Escape => {
                self.bytes = self.original;
                self.state = LineEditorState::Cancelled;
            }
            LineEditorInput::Enter => {
                self.state = LineEditorState::Accepted;
            }
        }
        self.state
    }

    /// Oracle printable-character path. Input byte zero, FONTMGR control
    /// bytes `|`, `<`, `>`, `~`, and a leading space are ignored. Accepted
    /// bytes overwrite the current cell rather than inserting a cell.
    fn write_character(&mut self, byte: u8) {
        if byte == 0
            || matches!(byte, b'|' | b'<' | b'>' | b'~')
            || (byte == b' ' && self.cursor == 0)
        {
            return;
        }
        let at_final_cell = self.cursor == WIDTH - 1;
        self.bytes[self.cursor] = byte;
        if !at_final_cell {
            self.cursor += 1;
        }
    }

    /// End-key oracle scan: move to the first trailing inactive cell, except
    /// that a completely full field leaves the cursor on its final cell.
    fn move_end(&mut self) {
        let mut end = WIDTH - 1;
        while end != 0 && self.bytes[end - 1] == STRING_FILL {
            end -= 1;
        }
        self.cursor = end;
    }

    /// Oracle insert operation. The operation is width clamped by the final
    /// cell: if that cell is already significant, no byte may be shifted out
    /// of the field and the insert is ignored.
    fn insert_blank(&mut self) {
        if self.bytes[WIDTH - 1] != STRING_FILL {
            return;
        }
        let mut position = WIDTH - 1;
        while position > self.cursor {
            self.bytes[position] = self.bytes[position - 1];
            position -= 1;
        }
        self.bytes[self.cursor] = b' ';
    }

    /// Delete the byte at the cursor, shifting every following byte left and
    /// filling the final cell with 0x1e.
    fn delete_at_cursor(&mut self) {
        let mut position = self.cursor;
        while position != WIDTH - 1 {
            self.bytes[position] = self.bytes[position + 1];
            position += 1;
        }
        self.bytes[WIDTH - 1] = STRING_FILL;
    }
}

/// Modem phonebook fixed text width in the career image.
pub const PHONEBOOK_TEXT_WIDTH: usize = 20;
/// Chat-macro fixed text width in the career image.
pub const CHAT_MACRO_TEXT_WIDTH: usize = 28;

/// Roster editor width alias matching the ten 12-byte pilot-name fields.
pub type PilotNameLineEditor = LineEditor<PILOT_NAME_LEN>;
/// Modem phonebook editor width alias.
pub type PhonebookLineEditor = LineEditor<PHONEBOOK_TEXT_WIDTH>;
/// Chat-macro editor width alias.
pub type ChatMacroLineEditor = LineEditor<CHAT_MACRO_TEXT_WIDTH>;

/// Commit an accepted roster edit using `pilot_name_edit_commit` semantics:
/// the edited fixed-width bytes become the pilot name and the pilot record is
/// reset. Returns `true` only when the editor reached `Accepted`; editing and
/// cancelled states leave the career image untouched.
pub fn commit_pilot_line_editor(
    career: &mut CareerImage,
    slot: usize,
    editor: &PilotNameLineEditor,
) -> bool {
    if editor.state() != LineEditorState::Accepted {
        return false;
    }
    career.commit_pilot_name(slot, editor.bytes());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savegame::{reset_grid, GRID_BEATEN, PILOT_SLOTS};

    fn input<const WIDTH: usize>(editor: &mut LineEditor<WIDTH>, byte: u8) {
        assert_eq!(
            editor.handle_input(LineEditorInput::Character(byte)),
            LineEditorState::Editing
        );
    }

    fn ascii<const WIDTH: usize>(editor: &mut LineEditor<WIDTH>, text: &[u8]) {
        for &byte in text {
            input(editor, byte);
        }
    }

    #[test]
    fn entry_blanks_working_buffer_but_snapshots_original() {
        let mut original = [STRING_FILL; 12];
        original[..7].copy_from_slice(b"Stinger");
        let editor = PilotNameLineEditor::new(&original);
        assert_eq!(editor.original_bytes(), &original);
        assert_eq!(editor.bytes(), &[STRING_FILL; 12]);
        assert_eq!(editor.cursor(), 0);
        assert!(editor.is_editing());
    }

    #[test]
    fn character_input_overwrites_and_clamps_at_final_cell() {
        let mut editor = LineEditor::<4>::new(&[STRING_FILL; 4]);
        ascii(&mut editor, b"abcde");
        assert_eq!(editor.bytes(), b"abce");
        assert_eq!(editor.cursor(), 3);
    }

    #[test]
    fn fontmgr_control_bytes_nul_and_leading_space_are_rejected() {
        let mut editor = LineEditor::<8>::new(&[STRING_FILL; 8]);
        for byte in [0, b'|', b'<', b'>', b'~', b' '] {
            input(&mut editor, byte);
        }
        assert!(editor.is_empty());
        assert_eq!(editor.cursor(), 0);
        ascii(&mut editor, b"A B");
        assert_eq!(&editor.bytes()[..3], b"A B");
    }

    #[test]
    fn cursor_motion_is_bounded_by_text_and_trailing_fill() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abc");
        assert_eq!(editor.cursor(), 3);
        assert_eq!(
            editor.handle_input(LineEditorInput::Right),
            LineEditorState::Editing
        );
        assert_eq!(editor.cursor(), 3, "right cannot enter fill");
        editor.handle_input(LineEditorInput::Left);
        assert_eq!(editor.cursor(), 2);
        editor.handle_input(LineEditorInput::Right);
        assert_eq!(editor.cursor(), 3);
        editor.handle_input(LineEditorInput::Home);
        assert_eq!(editor.cursor(), 0);
        editor.handle_input(LineEditorInput::End);
        assert_eq!(editor.cursor(), 3);
    }

    #[test]
    fn end_on_full_field_leaves_cursor_on_final_cell() {
        let mut editor = LineEditor::<4>::new(&[STRING_FILL; 4]);
        ascii(&mut editor, b"abcd");
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::End);
        assert_eq!(editor.cursor(), 3);
    }

    #[test]
    fn overwrite_in_middle_does_not_shift_tail() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abcd");
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::Right);
        input(&mut editor, b'Z');
        assert_eq!(&editor.bytes()[..4], b"aZcd");
        assert_eq!(editor.cursor(), 2);
    }

    #[test]
    fn insert_blank_shifts_tail_without_moving_cursor() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abcd");
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::Right);
        editor.handle_input(LineEditorInput::InsertBlank);
        assert_eq!(&editor.bytes()[..5], b"a bcd");
        assert_eq!(editor.cursor(), 1);
        input(&mut editor, b'Z');
        assert_eq!(&editor.bytes()[..5], b"aZbcd");
    }

    #[test]
    fn insert_blank_at_zero_uses_oracle_leading_space_exception() {
        let mut editor = LineEditor::<4>::new(&[STRING_FILL; 4]);
        editor.handle_input(LineEditorInput::InsertBlank);
        assert_eq!(editor.bytes()[0], b' ');
        assert_eq!(editor.cursor(), 0);
        editor.handle_input(LineEditorInput::Right);
        assert_eq!(editor.cursor(), 1);
    }

    #[test]
    fn insert_blank_is_ignored_when_field_is_full() {
        let mut editor = LineEditor::<4>::new(&[STRING_FILL; 4]);
        ascii(&mut editor, b"abcd");
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::InsertBlank);
        assert_eq!(editor.bytes(), b"abcd");
        assert_eq!(editor.cursor(), 0);
    }

    #[test]
    fn delete_shifts_tail_left_and_backfills() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abcd");
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::Right);
        editor.handle_input(LineEditorInput::Delete);
        assert_eq!(&editor.bytes()[..3], b"acd");
        assert_eq!(editor.bytes()[5], STRING_FILL);
        assert_eq!(editor.cursor(), 1);
    }

    #[test]
    fn backspace_decrements_then_deletes_but_stops_at_zero() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abc");
        editor.handle_input(LineEditorInput::Backspace);
        assert_eq!(&editor.bytes()[..2], b"ab");
        assert_eq!(editor.cursor(), 2);
        editor.handle_input(LineEditorInput::Home);
        editor.handle_input(LineEditorInput::Backspace);
        assert_eq!(&editor.bytes()[..2], b"ab");
        assert_eq!(editor.cursor(), 0);
    }

    #[test]
    fn escape_restores_original_and_cancels() {
        let mut original = [STRING_FILL; 12];
        original[..5].copy_from_slice(b"Viper");
        let mut editor = PilotNameLineEditor::new(&original);
        ascii(&mut editor, b"Replacement");
        assert_eq!(
            editor.handle_input(LineEditorInput::Escape),
            LineEditorState::Cancelled
        );
        assert_eq!(editor.bytes(), &original);
        assert_eq!(
            editor.handle_input(LineEditorInput::Character(b'X')),
            LineEditorState::Cancelled
        );
        assert_eq!(editor.bytes(), &original, "cancelled state is terminal");
    }

    #[test]
    fn enter_accepts_edited_bytes_and_is_terminal() {
        let mut editor = LineEditor::<6>::new(&[STRING_FILL; 6]);
        ascii(&mut editor, b"abc");
        assert_eq!(
            editor.handle_input(LineEditorInput::Enter),
            LineEditorState::Accepted
        );
        let expected = *editor.bytes();
        assert_eq!(
            editor.handle_input(LineEditorInput::Character(b'X')),
            LineEditorState::Accepted
        );
        assert_eq!(editor.bytes(), &expected, "accepted state is terminal");
    }

    #[test]
    fn roster_commit_writes_name_and_resets_pilot_record() {
        let mut career = CareerImage::new();
        let slot = 2;
        career.career_score[slot] = 9000;
        career.career_flight_ticks[slot] = 12345;
        career.career_kills[slot] = 30;
        career.grids[slot][0] = GRID_BEATEN;

        let mut editor = PilotNameLineEditor::new(&career.pilot_names[slot]);
        ascii(&mut editor, b"NewPilot");
        editor.handle_input(LineEditorInput::Enter);
        assert!(commit_pilot_line_editor(&mut career, slot, &editor));

        let mut expected_name = [STRING_FILL; PILOT_NAME_LEN];
        expected_name[..8].copy_from_slice(b"NewPilot");
        assert_eq!(career.pilot_names[slot], expected_name);
        assert_eq!(career.career_score[slot], 0);
        assert_eq!(career.career_flight_ticks[slot], 0);
        assert_eq!(career.career_kills[slot], 0);
        assert_eq!(career.grids[slot], reset_grid());
    }

    #[test]
    fn roster_commit_helper_ignores_cancelled_or_unfinished_edits() {
        for terminal_input in [None, Some(LineEditorInput::Escape)] {
            let mut career = CareerImage::new();
            let slot = PILOT_SLOTS - 1;
            career.set_pilot_name(slot, b"OldName");
            career.career_score[slot] = 77;
            let before = career.clone();
            let mut editor = PilotNameLineEditor::new(&career.pilot_names[slot]);
            ascii(&mut editor, b"NewName");
            if let Some(input) = terminal_input {
                editor.handle_input(input);
            }
            assert!(!commit_pilot_line_editor(&mut career, slot, &editor));
            assert_eq!(career, before);
        }
    }
}
