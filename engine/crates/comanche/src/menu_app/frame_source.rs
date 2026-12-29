use super::*;

impl FrameSource for GameApp {
    fn frame_size(&self) -> (usize, usize) {
        match &self.mode {
            // Script records render at the oracle's native menus-mode
            // 640×480; prototype fallback screens keep the logical
            // 320×200 surface.
            AppMode::Menu => match &self.screen {
                MenuScreen::Script(_) => (640, 480),
                // Preflight screens are native 640×480 in the oracle menus
                // mode: CC_SCRN5/BUTTNS/COM3_LDN decode at that geometry and
                // the FONTMGR text box uses unscaled design coordinates.
                MenuScreen::Preflight => (640, 480),
                // The retail multiplayer records (`>MULT<`, `>MIPX<`,
                // `>NETX<`, `>MP01<`) are ordinary script menus - the host
                // join/lobby screen renders at the same native geometry.
                MenuScreen::Multiplayer => (640, 480),
                // The Options screen renders through the same native
                // script-menu line path as the record it is launched from.
                MenuScreen::Options => (640, 480),
                // CREDITS.PCX and the retail credits text box are native
                // menus-mode 640×480.
                MenuScreen::Credits => (640, 480),
                // The key-binding editor renders through the same
                // generated-record native menu path as Options: oracle
                // fonts and chrome instead of the fallback bitmap surface.
                MenuScreen::HostKeybinds => (640, 480),
                _ => (320, 200),
            },
            AppMode::Mission { session, .. } => session.frame_size(),
            AppMode::Cinematic(playback) => playback.frame_size(),
        }
    }

    fn begin_presented_quanta(&mut self, quanta: u32) {
        if let AppMode::Mission { session, .. } = &mut self.mode {
            session.begin_presented_quanta(quanta);
        }
    }

    fn advance(&mut self, input: &InputState) -> bool {
        self.advance_pointer(input, &cg_shell::MouseState::default())
    }

