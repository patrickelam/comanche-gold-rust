use super::*;

fn press_key(session: &mut MissionSession, key: Key) {
    assert!(session.advance(&key_edge_input(key)));
}

fn open_pause_category(session: &mut MissionSession, category_steps: usize) {
    press_key(session, Key::Escape);
    for _ in 0..category_steps {
        press_key(session, Key::ArrowRight);
    }
}

fn enter_pause_item(session: &mut MissionSession) {
    press_key(session, Key::ArrowDown);
}

#[test]
fn resolution_parser_accepts_reasonable_dimensions_only() {
    assert_eq!(parse_resolution("1280x800"), Some((1280, 800)));
    assert_eq!(parse_resolution("640X400"), Some((640, 400)));
    assert_eq!(parse_resolution("320x200"), Some((320, 200)));
    assert_eq!(parse_resolution("0x200"), None);
    assert_eq!(parse_resolution("4097x200"), None);
    assert_eq!(parse_resolution("1280"), None);
}

#[test]
fn frame_dump_tick_parser_accepts_positive_frame_tick_pairs() {
    assert_eq!(
        parse_frame_dump_ticks("20=252, 180=2169,420=5049").unwrap(),
        vec![(20, 252), (180, 2169), (420, 5049)]
    );
    assert!(parse_frame_dump_ticks("20").is_err());
    assert!(parse_frame_dump_ticks("0=252").is_err());
    assert!(parse_frame_dump_ticks("20=0").is_err());
    assert!(parse_frame_dump_ticks("").is_err());
}

#[test]
fn escape_overlay_keeps_sim_live_captures_input_and_reports_restart_to_host() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let idle_input = empty_input();
    session.advance(&idle_input);

    // A more specific input context owns ESC first: numeric altitude
    // entry cancels on Escape rather than opening BAR0.
    session.altitude_modal = Some(input::AltitudeEntryModal::default());
    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(!session.pause_open());
    assert!(session.altitude_modal.is_none());
    let live_tick = session.sim.tick;

    // The opening ESC edge is consumed by the mission loop itself. It
    // neither exits the session nor passes through the freshly opened
    // overlay as a same-tick close edge. The quantum still advances: BAR0
    // captures player input without freezing the world.
    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(session.pause_open());
    assert_eq!(session.sim.tick, live_tick + 1);
    for step in 1i64..=3 {
        assert!(session.advance(&idle_input));
        assert_eq!(
            session.sim.tick,
            live_tick + 1 + step,
            "BAR0 owns player input while the sim continues"
        );
    }

    // Menu capture is complete rather than selective key filtering: the
    // collective preset edge is consumed by the overlay and never reaches
    // the flight mapper even though BAR0 itself ignores digit keys.
    let collective_before = session.collective;
    assert!(session.advance(&key_edge_input(Key::Digit0)));
    assert_eq!(session.collective, collective_before);
    assert!(session.pause_open());

    // CONTROL/REVERSE PITCH writes the session keybind inversion state
    // live. Right switches tabs while the bar owns focus; Down enters the
    // dropped submenu at row 0, where Enter activates REVERSE PITCH.
    // The oracle's FUN_00458911 returns `_ESC` the moment the Escape
    // event arrives: ESC closes the whole menu rather than collapsing
    // the dropped submenu first.
    press_key(&mut session, Key::ArrowRight);
    enter_pause_item(&mut session);
    press_key(&mut session, Key::Enter);
    assert!(session.keybinds.invert_pitch);
    assert!(
        session.pause_open(),
        "toggling an option must not close BAR0"
    );
    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(
        !session.pause_open(),
        "ESC dispatches _ESC unconditionally, closing the whole menu"
    );
    let tick_before_resume = session.sim.tick;
    assert!(session.advance(&idle_input));
    assert_eq!(
        session.sim.tick,
        tick_before_resume + 1,
        "the closing menu quantum is still a live simulation quantum"
    );

    // GAME/RESTART MISSION does not mutate the mission in place. The
    // session exposes the reconstruction request so whichever host owns
    // the assets can rebuild using its campaign/direct-mission policy.
    // Reopening lands on the tab bar; entering the submenu and moving one
    // row down reaches RMIS.
    press_key(&mut session, Key::Escape);
    enter_pause_item(&mut session);
    press_key(&mut session, Key::ArrowDown);
    press_key(&mut session, Key::Enter);
    assert_eq!(
        session.take_host_request(),
        Some(MissionHostRequest::RestartMission)
    );
}

