use super::*;

impl GameApp {
    /// Retail frontend dispatcher. Uppercase four-character tokens navigate
    /// or invoke host services; lowercase cXmY tokens fall through to the
    /// generic mission launcher exactly as in the oracle. `|` actions are
    /// variable writes performed by the menu input core rather than screen
    /// transitions.
    pub(crate) fn activate_script_action(
        &mut self,
        action: &fontmgr::MenuAction,
        current_record: &str,
    ) -> (bool, bool) {
        match action {
            fontmgr::MenuAction::Write { name, op } => {
                self.menu_vars.apply_write(name, *op, false);
                self.commit_menu_variable_write();
                self.notice = None;
                (true, false)
            }
            fontmgr::MenuAction::Token(token) => {
                if current_record == "NAME" {
                    if let Some(slot) = parse_pl_slot(token) {
                        if slot < PILOT_SLOTS {
                            self.select_pilot_slot(slot);
                            return (true, false);
                        }
                    }
                }
                if current_record == "PHON" {
                    if let Some(slot) = parse_pl_slot(token) {
                        if slot < self.save_files.career.phonebook.len() {
                            if self.save_files.career.phonebook[slot][0] == STRING_FILL {
                                // The oracle phonebook loop treats ENTER on an
                                // inactive entry exactly like `_DEL`: it opens
                                // the 20-byte line editor rather than dialing.
                                self.menu_text_editor = Some(MenuTextEditor::phonebook(
                                    slot,
                                    &self.save_files.career,
                                ));
                            } else {
                                self.notice = Some(
                                    "MODEM TRANSPORT NOT IMPLEMENTED - NO CALL DIALED".to_string(),
                                );
                            }
                            return (true, false);
                        }
                    }
                }
                if current_record == "CMAC" {
                    if let Some(slot) = parse_pl_slot(token) {
                        if slot < self.save_files.career.chat_macros.len() {
                            // In the oracle CMAC loop ENTER on a macro row is
                            // not an edit verb (`DEL` is); it ends that record
                            // invocation and returns to the multiplayer root.
                            self.script_back();
                            return (true, false);
                        }
                    }
                }
                if current_record == "USER" && self.activate_user_menu_token(token) {
                    return (true, false);
                }
                let upper = token.to_ascii_uppercase();
                match upper.as_str() {
                    "EXIT" => {
                        // Request Leave is the oracle frontend quit token.
                        // The retail persistence model is opportunistic;
                        // writing here preserves roster/preference edits made
                        // before any mission shell has had a chance to unwind.
                        self.persist();
                        return (false, false);
                    }
                    "XCFG" => {
                        // Legacy configuration token: the host configuration
                        // rows all live on the categorized Options pages, so
                        // the token lands on the same screen as OPTS.
                        self.enter_options(Some(MenuScreen::Script(current_record.to_string())));
                        return (true, false);
                    }
                    "OPTS" => {
                        // Host extension row injected into the MAIN record:
                        // the Options screen is the frontend home for the
                        // escape-menu-safe settings.
                        self.enter_options(Some(MenuScreen::Script(current_record.to_string())));
                        return (true, false);
                    }
                    "OVER" => {
                        if self.start_overview_cinematic() {
                            self.notice = None;
                        } else {
                            self.notice = Some("HOVRVIEW.KDV NOT AVAILABLE".to_string());
                        }
                        return (true, false);
                    }
                    "CRED" => {
                        self.enter_credits(current_record);
                        return (true, false);
                    }
                    "USER" => {
                        self.enter_user_missions();
                        return (true, false);
                    }
                    "NOV0" | "IPX1" | "MOD3" | "SER4" => {
                        // Retail `>MULT<` rows navigate to the actual MNU
                        // submenu records. Their radio rows are ordinary
                        // FONTMGR variable writes; only the final connect /
                        // host / join leaf is a transport operation.
                        let record = match upper.as_str() {
                            "NOV0" => "MNOV",
                            "IPX1" => "MIPX",
                            "MOD3" => "PHON",
                            _ => "MSER",
                        };
                        self.enter_script_record(record);
                        return (true, false);
                    }
                    "CGSV" => {
                        // Host extension row injected into `>MULT<`: preserve
                        // the existing cg-server/TCP lane exactly. It is the
                        // one implemented network transport and is not part of
                        // the retail transport tree.
                        self.enter_multiplayer();
                        if let Some(join) = self.mp.as_mut() {
                            join.lane = MpLane::Rust;
                            join.exit_to_script = true;
                        }
                        self.mp_selected = Self::MP_SERVER_CONNECT_ROW;
                        return (true, false);
                    }
                    "NEJ1" | "NEH1" | "NEJ4" | "NEH4" | "ANSW" => {
                        let transport = match current_record {
                            "MNOV" => "NOVAWORLD",
                            "MIPX" => "IPX",
                            "PHON" => "MODEM",
                            "MSER" => "SERIAL",
                            _ => "RETAIL NETWORK",
                        };
                        self.notice = Some(format!(
                            "{transport} TRANSPORT NOT IMPLEMENTED - NO SESSION STARTED"
                        ));
                        return (true, false);
                    }
                    "DISC" => {
                        self.notice =
                            Some("NO RETAIL TRANSPORT CONNECTION IS ACTIVE".to_string());
                        return (true, false);
                    }
                    "MP01" | "MP02" | "MP03" | "MP04" | "MP05" | "MP06" | "MP07"
                    | "MP08" | "MP09"
                        if current_record == "MP01" =>
                    {
                        // MP01..MP09 are lobby mission-vote tokens, not local
                        // mission launches. Voting is meaningful only after a
                        // retail transport session exists, which this port does
                        // not implement.
                        self.notice = Some(
                            "MULTIPLAYER MISSION VOTING REQUIRES RETAIL TRANSPORT".to_string(),
                        );
                        return (true, false);
                    }
                    _ if current_record == "NETX" && upper.starts_with("MIS") => {
                        self.notice = Some(
                            "MULTIPLAYER MISSION VOTING REQUIRES RETAIL TRANSPORT".to_string(),
                        );
                        return (true, false);
                    }
                    _ => {}
                }

                if token.starts_with('c') {
                    if let Some((row, col)) = mission_grid_position(token) {
                        let pilot = self.selected_pilot();
                        let state = self.save_files.career.grid_byte(pilot, row, col);
                        if state == GRID_LOCKED {
                            self.notice = Some("MISSION LOCKED".to_string());
                            return (true, false);
                        }
                        self.mission_token = token.to_ascii_uppercase();
                        self.enter_preflight(Some(current_record.to_string()));
                        return (true, false);
                    }
                }

                if self
                    .mnu
                    .as_ref()
                    .is_some_and(|tables| tables.record(&upper).is_some())
                {
                    self.enter_script_record(&upper);
                } else {
                    self.notice = Some(format!("{upper} NOT IMPLEMENTED"));
                }
                (true, false)
            }
        }
    }

