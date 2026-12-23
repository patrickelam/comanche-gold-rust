use super::*;

impl GameApp {
    const HOST_ROWS: usize = 12;
    const HOST_ROW_RESOLUTION: usize = 0;
    const HOST_ROW_KEYBINDS: usize = 10;
    const HOST_ROW_BACK: usize = 11;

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

    pub(crate) fn enter_host_config(&mut self, return_screen: Option<MenuScreen>) {
        // The file is authoritative even across paths that changed it outside
        // this frontend object (notably BAR0 in a mission). Refresh the copy
        // whenever the host extension screen is entered.
        let config = config_store::load_config();
        self.keybinds = Keybinds::from_config(config.as_ref());
        self.gamepad_settings = input::GamepadSettings::from_config(config.as_ref());
        self.menu_map_free_pan = config
            .as_ref()
            .is_some_and(|config| config.bool_or("menu", "map_free_pan", false));
        self.flight_tuning = FlightTuning::from_config(config.as_ref());
        self.configured_resolution =
            configured_file_resolution().unwrap_or(self.configured_resolution);
        self.host_config_return = return_screen;
        self.screen = MenuScreen::HostConfig;
        self.host_selected = 0;
        self.selected = 0;
        self.notice = None;
    }

    /// Cycle the configured next-launch resolution one step and persist it -
    /// the shared body of the HostConfig RESOLUTION row and the Options
    /// VIDEO section's resolution row.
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

    pub(crate) fn adjust_host_config_row(&mut self, row: usize, forward: bool) {
        match row {
            Self::HOST_ROW_RESOLUTION => self.cycle_configured_resolution(forward),
            1 => {
                self.flight_tuning.flight_model = match self.flight_tuning.flight_model {
                    FlightModel::Easy => FlightModel::Advanced,
                    FlightModel::Advanced => FlightModel::Easy,
                };
                self.persist_host_controls();
            }
            2 => {
                self.flight_tuning.assists.hover_hold = !self.flight_tuning.assists.hover_hold;
                self.persist_host_controls();
            }
            3 => {
                self.flight_tuning.assists.vertical_stabilizer =
                    !self.flight_tuning.assists.vertical_stabilizer;
                self.persist_host_controls();
            }
            4 => {
                self.flight_tuning.assists.limit_collective_overtorque =
                    !self.flight_tuning.assists.limit_collective_overtorque;
                self.persist_host_controls();
            }
            5 => {
                self.flight_tuning.assists.fantail_mix_cyclic =
                    !self.flight_tuning.assists.fantail_mix_cyclic;
                self.persist_host_controls();
            }
            6 => {
                self.flight_tuning.assists.limit_cyclic_range =
                    !self.flight_tuning.assists.limit_cyclic_range;
                self.persist_host_controls();
            }
            7 => {
                self.keybinds.invert_pitch = !self.keybinds.invert_pitch;
                self.persist_host_controls();
            }
            8 => {
                self.keybinds.invert_roll = !self.keybinds.invert_roll;
                self.persist_host_controls();
            }
            9 => {
                self.keybinds.invert_yaw = !self.keybinds.invert_yaw;
                self.persist_host_controls();
            }
            _ => {}
        }
    }

    pub(crate) fn update_host_config(&mut self, input_state: &InputState) {
        if input::action_edge(input_state, &self.keybinds, MENU_UP) {
            self.host_selected = (self.host_selected + Self::HOST_ROWS - 1) % Self::HOST_ROWS;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_DOWN) {
            self.host_selected = (self.host_selected + 1) % Self::HOST_ROWS;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_BACK) {
            self.back();
            return;
        }
        let left = input::action_edge(input_state, &self.keybinds, MENU_LEFT);
        let right = input::action_edge(input_state, &self.keybinds, MENU_RIGHT);
        if left || right {
            self.adjust_host_config_row(self.host_selected, right);
        }
        if !input::action_edge(input_state, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        match self.host_selected {
            Self::HOST_ROW_KEYBINDS => {
                self.keybinds_return = MenuScreen::HostConfig;
                self.screen = MenuScreen::HostKeybinds;
                self.keybind_selected = 0;
                self.keybind_capture = None;
                self.keybind_capture_modifier = None;
                self.notice = None;
            }
            Self::HOST_ROW_BACK => self.back(),
            row => self.adjust_host_config_row(row, true),
        }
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

    pub(crate) fn write_captured_binding(&mut self, action_index: usize, binding: Option<&str>) {
        let Some(spec) = cg_core::config::KEYBIND_SPECS.get(action_index) else {
            return;
        };
        match binding {
            Some(binding) => self.keybinds.set_keys(spec.action, &[binding]),
            None => self.keybinds.set_keys(spec.action, &[]),
        }
        self.persist_host_controls();
    }

    pub(crate) fn reset_keybind_to_oracle(&mut self, action_index: usize) {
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

    pub(crate) fn update_host_keybind_capture(&mut self, input_state: &InputState, action_index: usize) {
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
            }
        }
    }

    pub(crate) fn update_host_keybinds(&mut self, input_state: &InputState) {
        let count = cg_core::config::KEYBIND_SPECS.len();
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
            self.notice = None;
        }
    }

