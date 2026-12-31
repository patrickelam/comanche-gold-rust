use super::*;

fn menu_upper_short(text: &str, width: usize) -> String {
    let text: String = text
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                ch.to_ascii_uppercase()
            } else {
                ' '
            }
        })
        .collect();
    if text.chars().count() > width {
        let mut shortened: String = text.chars().take(width.saturating_sub(1)).collect();
        shortened.push('.');
        shortened
    } else {
        text
    }
}

fn canonical_path(path: &std::path::Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    left == right || canonical_path(left) == canonical_path(right)
}

fn relative_config_value(path: &std::path::Path, base_dir: &std::path::Path) -> Option<String> {
    let path = canonical_path(path);
    let base_dir = canonical_path(base_dir);
    let path_components: Vec<_> = path.components().collect();
    let base_components: Vec<_> = base_dir.components().collect();
    let common = path_components
        .iter()
        .zip(base_components.iter())
        .take_while(|(path_component, base_component)| path_component == base_component)
        .count();
    let mut relative = PathBuf::new();
    for component in &base_components[common..] {
        if !matches!(component, std::path::Component::Normal(_)) {
            return None;
        }
        relative.push("..");
    }
    for component in &path_components[common..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        None
    } else {
        Some(relative.to_string_lossy().into_owned())
    }
}

fn camera_mode_menu_label(mode: u8) -> String {
    let name = crate::camera::MODE_TABLE[mode as usize].name;
    let base = name.split_once(' ').map(|(_, base)| base).unwrap_or(name);
    let label = format!("{base} #{mode:02}");
    label.chars().take(24).collect()
}

fn soundbank_label(path: &std::path::Path) -> String {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let text = path
        .parent()
        .and_then(|parent| parent.file_name())
        .map(|parent| format!("{}/{}", parent.to_string_lossy(), file))
        .unwrap_or(file);
    let kind = crate::music_audio::soundbank_kind_label_for_path(path);
    let extension_matches = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(kind));
    let text = if extension_matches {
        text
    } else {
        format!("{text} {kind}")
    };
    menu_upper_short(&text, 20)
}