    /// Feed one input frame to the active fixed-width line editor. The
    /// editor is modal like `menu_text_input_edit` 004c0fa6 and therefore
    /// consumes all menu navigation while open.
    pub(crate) fn update_menu_text_editor(&mut self, input: &InputState) -> bool {
        let Some(mut editor) = self.menu_text_editor.take() else {
            return false;
        };
        let shift = input.down(Key::ShiftLeft) || input.down(Key::ShiftRight);
        let mut result = LineEditorState::Editing;
        for key in input.events.iter().copied() {
            let edit_input = match key {
                Key::Escape => Some(LineEditorInput::Escape),
                Key::Enter | Key::NumpadEnter => Some(LineEditorInput::Enter),
                Key::Home => Some(LineEditorInput::Home),
                Key::End => Some(LineEditorInput::End),
                Key::ArrowLeft => Some(LineEditorInput::Left),
                Key::ArrowRight => Some(LineEditorInput::Right),
                Key::Insert => Some(LineEditorInput::InsertBlank),
                Key::Delete => Some(LineEditorInput::Delete),
                Key::Backspace => Some(LineEditorInput::Backspace),
                _ => input::oracle_scan_ascii(key, shift).map(LineEditorInput::Character),
            };
            if let Some(edit_input) = edit_input {
                result = editor.handle_input(edit_input);
            }
        }
        if result == LineEditorState::Editing {
            self.menu_text_editor = Some(editor);
        } else if result == LineEditorState::Accepted && editor.commit(&mut self.save_files.career) {
            // The oracle has no explicit save verb; host text edits are
            // persisted immediately so closing the window before a mission
            // cannot drop a committed fixed-width string/career reset.
            self.persist();
        }
        true
    }