    /// Pointer-aware frame step: the preflight modal's control records
    /// hit-test the mouse exactly like the oracle's `ui_mouse_hit_test`
    /// pass, and mission mode forwards the full state for its own
    /// menus/HUD consumers.
    fn advance_pointer(&mut self, input: &InputState, mouse: &cg_shell::MouseState) -> bool {
        // Gamepad menu navigation is a frontend concern: fold the pad's
        // configured edges into the key-event stream only while the menu
        // owns the frame.
        let menu_input = if matches!(self.mode, AppMode::Menu) {
            self.menu_gamepad_input(input)
        } else {
            None
        };
        let input = menu_input.as_ref().unwrap_or(input);
        let gpu_capabilities = self.gpu_capabilities;
        if let AppMode::Mission { session, .. } = &mut self.mode {
            session.gpu_capabilities = gpu_capabilities;
        }
        let preflight_stores = self.preflight_stores();
        let mut launch = false;
        let mut running: bool;
        let mut mission_transition = None;
        // Set only when the transition came from the debrief exit command
        // (oracle tag 0x0e) in a networked session: that path follows the
        // server-decided mission outcome while keeping the lobby connection
        // for a rematch, unlike DISC/abort paths which send EXIT and leave.
        let mut debrief_exit = false;
        // Set when the transition came from the `LobbyReset` host request:
        // like a debrief exit the joined client is recovered onto the
        // lobby screen, but the lobby already reset itself so no additional
        // terminal input is needed.
        let mut lobby_reset_unwind = false;
        let mut exit_persist = false;
        let mut finish_cinematic = false;
        let mut control_tuning_mirror = None;
        match &mut self.mode {
            AppMode::Menu => {
                let (keep, launch_now) = self.update_menu(input, mouse);
                running = keep;
                launch = launch_now;
            }
            AppMode::Cinematic(playback) => {
                // The KDV shell polls the shared input-event queue after
                // each decoded video frame (004c26dd). That queue is fed by
                // keyboard presses and by the joystick-button edge poller;
                // either source ends playback. Mouse state is a separate
                // input channel and does not skip the oracle cinematic.
                playback.advance();
                running = !input.quit;
                let skipped =
                    input.quit || !input.events.is_empty() || input.gamepad.button_events != 0;
                // 004c1d78: when the stream-status helper reports end, the
                // overview player jumps back to its setup entry and starts
                // the KDV again. Only overview sets `cinematic_loops`;
                // campaign-completion playback remains finite.
                if playback.finished() && !skipped && self.cinematic_loops {
                    playback.restart();
                    if let Some((_, handle)) = &self.menu_audio {
                        let master = audio::oracle_os_mixer_volume_word(
                            self.save_files.prefs.sound_volume_index(),
                        ) as f32
                            / f32::from(u16::MAX);
                        playback.start_audio(handle, master);
                    }
                }
                finish_cinematic = playback.finished() || skipped;
            }
            AppMode::Mission { session, net, .. } => {
                let size = session.frame_size();
                // MissionSession owns BAR0 input and rendering. This shell
                // consumes only reconstruction-level outcomes: BAR0 RMIS is
                // the same campaign-flow restart as debrief digit 1, while
                // BAR0 EXIT terminates the whole game rather than returning
                // to the roster. A lobby-launched session carries the
                // multiplayer client, staged through the same TLS channel
                // DirectMissionHost uses.
                let session_running = if let Some(taken) = net.take() {
                    let (net_back, running) =
                        crate::mission_session::advance_pointer_net(session, taken, input, mouse);
                    *net = Some(net_back);
                    running
                } else {
                    session.advance_pointer(input, mouse)
                };
                // BAR2's oracle volume rows write the host-owned preference
                // image here. The session has already applied the same cyclic
                // adjustment live; re-applying the authoritative image keeps
                // runtime state and the future opportunistic C3.SAV write in
                // agreement without giving the mission machine save-file
                // ownership.
                let preference_commands = session.take_preference_audio_commands();
                let preferences_changed = !preference_commands.is_empty();
                for command in preference_commands {
                    match command {
                        bar0::PauseCommand::AdjustSoundVolume(forward) => {
                            self.save_files.prefs.cycle_sound_volume(forward);
                        }
                        bar0::PauseCommand::AdjustInGameMusic(forward) => {
                            self.save_files.prefs.cycle_in_game_music(forward);
                        }
                        bar0::PauseCommand::AdjustMenuMusic(forward) => {
                            self.save_files.prefs.cycle_menu_music(forward);
                        }
                        _ => {}
                    }
                }
                if preferences_changed {
                    // Keep the frontend's live variable bank coherent with
                    // BAR2 writes so a later script-menu variable write does
                    // not overwrite them with a stale preference image.
                    self.menu_vars
                        .set("G", self.save_files.prefs.sound_volume_index());
                    self.menu_vars
                        .set("M", self.save_files.prefs.in_game_music_index());
                    self.menu_vars
                        .set("GA", self.save_files.prefs.menu_music_index());
                    session.apply_preference_block(&self.save_files.prefs);
                }
                // BAR3/BAR4/VIDEO are live mission writes, but comanche.cfg is
                // the extended host configuration of record. The session only
                // raises dirty flags; the shell performs the read-modify-write
                // here because file ownership is host scope, not mission scope.
                let (control_dirty, camera_dirty, video_dirty, gpu_renderer_dirty, anti_aliasing_dirty, render_distance_dirty) =
                    session.take_config_persistence_flags();
                if control_dirty {
                    let tuning = session.flight_tuning_snapshot();
                    if let Err(error) =
                        config_store::persist_control_configuration(&session.keybinds, &tuning)
                    {
                        eprintln!("warning: could not write comanche.cfg controls: {error}");
                    } else {
                        control_tuning_mirror = Some(tuning);
                    }
                }
                if camera_dirty {
                    if let Err(error) = config_store::persist_see_blades_from_inside(
                        session.camera_system.see_blades_from_inside,
                    ) {
                        eprintln!("warning: could not write comanche.cfg camera detail: {error}");
                    }
                }
                if video_dirty {
                    let (width, height) = session.configured_resolution;
                    // BAR6's resolution commit is live in the oracle: the
                    // framebuffer and resolution-scaled cockpit art rebuild
                    // in place without restarting the mission, the comanche.cfg
                    // geometry writes immediately, and `Z` mirrors the nearest
                    // retail video class into the save image. `session` borrows
                    // `self.mode`, so the save write spells out its disjoint
                    // fields rather than calling `self.persist()`.
                    session.resize_video(&mut self.assets);
                    if let Err(error) = config_store::persist_resolution(width, height) {
                        eprintln!("warning: could not write comanche.cfg resolution: {error}");
                    }
                    let class = retail_video_class(width);
                    self.save_files.prefs.bytes[RETAIL_VIDEO_CLASS_INDEX] = class;
                    self.menu_vars.set("Z", class);
                    if let Err(paths) = savefiles::write(&self.game_dir, &self.save_files) {
                        for path in paths {
                            eprintln!("warning: could not write {}", path.display());
                        }
                    }
                }
                if gpu_renderer_dirty {
                    if let Err(error) = config_store::persist_gpu_renderer(
                        session.renderer_mode == crate::cli_config::RendererMode::Gpu,
                    ) {
                        eprintln!("warning: could not write comanche.cfg GPU renderer: {error}");
                    }
                }
                if anti_aliasing_dirty {
                    if let Err(error) = config_store::persist_gpu_antialiasing_settings(
                        session.gpu_msaa,
                        session.gpu_fxaa,
                    ) {
                        eprintln!("warning: could not write comanche.cfg anti-aliasing: {error}");
                    }
                }
                if render_distance_dirty {
                    if let Err(error) = config_store::persist_render_distance_levels(
                        session.terrain_distance_level,
                        session.object_distance_level,
                    ) {
                        eprintln!("warning: could not write comanche.cfg render distances: {error}");
                    }
                }
                match session.take_host_request() {
                    Some(MissionHostRequest::RestartMission) => {
                        mission_transition = Some((MissionEndCommand::Restart, size));
                        running = true;
                    }
                    Some(MissionHostRequest::PlaybackMission) => {
                        mission_transition = Some((MissionEndCommand::Playback, size));
                        running = true;
                    }
                    Some(MissionHostRequest::SaveMissionObjects(bytes)) => {
                        // SMIS targets the mission's object-placement file,
                        // `<mission>.POS` beside the installed game data. The
                        // oracle uses its current-mission four-character token
                        // in exactly that filename template.
                        let filename = format!("{}.POS", self.mission_token.to_ascii_uppercase());
                        let path = self.game_dir.join(filename);
                        if let Err(error) = std::fs::write(&path, bytes) {
                            eprintln!("warning: could not write {}: {error}", path.display());
                        }
                        running = true;
                    }
                    Some(MissionHostRequest::MarkMissionBeaten) => {
                        // SWIN's companion write is campaign-grid state only
                        // (`b` in the active pilot image), not an immediate
                        // disk flush and not the mission-unwind score pass.
                        let pilot = self.selected_pilot();
                        if let Some((row, col)) = mission_grid_position(&self.mission_token) {
                            self.save_files.career.mark_mission_beaten(pilot, row, col);
                        }
                        running = true;
                    }
                    Some(MissionHostRequest::ExitGame) => {
                        running = false;
                        // BAR0 EXIT unwinds the escape-menu shell out of the
                        // game entirely; the oracle still writes the
                        // persistence pair on that path. No career write -
                        // quitting mid-mission is not a mission end.
                        exit_persist = true;
                    }
                    Some(MissionHostRequest::Disconnect) => {
                        // BAR0 DISC leaves a networked session but not the
                        // game: the EXIT frame already went out through the
                        // session, so unwind the mission back to the menus
                        // exactly like a debrief digit-2 exit.
                        mission_transition = Some((MissionEndCommand::Exit, size));
                        running = true;
                    }
                    Some(MissionHostRequest::LobbyReset) => {
                        // The lobby reset to `waiting` underneath the
                        // mission (admin restart/stop, empty roster, or a
                        // server terminal reset): abort the mission and
                        // land on the lobby screen rematch-ready. Nothing
                        // goes on the wire - the lobby is already reset.
                        lobby_reset_unwind = true;
                        mission_transition = Some((MissionEndCommand::Exit, size));
                        running = true;
                    }
                    None => {
                        running = session_running;
                        let mut command = session.end_flow.take_command();
                        // Oracle debrief keys (FUN_004be4e8): restart and
                        // playback are gated on DAT_0040eb48 < 2 - in a
                        // networked session only the exit command (0x0e) is
                        // live. A restart digit is consumed and ignored
                        // rather than treated as an exit.
                        if net.is_some()
                            && matches!(command, MissionEndCommand::Restart | MissionEndCommand::Playback)
                        {
                            command = MissionEndCommand::None;
                        }
                        if command != MissionEndCommand::None {
                            debrief_exit = command == MissionEndCommand::Exit;
                            mission_transition = Some((command, size));
                            running = true;
                        } else if !running {
                            mission_transition = Some((MissionEndCommand::Exit, size));
                            running = true;
                        }
                    }
                }
            }
        }
        if finish_cinematic {
            let service_followup = std::mem::take(&mut self.cinematic_service_followup);
            self.mode = AppMode::Menu;
            self.applied_gamma = u8::MAX;
            if service_followup {
                self.enter_completion_service_record();
            }
            self.start_menu_music();
        }
        if let Some(tuning) = control_tuning_mirror {
            self.mirror_oracle_control_vars(&tuning);
        }
        if let Some((command, _outgoing_size)) = mission_transition {
            // Capture the outgoing session's terminal state before it is
            // dropped or rebuilt: the oracle's escape-menu shell unwind
            // writes both persistence files, and a terminal mission end
            // accumulates the career once per session. A server-initiated
            // CLOSE (admin stop, kick) surfaces its reason as a notice on
            // the menu the player lands on.
            let mut mp_close_reason = None;
            let mut mp_kicked = false;
            let mut was_networked = false;
            let mut mp_client_recovered = None;
            let unwind = match &mut self.mode {
                AppMode::Mission { session, net, .. } => {
                    was_networked = net.is_some();
                    // Sever the network session on any unwind path. DISC and
                    // session aborts send EXIT (idempotent). Debrief exits and
                    // server epoch resets keep the still-open NetClient so it
                    // returns to the waiting lobby phase for a rematch.
                    if let Some(mut net) = net.take() {
                        mp_close_reason = net.close_reason.clone();
                        mp_kicked = net.kicked;
                        if debrief_exit || lobby_reset_unwind {
                            mp_client_recovered = Some(net.client);
                            // The lobby connection survives for a rematch,
                            // but this client is no longer flying: release
                            // its in-mission presence so the server can stop
                            // the epoch once every player has unwound.
                            if let Some(client) = mp_client_recovered.as_mut() {
                                let _ = client.send_mission_exit();
                            }
                        } else {
                            net.disconnect();
                        }
                    }
                    let player_alive = session
                        .sim
                        .player
                        .and_then(|id| session.sim.objects.get(id))
                        .map(|player| player.hull > 0)
                        .unwrap_or(false);
                    Some((
                        session.end_flow.terminal_kind(),
                        session.sim.tick,
                        session.sim.local_player_kill_stats(),
                        session.sim.mission_objectives_destroyed(),
                        session.cheat_counter,
                        player_alive,
                        session.playback_entered,
                    ))
                }
                AppMode::Menu | AppMode::Cinematic(_) => None,
            };
            let mut completion_cinematic = None;
            if let Some((kind, ticks, kill_stats, mission_target_kills, cheat_counter, player_alive, entered_playback)) = unwind {
                // Oracle DAT_004be5fc gate: once playback machinery is used,
                // the run can no longer mint career progress. The first
                // playback transition itself already trips that gate, even
                // though the outgoing live session's flag is still false.
                if entered_playback || command == MissionEndCommand::Playback {
                    self.persist();
                } else {
                    self.record_mission_unwind(
                        kind,
                        ticks,
                        kill_stats,
                        mission_target_kills,
                        cheat_counter,
                    );
                    completion_cinematic = cinematic::campaign_completion_asset(
                        &self.mission_token,
                        kind == Some(MissionEndKind::Win),
                        player_alive,
                        !was_networked,
                    );
                }
            } else {
                self.persist();
            }
            // Networked debrief: digit 1 has no oracle meaning in a lobby -
            // RMIS is gated on DAT_0040eb48 < 2 and a rebuild would detach the
            // client from the authoritative epoch - so restart collapses onto
            // the exit path. The EXIT frame already went out in the unwind
            // above.
            let command = if was_networked && command == MissionEndCommand::Restart {
                MissionEndCommand::Exit
            } else {
                command
            };
            match command {
                MissionEndCommand::Exit => {
                    // Oracle debrief digit 2 injects command tag 0x0e; the
                    // sim loop observes that tag, runs frontend cleanup, and
                    // returns to the duty-roster path. In a networked
                    // session that path is the multiplayer lobby screen -
                    // the preserved join context lets the player re-enter
                    // the same server for a rematch once the lobby accepts
                    // joins again.
                    self.mode = AppMode::Menu;
                    // The gamma guard below only rebuilds the mission's
                    // display palette on an index move; any mode swap must
                    // re-arm it or the incoming palette keeps the stale
                    // gamma-scaled copy of the outgoing mode's palette.
                    self.applied_gamma = u8::MAX;
                    let mut menu_selection = 0;
                    if was_networked {
                        match self.mp_return.take() {
                            Some(saved) => self.mp = Some(saved),
                            None => self.enter_multiplayer(),
                        }
                        self.screen = MenuScreen::Multiplayer;
                        self.mp_selected = 0;
                        if let Some(join) = self.mp.as_mut() {
                            // A debrief exit keeps the joined client alive:
                            // the lobby is already back in `waiting` with
                            // the roster preserved, so READY/START_REQUEST
                            // can fire a rematch without re-JOIN. DISC and
                            // abort paths leave `mp_client_recovered` empty
                            // and fall back to the browse/rejoin flow.
                            join.client = mp_client_recovered.take();
                            join.ready = false;
                            join.stage = MpStage::List;
                            if lobby_reset_unwind {
                                if join.client.is_some() {
                                    join.status =
                                        "LOBBY RESET - READY FOR REMATCH".to_string();
                                } else {
                                    join.status =
                                        "LOBBY RESET - REJOIN TO PLAY AGAIN".to_string();
                                    fetch_mp_lobbies(join);
                                }
                            } else if join.client.is_some() {
                                join.status =
                                    "MISSION COMPLETE - LOBBY RESET FOR REMATCH".to_string();
                            } else {
                                join.status =
                                    "MISSION COMPLETE - REJOIN TO PLAY AGAIN".to_string();
                                fetch_mp_lobbies(join);
                            }
                        }
                    } else {
                        menu_selection = self.restore_single_player_mission_menu();
                    }
                    self.selected = menu_selection;
                    let cinematic_started = completion_cinematic
                        .map(|filename| self.start_campaign_cinematic(filename))
                        .unwrap_or(false);
                    if !cinematic_started {
                        self.start_menu_music();
                    }
                    if let Some(reason) = mp_close_reason {
                        self.notice = Some(if mp_kicked {
                            format!("KICKED FROM LOBBY: {reason}")
                        } else {
                            format!("SERVER CLOSED SESSION: {reason}")
                        });
                    }
                }
                MissionEndCommand::Restart => {
                    // Oracle debrief digit 1 (and BAR0 RMIS) reinitializes the
                    // same mission and starts a fresh recording. The mission
                    // machine itself is rebuilt here, threaded with the
                    // selected token. A BAR0
                    // VIDEO edit is already persisted by the host drain above,
                    // so rereading the configuration is also the resolution
                    // change application point.
                    let (width, height) = mission_resolution(None);
                    let vehicle = self.selected_vehicle_profile();
                    let (mut session, palette) = build_mission_session_sized_with_loadout(
                        &mut self.assets,
                        &self.mission_token.clone(),
                        width,
                        height,
                        preflight_stores,
                        vehicle,
                    );
                    session.renderer_mode = configured_renderer();
                    session.apply_preference_block(&self.save_files.prefs);
                    session.pilot_name = self
                        .save_files
                        .career
                        .pilot_name(self.save_files.career.selected_pilot as usize);
                    install_mission_audio(&mut session, &mut self.assets);
                    self.mode = AppMode::Mission {
                        session,
                        palette,
                        net: None,
                    };
                    self.applied_gamma = u8::MAX;
                }
                MissionEndCommand::Playback => {
                    // Oracle debrief digit 3 (and BAR0 REVP) first performs
                    // the same mission restart as RMIS, then converts the
                    // preserved in-memory recording to state-6 playback.
                    // Capture the recording before replacing the outgoing
                    // session; state 6 keeps camera input live during replay.
                    let recording = match &self.mode {
                        AppMode::Mission { session, .. } => session.recording_snapshot(),
                        AppMode::Menu | AppMode::Cinematic(_) => None,
                    };
                    let (width, height) = mission_resolution(None);
                    let vehicle = self.selected_vehicle_profile();
                    let (mut session, palette) = build_mission_session_sized_with_loadout(
                        &mut self.assets,
                        &self.mission_token.clone(),
                        width,
                        height,
                        preflight_stores,
                        vehicle,
                    );
                    session.renderer_mode = configured_renderer();
                    session.apply_preference_block(&self.save_files.prefs);
                    session.pilot_name = self
                        .save_files
                        .career
                        .pilot_name(self.save_files.career.selected_pilot as usize);
                    if let Some(recording) = recording {
                        if let Err(error) = session.begin_revp_playback(recording) {
                            eprintln!("warning: could not start mission playback: {error:?}");
                        }
                    }
                    install_mission_audio(&mut session, &mut self.assets);
                    self.mode = AppMode::Mission {
                        session,
                        palette,
                        net: None,
                    };
                    self.applied_gamma = u8::MAX;
                }
                MissionEndCommand::None => {}
            }
        }
        if launch {
            // Byte-verified: the WAV loop is the pre-launch soundtrack,
            // menu/preflight context only - it must stop when the mission
            // starts.
            self.stop_menu_music();
            if let Some((mut session, palette)) = self.pending_launch.take() {
                // The loading interstitial already built and preference-
                // tuned the session; only mission audio remains.
                install_mission_audio(&mut session, &mut self.assets);
                self.mode = AppMode::Mission {
                    session,
                    palette,
                    net: None,
                };
                self.applied_gamma = u8::MAX;
            } else {
                let (width, height) = mission_resolution(None);
                let token = self.mission_token.clone();
                let launch_stores = self.preflight_stores();
                let vehicle = self.selected_vehicle_profile();
                let (mut session, palette) = build_mission_session_sized_with_loadout(
                    &mut self.assets,
                    &token,
                    width,
                    height,
                    launch_stores,
                    vehicle,
                );
                session.renderer_mode = configured_renderer();
                session.apply_preference_block(&self.save_files.prefs);
                session.pilot_name = self
                    .save_files
                    .career
                    .pilot_name(self.save_files.career.selected_pilot as usize);
                install_mission_audio(&mut session, &mut self.assets);
                self.mode = AppMode::Mission {
                    session,
                    palette,
                    net: None,
                };
                self.applied_gamma = u8::MAX;
            }
        }
        if exit_persist {
            self.persist();
        }
        // BAR6 `|L+6` gamma is a presentation transform over whichever
        // palette the mode is showing. Menu palettes change per screen
        // family, so the menu side always rebuilds; the mission side only
        // rebuilds on an index move like DirectMissionHost.
        let gamma = bar0::gamma_index();
        match &self.mode {
            AppMode::Menu => {
                self.display_palette = gamma_scaled_palette(&self.menu_visuals().palette, gamma);
                self.applied_gamma = gamma;
            }
            AppMode::Mission { palette, .. } => {
                if gamma != self.applied_gamma {
                    self.display_palette = gamma_scaled_palette(palette.as_ref(), gamma);
                    self.applied_gamma = gamma;
                }
            }
            AppMode::Cinematic(playback) => {
                // Truecolor KDV playback negotiates a fresh median-cut palette
                // for each decoded video frame, so unlike the static mission
                // palette this copy must follow playback even when gamma is unchanged.
                self.display_palette = gamma_scaled_palette(playback.palette(), gamma);
                self.applied_gamma = gamma;
            }
        }
        running
    }