#[test]
fn pause_key_freezes_sim_without_opening_escape_menu() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let idle_input = empty_input();
    assert!(session.advance(&idle_input));
    let live_tick = session.sim.tick;

    assert!(session.advance(&key_edge_input(Key::Pause)));
    assert!(session.sim_frozen);
    assert!(
        !session.pause_open(),
        "Pause/Break is a sim freeze, not BAR0"
    );
    assert_eq!(
        session.sim.tick, live_tick,
        "the freeze-toggle edge is consumed"
    );

    for _ in 0..3 {
        assert!(session.advance(&idle_input));
        assert_eq!(session.sim.tick, live_tick);
    }
    let collective_before = session.collective;
    assert!(session.advance(&key_edge_input(Key::Digit0)));
    assert_eq!(session.sim.tick, live_tick);
    assert_eq!(session.collective, collective_before);

    assert!(session.advance(&key_edge_input(Key::Pause)));
    assert!(!session.sim_frozen);
    assert_eq!(
        session.sim.tick, live_tick,
        "the unfreeze-toggle edge is consumed"
    );
    assert!(session.advance(&idle_input));
    assert_eq!(session.sim.tick, live_tick + 1);
}

#[test]
fn pause_detail_volume_rows_adjust_live_mixer_and_queue_oracle_preference_writes() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));

    // Open BAR0 on the tab bar and step across GAME/CONTROL/OPTIONS to
    // DETAIL. Down enters the dropped submenu at row 0.
    open_pause_category(&mut session, 3);
    enter_pause_item(&mut session);

    // BAR2 row 0 is the oracle `|Y.4` blade-visibility toggle. It is
    // live camera state and raises the host-config persistence flag.
    assert!(!session.camera_system.see_blades_from_inside);
    press_key(&mut session, Key::Enter);
    assert!(session.camera_system.see_blades_from_inside);
    assert!(session.camera_config_dirty);
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert!(!session.camera_system.see_blades_from_inside);

    // The oracle's cyclic `|G+n` rows take their two activation
    // directions from accept (`+`), the physical '-' key, and the host's
    // item-focus Left/Right adjustment. The session applies immediately
    // and queues the persisted G write for the save-image-owning host.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.sound_volume_index, 6);
    assert!(session.advance(&key_edge_input(Key::NumpadSubtract)));
    assert_eq!(session.sound_volume_index, 5);

    // BAR2's oracle order is Sound, Menu Music, then the independent
    // in-game music oracle variable M.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.in_game_music_index, 3);

    // Rotor is the first host-only category trim. Its identity index is
    // 7; incrementing wraps to zero without inventing a persisted byte.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(
        session.sfx_category_index(crate::audio::SfxCategory::Rotor),
        0
    );

    let commands = session.take_preference_audio_commands();
    assert_eq!(
        commands,
        vec![
            crate::bar0::PauseCommand::AdjustSoundVolume(true),
            crate::bar0::PauseCommand::AdjustSoundVolume(false),
            crate::bar0::PauseCommand::AdjustInGameMusic(true),
        ],
        "only oracle-backed G/M/GA rows enter the host persistence queue"
    );
}

