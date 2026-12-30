use super::*;

impl GameApp {
    // ---- options screen --------------------------------------------------
    //
    // The host Options page aggregates the safe subset of the in-flight
    // escape-menu settings - the BAR2 audio rows, BAR6 video rows, BAR4
    // flight assists, BAR3 control inversions, and the keybind editor -
    // plus the `[enhancements]` toggles. Mission-only actions (restart,
    // quit, save objects, win flag) are deliberately absent: they have no
    // meaning outside a running mission. Every row edits the same state
    // BAR0 writes, so there is exactly one copy of each setting.

    /// Row ids consumed by `adjust_options_row` - stable across pages so
    /// the edit logic stays a single flat match.
    const OPTION_SOUND_VOLUME: usize = 0;
    const OPTION_MENU_MUSIC: usize = 1;
    const OPTION_IN_GAME_MUSIC: usize = 2;
    const OPTION_RESOLUTION: usize = 3;
    const OPTION_FULLSCREEN: usize = 4;
    const OPTION_GAMMA: usize = 5;
    const OPTION_FLIGHT_MODEL: usize = 6;
    const OPTION_HOVER_HOLD: usize = 7;
    const OPTION_VERTICAL_STAB: usize = 8;
    const OPTION_OVERTORQUE: usize = 9;
    const OPTION_FANTAIL: usize = 10;
    const OPTION_CYCLIC_LIMIT: usize = 11;
    const OPTION_INVERT_PITCH: usize = 12;
    const OPTION_INVERT_ROLL: usize = 13;
    const OPTION_INVERT_YAW: usize = 14;
    const OPTION_ENHANCED_ROCKETS: usize = 15;
    const OPTION_ENHANCED_CANNON: usize = 16;
    const OPTION_TERRAIN_DISTANCE: usize = 17;
    const OPTION_OBJECT_DISTANCE: usize = 18;
    const OPTION_SHOW_FPS: usize = 19;
    const OPTION_RENDERER: usize = 20;
    const OPTION_GPU_MSAA: usize = 21;
    const OPTION_GPU_FXAA: usize = 22;
    const OPTION_AIRCRAFT_SELECTION: usize = 23;
    const OPTION_ENHANCED_HELLFIRES: usize = 24;
    const OPTION_PAD_INVERT_COLLECTIVE: usize = 25;
    const OPTION_PAD_DEADZONE: usize = 26;
    const OPTION_PAD_SENSITIVITY: usize = 27;
    const OPTION_PAD_PITCH_SENSITIVITY: usize = 28;
    const OPTION_PAD_ROLL_SENSITIVITY: usize = 29;
    const OPTION_PAD_YAW_SENSITIVITY: usize = 30;
    const OPTION_PAD_ENDPOINT_MARGIN: usize = 31;
    const OPTION_PAD_COLLECTIVE_RATE: usize = 32;
    const OPTION_ROCKET_BURST_MODE: usize = 33;
    /// First row id of the Gameplay Tuning editors. Row ids encode
    /// `side_index * 16 + field` where field 0/1/2 are the health/range/
    /// ammo percentages and 3..=9 are the weapon-category toggles in
    /// `weapon_toggle::LABELS` order.
    const OPTION_TUNING_BASE: usize = 100;
    const TUNING_SIDE_STRIDE: usize = 16;

    /// Options entry point shared by the MAIN record's injected `OPTS` row
    /// and the prototype Main screen. The file is authoritative: every
    /// host-owned setting is re-read on entry so edits made by BAR0 in a
    /// mission or by hand are picked up.
    pub(crate) fn enter_options(&mut self, return_screen: Option<MenuScreen>) {
        let config = config_store::load_config();
        self.keybinds = input::unified_keybinds(config.as_ref());
        self.gamepad_settings = input::GamepadSettings::from_config(config.as_ref());
        self.menu_map_free_pan = config
            .as_ref()
            .is_some_and(|config| config.bool_or("menu", "map_free_pan", false));
        self.flight_tuning = FlightTuning::from_config(config.as_ref());
        self.enhancements = config_store::EnhancementSettings::from_config(config.as_ref());
        self.show_fps = config
            .as_ref()
            .is_some_and(|config| config.bool_or("video", config_store::SHOW_FPS_KEY, false));
        self.gameplay_tuning = config_store::tuning_from_config(config.as_ref());
        self.configured_resolution =
            configured_file_resolution().unwrap_or(self.configured_resolution);
        self.options_return = return_screen;
        self.screen = MenuScreen::Options;
        self.options_page = OptionsPage::Hub;
        self.options_selected = 0;
        self.selected = 0;
        self.notice = None;
    }