    fn render(&mut self, out: &mut [u8]) {
        match &mut self.mode {
            AppMode::Menu => self.draw_menu(out),
            AppMode::Mission { session, .. } => {
                // BAR0 overlay composition is internal to the mission session,
                // so menu-launched and direct missions share one render path.
                session.render(out);
            }
            AppMode::Cinematic(playback) => playback.render(out),
        }
    }

    fn take_presentation_time_pause(&mut self) -> bool {
        match &mut self.mode {
            AppMode::Mission { session, .. } => session.take_presentation_time_pause(),
            AppMode::Menu | AppMode::Cinematic(_) => false,
        }
    }

    fn palette(&self) -> Option<&[[u8; 3]; 256]> {
        // Before the first advance the gamma-scaled copy is unset; hand
        // back the live palette so headless captures render normally.
        if self.applied_gamma == u8::MAX {
            return match &self.mode {
                AppMode::Menu => Some(&self.menu_visuals().palette),
                AppMode::Mission { palette, .. } => Some(palette.as_ref()),
                AppMode::Cinematic(playback) => Some(playback.palette()),
            };
        }
        Some(self.display_palette.as_ref())
    }

    fn gamepad_host_config(&self) -> cg_shell::GamepadHostConfig {
        self.gamepad_host_config.clone()
    }