#[test]
fn gamepad_bumpers_step_bar0_tabs_and_dpad_adjusts_option_values() {
    use cg_shell::gamepad_button as gpb;
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));
    assert_eq!(session.sound_volume_index, 5);

    // Start opens BAR0 on the tab bar. Three right bumpers step
    // GAME -> CONTROL -> OPTIONS -> DETAIL without entering the submenu.
    assert!(session.advance(&pad_input(gpb::START)));
    assert!(session.pause_open());
    for _ in 0..3 {
        assert!(session.advance(&pad_input(gpb::RIGHT_BUMPER)));
    }
    // D-pad down enters the dropped submenu; a second down reaches the
    // Sound Volume row, and D-pad right increments it like ArrowRight.
    assert!(session.advance(&pad_input(gpb::DPAD_DOWN)));
    assert!(session.advance(&pad_input(gpb::DPAD_DOWN)));
    assert!(session.advance(&pad_input(gpb::DPAD_RIGHT)));
    assert_eq!(session.sound_volume_index, 6);
    assert!(session.pause_open(), "adjusting a value keeps BAR0 open");

    // D-pad left decrements the same row; it must not step the tab bar.
    assert!(session.advance(&pad_input(gpb::DPAD_LEFT)));
    assert_eq!(session.sound_volume_index, 5);
    assert!(session.pause_open());

    // A bumper still steps tabs from item focus without firing the row.
    assert!(session.advance(&pad_input(gpb::RIGHT_BUMPER)));
    assert_eq!(session.sound_volume_index, 5);
    assert!(session.pause_open());

    // B backs out of BAR0 like Escape.
    assert!(session.advance(&pad_input(gpb::EAST)));
    assert!(!session.pause_open());
}

#[test]
fn escape_menu_renderer_row_cycles_live_backend_and_marks_shell_time_pause() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));
    assert_eq!(session.renderer_mode, RendererMode::CpuOriginal);

    // Open BAR0 on the tab bar and step across GAME/CONTROL/OPTIONS/DETAIL
    // to VIDEO. VIDEO rows are Full Screen, Gamma, Resolution, Renderer,
    // MSAA, FXAA, Terrain Distance, Object Detail/Dist; the first Down
    // enters item focus and the next three reach Renderer.
    open_pause_category(&mut session, 4);
    for _ in 0..4 {
        press_key(&mut session, Key::ArrowDown);
    }

    let before_toggle_tick = session.sim.tick;
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.renderer_mode, RendererMode::CpuEnhanced);
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.renderer_mode, RendererMode::Gpu);
    assert!(
        !session.gpu_fallback_reported,
        "an explicit GPU selection retries after any earlier presentation fallback"
    );
    assert!(session.gpu_renderer_config_dirty);
    assert!(
        session.presentation_time_pause_pending,
        "single-player CPU->GPU transitions ask the shell to exclude upload time"
    );
    assert_eq!(
        session.sim.tick,
        before_toggle_tick + 2,
        "the pause is a fixed-timestep timebase adjustment, not a dropped menu quantum"
    );
    let flags = session.take_config_persistence_flags();
    assert_eq!(flags, (false, false, false, true, false, false));
    assert!(
        FrameSource::take_presentation_time_pause(&mut session),
        "the shell consumes the one-shot transition pause request"
    );
    assert!(!FrameSource::take_presentation_time_pause(&mut session));

    // Toggling back is immediate, drops the hardware renderer resources,
    // and does not request another upload pause.
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.renderer_mode, RendererMode::CpuOriginal);
    assert!(session.gpu_renderer.is_none());
    assert!(!session.presentation_time_pause_pending);
    assert!(session.gpu_renderer_config_dirty);
    let _ = session.take_config_persistence_flags();

    // The MSAA row sits immediately below Renderer. While a CPU backend is
    // active it is visible but disabled: activation neither changes the
    // setting nor raises a persistence write.
    assert_eq!(session.gpu_msaa, crate::config_store::GpuMsaaMode::Off);
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.gpu_msaa, crate::config_store::GpuMsaaMode::Off);
    assert!(!session.anti_aliasing_config_dirty);

    // Re-enable GPU presentation, return to MSAA, and cycle only the modes
    // the reported adapter format supports. With 2x/4x both present the row
    // runs OFF -> 2X -> 4X -> OFF and raises only its own persistence flag.
    session.gpu_capabilities = cg_shell::GpuDisplayCapabilities {
        msaa_2x: true,
        msaa_4x: true,
    };
    assert!(session.advance(&key_edge_input(Key::ArrowUp)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.renderer_mode, RendererMode::CpuEnhanced);
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.renderer_mode, RendererMode::Gpu);
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.gpu_msaa, crate::config_store::GpuMsaaMode::X2);
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.gpu_msaa, crate::config_store::GpuMsaaMode::X4);
    assert!(session.anti_aliasing_config_dirty);
    let flags = session.take_config_persistence_flags();
    assert_eq!(flags, (false, false, false, true, true, false));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.gpu_msaa, crate::config_store::GpuMsaaMode::Off);
    let _ = session.take_config_persistence_flags();

    // FXAA is independent of MSAA and remains a two-state row.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert!(session.gpu_fxaa);
    assert!(session.anti_aliasing_config_dirty);
    let flags = session.take_config_persistence_flags();
    assert_eq!(flags, (false, false, false, false, true, false));

    // The host-only distance rows sit immediately below FXAA. They
    // cycle live presentation state in both directions and raise the host's
    // render-distance persistence flag without touching video/backend flags.
    assert_eq!(session.terrain_distance_level, 0);
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.terrain_distance_level, 1);
    assert!(session.advance(&key_edge_input(Key::NumpadSubtract)));
    assert_eq!(session.terrain_distance_level, 0);
    assert!(session.render_distance_config_dirty);

    assert_eq!(session.object_distance_level, 0);
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.object_distance_level, 1);
    assert!(session.render_distance_config_dirty);
    let flags = session.take_config_persistence_flags();
    assert_eq!(flags, (false, false, false, false, false, true));
}