    /// Selectable entries of the current Options page, in draw order. The
    /// hub lists one row per section; each section page lists its value
    /// rows followed by Back.
    pub(crate) fn options_entries(&self) -> Vec<(String, OptionsEntry)> {
        let adjust = OptionsEntry::Adjust;
        match self.options_page {
            OptionsPage::Hub => vec![
                (
                    "Sound & Music".to_string(),
                    OptionsEntry::Page(OptionsPage::SoundMusic),
                ),
                ("Video".to_string(), OptionsEntry::Page(OptionsPage::Video)),
                (
                    "Flight Assists".to_string(),
                    OptionsEntry::Page(OptionsPage::Flight),
                ),
                (
                    "Controls".to_string(),
                    OptionsEntry::Page(OptionsPage::Controls),
                ),
                ("Edit Key Bindings".to_string(), OptionsEntry::KeyBinds),
                (
                    "Enhancements".to_string(),
                    OptionsEntry::Page(OptionsPage::Enhancements),
                ),
                (
                    "Gameplay Tuning".to_string(),
                    OptionsEntry::Page(OptionsPage::Tuning),
                ),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::Tuning => vec![
                (
                    "Player".to_string(),
                    OptionsEntry::Page(OptionsPage::TuningGroup(cg_core::sim::TuningSide::Player)),
                ),
                (
                    "Allies".to_string(),
                    OptionsEntry::Page(OptionsPage::TuningGroup(cg_core::sim::TuningSide::Allies)),
                ),
                (
                    "Enemies".to_string(),
                    OptionsEntry::Page(OptionsPage::TuningGroup(cg_core::sim::TuningSide::Enemies)),
                ),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::TuningGroup(side) => {
                let side_index = cg_core::sim::TuningSide::ALL
                    .iter()
                    .position(|candidate| *candidate == side)
                    .unwrap_or(0);
                let row = |field: usize| {
                    adjust(Self::OPTION_TUNING_BASE + side_index * Self::TUNING_SIDE_STRIDE + field)
                };
                let mut entries = vec![
                    ("Health %".to_string(), row(0)),
                    ("Range %".to_string(), row(1)),
                    ("Ammo %".to_string(), row(2)),
                ];
                for (index, (_, label)) in cg_core::sim::weapon_toggle::LABELS.iter().enumerate() {
                    entries.push((label.to_string(), row(3 + index)));
                }
                entries.push(("Back".to_string(), OptionsEntry::Back));
                entries
            }
            OptionsPage::SoundMusic => vec![
                ("Sound Volume".to_string(), adjust(Self::OPTION_SOUND_VOLUME)),
                ("Menu Music".to_string(), adjust(Self::OPTION_MENU_MUSIC)),
                ("In-Game Music".to_string(), adjust(Self::OPTION_IN_GAME_MUSIC)),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::Video => vec![
                ("Resolution".to_string(), adjust(Self::OPTION_RESOLUTION)),
                ("Full Screen".to_string(), adjust(Self::OPTION_FULLSCREEN)),
                ("Gamma".to_string(), adjust(Self::OPTION_GAMMA)),
                ("Show FPS".to_string(), adjust(Self::OPTION_SHOW_FPS)),
                (
                    "Terrain Distance".to_string(),
                    adjust(Self::OPTION_TERRAIN_DISTANCE),
                ),
                (
                    "Object Detail/Dist".to_string(),
                    adjust(Self::OPTION_OBJECT_DISTANCE),
                ),
                (
                    "Renderer".to_string(),
                    adjust(Self::OPTION_RENDERER),
                ),
                ("GPU MSAA".to_string(), adjust(Self::OPTION_GPU_MSAA)),
                ("GPU FXAA".to_string(), adjust(Self::OPTION_GPU_FXAA)),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::Flight => vec![
                ("Flight Model".to_string(), adjust(Self::OPTION_FLIGHT_MODEL)),
                ("Hover Hold".to_string(), adjust(Self::OPTION_HOVER_HOLD)),
                ("Vertical Stab".to_string(), adjust(Self::OPTION_VERTICAL_STAB)),
                ("Overtorque Limit".to_string(), adjust(Self::OPTION_OVERTORQUE)),
                ("Fantail Mixing".to_string(), adjust(Self::OPTION_FANTAIL)),
                ("Cyclic Limit".to_string(), adjust(Self::OPTION_CYCLIC_LIMIT)),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            // One unified control-tuning page: the shared inversion flags
            // cover every input device, and the analog rows below them are
            // the `[gamepad]` section's device-response tuning. There is no
            // enable row - a written binding is the enablement.
            OptionsPage::Controls => vec![
                ("Reverse Pitch".to_string(), adjust(Self::OPTION_INVERT_PITCH)),
                ("Reverse Roll".to_string(), adjust(Self::OPTION_INVERT_ROLL)),
                ("Reverse Yaw".to_string(), adjust(Self::OPTION_INVERT_YAW)),
                (
                    "Reverse Collective".to_string(),
                    adjust(Self::OPTION_PAD_INVERT_COLLECTIVE),
                ),
                ("Deadzone".to_string(), adjust(Self::OPTION_PAD_DEADZONE)),
                (
                    "Sensitivity".to_string(),
                    adjust(Self::OPTION_PAD_SENSITIVITY),
                ),
                (
                    "Pitch Sensitivity".to_string(),
                    adjust(Self::OPTION_PAD_PITCH_SENSITIVITY),
                ),
                (
                    "Roll Sensitivity".to_string(),
                    adjust(Self::OPTION_PAD_ROLL_SENSITIVITY),
                ),
                (
                    "Yaw Sensitivity".to_string(),
                    adjust(Self::OPTION_PAD_YAW_SENSITIVITY),
                ),
                (
                    "Endpoint Margin".to_string(),
                    adjust(Self::OPTION_PAD_ENDPOINT_MARGIN),
                ),
                (
                    "Collective Rate".to_string(),
                    adjust(Self::OPTION_PAD_COLLECTIVE_RATE),
                ),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::Enhancements => vec![
                (
                    "Enhanced Rockets".to_string(),
                    adjust(Self::OPTION_ENHANCED_ROCKETS),
                ),
                (
                    "Rocket Burst".to_string(),
                    adjust(Self::OPTION_ROCKET_BURST_MODE),
                ),
                (
                    "Enhanced Cannon".to_string(),
                    adjust(Self::OPTION_ENHANCED_CANNON),
                ),
                (
                    "Enhanced Hellfires".to_string(),
                    adjust(Self::OPTION_ENHANCED_HELLFIRES),
                ),
                (
                    "Aircraft Selection".to_string(),
                    adjust(Self::OPTION_AIRCRAFT_SELECTION),
                ),
                ("Back".to_string(), OptionsEntry::Back),
            ],
        }
    }

    /// Whether a value row can be adjusted in the current presentation
    /// configuration. GPU AA rows remain visible while the CPU renderer is
    /// selected, but render dim and reject activation.
    fn options_row_enabled(&self, row: usize) -> bool {
        match row {
            Self::OPTION_GPU_MSAA => {
                self.enhancements.renderer_mode == config_store::RendererMode::Gpu
                    && (self.gpu_capabilities.msaa_2x || self.gpu_capabilities.msaa_4x)
            }
            Self::OPTION_GPU_FXAA => {
                self.enhancements.renderer_mode == config_store::RendererMode::Gpu
            }
            _ => true,
        }
    }

    /// Current state text for a value row, or `None` for navigation rows.
    pub(crate) fn options_adjust_state(&self, row: usize) -> Option<String> {
        let on_off_label = |value: bool| if value { "ON" } else { "OFF" };
        Some(match row {
            Self::OPTION_SOUND_VOLUME => self.save_files.prefs.sound_volume_index().to_string(),
            Self::OPTION_MENU_MUSIC => self.save_files.prefs.menu_music_index().to_string(),
            Self::OPTION_IN_GAME_MUSIC => self.save_files.prefs.in_game_music_index().to_string(),
            Self::OPTION_RESOLUTION => format!(
                "{}X{}",
                self.configured_resolution.0, self.configured_resolution.1
            ),
            Self::OPTION_FULLSCREEN => on_off_label(bar0::fullscreen_requested()).to_string(),
            Self::OPTION_GAMMA => bar0::gamma_index().to_string(),
            Self::OPTION_SHOW_FPS => on_off_label(self.show_fps).to_string(),
            Self::OPTION_FLIGHT_MODEL => {
                if self.flight_tuning.flight_model == FlightModel::Advanced {
                    "ADVANCED"
                } else {
                    "EASY"
                }
                .to_string()
            }
            Self::OPTION_HOVER_HOLD => on_off_label(self.flight_tuning.assists.hover_hold).to_string(),
            Self::OPTION_VERTICAL_STAB => {
                on_off_label(self.flight_tuning.assists.vertical_stabilizer).to_string()
            }
            Self::OPTION_OVERTORQUE => {
                on_off_label(self.flight_tuning.assists.limit_collective_overtorque).to_string()
            }
            Self::OPTION_FANTAIL => {
                on_off_label(self.flight_tuning.assists.fantail_mix_cyclic).to_string()
            }
            Self::OPTION_CYCLIC_LIMIT => {
                on_off_label(self.flight_tuning.assists.limit_cyclic_range).to_string()
            }
            Self::OPTION_INVERT_PITCH => on_off_label(self.keybinds.invert_pitch).to_string(),
            Self::OPTION_INVERT_ROLL => on_off_label(self.keybinds.invert_roll).to_string(),
            Self::OPTION_INVERT_YAW => on_off_label(self.keybinds.invert_yaw).to_string(),
            Self::OPTION_PAD_INVERT_COLLECTIVE => {
                on_off_label(self.gamepad_settings.invert_collective).to_string()
            }
            Self::OPTION_PAD_DEADZONE => {
                format!("{}%", config_store::percent_text(self.gamepad_settings.deadzone))
            }
            Self::OPTION_PAD_SENSITIVITY => {
                format!("{}%", config_store::percent_text(self.gamepad_settings.sensitivity))
            }
            Self::OPTION_PAD_PITCH_SENSITIVITY => {
                format!("{}%", config_store::percent_text(self.gamepad_settings.pitch_sensitivity))
            }
            Self::OPTION_PAD_ROLL_SENSITIVITY => {
                format!("{}%", config_store::percent_text(self.gamepad_settings.roll_sensitivity))
            }
            Self::OPTION_PAD_YAW_SENSITIVITY => {
                format!("{}%", config_store::percent_text(self.gamepad_settings.yaw_sensitivity))
            }
            Self::OPTION_PAD_ENDPOINT_MARGIN => format!(
                "{}%",
                config_store::percent_text(self.gamepad_settings.collective_endpoint_margin)
            ),
            Self::OPTION_PAD_COLLECTIVE_RATE => {
                self.gamepad_settings.collective_rate.to_string()
            }
            Self::OPTION_ENHANCED_ROCKETS => on_off_label(self.enhancements.enhanced_rockets).to_string(),
            Self::OPTION_ROCKET_BURST_MODE => {
                self.enhancements.rocket_burst_mode.label().to_string()
            }
            Self::OPTION_ENHANCED_CANNON => on_off_label(self.enhancements.enhanced_cannon).to_string(),
            Self::OPTION_ENHANCED_HELLFIRES => {
                on_off_label(self.enhancements.enhanced_hellfires).to_string()
            }
            Self::OPTION_AIRCRAFT_SELECTION => {
                on_off_label(self.enhancements.allow_aircraft_selection).to_string()
            }
            Self::OPTION_TERRAIN_DISTANCE => {
                render_distance_level_label(self.enhancements.terrain_distance_level).to_string()
            }
            Self::OPTION_OBJECT_DISTANCE => {
                render_distance_level_label(self.enhancements.object_distance_level).to_string()
            }
            Self::OPTION_RENDERER => self.enhancements.renderer_mode.label().to_string(),
            Self::OPTION_GPU_MSAA => self
                .enhancements
                .gpu_msaa
                .supported_fallback(
                    self.gpu_capabilities.msaa_2x,
                    self.gpu_capabilities.msaa_4x,
                )
                .label()
                .to_string(),
            Self::OPTION_GPU_FXAA => on_off_label(self.enhancements.gpu_fxaa).to_string(),
            row if row >= Self::OPTION_TUNING_BASE => {
                let Some((side, field)) = self.tuning_row_target(row) else {
                    return None;
                };
                let group = self.gameplay_tuning.group(side);
                match field {
                    0 => format!("{}%", group.health_percent),
                    1 => format!("{}%", group.range_percent),
                    2 => format!("{}%", group.ammo_percent),
                    3..=9 => {
                        let bit = cg_core::sim::weapon_toggle::LABELS[field - 3].0;
                        // ON means the weapon fires; a suppressed category
                        // reads OFF so the toggle direction is obvious.
                        on_off_label(!group.weapon_disabled(bit)).to_string()
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    /// Generated record body for the current Options page in the retail
    /// `>MULT<`-family idiom: centered orange title, `|<|-` separator,
    /// two-space-indented `|g` items carrying their state in `|b` (value
    /// rows) or standing alone (navigation rows), a `|w` Back row, and the
    /// footer hint. Row tuples carry the page-local entry index so the
    /// oracle highlight tracks `options_selected` directly.
    pub(crate) fn options_record_lines(&self) -> Vec<(String, Option<usize>)> {
        let title = match self.options_page {
            OptionsPage::Hub => "Options",
            OptionsPage::SoundMusic => "Sound & Music",
            OptionsPage::Video => "Video",
            OptionsPage::Flight => "Flight Assists",
            OptionsPage::Controls => "Controls",
            OptionsPage::Enhancements => "Enhancements",
            OptionsPage::Tuning => "Gameplay Tuning",
            OptionsPage::TuningGroup(side) => side.label(),
        };
        let mut rows: Vec<(String, Option<usize>)> =
            vec![(format!("|.|1|o{title}"), None), ("|<|-".to_string(), None)];
        if self.options_page == OptionsPage::Enhancements {
            rows.push((
                "|.|0|dNon-oracle presets; stock is the default".to_string(),
                None,
            ));
        }
        if self.options_page == OptionsPage::Video {
            rows.push((
                "|.|0|dGPU renderer preferred; distances extend stock range".to_string(),
                None,
            ));
        }
        if matches!(
            self.options_page,
            OptionsPage::Tuning | OptionsPage::TuningGroup(_)
        ) {
            rows.push((
                "|.|0|d100% = stock; steps of 25%; OFF = weapon suppressed".to_string(),
                None,
            ));
        }
        for (index, (label, entry)) in self.options_entries().iter().enumerate() {
            let line = match entry {
                OptionsEntry::Adjust(row) => {
                    let state = self.options_adjust_state(*row).unwrap_or_default();
                    if self.options_row_enabled(*row) {
                        format!("  |g{label:<24}|b{state}")
                    } else {
                        format!("  |d{label:<24}|d{state}")
                    }
                }
                OptionsEntry::Back => "  |wBack".to_string(),
                _ => format!("  |g{label}"),
            };
            rows.push((line, Some(index)));
        }
        rows.push((
            "|.|0|rLEFT RIGHT CHANGE  ENTER SELECT  ESC BACK".to_string(),
            None,
        ));
        rows
    }

    /// Keep the live FONTMGR variable bank and the menu-music sink coherent
    /// with the preference image after a BAR2-style volume write - the same
    /// sync the mission-unwind drain performs for in-flight edits.
    pub(crate) fn sync_menu_audio_vars(&mut self) {
        self.menu_vars
            .set("G", self.save_files.prefs.sound_volume_index());
        self.menu_vars
            .set("M", self.save_files.prefs.in_game_music_index());
        self.menu_vars
            .set("GA", self.save_files.prefs.menu_music_index());
        if let Some(sink) = self.menu_music_sink.as_ref() {
            sink.set_volume(self.frontend_digitized_music_gain());
        }
    }

    pub(crate) fn persist_enhancement_settings(&mut self) {
        if let Err(error) = config_store::persist_enhancements(&self.enhancements) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
    }

    /// Persist the live `[gamepad]` settings after a Controls-page edit.
    /// Missions re-read the file at setup, so the write is the whole
    /// application contract - identical to the keybind editor's.
    pub(crate) fn persist_gamepad(&mut self) {
        if let Err(error) = config_store::persist_gamepad_settings(&self.gamepad_settings) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
    }

    /// Step one sensitivity value on its five-percent grid. Stepping the
    /// grid position directly keeps every value exactly representable -
    /// the 200% default is grid position 40.
    fn step_sensitivity(current: f32, forward: bool) -> f32 {
        let steps = (current * 20.0).round() as i32;
        let next = (if forward { steps + 1 } else { steps - 1 }).clamp(1, 80);
        next as f32 / 20.0
    }

    pub(crate) fn adjust_options_row(&mut self, row: usize, forward: bool) {
        if !self.options_row_enabled(row) {
            return;
        }
        match row {
            Self::OPTION_SOUND_VOLUME => {
                self.save_files.prefs.cycle_sound_volume(forward);
                self.sync_menu_audio_vars();
                self.persist();
            }
            Self::OPTION_MENU_MUSIC => {
                self.save_files.prefs.cycle_menu_music(forward);
                self.sync_menu_audio_vars();
                self.persist();
            }
            Self::OPTION_IN_GAME_MUSIC => {
                self.save_files.prefs.cycle_in_game_music(forward);
                self.sync_menu_audio_vars();
                self.persist();
            }
            Self::OPTION_RESOLUTION => self.cycle_configured_resolution(forward),
            // BAR6's runtime video-variable bank is process-global and not a
            // persisted preference: the same atomics the in-flight VIDEO
            // submenu writes, applied live to the frontend palette/window.
            Self::OPTION_FULLSCREEN => {
                bar0::apply_video_variable(bar0::PauseCommand::ToggleFullScreen);
            }
            Self::OPTION_GAMMA => {
                bar0::apply_video_variable(bar0::PauseCommand::AdjustGamma(forward));
            }
            Self::OPTION_SHOW_FPS => {
                self.show_fps = !self.show_fps;
                if let Err(error) = config_store::persist_show_fps(self.show_fps) {
                    self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
                } else {
                    self.notice = None;
                }
            }
            Self::OPTION_FLIGHT_MODEL => {
                self.flight_tuning.flight_model = match self.flight_tuning.flight_model {
                    FlightModel::Easy => FlightModel::Advanced,
                    FlightModel::Advanced => FlightModel::Easy,
                };
                self.persist_host_controls();
            }
            Self::OPTION_HOVER_HOLD => {
                self.flight_tuning.assists.hover_hold = !self.flight_tuning.assists.hover_hold;
                self.persist_host_controls();
            }
            Self::OPTION_VERTICAL_STAB => {
                self.flight_tuning.assists.vertical_stabilizer =
                    !self.flight_tuning.assists.vertical_stabilizer;
                self.persist_host_controls();
            }
            Self::OPTION_OVERTORQUE => {
                self.flight_tuning.assists.limit_collective_overtorque =
                    !self.flight_tuning.assists.limit_collective_overtorque;
                self.persist_host_controls();
            }
            Self::OPTION_FANTAIL => {
                self.flight_tuning.assists.fantail_mix_cyclic =
                    !self.flight_tuning.assists.fantail_mix_cyclic;
                self.persist_host_controls();
            }
            Self::OPTION_CYCLIC_LIMIT => {
                self.flight_tuning.assists.limit_cyclic_range =
                    !self.flight_tuning.assists.limit_cyclic_range;
                self.persist_host_controls();
            }
            Self::OPTION_INVERT_PITCH => {
                self.keybinds.invert_pitch = !self.keybinds.invert_pitch;
                self.persist_host_controls();
            }
            Self::OPTION_INVERT_ROLL => {
                self.keybinds.invert_roll = !self.keybinds.invert_roll;
                self.persist_host_controls();
            }
            Self::OPTION_INVERT_YAW => {
                self.keybinds.invert_yaw = !self.keybinds.invert_yaw;
                self.persist_host_controls();
            }
            Self::OPTION_PAD_INVERT_COLLECTIVE => {
                self.gamepad_settings.invert_collective = !self.gamepad_settings.invert_collective;
                self.persist_gamepad();
            }
            Self::OPTION_PAD_DEADZONE => {
                // Step the percent grid directly so float drift never
                // strays off the quarter-percent positions; the oracle
                // 6.25 default sits exactly on the grid.
                let steps = (self.gamepad_settings.deadzone * 400.0).round() as i32;
                let next = (if forward { steps + 1 } else { steps - 1 }).clamp(0, 360);
                self.gamepad_settings.deadzone = next as f32 / 400.0;
                self.persist_gamepad();
            }
            Self::OPTION_PAD_SENSITIVITY => {
                self.gamepad_settings.sensitivity =
                    Self::step_sensitivity(self.gamepad_settings.sensitivity, forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_PITCH_SENSITIVITY => {
                self.gamepad_settings.pitch_sensitivity =
                    Self::step_sensitivity(self.gamepad_settings.pitch_sensitivity, forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_ROLL_SENSITIVITY => {
                self.gamepad_settings.roll_sensitivity =
                    Self::step_sensitivity(self.gamepad_settings.roll_sensitivity, forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_YAW_SENSITIVITY => {
                self.gamepad_settings.yaw_sensitivity =
                    Self::step_sensitivity(self.gamepad_settings.yaw_sensitivity, forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_ENDPOINT_MARGIN => {
                let steps = (self.gamepad_settings.collective_endpoint_margin * 100.0).round() as i32;
                let next = (if forward { steps + 1 } else { steps - 1 }).clamp(0, 45);
                self.gamepad_settings.collective_endpoint_margin = next as f32 / 100.0;
                self.persist_gamepad();
            }
            Self::OPTION_PAD_COLLECTIVE_RATE => {
                let rate = self.gamepad_settings.collective_rate;
                self.gamepad_settings.collective_rate =
                    (if forward { rate + 1 } else { rate - 1 }).clamp(1, 64);
                self.persist_gamepad();
            }
            Self::OPTION_ENHANCED_ROCKETS => {
                self.enhancements.enhanced_rockets = !self.enhancements.enhanced_rockets;
                self.persist_enhancement_settings();
            }
            Self::OPTION_ROCKET_BURST_MODE => {
                self.enhancements.rocket_burst_mode =
                    self.enhancements.rocket_burst_mode.cycle(forward);
                self.persist_enhancement_settings();
            }
            Self::OPTION_ENHANCED_CANNON => {
                self.enhancements.enhanced_cannon = !self.enhancements.enhanced_cannon;
                self.persist_enhancement_settings();
            }
            Self::OPTION_ENHANCED_HELLFIRES => {
                self.enhancements.enhanced_hellfires = !self.enhancements.enhanced_hellfires;
                self.persist_enhancement_settings();
            }
            Self::OPTION_AIRCRAFT_SELECTION => {
                self.enhancements.allow_aircraft_selection =
                    !self.enhancements.allow_aircraft_selection;
                self.persist_enhancement_settings();
            }
            Self::OPTION_TERRAIN_DISTANCE => {
                let count = RENDER_DISTANCE_LEVEL_COUNT as u8;
                let level = &mut self.enhancements.terrain_distance_level;
                *level = if forward {
                    (*level + 1) % count
                } else {
                    (*level + count - 1) % count
                };
                self.persist_enhancement_settings();
            }
            Self::OPTION_OBJECT_DISTANCE => {
                let count = RENDER_DISTANCE_LEVEL_COUNT as u8;
                let level = &mut self.enhancements.object_distance_level;
                *level = if forward {
                    (*level + 1) % count
                } else {
                    (*level + count - 1) % count
                };
                self.persist_enhancement_settings();
            }
            Self::OPTION_RENDERER => {
                self.enhancements.renderer_mode =
                    self.enhancements.renderer_mode.cycle(forward);
                self.persist_enhancement_settings();
            }
            Self::OPTION_GPU_MSAA => {
                self.enhancements.gpu_msaa = self.enhancements.gpu_msaa.cycle(
                    forward,
                    self.gpu_capabilities.msaa_2x,
                    self.gpu_capabilities.msaa_4x,
                );
                self.persist_enhancement_settings();
            }
            Self::OPTION_GPU_FXAA => {
                self.enhancements.gpu_fxaa = !self.enhancements.gpu_fxaa;
                self.persist_enhancement_settings();
            }
            row if row >= Self::OPTION_TUNING_BASE => {
                self.adjust_tuning_row(row, forward);
            }
            _ => {}
        }
    }

    /// Decode an `OPTION_TUNING_BASE`-relative row id into its
    /// `(side, field)` target. Field 0/1/2 are health/range/ammo
    /// percentages; 3..=9 are weapon-category toggles.
    pub(crate) fn tuning_row_target(&self, row: usize) -> Option<(cg_core::sim::TuningSide, usize)> {
        let relative_row = row.checked_sub(Self::OPTION_TUNING_BASE)?;
        let side_index = relative_row / Self::TUNING_SIDE_STRIDE;
        let field = relative_row % Self::TUNING_SIDE_STRIDE;
        if field > 9 {
            return None;
        }
        cg_core::sim::TuningSide::ALL
            .get(side_index)
            .copied()
            .map(|tuning_side| (tuning_side, field))
    }

    /// Cycle one tuning percentage on its bounded grid. Health and range
    /// run 25..=400 step 25; ammo additionally accepts 0 (empty stores).
    pub(crate) fn cycle_tuning_percent(current: u16, allow_zero: bool, forward: bool) -> u16 {
        let min = if allow_zero {
            0
        } else {
            cg_core::sim::TUNING_PERCENT_MIN
        };
        let values: Vec<u16> = (min..=cg_core::sim::TUNING_PERCENT_MAX)
            .step_by(cg_core::sim::TUNING_PERCENT_STEP as usize)
            .collect();
        let position = values.iter().position(|percent| *percent == current).unwrap_or(0);
        let count = values.len();
        values[(position + if forward { 1 } else { count - 1 }) % count]
    }

    pub(crate) fn adjust_tuning_row(&mut self, row: usize, forward: bool) {
        let Some((side, field)) = self.tuning_row_target(row) else {
            return;
        };
        {
            let group = self.gameplay_tuning.group_mut(side);
            match field {
                0 => {
                    group.health_percent =
                        Self::cycle_tuning_percent(group.health_percent, false, forward);
                }
                1 => {
                    group.range_percent =
                        Self::cycle_tuning_percent(group.range_percent, false, forward);
                }
                2 => {
                    group.ammo_percent =
                        Self::cycle_tuning_percent(group.ammo_percent, true, forward);
                }
                3..=9 => {
                    let bit = cg_core::sim::weapon_toggle::LABELS[field - 3].0;
                    group.disabled_weapons ^= bit;
                }
                _ => return,
            }
        }
        if let Err(error) = config_store::persist_tuning(&self.gameplay_tuning) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
    }

    /// ESC contract for the Options screen: sub-pages step back to the
    /// hub first; the hub itself leaves through `options_return`.
    /// Tuning group editors return to the group picker first.
    pub(crate) fn options_back(&mut self) {
        match self.options_page {
            OptionsPage::TuningGroup(_) => {
                self.options_page = OptionsPage::Tuning;
                self.options_selected = 0;
            }
            OptionsPage::Hub => self.back(),
            _ => {
                self.options_page = OptionsPage::Hub;
                self.options_selected = 0;
            }
        }
    }

    pub(crate) fn update_options(&mut self, input_state: &InputState) {
        let entries = self.options_entries();
        let count = entries.len().max(1);
        if input::action_edge(input_state, &self.keybinds, MENU_UP) {
            self.options_selected = (self.options_selected + count - 1) % count;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_DOWN) {
            self.options_selected = (self.options_selected + 1) % count;
        }
        if input::action_edge(input_state, &self.keybinds, MENU_BACK) {
            self.options_back();
            return;
        }
        let entry = entries.get(self.options_selected).map(|(_, entry)| *entry);
        let left = input::action_edge(input_state, &self.keybinds, MENU_LEFT);
        let right = input::action_edge(input_state, &self.keybinds, MENU_RIGHT);
        if (left || right) && matches!(entry, Some(OptionsEntry::Adjust(_))) {
            if let Some(OptionsEntry::Adjust(row)) = entry {
                self.adjust_options_row(row, right);
            }
        }
        if !input::action_edge(input_state, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        match entry {
            Some(OptionsEntry::Page(page)) => {
                self.options_page = page;
                self.options_selected = 0;
            }
            Some(OptionsEntry::KeyBinds) => {
                self.keybinds_return = MenuScreen::Options;
                self.screen = MenuScreen::HostKeybinds;
                self.keybind_selected = 0;
                self.keybind_capture = None;
                self.keybind_capture_modifier = None;
                self.notice = None;
            }
            Some(OptionsEntry::Back) => self.options_back(),
            Some(OptionsEntry::Adjust(row)) => self.adjust_options_row(row, true),
            None => {}
        }
    }

    /// Native 640×480 Options render - the generated record goes through the
    /// same frame/span renderer the script records and multiplayer screen
    /// use, so chrome, text ramps, and the selection box match the retail
    /// menu family.
    pub(crate) fn draw_options_native(&self, out: &mut [u8]) {
        let rows = self.options_record_lines();
        let lines = self.expand_generated_lines(&rows);
        self.draw_native_menu_lines(out, &lines, [b'<', 0], self.options_selected);
    }

    pub(crate) fn draw_options(&self, out: &mut [u8]) {
        if out.len() == 640 * 480 {
            self.draw_options_native(out);
            return;
        }
        // 320×200 fallback surface, matching the other host screens.
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 8, 8, 304, 184, 0);
        fill_rect(out, 320, 200, 10, 10, 300, 25, 6);
        let title = match self.options_page {
            OptionsPage::Hub => "OPTIONS",
            OptionsPage::SoundMusic => "SOUND & MUSIC",
            OptionsPage::Video => "VIDEO",
            OptionsPage::Flight => "FLIGHT ASSISTS",
            OptionsPage::Controls => "CONTROLS",
            OptionsPage::Enhancements => "ENHANCEMENTS",
            OptionsPage::Tuning => "GAMEPLAY TUNING",
            OptionsPage::TuningGroup(side) => match side {
                cg_core::sim::TuningSide::Player => "TUNING: PLAYER",
                cg_core::sim::TuningSide::Allies => "TUNING: ALLIES",
                cg_core::sim::TuningSide::Enemies => "TUNING: ENEMIES",
            },
        };
        draw_centered(out, 320, 200, title, 17, 1, 4);
        let record_rows = self.options_record_lines();
        let item_rows: Vec<&(String, Option<usize>)> = record_rows
            .iter()
            .filter(|(_, item)| item.is_some())
            .collect();
        // Long pages tighten the row pitch rather than clipping off the
        // 200-line surface; short pages keep the airy 13-pixel default.
        let pitch = if item_rows.is_empty() {
            13
        } else {
            (140 / item_rows.len() as i32).min(13)
        };
        for (screen_row, (label, item)) in item_rows.iter().enumerate() {
            let y = 36 + screen_row as i32 * pitch;
            if *item == Some(self.options_selected) {
                fill_rect(out, 320, 200, 40, y - 2, 240, 9, 2);
            }
            let color = if *item == Some(self.options_selected) {
                4
            } else {
                1
            };
            let text = fontmgr::strip_escapes(label);
            draw_centered(out, 320, 200, &text, y, 1, color);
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
}