    /// BAR6 `|Y.0` Full Screen: the runtime video-variable bank is the
    /// owned state; the shell applies the window transition on the next
    /// presented frame - identical to the direct-mission host.
    fn fullscreen(&self) -> bool {
        bar0::fullscreen_requested()
    }

    /// The preflight modal (briefing/map/loadout) draws the oracle's
    /// `DAT_004b88a0` software cursor sprite as the last step of every page
    /// redraw, so the host OS cursor hides while that screen owns the frame
    /// - matching the oracle, where only the custom cursor is visible.
    fn os_cursor_visible(&self) -> bool {
        !matches!(&self.mode, AppMode::Cinematic(_))
            && !matches!(&self.mode, AppMode::Menu if matches!(self.screen, MenuScreen::Preflight | MenuScreen::Credits))
    }

    fn set_gpu_display_capabilities(&mut self, capabilities: cg_shell::GpuDisplayCapabilities) {
        self.gpu_capabilities = capabilities;
        if let AppMode::Mission { session, .. } = &mut self.mode {
            session.gpu_capabilities = capabilities;
        }
    }

    fn gpu_world_requested(&self) -> bool {
        match &self.mode {
            AppMode::Mission { session, .. } => session.gpu_world_requested(),
            AppMode::Menu | AppMode::Cinematic(_) => false,
        }
    }