#[test]
fn escape_menu_cheats_rows_apply_oracle_tags_with_counter_and_feedback() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));

    // Open BAR0 on the tab bar and step across GAME/CONTROL/OPTIONS/DETAIL/
    // VIDEO to the host-only CHEATS cell, then enter its submenu.
    open_pause_category(&mut session, 5);
    enter_pause_item(&mut session);

    // Row 0 is Repair Damage: identical to typing `fixme` - hull and
    // subsystem health restore, the counter increments, and the oracle
    // feedback string is queued.
    let player = session.sim.player.expect("mission player");
    let initial_hp = session.player_initial_hp;
    {
        let object = session.sim.objects.get_mut(player).expect("player object");
        object.hull = 1;
        object.dynamics.engine_health = 2;
    }
    assert!(session.advance(&key_edge_input(Key::Enter)));
    let object = session.sim.objects.get(player).expect("player object");
    assert_eq!(object.hull, initial_hp);
    assert_eq!(object.dynamics.engine_health, 10);
    assert_eq!(session.cheat_counter, 1);
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Cheat - Fix Damage!")
    );
    assert!(
        session.pause_open(),
        "the menu stays open so cheat rows can be applied in sequence"
    );

    // Five downs reach GPS Hellfires (oracle tag 6): ten Sidewinders, the
    // Hellfire lanes untouched, exactly like typing `harmony`.
    session.sim.weapons.hellfires = 4;
    session.sim.weapon_capacity.hellfires = 5;
    for _ in 0..5 {
        assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    }
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.sim.weapons.sidewinders, 10);
    assert_eq!(session.sim.weapon_capacity.sidewinders, 10);
    assert_eq!(session.sim.weapons.hellfires, 4);
    assert_eq!(session.sim.weapon_capacity.hellfires, 5);
    assert_eq!(session.cheat_counter, 2);
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Cheat - GPS Hellfires!")
    );

    // Escape closes the overlay back to ordinary play.
    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(!session.pause_open());
}

