use super::*;

impl MissionSession {
    #[cfg(all(test, feature = "asset-tests"))]
    pub(crate) fn pause_open(&self) -> bool {
        self.pause.is_some()
    }

    /// Apply one resolved BAR0 token. Tuning and inversion writes are live
    /// session state exactly as in the oracle; mission reconstruction and
    /// process exit are delegated to the host because they are outside the
    /// mission machine's ownership boundary.
    pub(crate) fn apply_pause_command(&mut self, command: bar0::PauseCommand) {
        match command {
            bar0::PauseCommand::None => {}
            // `ABOU` is consumed inside the overlay's activation path - the
            // oracle about modal runs inside the menu frame - so this arm
            // exists only for exhaustiveness.
            bar0::PauseCommand::About => {}
            bar0::PauseCommand::Resume => {
                // `_ESC`: close the menu and restore ordinary player input.
                self.pause = None;
            }
            bar0::PauseCommand::Restart => {
                self.pause = None;
                // RMIS is an SP-only token (oracle DAT_0040eb48 < 2): the
                // row is hidden in lobbies, and a stray dispatch must not
                // fork the networked session through a host rebuild. The
                // lobby slot layout is frozen mission configuration.
                if self.mission_config.player_slot_count == 0 {
                    self.host_request = Some(MissionHostRequest::RestartMission);
                }
            }
            bar0::PauseCommand::EndMission => {
                // `ABRT`: inject the end-of-mission command and RETURN TO
                // THE MISSION so the normal end flow runs - not an immediate
                // teardown. The pending latch makes the next single-player
                // semantic input carry the same command; in a multiplayer
                // session it instead travels on the wire as packed tag 0x0f
                // so the server-owned simulation latches `mission_ended`.
                self.pause = None;
                self.end_mission_command_pending = true;
                self.end_flow
                    .inject_end_mission(self.presentation_tick());
            }
            bar0::PauseCommand::Disconnect => {
                // `DISC`: the oracle's MP-only row sends the protocol EXIT
                // frame through the staged multiplayer link, then unwinds the
                // mission - the owning host decides whether that means
                // returning to the frontend or ending the process.
                with_mp_session(&mut self.active_mp_session, |net| net.disconnect());
                self.pause = None;
                self.host_request = Some(MissionHostRequest::Disconnect);
            }
            bar0::PauseCommand::ExitGame => {
                self.pause = None;
                self.host_request = Some(MissionHostRequest::ExitGame);
            }
            bar0::PauseCommand::SaveMissionObjects => {
                // SMIS writes exactly the object-table serialization shape of
                // 00437a18. File naming and overwrite policy are host/backend
                // concerns; the session emits only the byte image. The table
                // is stepped-sim state: in a networked session the startup
                // sim never advances, so there is no truthful local export.
                if self.mission_config.player_slot_count == 0 {
                    let states = self.sim.savegame_object_states();
                    self.host_request = Some(MissionHostRequest::SaveMissionObjects(
                        cg_mission::serialize_savegame_objects(&states),
                    ));
                }
            }
            bar0::PauseCommand::SetWinFlag => {
                // SWIN writes the oracle win latch directly. It deliberately
                // does not complete objectives, credits, or the end command;
                // the ordinary terminal banner flow observes the latched win.
                // In the full editor shell it also writes the owning pilot's
                // campaign-grid byte to `b`; persistence ownership stays with
                // the host, so expose that companion write as a request.
                // Both effects are single-player-sim state - a networked
                // mission's outcome and campaign record are server-owned.
                if self.mission_config.player_slot_count == 0 {
                    self.sim.mission_state = 1;
                    self.host_request = Some(MissionHostRequest::MarkMissionBeaten);
                }
            }
            bar0::PauseCommand::EnableEasyFlightBits => {
                // EASY is a one-way editor preset: DAT_0041263c |= 0x3b.
                // Those bits are fantail mixing, cyclic limiting, overtorque
                // limiting, hover hold, and vertical stabilizer. It does not
                // write BAR4's separate Easy/Advanced selector variable I.
                // Flight tuning is stepped-sim state: in a networked session
                // the write would land on the never-stepped startup sim and
                // then persist through `control_config_dirty`, corrupting
                // the local control config without any gameplay effect.
                if self.mission_config.player_slot_count == 0 {
                    if let Some(flight) = self.sim.flight.as_mut() {
                        flight.tuning.assists.fantail_mix_cyclic = true;
                        flight.tuning.assists.limit_cyclic_range = true;
                        flight.tuning.assists.limit_collective_overtorque = true;
                        flight.tuning.assists.hover_hold = true;
                        flight.tuning.assists.vertical_stabilizer = true;
                    }
                }
                self.control_config_dirty = true;
            }
            bar0::PauseCommand::ApplyCheat(tag) => {
                // Host-only CHEATS menu rows run the identical accepted-cheat
                // path as a typed phrase: melee-type rejection (mission-type
                // byte 1 suppresses the oracle matcher), counter increment,
                // feedback message, tag effect. The menu stays open so rows
                // can be applied in sequence; the feedback line is visible
                // once the overlay closes.
                if self.mission_type_byte != 1 {
                    if let Some(message) = oracle_cheat_tag_message(tag) {
                        self.accept_oracle_cheat(tag, message);
                    }
                }
            }
            bar0::PauseCommand::ToggleCheat(tag) => {
                self.apply_toggle_cheat(tag);
            }
            bar0::PauseCommand::ToggleEnhancedHellfires => {
                // Single player owns its local sim, so the row is both the
                // persistent next-mission preference and a live replacement
                // of the current Hellfire count with GPS Hellfires (or back).
                // Multiplayer keeps the server's START-locked value read-only:
                // rewriting it locally would diverge from the authoritative epoch.
                if self.mission_config.player_slot_count == 0 {
                    self.enhanced_hellfires_trigger = !self.enhanced_hellfires_trigger;
                    self.sim.enhanced_hellfires = self.enhanced_hellfires_trigger;
                    if self.enhanced_hellfires_trigger {
                        cg_core::weapons::move_hellfires_to_gps_hellfires(
                            &mut self.sim.weapon_capacity,
                            &mut self.sim.weapons,
                        );
                    } else {
                        cg_core::weapons::move_gps_hellfires_to_hellfires(
                            &mut self.sim.weapon_capacity,
                            &mut self.sim.weapons,
                        );
                    }
                    self.enhanced_hellfires_config_dirty = true;
                }
            }
            bar0::PauseCommand::ToggleSeeBladesFromInside => {
                // BAR2 `|Y.4`: the oracle writes the detail bit live in the
                // process-global menu-variable bank, and camera dispatch
                // consumes it on the next frame. The camera system is the
                // live owner here; the host persists the host config mirror.
                self.camera_system.see_blades_from_inside =
                    !self.camera_system.see_blades_from_inside;
                self.camera_config_dirty = true;
            }
            command @ (bar0::PauseCommand::AdjustSoundVolume(_)
            | bar0::PauseCommand::AdjustInGameMusic(_)
            | bar0::PauseCommand::AdjustMenuMusic(_)) => {
                // Apply the row immediately to the live session copy, then
                // queue the same write for the host-owned persistent image.
                // The host's authoritative write normally lands after this
                // input quantum and re-applies the same value through
                // `apply_preference_block`.
                match command {
                    bar0::PauseCommand::AdjustSoundVolume(forward) => {
                        self.sound_volume_index =
                            cycle_volume_index(self.sound_volume_index, forward);
                        self.sfx_mixer = self
                            .sfx_mixer
                            .with_master_volume_index(self.sound_volume_index);
                        if let Some(audio) = self.audio.as_ref() {
                            audio.set_sfx_mixer(self.sfx_mixer);
                        }
                    }
                    bar0::PauseCommand::AdjustInGameMusic(forward) => {
                        self.in_game_music_index =
                            cycle_volume_index(self.in_game_music_index, forward);
                        let gain = audio::in_game_music_output_gain(self.in_game_music_index);
                        self.mission_music_gain_override = Some(gain);
                        if let Some(driver) = self.music_driver.as_mut() {
                            driver.set_volume(gain);
                        }
                        if let Some(audio) = self.audio.as_ref() {
                            audio.set_music_volume(gain);
                        }
                    }
                    bar0::PauseCommand::AdjustMenuMusic(forward) => {
                        self.menu_music_index = cycle_volume_index(self.menu_music_index, forward);
                    }
                    _ => unreachable!(),
                }
                self.pending_preference_audio.push(command);
            }
            bar0::PauseCommand::AdjustSfxCategory(category, forward) => {
                self.cycle_sfx_category(category, forward);
            }
            bar0::PauseCommand::AdjustResolution(forward) => {
                // VIDEO is host display configuration, not a live renderer
                // mutation: changing the row updates the persisted target for
                // the next constructed session while the current mission keeps
                // its oracle-coherent cockpit/render layout.
                self.configured_resolution =
                    crate::cli_config::cycle_resolution_option(self.configured_resolution, forward);
                self.video_config_dirty = true;
            }
            bar0::PauseCommand::ToggleGpuRenderer => {
                // Host-only BAR6 presentation write: the backend changes at
                // the next render boundary without rebuilding the mission.
                // Dropping the GPU renderer on the CPU path releases its
                // mission-specific textures; switching back performs a fresh
                // synchronous upload. In single player the shell excludes
                // that upload interval from simulation time so the fixed
                // timestep does not fast-forward afterward. Networked sessions
                // keep normal time; this pause request is single-player-only
                // presentation behavior.
                self.renderer_mode = match self.renderer_mode {
                    RendererMode::Cpu => RendererMode::Gpu,
                    RendererMode::Gpu => RendererMode::Cpu,
                };
                if self.renderer_mode == RendererMode::Gpu {
                    self.gpu_fallback_reported = false;
                    self.presentation_time_pause_pending =
                        !mp_session_active(&self.active_mp_session);
                } else {
                    self.gpu_renderer = None;
                    self.presentation_time_pause_pending = false;
                }
                self.gpu_renderer_config_dirty = true;
            }
            bar0::PauseCommand::AdjustMsaa(forward) => {
                // Host-only BAR6 presentation write: the hardware world
                // renderer rebuilds itself at the new sample count on the
                // next presented frame (see render_gpu_world). Unsupported
                // choices are skipped rather than exposed. On the CPU backend
                // the row is disabled, so this state changes only while GPU
                // presentation is active.
                self.gpu_msaa = self.gpu_msaa.cycle(
                    forward,
                    self.gpu_capabilities.msaa_2x,
                    self.gpu_capabilities.msaa_4x,
                );
                self.anti_aliasing_config_dirty = true;
            }
            bar0::PauseCommand::ToggleFxaa => {
                self.gpu_fxaa = !self.gpu_fxaa;
                self.anti_aliasing_config_dirty = true;
            }
            command @ (bar0::PauseCommand::AdjustTerrainDistance(_)
            | bar0::PauseCommand::AdjustObjectDistance(_)) => {
                // Host-only BAR6 presentation writes. Both renderers consume
                // the same live level on the next object/terrain extraction,
                // so no mission rebuild or renderer re-upload is required.
                // Multiplayer keeps the lobby's visual-permission contract:
                // a deny flag pins the local session to stock range instead
                // of letting the menu smuggle the enhancement into a lobby.
                let allowed = with_mp_session(&mut self.active_mp_session, |net| {
                    net.allow_enhanced_render_distance
                })
                .unwrap_or(true);
                if allowed {
                    match command {
                        bar0::PauseCommand::AdjustTerrainDistance(forward) => {
                            self.terrain_distance_level = cycle_render_distance_level(
                                self.terrain_distance_level,
                                forward,
                            );
                        }
                        bar0::PauseCommand::AdjustObjectDistance(forward) => {
                            self.object_distance_level = cycle_render_distance_level(
                                self.object_distance_level,
                                forward,
                            );
                        }
                        _ => unreachable!(),
                    }
                    self.render_distance_config_dirty = true;
                }
            }
            command @ (bar0::PauseCommand::ToggleFullScreen
            | bar0::PauseCommand::AdjustGamma(_)) => {
                // BAR6's `|Y.0` and `|L+6` writes: the owned state is the
                // runtime video-variable bank in `bar0`, which the shell
                // applies to the host window (`fullscreen()`) and the host
                // applies to the presented palette - live display changes
                // without touching the session's persisted config.
                bar0::apply_video_variable(command);
            }
            command @ (bar0::PauseCommand::ToggleFlightModel
            | bar0::PauseCommand::ToggleHoverHold
            | bar0::PauseCommand::ToggleVerticalStabilizer
            | bar0::PauseCommand::ToggleOvertorqueLimiter
            | bar0::PauseCommand::ToggleInvertPitch
            | bar0::PauseCommand::ToggleInvertRoll
            | bar0::PauseCommand::ToggleInvertYaw
            | bar0::PauseCommand::ToggleFantailMix
            | bar0::PauseCommand::ToggleCyclicLimit) => {
                // BAR3/BAR4 menu writes: the oracle menu writes variables
                // I/Q and the control reverses live mid-mission - the
                // toggles mutate the running session and take effect on the
                // next control-processing quantum. Networked sessions keep
                // flight tuning server-authoritative: writing the dead
                // startup sim would only persist phantom tuning through
                // `control_config_dirty`.
                if self.mission_config.player_slot_count == 0 {
                    if let Some(flight) = self.sim.flight.as_mut() {
                        use cg_core::FlightModel;
                        match command {
                            bar0::PauseCommand::ToggleFlightModel => {
                                flight.tuning.flight_model = match flight.tuning.flight_model {
                                    FlightModel::Easy => FlightModel::Advanced,
                                    FlightModel::Advanced => FlightModel::Easy,
                                };
                            }
                            bar0::PauseCommand::ToggleHoverHold => {
                                flight.tuning.assists.hover_hold =
                                    !flight.tuning.assists.hover_hold;
                            }
                            bar0::PauseCommand::ToggleVerticalStabilizer => {
                                flight.tuning.assists.vertical_stabilizer =
                                    !flight.tuning.assists.vertical_stabilizer;
                            }
                            bar0::PauseCommand::ToggleOvertorqueLimiter => {
                                flight.tuning.assists.limit_collective_overtorque =
                                    !flight.tuning.assists.limit_collective_overtorque;
                            }
                            bar0::PauseCommand::ToggleFantailMix => {
                                flight.tuning.assists.fantail_mix_cyclic =
                                    !flight.tuning.assists.fantail_mix_cyclic;
                            }
                            bar0::PauseCommand::ToggleCyclicLimit => {
                                flight.tuning.assists.limit_cyclic_range =
                                    !flight.tuning.assists.limit_cyclic_range;
                            }
                            _ => {}
                        }
                    }
                }
                // The reverse rows live in the keybind table, not the flight
                // tuning - the inversion flags are read per input quantum,
                // so the write is live.
                match command {
                    bar0::PauseCommand::ToggleInvertPitch => {
                        self.keybinds.invert_pitch = !self.keybinds.invert_pitch;
                    }
                    bar0::PauseCommand::ToggleInvertRoll => {
                        self.keybinds.invert_roll = !self.keybinds.invert_roll;
                    }
                    bar0::PauseCommand::ToggleInvertYaw => {
                        self.keybinds.invert_yaw = !self.keybinds.invert_yaw;
                    }
                    _ => {}
                }
                self.control_config_dirty = true;
            }
        }
    }