    pub(crate) fn host_config_rows(&self) -> Vec<String> {
        let on_off_label = |value: bool| if value { "ON" } else { "OFF" };
        vec![
            format!(
                "RESOLUTION {}X{}",
                self.configured_resolution.0, self.configured_resolution.1
            ),
            format!(
                "FLIGHT MODEL {}",
                if self.flight_tuning.flight_model == FlightModel::Advanced {
                    "ADVANCED"
                } else {
                    "EASY"
                }
            ),
            format!(
                "HOVER HOLD {}",
                on_off_label(self.flight_tuning.assists.hover_hold)
            ),
            format!(
                "V-STAB {}",
                on_off_label(self.flight_tuning.assists.vertical_stabilizer)
            ),
            format!(
                "OVERTORQUE LIMIT {}",
                on_off_label(self.flight_tuning.assists.limit_collective_overtorque)
            ),
            format!(
                "FANTAIL MIXING {}",
                on_off_label(self.flight_tuning.assists.fantail_mix_cyclic)
            ),
            format!(
                "CYCLIC LIMIT {}",
                on_off_label(self.flight_tuning.assists.limit_cyclic_range)
            ),
            format!("REVERSE PITCH {}", on_off_label(self.keybinds.invert_pitch)),
            format!("REVERSE ROLL {}", on_off_label(self.keybinds.invert_roll)),
            format!("REVERSE YAW {}", on_off_label(self.keybinds.invert_yaw)),
            "EDIT KEY BINDINGS".to_string(),
            "BACK".to_string(),
        ]
    }

    pub(crate) fn draw_host_config(&self, out: &mut [u8]) {
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 8, 8, 304, 184, 0);
        fill_rect(out, 320, 200, 10, 10, 300, 25, 6);
        draw_centered(out, 320, 200, "HOST CONFIGURATION", 17, 1, 4);
        for (row, text) in self.host_config_rows().iter().enumerate() {
            let y = 42 + row as i32 * 10;
            if row == self.host_selected {
                fill_rect(out, 320, 200, 40, y - 2, 240, 9, 2);
            }
            let color = if row == self.host_selected { 4 } else { 1 };
            draw_centered(out, 320, 200, text, y, 1, color);
        }
        draw_centered(
            out,
            320,
            200,
            "LEFT RIGHT CHANGE  ENTER SELECT  ESC BACK",
            181,
            1,
            2,
        );
        if let Some(notice) = self.notice.as_ref() {
            draw_centered(out, 320, 200, notice, 168, 1, 5);
        }
    }

    pub(crate) fn draw_host_keybinds(&self, out: &mut [u8]) {
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 4, 8, 312, 184, 0);
        fill_rect(out, 320, 200, 6, 10, 308, 22, 6);
        draw_centered(out, 320, 200, "KEY BINDINGS", 17, 1, 4);
        let count = cg_core::config::KEYBIND_SPECS.len();
        let visible = 12;
        let mut first = self.keybind_selected.saturating_sub(visible / 2);
        first = first.min(count.saturating_sub(visible));
        for screen_row in 0..visible.min(count) {
            let index = first + screen_row;
            let spec = &cg_core::config::KEYBIND_SPECS[index];
            let action = spec.action.replace('_', " ").to_ascii_uppercase();
            let mut bindings = self.keybinds.binding_text(spec.action).to_ascii_uppercase();
            if bindings.len() > 31 {
                bindings.truncate(28);
                bindings.push_str("...");
            }
            let mut line = format!("{}  {}", action, bindings);
            if line.len() > 76 {
                line.truncate(76);
            }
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
        let position = format!(
            "{} OF {}  LEFT RIGHT PAGE",
            self.keybind_selected + 1,
            count
        );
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
            draw_centered(out, 320, 200, "PRESS NEW KEY OR CHORD", 86, 1, 4);
            draw_centered(
                out,
                320,
                200,
                "HOLD FOR CHORDS  RELEASE MODIFIER TO BIND",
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