#[test]
fn escape_menu_toggle_cheats_hold_cancel_and_report_state() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let idle_input = empty_input();
    assert!(session.advance(&idle_input));

    // Open BAR0 on the tab bar, step across to CHEATS, enter the submenu,
    // and move down to Freeze Time.
    open_pause_category(&mut session, 5);
    enter_pause_item(&mut session);
    for _ in 0..3 {
        press_key(&mut session, Key::ArrowDown);
    }

    // Engage: the oracle accepted-cheat path runs (counter, message,
    // lane write) and the lane stays as a binary state - no decay exists.
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.cheat_counter, 1);
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Cheat - Freeze Time!")
    );

    // After 100 quanta an oracle countdown would have visibly decayed;
    // the binary lane holds the oracle activation value exactly.
    for _ in 0..100 {
        assert!(session.advance(&idle_input));
    }
    assert_eq!(
        session.sim.universe_freeze_countdown(),
        0xe10,
        "the lane is binary: no decay, exactly the activation value"
    );

    // Disengage: same row, second activation cancels without a further
    // counter increment - the score was already invalidated on engage.
    assert!(session.pause_open());
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.cheat_counter, 1);
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Cheat - Freeze Time OFF!")
    );
    for _ in 0..4 {
        assert!(session.advance(&idle_input));
    }
    assert_eq!(session.sim.universe_freeze_countdown(), 0);

    // Invisible is the next row down - same toggle shape through the
    // signature-suppression lane.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.cheat_counter, 2);
    for _ in 0..8 {
        assert!(session.advance(&idle_input));
    }
    assert_eq!(
        session.sim.signature_suppression_countdown(),
        900,
        "the lane is binary: exactly the activation value, no decay"
    );
    assert!(session.advance(&key_edge_input(Key::Enter)));
    for _ in 0..4 {
        assert!(session.advance(&idle_input));
    }
    assert_eq!(session.sim.signature_suppression_countdown(), 0);
    assert_eq!(session.cheat_counter, 2);

    // Mercenary: spawn a bad-team (0x40) object, engage from the last row,
    // and the oracle scan dual-flags it; disengaging clears the good-team
    // bit back off.
    let player_id = session.sim.player.expect("mission player");
    let mut mercenary_object = session
        .sim
        .objects
        .get(player_id)
        .expect("player object")
        .clone();
    mercenary_object.flags = 0x40;
    let mercenary_id = session.sim.objects.spawn(mercenary_object);
    for _ in 0..2 {
        assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    }
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert!(session.cheat_mercenary_active);
    assert_eq!(session.cheat_counter, 3);
    assert_eq!(
        session.sim.objects.get(mercenary_id).expect("merc object").flags & 0xc0,
        0xc0,
        "engaging dual-flags the bad-team object"
    );
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert!(!session.cheat_mercenary_active);
    assert_eq!(
        session.sim.objects.get(mercenary_id).expect("merc object").flags & 0xc0,
        0x40,
        "disengaging clears the good-team bit back off"
    );
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Cheat - Mercenary OFF!")
    );
    assert_eq!(session.cheat_counter, 3);
}

#[test]
fn escape_menu_end_mission_enters_the_normal_debrief_flow() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));
    let live_tick = session.sim.tick;

    // BAR0 opens on the tab bar. Entering GAME and moving three rows down
    // reaches ABRT in BAR1 order: _ESC · RMIS · ABOU · ABRT.
    press_key(&mut session, Key::Escape);
    enter_pause_item(&mut session);
    press_key(&mut session, Key::ArrowDown);
    press_key(&mut session, Key::ArrowDown);
    press_key(&mut session, Key::ArrowDown);
    press_key(&mut session, Key::Enter);
    assert!(!session.pause_open());
    assert!(
        session.end_flow.in_debrief(),
        "ABRT injects command 0x0f rather than tearing down"
    );
    assert!(
        session.sim.mission_ended(),
        "ABRT also reaches caseD's end-of-mission latch in single player"
    );
    assert_eq!(
        session.sim.tick,
        live_tick + 6,
        "the six escape-menu input quanta all advance the live simulation"
    );

    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(!session.pause_open(), "mission-end input context owns ESC");
}