fn collect_soundbank_candidates(
    config: Option<&cg_core::Config>,
    base_dir: &std::path::Path,
    selection: Option<&str>,
) -> Vec<SoundbankMenuCandidate> {
    let selected_path = selection.map(|value| config_store::resolve_config_relative_path(base_dir, value));
    let process_paths = config_store::process_paths();
    let mut dirs = vec![
        process_paths.executable_dir.clone(),
        process_paths.working_dir.clone(),
    ];
    if let Some(asset_dir) = config_store::configured_asset_dir(config, base_dir) {
        dirs.push(asset_dir);
    }
    if let Some(parent) = selected_path.as_ref().and_then(|path| path.parent()) {
        dirs.push(parent.to_path_buf());
    }
    let mut seen_dirs = std::collections::HashSet::new();
    dirs.retain(|dir| seen_dirs.insert(canonical_path(dir)));

    let mut paths = crate::music_audio::existing_soundbank_paths();
    for dir in dirs {
        paths.extend(crate::music_audio::soundbanks_in_dir(&dir));
    }

    let mut seen_paths = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for path in paths {
        let key = canonical_path(&path);
        if !seen_paths.insert(key.clone()) {
            continue;
        }
        let selected = selected_path
            .as_ref()
            .is_some_and(|selected_path| same_path(selected_path, &key));
        let value = if selected {
            selection.expect("selected soundbank value").to_string()
        } else {
            relative_config_value(&key, base_dir).unwrap_or_else(|| key.to_string_lossy().into_owned())
        };
        candidates.push(SoundbankMenuCandidate {
            label: soundbank_label(&key),
            path: key,
            value,
        });
    }
    candidates
}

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
    const OPTION_MAP_FREE_PAN: usize = 34;
    const OPTION_INVERT_REVERSE_STEERING: usize = 35;
    const OPTION_ENEMY_COUNT: usize = 36;
    const OPTION_INPUT_DEVICE: usize = 37;
    const OPTION_SOUNDBANK: usize = 38;
    const OPTION_ZOOM_PRESETS: usize = 39;
    const OPTION_PAD_INVERT_PITCH: usize = 40;
    const OPTION_PAD_INVERT_ROLL: usize = 41;
    const OPTION_PAD_INVERT_YAW: usize = 42;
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
        let loaded = config_store::load_host_config();
        let config = loaded.config;
        self.keybinds = input::unified_keybinds(config.as_ref());
        self.gamepad_settings = input::GamepadSettings::from_config(config.as_ref());
        self.gamepad_host_config = input::gamepad_host_config(config.as_ref());
        self.gamepad_devices = cg_shell::connected_gamepad_devices();
        self.soundbank_selection = crate::music_audio::soundbank_config_value(config.as_ref());
        self.soundbank_candidates = collect_soundbank_candidates(
            config.as_ref(),
            &loaded.location.base_dir,
            self.soundbank_selection.as_deref(),
        );
        self.options_text_edit = None;
        self.menu_map_free_pan = config
            .as_ref()
            .is_some_and(|config| config.bool_or("menu", "map_free_pan", false));
        self.ground_invert_reverse_steering = config
            .as_ref()
            .map_or(true, |config| config.bool_or("vehicle", "invert_reverse_steering", true));
        self.flight_tuning = FlightTuning::from_config(config.as_ref());
        self.enhancements = config_store::EnhancementSettings::from_config(config.as_ref());
        self.show_fps = config
            .as_ref()
            .is_some_and(|config| config.bool_or("video", config_store::SHOW_FPS_KEY, false));
        self.gameplay_tuning = config_store::tuning_from_config(config.as_ref());
        self.zoom_presets = config
            .as_ref()
            .and_then(|config| config.get("zoom", "zoom_presets"))
            .map(crate::camera::parse_zoom_presets)
            .filter(|presets| !presets.is_empty())
            .unwrap_or_else(|| crate::camera::DEFAULT_ZOOM_PRESETS.to_vec());
        self.view_cycle = config
            .as_ref()
            .and_then(|config| config.get("camera", "view_cycle"))
            .map(crate::camera::parse_view_cycle)
            .unwrap_or_else(|| crate::camera::DEFAULT_VIEW_CYCLE.to_vec());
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
                ("Enemy Count %".to_string(), adjust(Self::OPTION_ENEMY_COUNT)),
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
                ("Sound Bank".to_string(), adjust(Self::OPTION_SOUNDBANK)),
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
                (
                    "Zoom Presets".to_string(),
                    adjust(Self::OPTION_ZOOM_PRESETS),
                ),
                (
                    "View Cycle".to_string(),
                    OptionsEntry::Page(OptionsPage::ViewCycle),
                ),
                ("Back".to_string(), OptionsEntry::Back),
            ],
            OptionsPage::ViewCycle => {
                let mut entries: Vec<(String, OptionsEntry)> = self
                    .view_cycle_display_modes()
                    .into_iter()
                    .enumerate()
                    .map(|(index, mode)| {
                        (
                            camera_mode_menu_label(mode),
                            OptionsEntry::ViewCycleMode(index),
                        )
                    })
                    .collect();
                entries.push(("Back".to_string(), OptionsEntry::Back));
                entries
            }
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
            // cover every input device, the pad rows expose their tri-state
            // overrides, and the analog rows below them are the device-response
            // tuning. There is no enable row - a written binding is the
            // enablement.
            OptionsPage::Controls => vec![
                ("Reverse Pitch".to_string(), adjust(Self::OPTION_INVERT_PITCH)),
                ("Reverse Roll".to_string(), adjust(Self::OPTION_INVERT_ROLL)),
                ("Reverse Yaw".to_string(), adjust(Self::OPTION_INVERT_YAW)),
                (
                    "Pad Reverse Pitch".to_string(),
                    adjust(Self::OPTION_PAD_INVERT_PITCH),
                ),
                (
                    "Pad Reverse Roll".to_string(),
                    adjust(Self::OPTION_PAD_INVERT_ROLL),
                ),
                (
                    "Pad Reverse Yaw".to_string(),
                    adjust(Self::OPTION_PAD_INVERT_YAW),
                ),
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
                ("Map Free Pan".to_string(), adjust(Self::OPTION_MAP_FREE_PAN)),
                (
                    "Invert Reverse Steer".to_string(),
                    adjust(Self::OPTION_INVERT_REVERSE_STEERING),
                ),
                ("Input Device".to_string(), adjust(Self::OPTION_INPUT_DEVICE)),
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
            Self::OPTION_SOUNDBANK => self.soundbank_state_label(),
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
            Self::OPTION_PAD_INVERT_PITCH => {
                self.gamepad_settings.invert_pitch.menu_label().to_string()
            }
            Self::OPTION_PAD_INVERT_ROLL => {
                self.gamepad_settings.invert_roll.menu_label().to_string()
            }
            Self::OPTION_PAD_INVERT_YAW => {
                self.gamepad_settings.invert_yaw.menu_label().to_string()
            }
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
            Self::OPTION_MAP_FREE_PAN => on_off_label(self.menu_map_free_pan).to_string(),
            Self::OPTION_INVERT_REVERSE_STEERING => {
                on_off_label(self.ground_invert_reverse_steering).to_string()
            }
            Self::OPTION_ENEMY_COUNT => {
                format!("{}%", self.gameplay_tuning.enemy_count_percent)
            }
            Self::OPTION_INPUT_DEVICE => self.input_device_label(),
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
            Self::OPTION_ZOOM_PRESETS => {
                if let Some(edit) = self.options_text_edit.as_ref() {
                    if edit.kind == OptionsTextEditKind::ZoomPresets {
                        return Some(edit.display(22));
                    }
                }
                self.zoom_presets
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            }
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
            OptionsPage::ViewCycle => "View Cycle",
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
        if self.options_page == OptionsPage::SoundMusic {
            rows.push((
                "|.|0|dSound Bank: arrows cycle; ENTER edits path".to_string(),
                None,
            ));
        }
        if self.options_page == OptionsPage::ViewCycle {
            rows.push((
                "|.|0|dENTER add/remove; LEFT/RIGHT reorder numbered stops".to_string(),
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
                OptionsEntry::ViewCycleMode(index) => {
                    let state = if *index < self.view_cycle.len() {
                        format!("{:02}", index + 1)
                    } else {
                        "--".to_string()
                    };
                    format!("  |g{label:<24}|b{state}")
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

    fn view_cycle_display_modes(&self) -> Vec<u8> {
        let mut modes = self.view_cycle.clone();
        for mode in 0..crate::camera::MODE_COUNT {
            if !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        modes
    }

    fn persist_view_cycle_choice(&mut self) {
        if let Err(error) = config_store::persist_view_cycle(&self.view_cycle) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
    }

    fn toggle_view_cycle_mode(&mut self, display_index: usize) {
        let modes = self.view_cycle_display_modes();
        let Some(mode) = modes.get(display_index).copied() else {
            return;
        };
        if display_index < self.view_cycle.len() {
            self.view_cycle.remove(display_index);
        } else if !self.view_cycle.contains(&mode) {
            self.view_cycle.push(mode);
        }
        self.persist_view_cycle_choice();
    }

    fn move_view_cycle_mode(&mut self, display_index: usize, forward: bool) {
        if display_index >= self.view_cycle.len() {
            return;
        }
        let next = if forward {
            display_index.saturating_add(1).min(self.view_cycle.len().saturating_sub(1))
        } else {
            display_index.saturating_sub(1)
        };
        if next == display_index {
            return;
        }
        let mode = self.view_cycle.remove(display_index);
        self.view_cycle.insert(next, mode);
        self.options_selected = next;
        self.persist_view_cycle_choice();
    }

    fn canonical_input_device_selection(&self) -> Option<String> {
        let current = self.gamepad_host_config.device.as_deref()?;
        Some(
            self.gamepad_devices
                .iter()
                .find(|device| device.matches_selector(current))
                .map(|device| device.uuid.clone())
                .unwrap_or_else(|| current.to_string()),
        )
    }

    fn input_device_choices(&self) -> Vec<Option<String>> {
        let mut choices = vec![None];
        if let Some(current) = self.canonical_input_device_selection() {
            if !self
                .gamepad_devices
                .iter()
                .any(|device| device.uuid == current)
            {
                choices.push(Some(current));
            }
        }
        choices.extend(
            self.gamepad_devices
                .iter()
                .map(|device| Some(device.uuid.clone())),
        );
        choices
    }

    fn input_device_label(&self) -> String {
        let Some(selector) = self.gamepad_host_config.device.as_deref() else {
            return "AUTO".to_string();
        };
        let text = self
            .gamepad_devices
            .iter()
            .find(|device| device.matches_selector(selector))
            .map(|device| device.display_name())
            .unwrap_or_else(|| {
                if selector.len() == 32 && selector.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    "missing device".to_string()
                } else {
                    selector.to_string()
                }
            });
        let text: String = text
            .chars()
            .map(|ch| {
                if ch.is_ascii() {
                    ch.to_ascii_uppercase()
                } else {
                    ' '
                }
            })
            .collect();
        if text.chars().count() > 20 {
            let mut shortened: String = text.chars().take(19).collect();
            shortened.push('.');
            shortened
        } else {
            text
        }
    }

    fn cycle_input_device(&mut self, forward: bool) {
        let choices = self.input_device_choices();
        let current = self.canonical_input_device_selection();
        let index = choices
            .iter()
            .position(|choice| choice.as_deref() == current.as_deref())
            .unwrap_or(0) as i32;
        let count = choices.len() as i32;
        let next = choices[(index + if forward { 1 } else { -1 }).rem_euclid(count) as usize].clone();
        self.gamepad_host_config.device = next.clone();
        if let Err(error) = config_store::persist_gamepad_device(next.as_deref()) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
        } else {
            self.notice = None;
        }
    }

    fn resolved_soundbank_path(value: &str) -> PathBuf {
        config_store::resolve_config_relative_path(&config_store::config_location().base_dir, value)
    }

    fn canonical_soundbank_selection(&self) -> Option<String> {
        let current = self.soundbank_selection.as_deref()?;
        let resolved = Self::resolved_soundbank_path(current);
        Some(
            self.soundbank_candidates
                .iter()
                .find(|candidate| same_path(&candidate.path, &resolved))
                .map(|candidate| candidate.value.clone())
                .unwrap_or_else(|| current.to_string()),
        )
    }

    fn soundbank_choices(&self) -> Vec<Option<String>> {
        let mut choices = vec![None];
        if let Some(current) = self.canonical_soundbank_selection() {
            if !self
                .soundbank_candidates
                .iter()
                .any(|candidate| candidate.value == current)
            {
                choices.push(Some(current));
            }
        }
        choices.extend(
            self.soundbank_candidates
                .iter()
                .map(|candidate| Some(candidate.value.clone())),
        );
        choices
    }

    fn soundbank_state_label(&self) -> String {
        if let Some(edit) = self.options_text_edit.as_ref() {
            if edit.kind == OptionsTextEditKind::Soundbank {
                return edit.display(22);
            }
        }
        let Some(selection) = self.soundbank_selection.as_deref() else {
            return "AUTO".to_string();
        };
        let resolved = Self::resolved_soundbank_path(selection);
        if let Some(candidate) = self
            .soundbank_candidates
            .iter()
            .find(|candidate| same_path(&candidate.path, &resolved))
        {
            return candidate.label.clone();
        }
        if resolved.is_file() {
            soundbank_label(&resolved)
        } else {
            let file = resolved
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| selection.to_string());
            menu_upper_short(&format!("missing {file}"), 20)
        }
    }

    fn persist_soundbank_choice(&mut self) {
        let selection = self.soundbank_selection.clone();
        if let Err(error) = config_store::persist_soundbank(selection.as_deref()) {
            self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
            return;
        }
        self.notice = selection.as_deref().and_then(|selection| {
            (!Self::resolved_soundbank_path(selection).is_file())
                .then(|| "SOUND BANK FILE NOT FOUND".to_string())
        });
    }

    fn cycle_soundbank(&mut self, forward: bool) {
        let choices = self.soundbank_choices();
        let current = self.canonical_soundbank_selection();
        let index = choices
            .iter()
            .position(|choice| choice.as_deref() == current.as_deref())
            .unwrap_or(0) as i32;
        let count = choices.len() as i32;
        let next = choices[(index + if forward { 1 } else { -1 }).rem_euclid(count) as usize].clone();
        self.soundbank_selection = next;
        self.persist_soundbank_choice();
    }

    fn begin_soundbank_edit(&mut self) {
        self.options_text_edit = Some(OptionsTextEdit::new(
            OptionsTextEditKind::Soundbank,
            self.soundbank_selection.clone().unwrap_or_default(),
        ));
        self.notice = Some("ENTER ACCEPTS  ESC CANCELS  EMPTY = AUTO".to_string());
    }

    fn begin_zoom_presets_edit(&mut self) {
        let text = self
            .zoom_presets
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        self.options_text_edit = Some(OptionsTextEdit::new(OptionsTextEditKind::ZoomPresets, text));
        self.notice = Some("0-100 LIST  ENTER ACCEPTS  ESC CANCELS".to_string());
    }

    fn zoom_presets_editor_value(text: &str) -> Option<Vec<u32>> {
        if text.trim().is_empty() {
            return Some(crate::camera::DEFAULT_ZOOM_PRESETS.to_vec());
        }
        if text.split(',').any(|token| token.trim().parse::<u32>().is_err()) {
            return None;
        }
        Some(crate::camera::parse_zoom_presets(text))
    }

    fn commit_options_text_edit(&mut self, edit: OptionsTextEdit) {
        match edit.kind {
            OptionsTextEditKind::Soundbank => {
                let value = edit.text.trim();
                self.soundbank_selection = (!value.is_empty()
                    && !matches!(value.to_ascii_lowercase().as_str(), "auto" | "none"))
                .then(|| value.to_string());
                self.persist_soundbank_choice();
            }
            OptionsTextEditKind::ZoomPresets => {
                if let Some(presets) = Self::zoom_presets_editor_value(&edit.text) {
                    self.zoom_presets = presets;
                    if let Err(error) = config_store::persist_zoom_presets(&self.zoom_presets) {
                        self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
                    } else {
                        self.notice = None;
                    }
                } else {
                    self.notice = Some("INVALID ZOOM PRESET LIST".to_string());
                    self.options_text_edit = Some(edit);
                }
            }
        }
    }

    fn update_options_text_edit(&mut self, input_state: &InputState) -> bool {
        let Some(mut edit) = self.options_text_edit.take() else {
            return false;
        };
        let shift = input_state.down(Key::ShiftLeft) || input_state.down(Key::ShiftRight);
        let mut result = None;
        for key in input_state.events.iter().copied() {
            match key {
                Key::Escape => result = Some(false),
                Key::Enter | Key::NumpadEnter => result = Some(true),
                Key::Home => edit.cursor = 0,
                Key::End => edit.cursor = edit.text.len(),
                Key::ArrowLeft => edit.move_left(),
                Key::ArrowRight => edit.move_right(),
                Key::Backspace => edit.backspace(),
                Key::Delete => edit.delete(),
                _ => {
                    if let Some(ch) = input::oracle_scan_ascii(key, shift) {
                        edit.insert(ch as char);
                    }
                }
            }
            if result.is_some() {
                break;
            }
        }
        match result {
            Some(true) => self.commit_options_text_edit(edit),
            Some(false) => self.notice = None,
            None => self.options_text_edit = Some(edit),
        }
        true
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
            Self::OPTION_PAD_INVERT_PITCH => {
                self.gamepad_settings.invert_pitch =
                    self.gamepad_settings.invert_pitch.cycle(forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_INVERT_ROLL => {
                self.gamepad_settings.invert_roll =
                    self.gamepad_settings.invert_roll.cycle(forward);
                self.persist_gamepad();
            }
            Self::OPTION_PAD_INVERT_YAW => {
                self.gamepad_settings.invert_yaw =
                    self.gamepad_settings.invert_yaw.cycle(forward);
                self.persist_gamepad();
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
            Self::OPTION_MAP_FREE_PAN => {
                self.menu_map_free_pan = !self.menu_map_free_pan;
                if let Err(error) = config_store::persist_map_free_pan(self.menu_map_free_pan) {
                    self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
                } else {
                    self.notice = None;
                }
            }
            Self::OPTION_INVERT_REVERSE_STEERING => {
                self.ground_invert_reverse_steering = !self.ground_invert_reverse_steering;
                crate::helicopters::apply_ground_preferences(
                    &mut self.helicopters,
                    self.ground_invert_reverse_steering,
                );
                if let Err(error) = config_store::persist_invert_reverse_steering(
                    self.ground_invert_reverse_steering,
                ) {
                    self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
                } else {
                    self.notice = None;
                }
            }
            Self::OPTION_ENEMY_COUNT => {
                self.gameplay_tuning.enemy_count_percent = Self::cycle_tuning_percent(
                    self.gameplay_tuning.enemy_count_percent,
                    false,
                    forward,
                );
                if let Err(error) = config_store::persist_tuning(&self.gameplay_tuning) {
                    self.notice = Some(format!("CONFIG WRITE FAILED: {error}"));
                } else {
                    self.notice = None;
                }
            }
            Self::OPTION_INPUT_DEVICE => self.cycle_input_device(forward),
            Self::OPTION_SOUNDBANK => self.cycle_soundbank(forward),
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
        if self.update_options_text_edit(input_state) {
            return;
        }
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
        if left || right {
            match entry {
                Some(OptionsEntry::Adjust(row)) => self.adjust_options_row(row, right),
                Some(OptionsEntry::ViewCycleMode(index)) => self.move_view_cycle_mode(index, right),
                _ => {}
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
            Some(OptionsEntry::ViewCycleMode(index)) => self.toggle_view_cycle_mode(index),
            Some(OptionsEntry::Adjust(row)) if row == Self::OPTION_SOUNDBANK => {
                self.begin_soundbank_edit();
            }
            Some(OptionsEntry::Adjust(row)) if row == Self::OPTION_ZOOM_PRESETS => {
                self.begin_zoom_presets_edit();
            }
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
            OptionsPage::ViewCycle => "VIEW CYCLE",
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