    fn gpu_world_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        match &self.mode {
            AppMode::Mission { session, .. } => session.gpu_world_source_viewport(),
            AppMode::Menu | AppMode::Cinematic(_) => None,
        }
    }

    fn gpu_inset_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        match &self.mode {
            AppMode::Mission { session, .. } => session.gpu_inset_source_viewport(),
            AppMode::Menu | AppMode::Cinematic(_) => None,
        }
    }

    fn gpu_overlay_transparent(
        &self,
        pixel_x: usize,
        pixel_y: usize,
        palette_index: u8,
    ) -> bool {
        match &self.mode {
            AppMode::Mission { session, .. } => {
                session.gpu_overlay_transparent(pixel_x, pixel_y, palette_index)
            }
            AppMode::Menu | AppMode::Cinematic(_) => false,
        }
    }

    fn render_gpu_world(
        &mut self,
        device: &cg_shell::wgpu::Device,
        queue: &cg_shell::wgpu::Queue,
        encoder: &mut cg_shell::wgpu::CommandEncoder,
        target: &cg_shell::wgpu::TextureView,
        format: cg_shell::wgpu::TextureFormat,
        viewport: cg_shell::GpuWorldViewport,
        tads_viewport: Option<cg_shell::GpuWorldViewport>,
        palette: &[[u8; 3]; 256],
    ) -> bool {
        match &mut self.mode {
            AppMode::Mission { session, .. } => session.render_gpu_world(
                device,
                queue,
                encoder,
                target,
                format,
                viewport,
                tads_viewport,
                palette,
            ),
            AppMode::Menu | AppMode::Cinematic(_) => false,
        }
    }

    fn note_frame_timing(&mut self, timing: cg_shell::PresentedFrameTiming) {
        if let AppMode::Mission { session, .. } = &mut self.mode {
            session.note_frame_timing(timing);
        }
    }
}