#[test]
fn objective_end_key_latches_sim_end_sequence_in_single_player() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&empty_input()));

    session.sim.mission_state = 1;
    assert!(session.advance(&empty_input()));
    assert_eq!(
        session.end_flow.phase,
        crate::mission_end::MissionEndPhase::ObjectiveBanner
    );
    assert!(!session.sim.mission_ended());

    assert!(session.advance(&key_edge_input(Key::KeyE)));
    assert!(
        session.sim.mission_ended(),
        "the objective-banner E key is packed control command 0x0f, not only a host debrief key"
    );
    assert!(session.end_flow.in_debrief());
}

#[test]
fn mission_terminal_mapping_separates_objective_loss_from_player_death() {
    let mut sim = cg_core::Sim::new();
    sim.mission_state = 1;
    assert_eq!(mission_end_kind(&sim), Some(MissionEndKind::Win));
    sim.mission_state = 2;
    assert_eq!(mission_end_kind(&sim), Some(MissionEndKind::End));

    let player = sim.objects.spawn(test_player_object(500));
    sim.player = Some(player);
    sim.mission_state = 3;
    assert_eq!(mission_end_kind(&sim), Some(MissionEndKind::Lose));
    sim.objects.get_mut(player).unwrap().hull = 0;
    assert_eq!(mission_end_kind(&sim), Some(MissionEndKind::PlayerDown));
}

#[test]
fn objective_banner_waits_for_end_key_then_accepts_only_debrief_commands() {
    let mut flow = MissionEndFlow::new();
    flow.observe_terminal(MissionEndKind::Win, 100);
    assert_eq!(
        flow.banner_text(100),
        Some("Objectives Complete - Press \"E\" to End")
    );

    // Digit-key input is inert before command 0x0f reaches the debrief
    // context; in normal flight those same digits remain collective keys.
    flow.advance(false, true, true, true, 101, 0);
    assert!(!flow.in_debrief());
    assert_eq!(flow.take_command(), MissionEndCommand::None);

    flow.advance(true, false, false, false, 102, 0);
    assert!(flow.in_debrief());
    assert_eq!(flow.banner_text(102), Some("Objectives Complete"));

    flow.advance(false, true, false, false, 103, 0);
    assert_eq!(flow.take_command(), MissionEndCommand::Restart);
    flow.advance(false, false, true, false, 104, 0);
    assert_eq!(flow.take_command(), MissionEndCommand::Exit);
}

#[test]
fn lose_banner_and_end_trigger_follow_their_oracle_variants() {
    let mut lose = MissionEndFlow::new();
    lose.observe_terminal(MissionEndKind::Lose, 10);
    assert_eq!(
        lose.banner_text(10),
        Some("Mission Objectives Lost - Press \"E\" to End")
    );
    lose.advance(true, false, false, false, 11, 0);
    assert_eq!(lose.banner_text(11), Some("Mission Objectives Lost"));

    let mut end = MissionEndFlow::new();
    end.observe_terminal(MissionEndKind::End, 20);
    assert!(end.in_debrief());
    // END directly activates the end sequencer/debrief. It is not a WIN
    // or LOSE objective latch, so no objective banner is selected.
    assert_eq!(end.banner_text(20), None);
}

