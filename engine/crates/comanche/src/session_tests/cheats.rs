use super::*;

#[test]
fn edit_menu_x_gate_exposes_smis_and_swin_actions() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    session.edit_menu_enabled = true;
    session.advance(&empty_input());

    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(session.pause_open());
    // From GAME the preceding bar cell is the suffix-gated EDIT cell.
    assert!(session.advance(&key_edge_input(Key::ArrowLeft)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    let Some(MissionHostRequest::SaveMissionObjects(bytes)) = session.take_host_request() else {
        panic!("SMIS must emit oracle object-section bytes")
    };
    assert!(
        !bytes.is_empty(),
        "a loaded mission has qualifying object records"
    );
    assert_eq!(bytes.len() % cg_mission::POS_RECORD_LEN, 0);

    // EASY is the one-way 0x3b assist preset, distinct from BAR4's
    // variable-I Easy/Advanced toggle.
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::ArrowDown)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    let assists = session
        .sim
        .flight
        .as_ref()
        .expect("flight model")
        .tuning
        .assists;
    assert!(assists.fantail_mix_cyclic);
    assert!(assists.limit_cyclic_range);
    assert!(assists.limit_collective_overtorque);
    assert!(assists.hover_hold);
    assert!(assists.vertical_stabilizer);

    // SWIN writes the sticky win latch directly rather than completing
    // the mission script's objectives.
    assert!(session.advance(&key_edge_input(Key::ArrowUp)));
    assert!(session.advance(&key_edge_input(Key::Enter)));
    assert_eq!(session.sim.mission_state, 1);
    assert_eq!(
        session.take_host_request(),
        Some(MissionHostRequest::MarkMissionBeaten)
    );
}

#[test]
fn typed_fixme_uses_fixed_phrase_table_and_marks_score_invalid() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let player = session.sim.player.expect("mission player");
    {
        let object = session.sim.objects.get_mut(player).expect("player object");
        object.hull = 1;
        object.damage = 7;
        object.dynamics.rotor_health = 2;
    }

    assert!(session.advance(&key_edge_input(Key::KeyR)));
    assert!(session.cheat_entry.is_some());
    let cheat_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyF,
            Key::KeyI,
            Key::KeyX,
            Key::KeyM,
            Key::KeyE,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&cheat_input));
    assert!(session.cheat_entry.is_none());
    assert_eq!(session.cheat_counter, 1);
    let object = session.sim.objects.get(player).expect("player object");
    assert_eq!(object.hull, session.player_initial_hp);
    assert_eq!(
        object.damage, 7,
        "the oracle tag-1 block does not clear the INTACT accumulator"
    );
    assert_eq!(object.dynamics.rotor_health, 10);
}

#[test]
fn typed_imacow_starts_oracle_freeze_countdown() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let cheat_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyI,
            Key::KeyM,
            Key::KeyA,
            Key::KeyC,
            Key::KeyO,
            Key::KeyW,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&cheat_input));
    assert_eq!(session.cheat_counter, 1);
    assert_eq!(
        session.sim.universe_freeze_countdown(),
        0xe10,
        "caseD writes the count inside the object pass, after that frame's entry gate"
    );
    assert!(session.advance(&empty_input()));
    assert_eq!(
        session.sim.universe_freeze_countdown(),
        0xe10,
        "the lane is a binary state in this engine - the oracle decay is deliberately absent"
    );
}

#[test]
fn typed_x666_posts_wingman_kill_without_marking_score_invalid() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let cheat_input = InputState {
        pressed: Vec::new(),
        events: vec![Key::KeyX, Key::Digit6, Key::Digit6, Key::Digit6, Key::Enter],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&cheat_input));
    assert_eq!(session.cheat_counter, 0);
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("Die Team Mate!")
    );
}