    pub(crate) fn update_script_menu(&mut self, record_name: &str, input: &InputState) -> (bool, bool) {
        if self.update_menu_text_editor(input) {
            return (true, false);
        }
        let view = self.script_view(record_name);
        let item_count = view.iter().filter(|line| line.item_index.is_some()).count();
        if item_count == 0 {
            // SERV has no selectable rows. The oracle dispatcher renders it
            // once and then waits on the same input-event queue used by
            // cinematic skip; any keyboard or joystick-button edge returns
            // to the caller menu.
            let service_key_exit = record_name == "SERV"
                && (input.events.iter().any(|key| *key != Key::ScrollLock)
                    || input.gamepad.button_events != 0);
            if service_key_exit || input::action_edge(input, &self.keybinds, MENU_BACK) {
                self.script_back();
            }
            return (true, false);
        }
        self.selected %= item_count;
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.selected = (self.selected + item_count - 1) % item_count;
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.selected = (self.selected + 1) % item_count;
        }
        self.store_script_cursor(record_name);
        if input::action_edge(input, &self.keybinds, MENU_BACK) {
            self.script_back();
            return (true, false);
        }
        if input.pressed_edge(Key::Delete) {
            let slot = view
                .iter()
                .find(|line| line.item_index == Some(self.selected))
                .and_then(|line| line.action.as_ref())
                .and_then(|action| match action {
                    fontmgr::MenuAction::Token(token) => parse_pl_slot(token),
                    fontmgr::MenuAction::Write { .. } => None,
                });
            if let Some(slot) = slot {
                let editor = match record_name {
                    "NAME" if slot < PILOT_SLOTS => {
                        Some(MenuTextEditor::pilot(slot, &self.save_files.career))
                    }
                    "PHON" if slot < self.save_files.career.phonebook.len() => {
                        Some(MenuTextEditor::phonebook(slot, &self.save_files.career))
                    }
                    "CMAC" if slot < self.save_files.career.chat_macros.len() => {
                        Some(MenuTextEditor::chat_macro(slot, &self.save_files.career))
                    }
                    _ => None,
                };
                if let Some(editor) = editor {
                    self.menu_text_editor = Some(editor);
                    return (true, false);
                }
            }
        }
        if !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return (true, false);
        }
        let Some(line) = view
            .iter()
            .find(|line| line.item_index == Some(self.selected))
        else {
            return (true, false);
        };
        let Some(action) = line.action.clone() else {
            return (true, false);
        };
        self.activate_script_action(&action, record_name)
    }

    /// The negotiated visual bundle for the screen currently being drawn.
    /// NAME-family records composite COM_BK01 while every other script
    /// record uses the CMOFLUFF-family bundle; prototype host screens keep
    /// the hand-authored palette their hardcoded color indices target. The
    /// multiplayer screen joins the MAIN family - the retail MP records it
    /// replaces sit under the duty-roster menu tree and share its
    /// CMOFLUFF backdrop/panel negotiation.
    pub(crate) fn menu_visuals(&self) -> &MenuVisuals {
        match &self.screen {
            MenuScreen::Script(record) if record == "NAME" => &self.visuals_name,
            MenuScreen::Script(_) => &self.visuals_main,
            MenuScreen::Preflight
                if self.preflight_flow.as_ref().is_some_and(|flow| {
                    flow.page == crate::preflight_screens::PreflightPage::Loading
                }) =>
            {
                &self.visuals_loading
            }
            MenuScreen::Preflight => &self.visuals_preflight,
            MenuScreen::Credits => self
                .visuals_credits
                .as_ref()
                .unwrap_or(&self.visuals_fallback),
            MenuScreen::Multiplayer | MenuScreen::Options => &self.visuals_main,
            // The key-binding editor is a host extension, but its chrome is
            // the duty-roster family: same backdrop artwork, same negotiated
            // palette, same FNT text as the retail menus.
            MenuScreen::HostKeybinds => &self.visuals_main,
            _ => &self.visuals_fallback,
        }
    }

    pub(crate) fn draw_script_menu(&self, out: &mut [u8], record_name: &str) {
        // Script records render at the oracle's native menus-mode
        // resolution; the 320×200 branch below is the fallback surface.
        if out.len() == 640 * 480 {
            self.draw_script_menu_native(out, record_name);
            return;
        }
        let visuals = self.menu_visuals();
        // Oracle transition loader: paint the composited PANEL_OB backdrop
        // screen artwork first. The boxed frame then darkens this artwork in
        // place rather than replacing it with an opaque prototype panel.
        if let Some(artwork) = visuals.artwork.as_ref() {
            if artwork.width == 320 && artwork.height == 200 && artwork.pixels.len() == out.len() {
                out.copy_from_slice(&artwork.pixels);
            } else {
                out.fill(0);
            }
        } else {
            out.fill(0);
        }

        let lines = self.script_view(record_name);
        let fallback_measure = |line: &ScriptLineView| OracleLineMeasure {
            width: line.expanded.plain_text().chars().count() as i32 * 4,
            cell_height: 8,
            baseline_offset: 6,
        };
        let measures: Vec<OracleLineMeasure> = lines
            .iter()
            .map(|line| {
                measure_menu_spans_oracle(
                    &self.menu_fonts,
                    &line.expanded.spans,
                    line.initial_font_digit,
                    line.expanded.separator,
                    0,
                )
                .unwrap_or_else(|| fallback_measure(line))
            })
            .collect();

        // Oracle vertical-menu measurement pass 004138f9. The item array
        // width is the widest measured text line plus 8; the frame is another
        // 8 wider. Height is the accumulated font-metric line advances plus
        // 5 pixels of frame padding. This replaces the prototype fixed
        // 10-pixel grid, which is the main reason mixed HELV8/12 menu text
        // previously overlapped into a blocky mass.
        let item_area_w = measures
            .iter()
            .map(|measure| measure.width + 8)
            .max()
            .unwrap_or(8)
            .max(8);
        let text_height: i32 = measures.iter().map(|measure| measure.cell_height + 1).sum();
        let mut frame_w = item_area_w + 8;
        let frame_h = text_height + 5;
        let mut frame_x = {
            let limit = 320 - 4;
            if frame_w > limit {
                frame_w = limit - 1;
                0
            } else {
                ((limit - frame_w) + 5) / 2
            }
        };
        let mut frame_y = (200 - frame_h) / 2;

        // Oracle record-header anchoring. The first byte after the fixed
        // four-byte record token is the layout flag: `<` left-docks the frame
        // at pitch/16 (x=20 in 320×200), while a following `v` biases it down
        // and applies the oracle bottom-overflow correction. A leading `v`
        // bottom-anchors records such as LOADv.
        let layout_flags = self
            .mnu
            .as_ref()
            .and_then(|tables| tables.record(record_name))
            .map(|record| record.layout_flags)
            .unwrap_or([0, 0]);
        if layout_flags[0] == b'<' {
            frame_x = 320 >> 4;
            if layout_flags[1] == b'v' {
                frame_y += 200 >> 4;
                let overflow = frame_y + frame_h + ((frame_h * 5) >> 7) - 200;
                if overflow >= 0 {
                    frame_y -= overflow;
                }
            }
        } else if layout_flags[0] == b'v' {
            frame_y = 200 - frame_h - (200 >> 4);
        }

        let frame = Rect::new(frame_x, frame_y, frame_w, frame_h);
        let edges = visuals.chrome.colors.frame_edges();
        frontend_visuals::draw_boxed_frame(out, 320, 200, frame, edges, &visuals.chrome.darken);

        let text_left = frame.x + 4;
        let text_right = frame.x + frame.w - 4;
        let text_width = frame.w - 8;
        let mut cumulative_y = 0i32;
        for (line, measure) in lines.iter().zip(&measures) {
            let line_top = frame.y + 3 + cumulative_y;
            if line.expanded.separator {
                if line.expanded.visible && !line.expanded.truncated {
                    frontend_visuals::draw_boxed_separator(
                        out,
                        320,
                        200,
                        frame,
                        line_top + 2,
                        edges,
                    );
                }
                cumulative_y += measure.cell_height + 1;
                continue;
            }
            let width = measure.width;
            let x = match line.justification {
                fontmgr::justification::CENTER => ((text_left + text_right) / 2) - (width / 2),
                fontmgr::justification::RIGHT => text_right - width,
                _ => text_left,
            };
            let baseline_y = line_top + measure.baseline_offset;
            if line.item_index == Some(self.selected) {
                // The oracle item hit/highlight rectangle spans the item area,
                // not merely the glyphs on the current line.
                frontend_visuals::draw_item_highlight_fill(
                    out,
                    320,
                    200,
                    Rect::new(
                        frame.x + 2,
                        frame.y + cumulative_y + 2,
                        item_area_w + 4,
                        measure.cell_height + 2,
                    ),
                    edges,
                    false,
                );
            }
            if !line.expanded.plain_text().trim().is_empty()
                && !draw_menu_spans_at_baseline(
                    out,
                    320,
                    200,
                    &self.menu_fonts,
                    &visuals.text_ramps,
                    &line.expanded.spans,
                    x,
                    baseline_y,
                    0,
                )
            {
                draw_spans_centered(
                    out,
                    &line.expanded.spans,
                    line_top,
                    line.item_index == Some(self.selected),
                );
            }
            cumulative_y += measure.cell_height + 1;
        }
        let _ = text_width;

        if let Some(notice) = self.notice.as_ref() {
            draw_centered(out, 320, 200, notice, 160, 1, 5);
        }
        // Retail script records carry their own oracle footer lines (for
        // example `|.|0|w'DEL' enters name`). Do not overlay the prototype's
        // fixed bitmap-font help strip on top of them.
    }

    /// Native 640×480 script-menu render - the oracle menus video mode.
    /// Mirrors `draw_script_menu` but at the framebuffer's real resolution:
    /// the negotiated backdrop fills the frame, the PANEL_* sprite is
    /// filtered-scaled into the smoked-glass region around the measured
    /// menu rect, the alt color scheme's shadow frame darkens it, and text
    /// resolves through the hi-res font bank (digit + 1).
    pub(crate) fn draw_script_menu_native(&self, out: &mut [u8], record_name: &str) {
        let lines = self.script_view(record_name);
        let layout_flags = self
            .mnu
            .as_ref()
            .and_then(|tables| tables.record(record_name))
            .map(|record| record.layout_flags)
            .unwrap_or([0, 0]);
        self.draw_native_menu_lines(out, &lines, layout_flags, self.selected);
    }

    /// Shared native 640×480 line-menu renderer: the oracle measure pass,
    /// layout-flag frame anchoring, backdrop + panel composite, and
    /// per-line span drawing with the item highlight. Host screens whose
    /// content is generated rather than read from WC3.MNU - the
    /// multiplayer join/lobby view - feed `ScriptLineView`s through the
    /// same path so chrome, text, and selection visuals stay identical to
    /// retail records.
    pub(crate) fn draw_native_menu_lines(
        &self,
        out: &mut [u8],
        lines: &[ScriptLineView],
        layout_flags: [u8; 2],
        selected: usize,
    ) {
        self.draw_native_menu_lines_floored(out, lines, layout_flags, selected, 0);
    }

    /// `draw_native_menu_lines` with a floor on the item-area width. The
    /// oracle sizes the frame to the widest measured line, which makes a
    /// scroll-windowed screen reframe whenever the widest row leaves the
    /// window; the keybind editor passes the width of the widest row in
    /// the whole table so the frame geometry is constant while scrolling.
    pub(crate) fn draw_native_menu_lines_floored(
        &self,
        out: &mut [u8],
        lines: &[ScriptLineView],
        layout_flags: [u8; 2],
        selected: usize,
        min_item_width: i32,
    ) {
        const WIDTH: usize = 640;
        const HEIGHT: usize = 480;
        let visuals = self.menu_visuals();
        let notice_line = self.notice.as_ref().map(|notice| ScriptLineView {
            expanded: fontmgr::ExpandedLine {
                spans: vec![fontmgr::TextSpan {
                    text: notice.clone(),
                    color: fontmgr::TextColor::Green,
                    font_digit: 0,
                }],
                visible: true,
                separator: false,
                grid_state: None,
                inline_images: Vec::new(),
                truncated: false,
            },
            action: None,
            item_index: None,
            initial_font_digit: 0,
            justification: fontmgr::justification::CENTER,
        });
        let line_refs: Vec<&ScriptLineView> = lines.iter().chain(notice_line.as_ref()).collect();
        let fallback_measure = |line: &ScriptLineView| OracleLineMeasure {
            width: line.expanded.plain_text().chars().count() as i32 * 8,
            cell_height: 16,
            baseline_offset: 12,
        };
        let measures: Vec<OracleLineMeasure> = line_refs
            .iter()
            .copied()
            .map(|line| {
                measure_menu_spans_oracle(
                    &self.menu_fonts,
                    &line.expanded.spans,
                    line.initial_font_digit,
                    line.expanded.separator,
                    1,
                )
                .unwrap_or_else(|| fallback_measure(line))
            })
            .collect();

        // Same oracle measurement pass as the 320×200 path, evaluated at
        // the native pitch: item width is the widest measured line plus 8,
        // the frame another 8, height the accumulated advances plus 5.
        let item_area_w = measures
            .iter()
            .map(|measure| measure.width + 8)
            .max()
            .unwrap_or(8)
            .max(8)
            .max(min_item_width);
        let text_height: i32 = measures.iter().map(|measure| measure.cell_height + 1).sum();
        let mut frame_w = item_area_w + 8;
        let frame_h = text_height + 5;
        let mut frame_x = {
            let limit = WIDTH as i32 - 4;
            if frame_w > limit {
                frame_w = limit - 1;
                0
            } else {
                ((limit - frame_w) + 5) / 2
            }
        };
        let mut frame_y = (HEIGHT as i32 - frame_h) / 2;

        if layout_flags[0] == b'<' {
            frame_x = WIDTH as i32 >> 4;
            if layout_flags[1] == b'v' {
                frame_y += HEIGHT as i32 >> 4;
                let overflow = frame_y + frame_h + ((frame_h * 5) >> 7) - HEIGHT as i32;
                if overflow >= 0 {
                    frame_y -= overflow;
                }
            }
        } else if layout_flags[0] == b'v' {
            frame_y = HEIGHT as i32 - frame_h - (HEIGHT as i32 >> 4);
        }

        let frame = Rect::new(frame_x, frame_y, frame_w, frame_h);

        // Oracle transition composite at native resolution: backdrop first,
        // then the panel sprite filtered-scaled into the frame's
        // shadow-expanded rectangle.
        match visuals.script_art.as_ref() {
            Some(art) => {
                if let Some(backdrop) = art.backdrop.as_ref() {
                    if backdrop.pixels.len() == backdrop.width * backdrop.height {
                        // The oracle's transition loader always runs the
                        // filtered scaler - even at the native 640×480
                        // geometry it blends texel-boundary pairs, which the
                        // captures show as position-dependent remaps of the
                        // same source index.
                        let scaled = crate::cockpit_light::scale_normal_filtered(
                            &backdrop.pixels,
                            backdrop.width,
                            backdrop.height,
                            WIDTH,
                            HEIGHT,
                            &art.blend,
                        );
                        out.copy_from_slice(&scaled);
                    } else {
                        out.fill(0);
                    }
                } else {
                    out.fill(0);
                }
                if let Some(panel) = art.panel.as_ref() {
                    let extend_x = frame.w * 5 / 64;
                    let extend_y = frame.h * 5 / 128;
                    let origin_x = frame.x - extend_x;
                    let origin_y = (frame.y - extend_y).max(0);
                    let edge_x = frame.x + frame.w + extend_x;
                    let edge_y = frame.y + frame.h + extend_y;
                    let dest_width = (edge_x - origin_x).max(0) as usize;
                    let dest_height = (edge_y - origin_y).max(0) as usize;
                    if dest_width > 0 && dest_height > 0 {
                        let scaled = crate::cockpit_light::scale_normal_filtered(
                            &panel.pixels,
                            panel.width,
                            panel.height,
                            dest_width,
                            dest_height,
                            &art.blend,
                        );
                        for row in 0..dest_height as i32 {
                            for col in 0..dest_width as i32 {
                                let pixel = scaled[row as usize * dest_width + col as usize];
                                if pixel == 0 {
                                    continue;
                                }
                                let pixel_x = origin_x + col;
                                let pixel_y = origin_y + row;
                                if pixel_x >= 0
                                    && pixel_y >= 0
                                    && pixel_x < WIDTH as i32
                                    && pixel_y < HEIGHT as i32
                                {
                                    out[pixel_y as usize * WIDTH + pixel_x as usize] = pixel;
                                }
                            }
                        }
                    }
                }
            }
            None => out.fill(0),
        }

        // The NAME-family captures show no frame darkening over the panel
        // artwork - the smoked region is the panel sprite itself, so the
        // shadow/boxed frame primitives stay out of this path.
        let edges = visuals.chrome.colors.frame_edges();
        let text_left = frame.x + 4;
        let text_right = frame.x + frame.w - 4;
        let mut cumulative_y = 0i32;
        for (line, measure) in line_refs.iter().copied().zip(&measures) {
            let line_top = frame.y + 3 + cumulative_y;
            if line.expanded.separator {
                if line.expanded.visible && !line.expanded.truncated {
                    // Shadow-style separator: the shared underline
                    // primitive across the item text width.
                    frontend_visuals::draw_underline(
                        out,
                        WIDTH,
                        HEIGHT,
                        text_left,
                        line_top + 2,
                        // Oracle separators span item_area_w - 1: one pixel
                        // shorter than the frame's inner text width (the
                        // captured MAIN underline runs x+0..x+240 of a
                        // 250-wide frame).
                        frame.w - 9,
                        edges.light,
                    );
                }
                cumulative_y += measure.cell_height + 1;
                continue;
            }
            let width = measure.width;
            let x = match line.justification {
                fontmgr::justification::CENTER => ((text_left + text_right) / 2) - (width / 2),
                fontmgr::justification::RIGHT => text_right - width,
                _ => text_left,
            };
            let baseline_y = line_top + measure.baseline_offset;
            if line.item_index == Some(selected) {
                // Shadow-style highlight: one-pixel border with the
                // interior remapped through the dim table. Captured NAME
                // frames show the corner edge color on all four sides.
                let highlight_edges = frontend_visuals::FrameEdges {
                    light: edges.light,
                    corner: edges.corner,
                    dark: edges.corner,
                };
                frontend_visuals::draw_item_highlight_remap(
                    out,
                    WIDTH,
                    HEIGHT,
                    // The captured oracle highlight is one pixel narrower
                    // than the frame's item area plus border: its right edge
                    // sits at frame.x + item_area_w + 4.
                    Rect::new(
                        frame.x + 2,
                        frame.y + cumulative_y + 2,
                        item_area_w + 3,
                        measure.cell_height + 2,
                    ),
                    highlight_edges,
                    &visuals.chrome.darken,
                    false,
                );
            }
            if !line.expanded.plain_text().trim().is_empty()
                && !draw_menu_spans_at_baseline(
                    out,
                    WIDTH,
                    HEIGHT,
                    &self.menu_fonts,
                    &visuals.text_ramps,
                    &line.expanded.spans,
                    x,
                    baseline_y,
                    1,
                )
            {
                draw_spans_centered(
                    out,
                    &line.expanded.spans,
                    line_top,
                    line.item_index == Some(selected),
                );
            }
            cumulative_y += measure.cell_height + 1;
        }
    }

    /// Prototype screen items. The Training screen is data-driven by the
    /// asset probe - the skeleton of the oracle's MNU-line generation, in
    /// which each mission line emits its lowercase mission token on
    /// activation. Titles/labels remain prototype text until the full
    /// FONTMGR interpreter renders the retail records.
    pub(crate) fn items(&self) -> (&'static str, Vec<String>) {
        match &self.screen {
            MenuScreen::Main => (
                "COMANCHE GOLD",
                vec![
                    "SINGLE PLAYER".to_string(),
                    "OPTIONS".to_string(),
                    "EXIT".to_string(),
                ],
            ),
            MenuScreen::PilotRoster => {
                // Ten fixed slots of the oracle `>NAME` record, labeled from
                // the career image with 0x1e-fill decoding; empty slots show
                // an inactive placeholder until the line editor lands.
                let mut items: Vec<String> = (0..PILOT_SLOTS)
                    .map(|slot| {
                        let name = self.save_files.career.pilot_name(slot);
                        if name.is_empty() {
                            "- EMPTY -".to_string()
                        } else {
                            name.to_uppercase()
                        }
                    })
                    .collect();
                items.push("BACK".to_string());
                ("PILOT ROSTER", items)
            }
            MenuScreen::DutyRoster => (
                "DUTY ROSTER",
                vec!["TRAINING FLIGHTS".to_string(), "BACK".to_string()],
            ),
            MenuScreen::Training => {
                let mut items: Vec<String> = self
                    .training_missions
                    .iter()
                    .map(|token| format!("{token} TRAINING FLIGHT"))
                    .collect();
                items.push("BACK".to_string());
                ("TRAINING", items)
            }
            MenuScreen::Preflight => (
                "PREFLIGHT",
                vec!["FLY MISSION".to_string(), "BACK".to_string()],
            ),
            MenuScreen::HostKeybinds => ("KEY BINDINGS", Vec::new()),
            MenuScreen::Options => ("OPTIONS", Vec::new()),
            MenuScreen::Multiplayer => ("MULTIPLAYER", Vec::new()),
            MenuScreen::Credits => ("CREDITS", Vec::new()),
            // Script records are interpreted by `script_view`; this fallback
            // branch exists only so the hardcoded tree remains total when a
            // retail MNU is absent.
            MenuScreen::Script(_) => ("FONTMGR", Vec::new()),
        }
    }

    pub(crate) fn back(&mut self) {
        if let MenuScreen::Script(_) = self.screen {
            self.script_back();
            return;
        }
        if self.screen == MenuScreen::Credits {
            self.exit_credits();
            self.selected = 0;
            return;
        }
        self.screen = match &self.screen {
            MenuScreen::Main => MenuScreen::Main,
            MenuScreen::PilotRoster => MenuScreen::Main,
            MenuScreen::DutyRoster => MenuScreen::PilotRoster,
            MenuScreen::Training => MenuScreen::DutyRoster,
            MenuScreen::Preflight => self
                .preflight_return
                .clone()
                .map(MenuScreen::Script)
                .unwrap_or(MenuScreen::Training),
            MenuScreen::HostKeybinds => self.keybinds_return.clone(),
            MenuScreen::Options => self.options_return.take().unwrap_or_else(|| {
                if self.mnu.is_some() {
                    self.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
                    MenuScreen::Script("MAIN".to_string())
                } else {
                    MenuScreen::Main
                }
            }),
            MenuScreen::Multiplayer => {
                if self.mnu.is_some() && !self.script_stack.is_empty() {
                    if let Some(record) = self.script_stack.last().cloned() {
                        MenuScreen::Script(record)
                    } else {
                        MenuScreen::Main
                    }
                } else {
                    MenuScreen::Main
                }
            }
            MenuScreen::Script(_) | MenuScreen::Credits => unreachable!(),
        };
        self.selected = 0;
    }

    /// Frontend-only gamepad translation. While the menu owns the frame,
    /// the configured pad navigation is expressed as the same key events
    /// the keyboard `menu_*` actions produce - arrows for the D-pad and
    /// menu axis, Enter for accept, Escape for back - so every menu
    /// surface (prototype screens, script records, host config, the
    /// preflight modal, and the pilot-name editor) shares one input path.
    /// Key-bind capture is the exception: translating the pad's menu-back
    /// button to Escape there would cancel capture before the raw button
    /// could itself become a binding, so the modal reads the untranslated
    /// device state and physical keyboard Escape remains the only cancel.
    /// Mission mode uses the sibling translation in `MissionSession`.
    pub(crate) fn menu_gamepad_input(&mut self, input: &InputState) -> Option<InputState> {
        if self.screen == MenuScreen::HostKeybinds && self.keybind_capture.is_some() {
            return None;
        }
        input::menu_gamepad_input(
            input,
            &self.keybinds,
            &self.gamepad_settings,
            &mut self.menu_pad_nav,
        )
    }

    /// Update menu state. Returns (keep_running, launch_mission). The
    /// mouse state is the oracle control-record hit-test input; screens
    /// without control tables ignore it.
    pub(crate) fn update_menu(&mut self, input: &InputState, mouse: &cg_shell::MouseState) -> (bool, bool) {
        if self.screen == MenuScreen::Preflight {
            return self.update_preflight(input, mouse);
        }
        if self.screen == MenuScreen::Options {
            self.update_options(input);
            return (true, false);
        }
        if self.screen == MenuScreen::HostKeybinds {
            self.update_host_keybinds(input);
            return (true, false);
        }
        if self.screen == MenuScreen::Multiplayer {
            self.update_multiplayer(input);
            return (true, false);
        }
        if self.screen == MenuScreen::Credits {
            self.update_credits(input);
            return (true, false);
        }
        if let MenuScreen::Script(record_name) = self.screen.clone() {
            return self.update_script_menu(&record_name, input);
        }
        let (_, items) = self.items();
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.selected = (self.selected + items.len() - 1) % items.len();
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.selected = (self.selected + 1) % items.len();
        }
        if input::action_edge(input, &self.keybinds, MENU_BACK) {
            self.back();
            return (true, false);
        }
        if !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return (true, false);
        }
        let screen = self.screen.clone();
        match (screen, self.selected) {
            (MenuScreen::Script(_), _) => {
                unreachable!("script screens return before prototype update")
            }
            (MenuScreen::Main, 0) => self.screen = MenuScreen::PilotRoster,
            (MenuScreen::Main, 1) => self.enter_options(Some(MenuScreen::Main)),
            (MenuScreen::Main, 2) => return (false, false),
            (MenuScreen::PilotRoster, index) if index < PILOT_SLOTS => {
                // Oracle slot selection: the chosen pilot becomes the active
                // career whose grid/stats drive the campaign menus. The
                // name-edit line editor (DEL on the oracle roster) is a
                // separate milestone; selection alone is wired here.
                self.save_files.career.selected_pilot = index as u32;
                self.screen = MenuScreen::DutyRoster;
            }
            (MenuScreen::DutyRoster, 0) => self.screen = MenuScreen::Training,
            (MenuScreen::Training, index) if index < self.training_missions.len() => {
                // Oracle mission-line activation: the line's lowercase token
                // falls through the dispatcher to the generic launcher, which
                // copies it into the asset-name templates. Here the token is
                // threaded into host state; preflight and launch consume it.
                self.mission_token = self.training_missions[index].clone();
                self.enter_preflight(None);
            }
            (_, _) => self.back(),
        }
        self.selected = 0;
        (true, false)
    }

    pub(crate) fn draw_menu(&self, out: &mut [u8]) {
        if self.screen == MenuScreen::Preflight {
            self.draw_preflight(out);
            return;
        }
        if self.screen == MenuScreen::Options {
            self.draw_options(out);
            return;
        }
        if self.screen == MenuScreen::HostKeybinds {
            self.draw_host_keybinds(out);
            return;
        }
        if self.screen == MenuScreen::Multiplayer {
            self.draw_multiplayer(out);
            return;
        }
        if self.screen == MenuScreen::Credits {
            self.draw_credits(out);
            return;
        }
        if let MenuScreen::Script(record_name) = &self.screen {
            self.draw_script_menu(out, &record_name.clone());
            return;
        }
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 8, 8, 304, 184, 0);
        fill_rect(out, 320, 200, 10, 10, 300, 28, 6);
        let (title, items) = self.items();
        draw_centered(out, 320, 200, title, 18, 2, 4);
        draw_centered(out, 320, 200, "CLEAN ROOM REIMPLEMENTATION", 42, 1, 2);
        // The ten-slot pilot roster carries more lines than the default
        // 18-pixel spacing fits above the footer; tall lists pack tighter
        // and start higher. Prototype layout only - the FONTMGR interpreter
        // owns the oracle's centered vertical bounds when it lands.
        let tall = items.len() > 7;
        let base_y = if tall { 56 } else { 78 };
        let spacing = if tall { 11 } else { 18 };
        for (i, item) in items.iter().enumerate() {
            let y = (base_y + i * spacing) as i32;
            // Labels route through the FONTMGR escape stripper: prototype
            // labels carry no escapes so this is behavior-preserving, but the
            // interpreter's render seam is established here rather than in a
            // future rewrite.
            let label = fontmgr::strip_escapes(item);
            if i == self.selected {
                fill_rect(out, 320, 200, 82, y - 3, 156, 14, 2);
                draw_centered(out, 320, 200, &label, y, 2, 4);
            } else {
                draw_centered(out, 320, 200, &label, y, 2, 1);
            }
        }
        draw_centered(
            out,
            320,
            200,
            "ARROWS SELECT  ENTER ACCEPT  ESC BACK",
            178,
            1,
            2,
        );
        if let Some(mnu) = self.mnu.as_ref() {
            // Evidence that the FONTMGR table load is live: the parsed retail
            // script's record count. The full interpreter replaces the
            // prototype screens entirely; until then the tables are parsed
            // and validated but not yet the driver.
            let footer = format!("FONTMGR {} RECORDS LOADED", mnu.records.len());
            draw_centered(out, 320, 200, &footer, 190, 1, 2);
        }
    }
}
