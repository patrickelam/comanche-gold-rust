use super::*;

impl GameApp {
    /// Mirror the authoritative host control configuration into the oracle
    /// variable bytes. The mirror is not input authority: it exists so the
    /// C3.SAV image remains meaningful to the retail-script variable system
    /// while comanche.cfg owns the user-facing control options.
    pub(crate) fn mirror_oracle_control_vars(&mut self, tuning: &FlightTuning) {
        self.menu_vars.set(
            "I",
            match tuning.flight_model {
                FlightModel::Easy => 0,
                FlightModel::Advanced => 1,
            },
        );
        self.menu_vars.set("Q", tuning.assists.bits() as u8);
        self.save_files.prefs.bytes = self.menu_vars.bytes();
    }

    pub(crate) fn persist_host_controls(&mut self) {
        if let Err(error) =
            config_store::persist_control_configuration(&self.keybinds, &self.flight_tuning)
        {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            let tuning = self.flight_tuning;
            self.mirror_oracle_control_vars(&tuning);
            self.notice = None;
        }
    }

    /// Cycle the configured next-launch resolution one step and persist it -
    /// the body of the Options VIDEO section's resolution row.
    pub(crate) fn cycle_configured_resolution(&mut self, forward: bool) {
        self.configured_resolution = cycle_resolution_option(self.configured_resolution, forward);
        let (width, height) = self.configured_resolution;
        if let Err(error) = config_store::persist_resolution(width, height) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
        let class = retail_video_class(width);
        self.save_files.prefs.bytes[RETAIL_VIDEO_CLASS_INDEX] = class;
        self.menu_vars.set("Z", class);
        self.persist();
    }

    pub(crate) fn unmodified_modifier_free_key(&self, input_state: &InputState, key: Key) -> bool {
        !(input_state.down(Key::AltLeft)
            || input_state.down(Key::AltRight)
            || input_state.down(Key::ControlLeft)
            || input_state.down(Key::ControlRight)
            || input_state.down(Key::ShiftLeft)
            || input_state.down(Key::ShiftRight))
            && !input::is_modifier_key(key)
    }

    /// Total row count of the key-bindings table: every digital action in
    /// `KEYBIND_SPECS` followed by the analog axis assignments in
    /// `AXIS_ROW_SPECS`. Axis rows live outside the oracle action table
    /// because they bind positional device axes, not keys or buttons.
    pub(crate) fn keybind_row_count() -> usize {
        cg_core::config::KEYBIND_SPECS.len() + input::AXIS_ROW_SPECS.len()
    }