#[test]
fn typed_die_team_mate_exclamation_uses_shifted_scan_ascii() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let letters_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyD,
            Key::KeyI,
            Key::KeyE,
            Key::Space,
            Key::KeyT,
            Key::KeyE,
            Key::KeyA,
            Key::KeyM,
            Key::Space,
            Key::KeyM,
            Key::KeyA,
            Key::KeyT,
            Key::KeyE,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&letters_input));
    let shifted_finish_input = InputState {
        pressed: vec![Key::ShiftLeft],
        events: vec![Key::Digit1, Key::Enter],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&shifted_finish_input));
    assert_eq!(
        session.cheat_counter, 0,
        "b1=0 records are not score-invalidating cheats"
    );
    assert_eq!(
        session.message.as_ref().map(|(text, _)| text.as_str()),
        Some("die team mate!")
    );
}

#[test]
fn melee_mission_type_suppresses_fixed_cheat_matcher() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    session.mission_type_byte = 1;
    let player = session.sim.player.expect("mission player");
    session
        .sim
        .objects
        .get_mut(player)
        .expect("player object")
        .hull = 1;

    assert!(session.advance(&key_edge_input(Key::KeyR)));
    assert!(
        session.cheat_entry.is_some(),
        "melee suppresses matching, not chat-line entry"
    );
    let cheat_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyF,
            Key::KeyI,
            Key::KeyX,
            Key::KeyM,
            Key::KeyE,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&cheat_input));
    assert_eq!(session.cheat_counter, 0);
    assert_eq!(
        session.sim.objects.get(player).expect("player object").hull,
        1
    );
}

#[test]
fn typed_ammo_cheats_use_oracle_lane_widths_and_targets() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();

    session.sim.weapon_capacity.cannon = 0x1234;
    session.sim.weapon_capacity.rockets = 0x163;
    session.sim.weapon_capacity.stingers = 0x105;
    session.sim.weapon_capacity.hellfires = 0x106;
    session.sim.weapon_capacity.artillery = 0x107;
    session.sim.weapon_capacity.wingmen = 9;
    session.sim.weapon_capacity.sidewinders = 0x108;
    session.sim.weapons.cannon = 0;
    session.sim.weapons.rockets = 0;
    session.sim.weapons.stingers = 0;
    session.sim.weapons.hellfires = 0;
    session.sim.weapons.artillery = 0;
    session.sim.weapons.wingmen = 7;
    session.sim.weapons.sidewinders = 0;

    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let loadme_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyL,
            Key::KeyO,
            Key::KeyA,
            Key::KeyD,
            Key::KeyM,
            Key::KeyE,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&loadme_input));
    assert_eq!(
        session.sim.weapons.cannon, 0x1234,
        "cannon reload is dword-width"
    );
    assert_eq!(
        session.sim.weapons.rockets, 0x63,
        "non-cannon reload lanes are byte-width"
    );
    assert_eq!(session.sim.weapons.stingers, 5);
    assert_eq!(session.sim.weapons.hellfires, 6);
    assert_eq!(session.sim.weapons.artillery, 7);
    assert_eq!(session.sim.weapons.sidewinders, 8);
    assert_eq!(
        session.sim.weapons.wingmen, 7,
        "loadme has no wingman-lane write"
    );

    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let pigsoink_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyP,
            Key::KeyI,
            Key::KeyG,
            Key::KeyS,
            Key::KeyO,
            Key::KeyI,
            Key::KeyN,
            Key::KeyK,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&pigsoink_input));
    assert_eq!(session.sim.weapons.cannon, 5000);
    assert_eq!(session.sim.weapons.rockets, 99);
    assert_eq!(session.sim.weapons.stingers, 99);
    assert_eq!(session.sim.weapons.hellfires, 99);
    assert_eq!(session.sim.weapons.artillery, 99);
    assert_eq!(session.sim.weapons.sidewinders, 99);
    assert_eq!(
        session.sim.weapons.wingmen, 7,
        "pigsoink has no wingman-lane write"
    );

    session.sim.weapon_capacity.sidewinders = 3;
    session.sim.weapons.sidewinders = 1;
    session.sim.weapons.hellfires = 4;
    session.sim.weapon_capacity.hellfires = 5;
    assert!(session.advance(&key_edge_input(Key::KeyR)));
    let harmony_input = InputState {
        pressed: Vec::new(),
        events: vec![
            Key::KeyH,
            Key::KeyA,
            Key::KeyR,
            Key::KeyM,
            Key::KeyO,
            Key::KeyN,
            Key::KeyY,
            Key::Enter,
        ],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&harmony_input));
    assert_eq!(session.sim.weapons.sidewinders, 10);
    assert_eq!(session.sim.weapon_capacity.sidewinders, 10);
    assert_eq!(
        session.sim.weapons.hellfires, 4,
        "tag 6 does not write the Hellfire lane"
    );
    assert_eq!(session.sim.weapon_capacity.hellfires, 5);
}