    /// Live snapshot consumed by BAR0's state column. The menu reflects the
    /// running sim's tuning, never a stale copy.
    pub(crate) fn pause_options_state(&self) -> bar0::OptionsState {
        let mut options = bar0::OptionsState {
            advanced_flight: false,
            hover_hold: false,
            vertical_stabilizer: false,
            overtorque_limiter: false,
            invert_pitch: self.keybinds.invert_pitch,
            invert_roll: self.keybinds.invert_roll,
            invert_yaw: self.keybinds.invert_yaw,
            fantail_mix: false,
            cyclic_limit: false,
            see_blades_from_inside: self.camera_system.see_blades_from_inside,
            sound_volume: self.sound_volume_index,
            in_game_music: self.in_game_music_index,
            menu_music: self.menu_music_index,
            resolution_width: self.configured_resolution.0,
            resolution_height: self.configured_resolution.1,
            fullscreen: bar0::fullscreen_requested(),
            gamma_index: bar0::gamma_index(),
            gpu_renderer: self.renderer_mode == RendererMode::Gpu,
            gpu_msaa: self.gpu_msaa,
            msaa_2x_supported: self.gpu_capabilities.msaa_2x,
            msaa_4x_supported: self.gpu_capabilities.msaa_4x,
            gpu_fxaa: self.gpu_fxaa,
            terrain_distance_level: self.terrain_distance_level,
            object_distance_level: self.object_distance_level,
            // Network membership, not the TLS staging window: the pause
            // overlay also draws outside `advance_pointer_net`, where the
            // staged session is absent but the frozen lobby slot layout
            // still proves this is a networked mission (only the
            // multiplayer builders call `init_player_slots`).
            multiplayer: self.mission_config.player_slot_count != 0,
            rotor_trim: self.sfx_category_index(audio::SfxCategory::Rotor),
            weapons_trim: self.sfx_category_index(audio::SfxCategory::Weapons),
            explosions_trim: self.sfx_category_index(audio::SfxCategory::Explosions),
            speech_trim: self.sfx_category_index(audio::SfxCategory::Speech),
            effects_trim: self.sfx_category_index(audio::SfxCategory::Effects),
            // Toggle rows read engagement directly from the binary sim
            // lanes - typed and menu activation are the same state.
            // Cheats only engage the stepped single-player sim; in a
            // networked session the countdown lanes are dead state that
            // never decays, so the rows report disengaged.
            cheat_freeze_active: self.mission_config.player_slot_count == 0
                && self.sim.universe_freeze_countdown() != 0,
            cheat_invisible_active: self.mission_config.player_slot_count == 0
                && self.sim.signature_suppression_countdown() != 0,
            cheat_mercenary_active: self.cheat_mercenary_active,
            enhanced_hellfires_trigger: self.enhanced_hellfires_trigger,
        };
        // Single-player reflects the live stepped-sim tuning the menu
        // writes mutate; networked sessions show the frozen mission-load
        // configuration because the startup sim's tuning lanes are dead.
        let flight_tuning = if self.mission_config.player_slot_count == 0 {
            self.sim.flight.as_ref().map(|flight| flight.tuning)
        } else {
            self.mission_config.flight_tuning
        };
        if let Some(tuning) = flight_tuning {
            options.advanced_flight = tuning.flight_model == cg_core::FlightModel::Advanced;
            options.hover_hold = tuning.assists.hover_hold;
            options.vertical_stabilizer = tuning.assists.vertical_stabilizer;
            options.overtorque_limiter = tuning.assists.limit_collective_overtorque;
            options.fantail_mix = tuning.assists.fantail_mix_cyclic;
            options.cyclic_limit = tuning.assists.limit_cyclic_range;
        }
        options
    }