#[test]
fn player_death_banner_and_debrief_use_exact_oracle_tick_gates() {
    let mut flow = MissionEndFlow::new();
    flow.observe_terminal(MissionEndKind::PlayerDown, 100);

    // MDOA appears strictly more than 0xb3 ticks after the death latch.
    assert_eq!(flow.banner_text(100 + 0xb3), None);
    assert_eq!(
        flow.banner_text(100 + 0xb3 + 1),
        Some("Comanche Down, Mission Failed")
    );

    // Debrief requires both sides of the crash gate: low wreck and more
    // than 0x167 elapsed ticks. Both comparisons are strict as decoded.
    flow.advance(false, false, false, false, 100 + 0x167, 0xd5551);
    assert!(!flow.in_debrief());
    flow.advance(false, false, false, false, 100 + 0x167 + 1, 0xd5552);
    assert!(!flow.in_debrief());
    flow.advance(false, false, false, false, 100 + 0x167 + 2, 0xd5551);
    assert!(flow.in_debrief());
    assert_eq!(
        flow.banner_text(100 + 0x167 + 2),
        Some("Comanche Down, Mission Failed")
    );
}

#[test]
fn default_e_end_binding_is_suppressed_by_alt_e_rotor_chord() {
    let keybinds = Keybinds::defaults();
    assert_eq!(keybinds.keys(MISSION_END), &["E".to_string()]);
    assert_eq!(keybinds.keys(DEBRIEF_RESTART), &["1".to_string()]);
    assert_eq!(keybinds.keys(DEBRIEF_EXIT), &["2".to_string()]);
    assert_eq!(keybinds.keys(DEBRIEF_PLAYBACK), &["3".to_string()]);

    let plain_e = InputState {
        pressed: vec![Key::KeyE],
        events: vec![Key::KeyE],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(objective_end_key_pressed(&plain_e, &keybinds));

    let alt_e = InputState {
        pressed: vec![Key::KeyE, Key::AltLeft],
        events: vec![Key::KeyE],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(!objective_end_key_pressed(&alt_e, &keybinds));
    assert!(input::action_edge(&alt_e, &keybinds, "rotor_engine"));
}

fn playback_test_recording(frame_count: usize) -> cg_core::OracleRec {
    cg_core::OracleRec::new(
        *b"c1m1",
        (0..frame_count)
            .map(|_| cg_core::RecFrame {
                control: cg_core::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, 2, 0]),
                camera: crate::camera::MODE_FORWARD_COCKPIT,
            })
            .collect(),
    )
}

#[test]
fn interactive_recording_writes_generations_on_twelve_tick_boundaries() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    let idle = empty_input();
    assert_eq!(
        session.recording_snapshot().map(|recording| recording.frames.len()),
        Some(1),
        "mission construction preloads generation zero"
    );

    for _ in 0..11 {
        assert!(session.advance(&idle));
    }
    assert_eq!(session.sim.tick, 11);
    assert_eq!(
        session.recording_snapshot().map(|recording| recording.frames.len()),
        Some(1),
        "no generation is complete before tick twelve"
    );

    session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
    assert!(session.advance(&idle));
    assert_eq!(session.sim.tick, 12);
    let recording = session.recording_snapshot().expect("single-player recording");
    assert_eq!(recording.mission_token, *b"c1m1");
    assert_eq!(recording.frames.len(), 2);
    assert_eq!(
        recording.frames[1].camera,
        crate::camera::MODE_FULL_SCREEN,
        "the generation stores the camera byte live at its boundary"
    );
}

#[test]
fn state6_playback_keeps_camera_input_live_and_suppresses_weapon_input() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    session
        .begin_revp_playback(playback_test_recording(3))
        .expect("synthetic recording enters state 6");
    assert!(session.playback_active());

    assert!(session.advance(&key_edge_input(Key::F2)));
    assert_eq!(session.camera_system.mode(), crate::camera::MODE_FULL_SCREEN);
    assert_eq!(
        session.recording_snapshot().unwrap().frames[0].camera,
        crate::camera::MODE_FULL_SCREEN,
        "state-6 consumption writes the viewer's live camera byte back"
    );

    let selected_before = session.sim.selected_weapon;
    assert!(session.advance(&key_edge_input(Key::KeyX)));
    assert_eq!(
        session.sim.selected_weapon, selected_before,
        "live weapon selection is not applied while the recording owns the lane"
    );
    assert!(session.playback_active());
}