#[test]
fn modified_r_open_branch_matches_oracle_control_gate() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let alt_r_input = InputState {
        pressed: vec![Key::AltLeft, Key::KeyR],
        events: vec![Key::KeyR],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&alt_r_input));
    assert!(
            session.cheat_entry.is_some(),
            "Alt/Shift chords still open because the oracle branch compares scan byte 0x13 and tests only the control-key bit"
        );
    session.cheat_entry = None;
    let ctrl_r_input = InputState {
        pressed: vec![Key::ControlLeft, Key::KeyR],
        events: vec![Key::KeyR],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    assert!(session.advance(&ctrl_r_input));
    assert!(
        session.cheat_entry.is_none(),
        "004bfdfa..004bfe06 rejects scan 0x13 while BIOS keyboard flag bit 2 (Ctrl) is set"
    );
}

#[test]
fn team_handoff_link_state_follows_oracle_three_way_branch() {
    use cg_core::sim::WingmanTeamState;
    assert_eq!(
        team_link_state(WingmanTeamState::Unavailable, -1),
        hud::TeamLinkState::NotResponding
    );
    assert_eq!(
        team_link_state(WingmanTeamState::Down, -1),
        hud::TeamLinkState::NotResponding
    );
    assert_eq!(
        team_link_state(WingmanTeamState::Active, -1),
        hud::TeamLinkState::LinkReady
    );
    assert_eq!(
        team_link_state(WingmanTeamState::Active, 12),
        hud::TeamLinkState::LinkActive
    );
}

#[test]
fn team_mate_orders_modal_captures_digits_and_posts_order() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
    session.keybinds = Keybinds::defaults();
    let idle_input = empty_input();
    assert!(session.advance(&idle_input));

    // Register one valid fixed-wing consumer even if the test mission's
    // POS set changes. The mailbox validator needs oracle object state,
    // not a render binding.
    let player_id = session.sim.player.expect("mission player");
    let mut wingman_object = session
        .sim
        .objects
        .get(player_id)
        .expect("player object")
        .clone();
    wingman_object.behavior = cg_core::object::Behavior::FixedWing;
    wingman_object.flags = 0xb3;
    wingman_object.hull = 30;
    let wingman_id = session.sim.objects.spawn(wingman_object);
    session.sim.register_wingman_object(wingman_id);

    // M opens the modal without closing it on the opening edge; the world
    // continues to advance behind the text record.
    let tick_before = session.sim.tick;
    assert!(session.advance(&key_edge_input(Key::KeyM)));
    assert!(session.wingman_orders_modal);
    assert_eq!(session.sim.tick, tick_before + 1);

    // Digit 2 is modal input, not collective detent input. It posts order
    // 2 through the semantic input channel and closes the modal.
    let collective_before = session.collective;
    assert!(session.advance(&key_edge_input(Key::Digit2)));
    assert!(!session.wingman_orders_modal);
    assert_eq!(session.collective, collective_before);
    for _ in 0..20 {
        assert!(session.advance(&idle_input));
    }
    assert_eq!(session.sim.last_wingman_order(), 2);

    // M again cancels without posting. ESC likewise closes the modal and
    // is consumed before the BAR0 escape overlay context.
    assert!(session.advance(&key_edge_input(Key::KeyM)));
    assert!(session.wingman_orders_modal);
    assert!(session.advance(&key_edge_input(Key::KeyM)));
    assert!(!session.wingman_orders_modal);
    assert_eq!(session.sim.last_wingman_order(), 2);
    assert!(session.advance(&key_edge_input(Key::KeyM)));
    assert!(session.advance(&key_edge_input(Key::Escape)));
    assert!(!session.wingman_orders_modal);
    assert!(!session.pause_open(), "modal ESC must not leak into BAR0");
}