    /// Draw BAR0 chrome into the presented output copy. The canonical frame
    /// remains mission imagery only; the overlay is shell chrome composited
    /// at the same boundary menu_app formerly used. `&mut self` because the
    /// draw consumes the oracle `DAT_00413d5c` activation-flash latch.
    pub(crate) fn draw_pause_overlay(&mut self, output: &mut [u8]) {
        if self.pause.is_none() {
            return;
        }
        let width = self.frame.width;
        let height = self.frame.height;
        let light = nearest_palette_index([232, 232, 220], &self.palette);
        let dark = nearest_palette_index([24, 24, 20], &self.palette);
        let shadow = nearest_palette_index([8, 8, 8], &self.palette);
        let dim = nearest_palette_index([110, 110, 100], &self.palette);
        let scale = (width as i32 / 320).max(1);
        let options = self.pause_options_state();
        let matcher = cg_render::PaletteMatcher::new(&self.palette);
        let darken = crate::frontend_visuals::build_dim_table(&self.palette, &matcher, 128);
        let scheme = crate::frontend_visuals::MENU_SCHEME_DEFAULT_RGB;
        // BAR0 text ramps in this module's white/green/red/dim order. The
        // green and red entries are shared by the default and alternate
        // oracle schemes, so the shadow-style alternate scheme does not
        // change these pens.
        let text_ramps = [
            crate::frontend_visuals::build_color_ramp(
                scheme[crate::frontend_visuals::scheme_entry::WHITE_BRIGHT],
                crate::frontend_visuals::RAMP_TINT_RGB,
                &matcher,
            ),
            crate::frontend_visuals::build_color_ramp(
                scheme[crate::frontend_visuals::scheme_entry::GREEN_BRIGHT],
                crate::frontend_visuals::RAMP_TINT_RGB,
                &matcher,
            ),
            crate::frontend_visuals::build_color_ramp(
                scheme[crate::frontend_visuals::scheme_entry::RED_BRIGHT],
                crate::frontend_visuals::RAMP_TINT_RGB,
                &matcher,
            ),
            crate::frontend_visuals::build_color_ramp(
                scheme[crate::frontend_visuals::scheme_entry::FRAME_EDGE_DARK],
                crate::frontend_visuals::RAMP_TINT_RGB,
                &matcher,
            ),
        ];
        // BAR0 uses only the three Helvetica banks (`HELV8`, `HELV12`, `HELV24`):
        // bank 3 is the digits-only `HUD5.FNT`, which has no letters and would
        // collapse all menu labels to zero width at width >= 800.
        let helv_tier = if width < 640 {
            0
        } else if width < 1024 {
            1
        } else {
            2
        };
        let font = self
            .menu_bar_fonts
            .get(helv_tier)
            .and_then(Option::as_ref)
            .or_else(|| self.menu_bar_fonts[..3].iter().rev().flatten().next())
            .or_else(|| self.hud_fonts.for_width(width));
        self.pause.as_mut().expect("checked above").draw(
            output,
            width as i32,
            height as i32,
            light,
            dark,
            shadow,
            dim,
            scale,
            &options,
            font,
            &text_ramps,
            &darken,
        );
    }
}