#[test]
fn playback_generation_replaces_the_constructor_seed_at_the_oracle_ring_tick() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let mut recording = playback_test_recording(2);
    recording.frames[0].control.bytes[0] = 7;
    recording.frames[0].control.bytes[3] = 0x90;
    session
        .begin_revp_playback(recording)
        .expect("synthetic recording enters state 6");
    assert!(session.playback_entered);

    let idle = empty_input();
    for _ in 0..23 {
        assert!(session.advance(&idle));
    }
    assert_eq!(
        session.sim.oracle_control_record.unwrap().bytes[..4],
        [0, 0, 0, 0],
        "generation zero remains behind the input-ring delay through tick 23"
    );

    assert!(session.advance(&idle));
    assert_eq!(
        session.sim.oracle_control_record.unwrap().bytes[..4],
        [7, 0, 0, 0x90],
        "the first recorded generation merges into the persistent control latch at tick 24"
    );
}

#[test]
fn takeover_key_truncates_playback_restores_control_state_and_resumes_recording() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let mut recording = playback_test_recording(4);
    recording.frames[0].control.bytes[7] = cg_core::WeaponSlot::Rockets.index() as u8;
    session
        .begin_revp_playback(recording)
        .expect("synthetic recording enters state 6");

    assert!(session.advance(&key_edge_input(Key::F2)));
    assert_eq!(
        session.replay_pump.as_ref().unwrap().demo().read_frame(),
        1,
        "the startup preload consumes generation zero"
    );
    let takeover_input = InputState {
        pressed: vec![Key::AltLeft],
        events: vec![Key::KeyT],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&takeover_input));

    assert!(!session.playback_active(), "TAKE converts the demo back to recording");
    assert_eq!(session.collective, 512);
    assert_eq!(session.sim.selected_weapon, cg_core::WeaponSlot::Rockets);
    assert_eq!(session.camera_system.mode(), crate::camera::MODE_FULL_SCREEN);
    assert_eq!(
        session.recording_snapshot().unwrap().frames.len(),
        1,
        "frames after the current read offset are truncated"
    );

    let idle = empty_input();
    while session.sim.tick < 12 {
        assert!(session.advance(&idle));
    }
    assert_eq!(
        session.recording_snapshot().unwrap().frames.len(),
        2,
        "live input appends generation one at the next twelve-tick boundary"
    );
    assert_eq!(
        session.recording_snapshot().unwrap().frames[1].control.bytes[7] & 7,
        cg_core::WeaponSlot::Rockets.index() as u8,
        "the first post-TAKE generation records the restored weapon class"
    );
    while session.sim.tick < 24 {
        assert!(session.advance(&idle));
    }
    assert_eq!(
        session.recording_snapshot().unwrap().frames.len(),
        3,
        "recording continues while the consumed generation-zero ring frame releases"
    );
    assert!(
        session.sim.oracle_control_record.is_none(),
        "the final replay latch clears once its ring frame has been applied"
    );
}

#[test]
fn end_of_playback_recording_requests_mission_exit() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session
        .begin_revp_playback(playback_test_recording(1))
        .expect("one-frame recording enters state 6");
    let idle = empty_input();
    for _ in 0..24 {
        // The final advance returns false because Exit is the mission-end
        // command; the session still completes that tick before unwinding.
        session.advance(&idle);
    }
    assert_eq!(session.end_flow.take_command(), MissionEndCommand::Exit);
}

#[test]
fn debrief_digit_three_requests_mission_playback() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session
        .end_flow
        .observe_terminal(MissionEndKind::End, session.sim.tick);
    assert!(session.advance(&key_edge_input(Key::Digit3)));
    assert_eq!(session.end_flow.take_command(), MissionEndCommand::Playback);
}
