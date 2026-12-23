use super::*;

impl GameApp {
    pub(crate) fn selected_pilot(&self) -> usize {
        (self.save_files.career.selected_pilot as usize).min(PILOT_SLOTS - 1)
    }

    /// `C3.NAM` menu-state dword backing a script record's cursor. The
    /// oracle layout is exact: 0 MULT, 1 multiplayer mission vote, 2 PHON,
    /// 3 MAIN, 4+CAMn CAM1..CAM4 submenu cursors, and 9 CMAC. Index 4 is
    /// unused because no CAM0 record exists.
    fn oracle_cursor_slot(record_name: &str) -> Option<usize> {
        match record_name {
            "MULT" => Some(0),
            "MP01" => Some(1),
            "PHON" => Some(2),
            "MAIN" => Some(3),
            "CMAC" => Some(9),
            _ => record_name
                .strip_prefix("CAM")
                .and_then(|digit| digit.parse::<usize>().ok())
                .filter(|index| (1..=4).contains(index))
                .map(|index| 4 + index),
        }
    }

    /// Restore a record cursor from the whole-image career state, clamped to
    /// the record's currently visible item count (conditional rows can make
    /// that count smaller than the maximum the oracle cursor table allows).
    pub(crate) fn restore_script_cursor(&mut self, record_name: &str) {
        let item_count = self
            .script_view(record_name)
            .iter()
            .filter(|line| line.item_index.is_some())
            .count();
        self.selected = Self::oracle_cursor_slot(record_name)
            .and_then(|slot| self.save_files.career.menu_state.get(slot).copied())
            .map(|cursor| cursor as usize)
            .unwrap_or(0);
        if item_count != 0 {
            self.selected %= item_count;
        } else {
            self.selected = 0;
        }
    }

    /// Mirror the live cursor into the in-memory `C3.NAM` image. Persistence
    /// remains the oracle's opportunistic whole-image write; this is the
    /// state byte that image eventually serializes.
    pub(crate) fn store_script_cursor(&mut self, record_name: &str) {
        if let Some(slot) = Self::oracle_cursor_slot(record_name) {
            self.save_files.career.menu_state[slot] = self.selected as u32;
        }
    }

    /// Service-record inputs computed by the oracle dispatcher before the
    /// SERV record runs: rank indices W/U come from counts of beaten grid
    /// bytes, while the numeric stat slots expose training/combat counts,
    /// career kills, score, and flight time.
    pub(crate) fn service_screen_values(&self) -> (fontmgr::MenuVars, fontmgr::StatSlots) {
        let pilot = self.selected_pilot();
        let service = service_record_for_pilot(&self.save_files.career, pilot);
        let mut vars = self.menu_vars.clone();
        vars.set("W", service.rank_index);
        vars.set("U", service.aviator_badge_index);
        let stats = fontmgr::StatSlots {
            a: service.training_missions,
            b: service.combat_missions,
            t: service.confirmed_targets,
            s: service.total_score,
            time_seconds: service.flight_time.total_seconds,
            ..fontmgr::StatSlots::default()
        };
        (vars, stats)
    }

    /// Interpret one retail MNU record into visible lines and selectable
    /// actions. This is the screen-driver half of the oracle `menu_run`
    /// loop: every frame re-expands the same script lines against live menu
    /// variables and the selected pilot's grid, so conditional visibility,
    /// volume/checkbox glyphs, service statistics, and campaign colors are
    /// data-driven rather than baked into the host.
    pub(crate) fn script_view(&self, record_name: &str) -> Vec<ScriptLineView> {
        let Some(record) = self
            .mnu
            .as_ref()
            .and_then(|tables| tables.record(record_name))
        else {
            return Vec::new();
        };
        let pilot = self.selected_pilot();
        let pilot_name = self.save_files.career.pilot_name(pilot);
        let (vars, stats) = self.service_screen_values();
        let mut context = fontmgr::EscapeContext::new(&vars);
        context.grid = Some(&self.save_files.career.grids[pilot]);
        context.pilot_name = &pilot_name;
        context.stats = stats;

        let mut lines = Vec::new();
        let mut item_count = 0usize;
        let mut font_digit = 0u8;
        let mut text_color = fontmgr::TextColor::White;
        let mut justification = fontmgr::justification::LEFT;
        for line in &record.lines {
            let mut label = line.label.clone();
            if let Some(fontmgr::MenuAction::Token(token)) = &line.action {
                if let Some(slot) = parse_pl_slot(token) {
                    let replacement = if let Some(editing) = self
                        .menu_text_editor
                        .as_ref()
                        .and_then(|editor| editor.replacement_for(record.name.as_str(), slot))
                    {
                        editing
                    } else {
                        match record.name.as_str() {
                            "NAME" => {
                                // Empty roster slots render as blank rows in
                                // the oracle captures - the x-run collapses
                                // to nothing rather than a placeholder.
                                self.save_files.career.pilot_name(slot)
                            }
                            "PHON" => self
                                .save_files
                                .career
                                .phonebook
                                .get(slot)
                                .map(|entry| fixed_oracle_string(entry))
                                .unwrap_or_default(),
                            "CMAC" => self
                                .save_files
                                .career
                                .chat_macros
                                .get(slot)
                                .map(|entry| fixed_oracle_string(entry))
                                .unwrap_or_default(),
                            _ => String::new(),
                        }
                    };
                    if !matches!(record.name.as_str(), "NAME" | "PHON" | "CMAC") {
                        // LOOK and multiplayer tables retain their filler x
                        // slots until networking supplies player names.
                    } else {
                        label = replace_x_placeholder(&label, &replacement);
                    }
                }
            }
            let initial_font_digit = font_digit;
            let (line_justification, next_justification) =
                fontmgr::scan_justification(&label, justification);
            let (mut expanded, next_font_digit, next_color) =
                fontmgr::expand_line_with_state(&label, &context, font_digit, text_color);
            // A true `!` test makes the oracle conditional scanner consume the
            // remainder of the physical line including its CR. Measurement then
            // continues at the next line within the same vertical row, so a
            // fully suppressed line contributes no height at all. This is what
            // allows the service record's one-of-five rank lines and MAIN's
            // CD-absence warnings to be data-driven without leaving gaps.
            font_digit = next_font_digit;
            text_color = next_color;
            justification = next_justification;
            let empty_suppressed = !expanded.visible && expanded.plain_text().trim().is_empty();
            let empty_truncated = expanded.truncated && expanded.plain_text().trim().is_empty();
            if empty_suppressed || empty_truncated {
                continue;
            }
            // A conditional cut prevents the oracle scanner from ever reaching
            // the `~TOKEN` tail, so the line is not merely invisible - it is
            // not an item at all while the test suppresses it.
            let suppressed = !expanded.visible || expanded.truncated;
            let action = if suppressed {
                None
            } else {
                line.action.clone()
            };
            if let Some(fontmgr::MenuAction::Token(token)) = &action {
                if completion_action_beaten(token, &self.save_files.career.grids[pilot]) {
                    for span in &mut expanded.spans {
                        span.color = fontmgr::TextColor::Blue;
                    }
                }
            }
            let item_index = if action.is_some() {
                let index = item_count;
                item_count += 1;
                Some(index)
            } else {
                None
            };
            lines.push(ScriptLineView {
                expanded,
                action,
                item_index,
                initial_font_digit,
                justification: line_justification,
            });
        }
        // The oracle MAIN record carries no host-extension row: an appended
        // line would grow the measured frame, shift the filtered-scaled panel
        // sprite, and break byte parity with the oracle captures. The host
        // configuration screen stays reachable through the prototype Main
        // screen's accept path instead.
        lines
    }