    /// The analog axis spec for a table row, or `None` for digital rows.
    pub(crate) fn axis_row_spec(row: usize) -> Option<&'static input::AxisRowSpec> {
        row.checked_sub(cg_core::config::KEYBIND_SPECS.len())
            .and_then(|index| input::AXIS_ROW_SPECS.get(index))
    }

    pub(crate) fn write_captured_binding(&mut self, action_index: usize, binding: Option<&str>) {
        if let Some(spec) = Self::axis_row_spec(action_index) {
            match binding {
                Some(token) => {
                    let Some(axis) = input::parse_pad_axis(token) else {
                        return;
                    };
                    let mut row_binding = (spec.get)(&self.gamepad_settings);
                    if row_binding.contains_axis(axis) {
                        self.notice = Some("ALREADY BOUND".to_string());
                        return;
                    }
                    row_binding.push_axis(axis);
                    (spec.set)(&mut self.gamepad_settings, row_binding);
                }
                None => {
                    (spec.set)(&mut self.gamepad_settings, input::PadAxisBinding::unbound());
                }
            }
            if let Err(error) = config_store::persist_gamepad_settings(&self.gamepad_settings) {
                self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
            } else {
                self.notice = None;
            }
            return;
        }
        let Some(spec) = cg_core::config::KEYBIND_SPECS.get(action_index) else {
            return;
        };
        match binding {
            Some(binding) => {
                // Capture appends: the unified table is one line per action
                // mixing every input type, so a freshly captured gamepad or
                // mouse input joins the existing keyboard alternatives
                // rather than replacing them. Delete clears the whole line
                // when a clean replacement is wanted.
                let mut keys: Vec<String> = self.keybinds.keys(spec.action).to_vec();
                if keys.iter().any(|existing| existing == binding) {
                    self.notice = Some("ALREADY BOUND".to_string());
                    return;
                }
                keys.push(binding.to_string());
                let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
                self.keybinds.set_keys(spec.action, &refs);
            }
            None => self.keybinds.set_keys(spec.action, &[]),
        }
        self.persist_host_controls();
    }

    pub(crate) fn reset_keybind_to_oracle(&mut self, action_index: usize) {
        if let Some(spec) = Self::axis_row_spec(action_index) {
            // The oracle has no gamepad at all: the compiled default for
            // every analog assignment is unbound.
            (spec.set)(&mut self.gamepad_settings, input::PadAxisBinding::unbound());
            if let Err(error) = config_store::persist_gamepad_settings(&self.gamepad_settings) {
                self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
            } else {
                self.notice = Some("ORACLE DEFAULT RESTORED".to_string());
            }
            return;
        }
        let Some(spec) = cg_core::config::KEYBIND_SPECS.get(action_index) else {
            return;
        };
        // Non-oracle actions carry an empty oracle list; splitting it must
        // not leave a phantom empty binding token behind.
        let keys: Vec<&str> = spec
            .oracle
            .split(',')
            .filter(|key| !key.is_empty())
            .collect();
        self.keybinds.set_keys(spec.action, &keys);
        self.persist_host_controls();
        if self.notice.is_none() {
            self.notice = Some("ORACLE DEFAULT RESTORED".to_string());
        }
    }

    /// Scan a capture frame for any non-keyboard input and return its
    /// canonical token: mouse buttons first, then logical gamepad buttons
    /// (the portable spelling, preferred when SDL translation produced
    /// one), then raw physical buttons, then the dominant axis deflection.
    /// The ordering matters because one physical press can raise several
    /// of these at once - a gamepad button sets its logical bit, its raw
    /// bit, and nothing else, while a stick deflection raises only axis
    /// digitals.
    fn capture_non_keyboard_token(
        input_state: &InputState,
        axis_baseline: &cg_shell::GamepadState,
    ) -> Option<String> {
        use cg_shell::gamepad_button as gpb;
        use cg_shell::mouse_button as mb;
        for bit in [mb::LEFT, mb::RIGHT, mb::MIDDLE, mb::BACK, mb::FORWARD] {
            if input_state.mouse_button_events & bit != 0 {
                if let Some(name) = input::canonical_mouse_button_name(bit) {
                    return Some(format!("mouse:{name}"));
                }
            }
        }
        let pad = &input_state.gamepad;
        if pad.connected {
            let logical_bits = [
                gpb::SOUTH,
                gpb::EAST,
                gpb::WEST,
                gpb::NORTH,
                gpb::LEFT_BUMPER,
                gpb::RIGHT_BUMPER,
                gpb::BACK,
                gpb::START,
                gpb::DPAD_UP,
                gpb::DPAD_DOWN,
                gpb::DPAD_LEFT,
                gpb::DPAD_RIGHT,
                gpb::LEFT_TRIGGER,
                gpb::RIGHT_TRIGGER,
            ];
            for bit in logical_bits {
                if pad.button_events & bit != 0 {
                    if let Some(name) = input::canonical_pad_button_name(bit) {
                        return Some(format!("gamepad:{name}"));
                    }
                }
            }
            for index in 0..cg_shell::gamepad_button::RAW_BUTTON_COUNT {
                let bit = gpb::raw(index as usize);
                if pad.button_events & bit != 0 {
                    return Some(format!("sdl:b{index}"));
                }
            }
            if let Some(token) = input::capture_axis_token(pad, axis_baseline) {
                return Some(token);
            }
        }
        None
    }

    /// Capture loop for analog axis rows: only a stick, trigger, or
    /// throttle deflection binds, recording the bare axis token. Escape and
    /// Delete behave exactly as on digital rows; any other input explains
    /// the rejection rather than writing a binding the row cannot use.
    fn update_axis_row_capture(&mut self, input_state: &InputState, action_index: usize) {
        let capture_start_key_down = self.keybind_capture_wait_release
            && input::action_down(input_state, &self.keybinds, MENU_ACCEPT);
        if !capture_start_key_down {
            self.keybind_capture_wait_release = false;
        }
        for key in input_state.events.iter().copied() {
            let modifier_free = self.unmodified_modifier_free_key(input_state, key);
            if modifier_free && key == Key::Escape {
                self.keybind_capture = None;
                self.notice = Some("CAPTURE CANCELLED".to_string());
                return;
            }
            if modifier_free && matches!(key, Key::Backspace | Key::Delete) {
                self.write_captured_binding(action_index, None);
                self.keybind_capture = None;
                return;
            }
        }
        if capture_start_key_down {
            return;
        }
        if let Some(token) = input::capture_analog_axis_token(
            &input_state.gamepad,
            &self.keybind_capture_axis_baseline,
        ) {
            self.write_captured_binding(action_index, Some(&token));
            self.keybind_capture = None;
            return;
        }
        let rejected_input = input_state
            .events
            .iter()
            .any(|key| !input::is_modifier_key(*key))
            || input_state.mouse_button_events != 0
            || input_state.gamepad.button_events != 0;
        if rejected_input {
            self.notice = Some("ANALOG AXIS ONLY - MOVE A STICK OR THROTTLE".to_string());
        }
    }

    pub(crate) fn update_host_keybind_capture(&mut self, input_state: &InputState, action_index: usize) {
        if Self::axis_row_spec(action_index).is_some() {
            self.update_axis_row_capture(input_state, action_index);
            return;
        }
        let capture_start_key_down = self.keybind_capture_wait_release
            && input::action_down(input_state, &self.keybinds, MENU_ACCEPT);
        if !capture_start_key_down {
            self.keybind_capture_wait_release = false;
        }
        for key in input_state.events.iter().copied() {
            let modifier_free = self.unmodified_modifier_free_key(input_state, key);
            if modifier_free && key == Key::Escape {
                self.keybind_capture = None;
                self.keybind_capture_modifier = None;
                self.notice = Some("CAPTURE CANCELLED".to_string());
                return;
            }
            if modifier_free && matches!(key, Key::Backspace | Key::Delete) {
                self.write_captured_binding(action_index, None);
                self.keybind_capture = None;
                self.keybind_capture_modifier = None;
                return;
            }
            if capture_start_key_down && !input::is_modifier_key(key) {
                // Ignore typematic repeats of the Enter/accept key that opened
                // capture, while still remembering an early modifier press.
                continue;
            }
            if input::is_modifier_key(key) {
                // Bare Shift/Ctrl/Alt keys are legitimate bindings (the
                // oracle defaults use RightShift), but they are also chord
                // prefixes. Defer the decision until either a non-modifier
                // completes the chord or every key is released.
                self.keybind_capture_modifier = Some(key);
                continue;
            }
            if let Some(chord) = input::capture_chord(input_state, key) {
                if input::parse_chord(&chord).is_some() {
                    self.write_captured_binding(action_index, Some(&chord));
                } else {
                    // Never serialize a capture the runtime cannot read back:
                    // comanche.cfg is authoritative, so an unparseable row
                    // would silently dead-end the action on the next launch.
                    self.notice = Some(format!("{} UNSUPPORTED", input::config_key_name(key)));
                }
                self.keybind_capture = None;
                self.keybind_capture_modifier = None;
                return;
            }
        }
        if input_state.pressed.is_empty() {
            if let Some(modifier) = self.keybind_capture_modifier.take() {
                let binding = input::config_key_name(modifier);
                self.write_captured_binding(action_index, Some(&binding));
                self.keybind_capture = None;
                return;
            }
        }
        // Mouse buttons, gamepad buttons, raw device buttons, and axis
        // deflections capture identically - whatever the probe sees first
        // becomes the binding. The pad's own menu-accept button edge is
        // filtered on the capture-entry frame so the press that opened
        // capture does not instantly bind itself.
        if capture_start_key_down {
            return;
        }
        if let Some(token) = Self::capture_non_keyboard_token(
            input_state,
            &self.keybind_capture_axis_baseline,
        ) {
            self.write_captured_binding(action_index, Some(&token));
            self.keybind_capture = None;
            self.keybind_capture_modifier = None;
        }
    }

    pub(crate) fn update_host_keybinds(&mut self, input_state: &InputState) {
        let count = Self::keybind_row_count();
        if let Some(action_index) = self.keybind_capture {
            self.update_host_keybind_capture(input_state, action_index);
            return;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_UP) {
            self.keybind_selected = (self.keybind_selected + count - 1) % count;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_DOWN) {
            self.keybind_selected = (self.keybind_selected + 1) % count;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_LEFT) {
            self.keybind_selected = self.keybind_selected.saturating_sub(10);
        }
        if input::action_edge(input_state, &self.keybinds, MENU_RIGHT) {
            self.keybind_selected = (self.keybind_selected + 10).min(count - 1);
        }
        if input::action_edge(input_state, &self.keybinds, MENU_BACK) {
            self.screen = self.keybinds_return.clone();
            self.notice = None;
            return;
        }
        if input_state.pressed_edge(Key::Backspace) || input_state.pressed_edge(Key::Delete) {
            self.write_captured_binding(self.keybind_selected, None);
            return;
        }
        if input_state.pressed_edge(Key::KeyR) {
            self.reset_keybind_to_oracle(self.keybind_selected);
            return;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_ACCEPT) {
            self.keybind_capture = Some(self.keybind_selected);
            self.keybind_capture_wait_release = true;
            self.keybind_capture_modifier = None;
            self.keybind_capture_axis_baseline = input_state.gamepad;
            self.notice = None;
        }
    }

    /// Draw one string in a retail FNT font through the screen family's
    /// negotiated shade ramps. `x` negative centers the line. Returns false
    /// when the font banks are absent (asset-less harness runs), so the
    /// caller can fall back to the built-in bitmap font.
    pub(crate) fn draw_game_font_line(
        &self,
        out: &mut [u8],
        text: &str,
        x: i32,
        cell_top: i32,
        font_digit: u8,
        color: fontmgr::TextColor,
    ) -> bool {
        let visuals = self.menu_visuals();
        let Some(font) = self.menu_fonts.bank_shifted(font_digit, 0) else {
            return false;
        };
        let width = measure_menu_text(font, text);
        let start_x = if x < 0 { (320 - width) / 2 } else { x };
        draw_menu_glyph_text(
            out,
            320,
            200,
            font,
            start_x,
            cell_top,
            text,
            &visuals.text_ramps[text_color_slot(color)],
        );
        true
    }

    /// Paint the screen family's backdrop artwork into the frame, the same
    /// transition-loader first step the script menus perform. Returns true
    /// when artwork was available.
    fn paint_menu_backdrop(&self, out: &mut [u8]) -> bool {
        let visuals = self.menu_visuals();
        if let Some(artwork) = visuals.artwork.as_ref() {
            if artwork.width == 320 && artwork.height == 200 && artwork.pixels.len() == out.len() {
                out.copy_from_slice(&artwork.pixels);
                return true;
            }
        }
        out.fill(0);
        false
    }

    /// The host screens' shared chrome: a game-font capture of the oracle
    /// menu look - family backdrop, boxed frame darkened in place, FNT
    /// text. Falls back to the built-in bitmap font when the FNT banks are
    /// absent. Returns true when the game-font path ran.
    fn draw_host_frame_start(&self, out: &mut [u8], frame: frontend_visuals::Rect, title: &str) -> bool {
        if self.menu_fonts.bank_shifted(0, 0).is_none() {
            return false;
        }
        let visuals = self.menu_visuals();
        self.paint_menu_backdrop(out);
        frontend_visuals::draw_boxed_frame(
            out,
            320,
            200,
            frame,
            visuals.chrome.colors.frame_edges(),
            &visuals.chrome.darken,
        );
        self.draw_game_font_line(out, title, -1, frame.y + 4, 1, fontmgr::TextColor::Yellow);
        true
    }

    /// Row label and binding text for one table row. Digital rows read the
    /// action table and `Keybinds`; analog axis rows read their live
    /// `GamepadSettings` binding, labeled by the `[gamepad]` config key so
    /// the row matches the file line it writes.
    fn keybind_row_text(&self, index: usize) -> (String, String) {
        if let Some(spec) = Self::axis_row_spec(index) {
            return (
                spec.action.replace('_', " "),
                (spec.get)(&self.gamepad_settings).binding_text(),
            );
        }
        let spec = &cg_core::config::KEYBIND_SPECS[index];
        (
            spec.action.replace('_', " "),
            self.keybinds.binding_text(spec.action),
        )
    }

    /// One binding-table row in the generated-record format. Shared by the
    /// windowed record lines and the width-floor measurement so both see
    /// byte-identical text.
    fn keybind_row_line(&self, index: usize) -> (String, Option<usize>) {
        // FONTMGR font digits persist across lines, and the title leaves
        // digit 1 (the large bank) selected: rows must reselect digit 0
        // explicitly or they inherit the title's line pitch.
        let (mut action, bindings) = self.keybind_row_text(index);
        // The FNT banks are byte-fonts without a Unicode ellipsis, so
        // truncation ends plain: the padding column keeps the binding
        // column aligned either way.
        if action.len() > 25 {
            action.truncate(25);
        }
        let bindings = if bindings.trim().is_empty() {
            "-".to_string()
        } else {
            bindings
        };
        (format!("|0  |g{action:<26}|b{bindings}"), Some(index))
    }

    /// Item-area width floor for the keybinds frame: the widest row in the
    /// whole action table, measured through the same expansion and oracle
    /// measure pass the renderer applies. The oracle sizes the frame to the
    /// widest visible line, which reframes a scroll-windowed list whenever
    /// the widest row leaves the window; flooring the width to the global
    /// maximum keeps the frame geometry constant while scrolling.
    fn keybinds_item_width_floor(&self) -> i32 {
        let count = Self::keybind_row_count();
        let mut rows: Vec<(String, Option<usize>)> =
            (0..count).map(|index| self.keybind_row_line(index)).collect();
        // The capture prompt rows are constant text but wider than most
        // binding rows; including them keeps the frame geometry constant
        // across the capture modal swap as well.
        rows.push(("|.|0|yPress any key, button, or axis".to_string(), None));
        rows.push((
            "|.|0|wkeyboard - mouse - gamepad - joystick; capture adds".to_string(),
            None,
        ));
        rows.push(("|.|0|dDel unbinds - Esc cancels".to_string(), None));
        self.expand_generated_lines(&rows)
            .iter()
            .map(|line| {
                measure_menu_spans_oracle(
                    &self.menu_fonts,
                    &line.expanded.spans,
                    line.initial_font_digit,
                    line.expanded.separator,
                    1,
                )
                .map(|measure| measure.width + 8)
                .unwrap_or(line.expanded.plain_text().chars().count() as i32 * 8 + 8)
            })
            .max()
            .unwrap_or(0)
    }

    /// Generated record rows for the native key-bindings render. The list
    /// windows around the selection because the full action table is taller
    /// than the native frame; each visible row carries its action index as
    /// the item index so the oracle highlight tracks the selection.
    /// While capture is armed the hint rows swap for the capture prompt.
    pub(crate) fn host_keybinds_record_lines(&self) -> Vec<(String, Option<usize>)> {
        let count = Self::keybind_row_count();
        let visible = 22;
        let mut first = self.keybind_selected.saturating_sub(visible / 2);
        first = first.min(count.saturating_sub(visible));
        let mut lines: Vec<(String, Option<usize>)> = vec![
            ("|.|1|oKey Bindings".to_string(), None),
            ("|<|-".to_string(), None),
        ];
        for index in first..(first + visible).min(count) {
            lines.push(self.keybind_row_line(index));
        }
        if self.keybind_capture.is_some() {
            lines.push(("|<|-".to_string(), None));
            lines.push((
                "|.|0|yPress any key, button, or axis".to_string(),
                None,
            ));
            lines.push((
                "|.|0|wkeyboard - mouse - gamepad - joystick; capture adds".to_string(),
                None,
            ));
            lines.push(("|.|0|dDel unbinds - Esc cancels".to_string(), None));
        } else {
            lines.push((
                format!(
                    "|<|.|0|d{} of {} - Enter bind - R reset - Del unbind - Esc back",
                    self.keybind_selected + 1,
                    count
                ),
                None,
            ));
        }
        lines
    }

    pub(crate) fn draw_host_keybinds_native(&self, out: &mut [u8]) {
        let rows = self.host_keybinds_record_lines();
        let lines = self.expand_generated_lines(&rows);
        let floor = self.keybinds_item_width_floor();
        self.draw_native_menu_lines_floored(out, &lines, [b'<', 0], self.keybind_selected, floor);
    }

    pub(crate) fn draw_host_keybinds(&self, out: &mut [u8]) {
        if out.len() == 640 * 480 {
            self.draw_host_keybinds_native(out);
            return;
        }
        let count = Self::keybind_row_count();
        let visible = 12;
        let mut first = self.keybind_selected.saturating_sub(visible / 2);
        first = first.min(count.saturating_sub(visible));
        let row_text = |index: usize| {
            let (action, bindings) = self.keybind_row_text(index);
            let action = action.to_ascii_uppercase();
            let mut bindings = bindings.to_ascii_uppercase();
            if bindings.len() > 31 {
                bindings.truncate(28);
                bindings.push_str("...");
            }
            let mut line = format!("{}  {}", action, bindings);
            if line.len() > 76 {
                line.truncate(76);
            }
            line
        };
        let position = format!(
            "{} OF {}  LEFT RIGHT PAGE",
            self.keybind_selected + 1,
            count
        );
        if self.draw_host_frame_start(out, frontend_visuals::Rect::new(4, 6, 312, 188), "KEY BINDINGS") {
            for screen_row in 0..visible.min(count) {
                let index = first + screen_row;
                let y = 30 + screen_row as i32 * 11;
                if index == self.keybind_selected {
                    let visuals = self.menu_visuals();
                    frontend_visuals::draw_item_highlight_fill(
                        out,
                        320,
                        200,
                        frontend_visuals::Rect::new(10, y - 1, 300, 11),
                        visuals.chrome.colors.frame_edges(),
                        false,
                    );
                }
                let color = if index == self.keybind_selected {
                    fontmgr::TextColor::X
                } else {
                    fontmgr::TextColor::White
                };
                self.draw_game_font_line(out, &row_text(index), 14, y, 0, color);
            }
            self.draw_game_font_line(out, &position, -1, 166, 0, fontmgr::TextColor::Dim);
            self.draw_game_font_line(
                out,
                "ENTER BIND  R RESET  DEL UNBIND  ESC BACK",
                -1,
                179,
                0,
                fontmgr::TextColor::Dim,
            );
            if self.keybind_capture.is_some() {
                let visuals = self.menu_visuals();
                let frame = frontend_visuals::Rect::new(42, 72, 236, 52);
                frontend_visuals::draw_boxed_frame(
                    out,
                    320,
                    200,
                    frame,
                    visuals.chrome.colors.frame_edges(),
                    &visuals.chrome.darken,
                );
                self.draw_game_font_line(
                    out,
                    "PRESS ANY KEY BUTTON OR AXIS",
                    -1,
                    80,
                    1,
                    fontmgr::TextColor::Yellow,
                );
                self.draw_game_font_line(
                    out,
                    "KEYBOARD MOUSE GAMEPAD JOYSTICK - CAPTURE ADDS",
                    -1,
                    96,
                    0,
                    fontmgr::TextColor::White,
                );
                self.draw_game_font_line(
                    out,
                    "DEL UNBINDS  ESC CANCELS",
                    -1,
                    108,
                    0,
                    fontmgr::TextColor::Dim,
                );
            } else if let Some(notice) = self.notice.as_ref() {
                let notice_y = 154;
                self.draw_game_font_line(out, notice, -1, notice_y, 0, fontmgr::TextColor::Green);
            }
            return;
        }
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 4, 8, 312, 184, 0);
        fill_rect(out, 320, 200, 6, 10, 308, 22, 6);
        draw_centered(out, 320, 200, "KEY BINDINGS", 17, 1, 4);
        for screen_row in 0..visible.min(count) {
            let index = first + screen_row;
            let line = row_text(index);
            let y = 39 + screen_row as i32 * 10;
            if index == self.keybind_selected {
                fill_rect(out, 320, 200, 8, y - 2, 304, 9, 2);
            }
            draw_text(
                out,
                320,
                200,
                &line,
                12,
                y,
                1,
                if index == self.keybind_selected { 4 } else { 1 },
            );
        }
        draw_centered(out, 320, 200, &position, 164, 1, 2);
        draw_centered(
            out,
            320,
            200,
            "ENTER REBIND  R RESET  DEL UNBIND  ESC BACK",
            176,
            1,
            2,
        );
        if self.keybind_capture.is_some() {
            fill_rect(out, 320, 200, 42, 72, 236, 56, 2);
            fill_rect(out, 320, 200, 46, 76, 228, 48, 0);
            draw_centered(out, 320, 200, "PRESS ANY KEY BUTTON OR AXIS", 86, 1, 4);
            draw_centered(
                out,
                320,
                200,
                "KEYBOARD MOUSE GAMEPAD JOYSTICK  CAPTURE ADDS",
                99,
                1,
                1,
            );
            draw_centered(out, 320, 200, "DEL UNBINDS  ESC CANCELS", 112, 1, 2);
        } else if let Some(notice) = self.notice.as_ref() {
            draw_centered(out, 320, 200, notice, 188, 1, 5);
        }
    }
}