    pub(crate) fn enter_script_record(&mut self, record_name: &str) {
        if self
            .mnu
            .as_ref()
            .and_then(|tables| tables.record(record_name))
            .is_none()
        {
            self.notice = Some(format!("MENU {record_name} NOT FOUND"));
            return;
        }
        if record_name == "NAME" {
            self.script_stack.clear();
            self.script_stack.push("NAME".to_string());
        } else {
            if self.script_stack.last().map(String::as_str) != Some(record_name) {
                self.script_stack.push(record_name.to_string());
            }
        }
        self.screen = MenuScreen::Script(record_name.to_string());
        self.restore_script_cursor(record_name);
        self.notice = None;
    }

    pub(crate) fn script_back(&mut self) {
        if self.script_stack.len() > 1 {
            self.script_stack.pop();
        }
        if let Some(record_name) = self.script_stack.last().cloned() {
            self.screen = MenuScreen::Script(record_name.clone());
            self.restore_script_cursor(&record_name);
        } else {
            self.selected = 0;
        }
        self.notice = None;
    }

    /// Restore the menu context for a single-player mission exit. Scripted
    /// missions return to the record whose mission row launched preflight
    /// (training or campaign picker); the launch path already left that
    /// record on the script stack. The MAIN reset remains the fallback for
    /// legacy/direct launches that did not carry a return record.
    pub(crate) fn restore_single_player_mission_menu(&mut self) -> usize {
        if self.mnu.is_none() {
            self.screen = MenuScreen::Preflight;
            return 0;
        }
        let return_record = self.preflight_return.clone().filter(|record| {
            self.mnu
                .as_ref()
                .is_some_and(|tables| tables.record(record).is_some())
        });
        if let Some(record) = return_record {
            if self.script_stack.last() != Some(&record) {
                if record == "NAME" {
                    self.script_stack.clear();
                }
                self.script_stack.push(record.clone());
            }
            let mission_token = self.mission_token.clone();
            let row_token = if record == "USER" {
                self.user_mission_action.clone().unwrap_or(mission_token)
            } else {
                mission_token
            };
            let selection = self
                .script_view(&record)
                .iter()
                .find_map(|line| {
                    match (line.item_index, line.action.as_ref()) {
                        (Some(index), Some(fontmgr::MenuAction::Token(token)))
                            if token.eq_ignore_ascii_case(&row_token) =>
                        {
                            Some(index)
                        }
                        _ => None,
                    }
                })
                .unwrap_or(0);
            self.screen = MenuScreen::Script(record);
            selection
        } else {
            self.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
            self.screen = MenuScreen::Script("MAIN".to_string());
            0
        }
    }

    pub(crate) fn select_pilot_slot(&mut self, slot: usize) {
        self.save_files.career.selected_pilot = slot as u32;
        // Loading a pilot profile refreshes the oracle availability scan so
        // column-8 bytes locked in an older image open when their rows are
        // complete. The scan is idempotent for ordinary in-progress rows.
        campaign_grid_update(&mut self.save_files.career.grids[slot]);
        self.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
        self.screen = MenuScreen::Script("MAIN".to_string());
        self.restore_script_cursor("MAIN");
        self.notice = None;
    }

    pub(crate) fn commit_menu_variable_write(&mut self) {
        self.save_files.prefs.bytes = self.menu_vars.bytes();
        if let Some(sink) = self.menu_music_sink.as_ref() {
            sink.set_volume(self.frontend_digitized_music_gain());
        }
    }
}
