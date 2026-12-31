use super::*;

    static MENU_CONFIG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Removes the resolved test comanche.cfg on drop - critically also when
    /// the test panics, so a failed assertion cannot leave a stray config
    /// file behind that poisons every later config-touching test run.
    struct ConfigFileCleanup(std::path::PathBuf);
    impl Drop for ConfigFileCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn test_app() -> GameApp {
        GameApp::new(Vfs::new(), PathBuf::new())
    }

    fn preflight_test_header() -> cg_mission::MissionHeader {
        cg_mission::MissionHeader {
            terrain_camo: String::new(),
            color_map: String::new(),
            elevation_map: String::new(),
            character_map: String::new(),
            char_displacement: String::new(),
            char_shader: String::new(),
            char_color: String::new(),
            cloud_layer: String::new(),
            sky_gradient: String::new(),
            sun_object: String::new(),
            star_field: String::new(),
            sun_slope: 0,
            lowest_elevation: 0,
            cloud_layer_feet: 0,
            terrain_scale_bits: 0,
            gamma: 0,
            saturation: 0,
            rgb: [0; 3],
            cannon_rounds: 500,
            rockets: 24,
            stingers: 2,
            hellfire: 2,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            line_of_sight: false,
            line_of_sight_byte: 0,
            show_efams: true,
            music: String::new(),
            mission_type: 0,
            copilot: false,
            copilot_byte: 0,
            ideal_altitude: 0,
            magic_pal: 0,
            obj_weight: 0,
            snowfall: 0,
            fixed_loadout_suppression: 0,
        }
    }

    fn install_preflight_aircraft_page(app: &mut GameApp, aircraft_index: usize) {
        app.helicopters = crate::helicopters::load_helicopter_registry();
        app.preflight = Some(cg_mission::PreflightMission {
            ord: None,
            jim: None,
            loadout: cg_mission::LoadoutState::from_mission_header(&preflight_test_header()),
        });
        let mut flow = PreflightFlow::new(None, Vec::new(), None);
        flow.aircraft_rows = app
            .helicopters
            .iter()
            .map(|row| row.display_name.clone())
            .collect();
        flow.aircraft_index = aircraft_index;
        app.preflight_flow = Some(flow);
        app.preflight_loadout_aircraft = None;
    }

    fn preflight_housekeeping_tick(app: &mut GameApp) {
        app.preflight_tick_phase = false;
        let input = InputState::default();
        let mouse = cg_shell::MouseState::default();
        app.update_preflight(&input, &mouse);
    }

    fn synthetic_menu_font() -> cg_asset::FntFont {
        let mut data = vec![0u8; 8 + 256 * 4];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 8;
        data[6] = 1;
        data[7] = 7;
        for code in 32u8..=126 {
            let entry_at = 8 + code as usize * 4;
            let offset = data.len() as u32;
            data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 4).to_le_bytes());
            data.extend_from_slice(&[0, 5, 0xff, 0xff, 0x0f]);
        }
        cg_asset::parse_fnt(&data).unwrap()
    }

    fn script_text_line(text: &str, color: fontmgr::TextColor) -> ScriptLineView {
        ScriptLineView {
            expanded: fontmgr::ExpandedLine {
                spans: vec![fontmgr::TextSpan {
                    text: text.to_string(),
                    color,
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
            justification: fontmgr::justification::LEFT,
        }
    }

    fn color_bounds(frame: &[u8], width: usize, color: u8) -> Option<(i32, i32, i32, i32)> {
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        for (index, pixel) in frame.iter().enumerate() {
            if *pixel != color {
                continue;
            }
            let x = (index % width) as i32;
            let y = (index / width) as i32;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        (min_x <= max_x).then_some((min_x, max_x, min_y, max_y))
    }

    fn write_mock_wire_frame(stream: &mut std::net::TcpStream, ty: u8, payload: &[u8]) {
        std::io::Write::write_all(stream, &(payload.len() as u16).to_le_bytes()).unwrap();
        std::io::Write::write_all(stream, &[ty]).unwrap();
        std::io::Write::write_all(stream, payload).unwrap();
    }

    fn read_mock_wire_frame(stream: &mut std::net::TcpStream) -> (u8, Vec<u8>) {
        let mut len_bytes = [0u8; 2];
        std::io::Read::read_exact(stream, &mut len_bytes).unwrap();
        let len = u16::from_le_bytes(len_bytes) as usize;
        let mut ty = [0u8; 1];
        std::io::Read::read_exact(stream, &mut ty).unwrap();
        let mut payload = vec![0u8; len];
        std::io::Read::read_exact(stream, &mut payload).unwrap();
        (ty[0], payload)
    }

    fn stored_zip_for_test(name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn text_field_keys_accept_numpad_digits_and_punctuation() {
        for (key, byte) in [
            (Key::Digit1, b'1'),
            (Key::Numpad1, b'1'),
            (Key::Numpad0, b'0'),
            (Key::Numpad9, b'9'),
            (Key::NumpadDecimal, b'.'),
            (Key::NumpadSubtract, b'-'),
            (Key::Minus, b'-'),
        ] {
            assert_eq!(editor_key_ascii(key), Some(byte), "{key:?}");
            assert_eq!(mp_key_ascii(key), Some(byte), "{key:?}");
        }
        // ':' only exists in the multiplayer host:port field.
        assert_eq!(mp_key_ascii(Key::Semicolon), Some(b':'));
        assert_eq!(editor_key_ascii(Key::Semicolon), None);
    }

    #[test]
    fn native_notice_is_laid_out_as_menu_footer() {
        let mut app = test_app();
        app.menu_fonts.fonts[0] = Some(synthetic_menu_font());
        app.notice = Some("SERVER CLOSED SESSION: LOBBY STOPPED BY ADMIN".to_string());
        let lines = vec![script_text_line("READY", fontmgr::TextColor::White)];
        let mut frame = vec![0u8; 640 * 480];

        app.draw_native_menu_lines(&mut frame, &lines, [0, 0], 0);

        let ramps = app.menu_visuals().text_ramps;
        let white = ramps[text_color_slot(fontmgr::TextColor::White)][1];
        let green = ramps[text_color_slot(fontmgr::TextColor::Green)][1];
        let white_bounds = color_bounds(&frame, 640, white).expect("white menu text");
        let green_bounds = color_bounds(&frame, 640, green).expect("green notice text");
        assert!(
            white_bounds.3 < green_bounds.2,
            "notice must begin below the menu row: row={white_bounds:?} notice={green_bounds:?}"
        );
        assert!(
            green_bounds.2 < 300,
            "notice must move with the measured panel rather than use the old fixed overlay: {green_bounds:?}"
        );
    }

    #[test]
    fn aircraft_summary_uses_shared_display_names_and_comanche_for_absent_selection() {
        assert_eq!(aircraft_summary(None), "RAH-66 Comanche");
        assert_eq!(aircraft_summary(Some("apache")), "AH-64D Apache Longbow");
        assert_eq!(aircraft_summary(Some("unknown-aircraft")), "RAH-66 Comanche");
    }

    #[test]
    fn mirrored_loadout_restores_against_airframe_geometry_before_rebuild() {
        let mut loadout = cg_mission::LoadoutState::from_mission_header(&preflight_test_header());
        let apache = cg_aircraft::resolve_profile("apache").expect("Apache profile");
        restore_preflight_loadout_for_airframe(
            &mut loadout,
            apache,
            cg_mission::LoadoutStores {
                rockets: 0,
                stingers: 0,
                hellfires: 16,
                show_efams: false,
            },
        );
        assert_eq!(loadout.count(cg_mission::OrdnanceFamily::Hellfires), 16);
        assert_eq!(loadout.hardpoint_geometry(), (16, 0));
    }

    #[test]
    fn preflight_aircraft_defaults_install_once_and_follow_selection_changes() {
        let mut app = test_app();
        install_preflight_aircraft_page(&mut app, 0);
        let apache_index = app
            .helicopters
            .iter()
            .position(|row| row.id == "apache")
            .expect("Apache roster row");
        app.preflight_flow.as_mut().unwrap().aircraft_index = apache_index;

        preflight_housekeeping_tick(&mut app);
        {
            let loadout = &app.preflight.as_ref().unwrap().loadout;
            assert_eq!(loadout.count(cg_mission::OrdnanceFamily::Hellfires), 16);
            assert_eq!(loadout.count(cg_mission::OrdnanceFamily::Rockets), 0);
        }

        // A manual edit belongs to the pilot: subsequent housekeeping passes
        // refresh constraints but must not reinstall the default package.
        assert!(app
            .preflight
            .as_mut()
            .unwrap()
            .loadout
            .decrement(cg_mission::OrdnanceFamily::Hellfires));
        preflight_housekeeping_tick(&mut app);
        assert_eq!(
            app.preflight.as_ref().unwrap().loadout.count(cg_mission::OrdnanceFamily::Hellfires),
            15
        );

        // An actual aircraft change starts the new airframe's package. The
        // Hind's eight beam-riding ATGMs occupy eight stations and the other
        // twenty-four stations carry rocket packages.
        let hind_index = app
            .helicopters
            .iter()
            .position(|row| row.id == "hind")
            .expect("Hind roster row");
        app.preflight_flow.as_mut().unwrap().aircraft_index = hind_index;
        preflight_housekeeping_tick(&mut app);
        let loadout = &app.preflight.as_ref().unwrap().loadout;
        assert_eq!(loadout.count(cg_mission::OrdnanceFamily::Hellfires), 8);
        assert_eq!(loadout.count(cg_mission::OrdnanceFamily::Rockets), 96);
    }

    #[test]
    fn multiplayer_entry_uses_the_selected_pilot_name() {
        let mut app = test_app();
        app.save_files.career.selected_pilot = 2;
        app.save_files.career.set_pilot_name(2, b"Stinger");

        app.enter_multiplayer();

        let join = app.mp.as_ref().expect("multiplayer join state");
        assert_eq!(join.name, "Stinger");
        assert_eq!(join.stage, MpStage::Server);
    }

    #[test]
    fn multiplayer_entry_parks_on_the_connect_row() {
        let mut app = test_app();
        app.enter_multiplayer();

        let join = app.mp.as_ref().expect("multiplayer join state");
        assert_eq!(join.stage, MpStage::Server);
        assert_eq!(app.mp_selected, GameApp::MP_SERVER_CONNECT_ROW);
        assert_eq!(app.screen, MenuScreen::Multiplayer);
    }

    #[test]
    fn completed_lobby_list_selects_the_first_lobby_row() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        let original_config = std::fs::read_to_string(&cfg).ok();
        let mut app = test_app();
        app.enter_multiplayer();
        let mut join = app.mp.take().unwrap();
        join.stage = MpStage::Server;
        join.server = "server.test:9170".to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        join.list_job = Some(MpListJob {
            server: join.server.clone(),
            rx,
        });
        tx.send((
            join.server.clone(),
            Ok(vec![crate::net_client::LobbySummary {
                id: 42,
                name: "Waiting Lobby".to_string(),
                mode: "coop".to_string(),
                state: "waiting".to_string(),
                players: 1,
                max_players: 4,
                has_password: false,
                mission_ref: "retail:C1M1".to_string(),
            }]),
        ))
        .unwrap();
        app.mp_selected = GameApp::MP_SERVER_CONNECT_ROW;

        app.poll_mp_network_jobs(&mut join);

        if let Some(original) = original_config {
            std::fs::write(&cfg, original).expect("restore pre-test comanche.cfg");
        } else {
            let _ = std::fs::remove_file(&cfg);
        }

        assert_eq!(join.stage, MpStage::List);
        assert_eq!(join.lobbies.len(), 1);
        assert_eq!(app.mp_selected, 0);
    }

    #[test]
    fn selecting_a_waiting_lobby_joins_immediately_with_the_pilot_name() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut len_bytes = [0u8; 2];
            std::io::Read::read_exact(&mut stream, &mut len_bytes).unwrap();
            let len = u16::from_le_bytes(len_bytes) as usize;
            let mut ty = [0u8; 1];
            std::io::Read::read_exact(&mut stream, &mut ty).unwrap();
            assert_eq!(ty[0], 0x01, "first frame must be JOIN");
            let mut payload = vec![0u8; len];
            std::io::Read::read_exact(&mut stream, &mut payload).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&payload).unwrap();
            tx.send(json).unwrap();
            // Closing without JOIN_ACCEPT is enough for this menu-flow test:
            // the client remains on the lobby list after the immediate attempt.
        });

        let mut app = test_app();
        app.save_files.career.selected_pilot = 2;
        app.save_files.career.set_pilot_name(2, b"Stinger");
        app.enter_multiplayer();
        let mut join = app.mp.take().unwrap();
        join.stage = MpStage::List;
        join.server = addr;
        join.lobbies = vec![crate::net_client::LobbySummary {
            id: 42,
            name: "Waiting Lobby".to_string(),
            mode: "coop".to_string(),
            state: "waiting".to_string(),
            players: 1,
            max_players: 4,
            has_password: false,
            mission_ref: "retail:C1M1".to_string(),
        }];
        app.mp_selected = 0;

        app.update_mp_list(&mut join, &key_tap(Key::Enter));

        let join_json = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("lobby selection should send JOIN immediately");
        assert_eq!(join_json["lobby_id"], 42);
        assert_eq!(join_json["player_name"], "Stinger");
        assert!(join.client.is_none(), "the mock server closed before accept");
        assert!(join.join_job.is_some(), "interactive join stays worker-backed until harvested");
        assert_eq!(join.stage, MpStage::List);
    }

    #[test]
    fn completed_worker_join_harvests_into_lobby() {
        use sha2::Digest;

        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let zip = stored_zip_for_test("C1M1.MIS", b"mission-bytes");
        let digest = sha2::Sha256::digest(&zip);
        let sha = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let server_zip = zip.clone();
        let server_sha = sha.clone();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let (ty, _) = read_mock_wire_frame(&mut stream);
            assert_eq!(ty, crate::net_client::ty::JOIN);
            let accept = serde_json::json!({
                "slot": 0,
                "lobby_id": 42,
                "lobby_name": "Waiting Lobby",
                "mode": "coop",
                "min_players": 1,
                "mission_ref": "retail:C1M1",
                "mission_sha256": server_sha,
                "roster": [{
                    "slot": 0,
                    "name": "Stinger",
                    "ready": false,
                    "mission_synced": false
                }],
                "enhanced_rockets": false,
                "enhanced_cannon": false,
                "allow_enhanced_render_distance": false,
                "sync_mode": "modern",
                "modern_codec_version": cg_netproto::CODEC_VERSION
            });
            write_mock_wire_frame(
                &mut stream,
                crate::net_client::ty::JOIN_ACCEPT,
                accept.to_string().as_bytes(),
            );
            let (ty, _) = read_mock_wire_frame(&mut stream);
            assert_eq!(ty, crate::net_client::ty::MISSION_REQUEST);
            let mut chunk = Vec::with_capacity(4 + server_zip.len());
            chunk.extend_from_slice(&0u32.to_le_bytes());
            chunk.extend_from_slice(&server_zip);
            write_mock_wire_frame(&mut stream, crate::net_client::ty::MISSION_CHUNK, &chunk);
            let mut done = Vec::with_capacity(36);
            done.extend_from_slice(&(server_zip.len() as u32).to_le_bytes());
            done.extend_from_slice(&digest);
            write_mock_wire_frame(&mut stream, crate::net_client::ty::MISSION_DONE, &done);
        });

        let mut app = test_app();
        app.save_files.career.selected_pilot = 2;
        app.save_files.career.set_pilot_name(2, b"Stinger");
        app.enter_multiplayer();
        let mut join = app.mp.take().unwrap();
        join.stage = MpStage::List;
        join.server = addr;
        join.lobbies = vec![crate::net_client::LobbySummary {
            id: 42,
            name: "Waiting Lobby".to_string(),
            mode: "coop".to_string(),
            state: "waiting".to_string(),
            players: 1,
            max_players: 4,
            has_password: false,
            mission_ref: "retail:C1M1".to_string(),
        }];
        app.mp_selected = 0;
        app.update_mp_list(&mut join, &key_tap(Key::Enter));
        assert!(join.join_job.is_some());

        let deadline = web_time::Instant::now() + std::time::Duration::from_secs(2);
        while join.client.is_none() && web_time::Instant::now() < deadline {
            app.poll_mp_network_jobs(&mut join);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        assert!(join.client.is_some(), "worker join did not harvest: {}", join.status);
        assert!(join.join_job.is_none());
        assert_eq!(join.installed_mission_version, 1);
        assert_eq!(join.roster.len(), 1);
        assert!(join.status.starts_with("JOINED Waiting Lobby"), "{}", join.status);
        std::fs::remove_file(&cfg).expect("clean up multiplayer test comanche.cfg");
    }

    #[test]
    fn lobby_list_refresh_is_worker_backed_before_harvest() {
        let mut app = test_app();
        app.enter_multiplayer();
        let mut join = app.mp.take().unwrap();
        join.server = "127.0.0.1:9".to_string();

        fetch_mp_lobbies(&mut join);

        assert!(join.list_job.is_some(), "lobby refresh must not block the menu thread");
        assert_eq!(join.status, "CONTACTING SERVER...");
    }

    #[test]
    fn war_games_row_enters_the_server_connect_screen_directly() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\n\
             Multi-Player War Games~MULT\n\
             <\n\
             >MULT<\n|oMulti-Player War Games\n<\n",
        ));
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];

        let action = fontmgr::MenuAction::Token("MULT".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));

        assert_eq!(app.screen, MenuScreen::Multiplayer);
        let join = app.mp.as_ref().expect("cg-server join state");
        assert_eq!(join.stage, MpStage::Server);
        assert_eq!(app.mp_selected, GameApp::MP_SERVER_CONNECT_ROW);
        // The MULT record is never pushed, so the script stack top stays
        // MAIN - the server screen's outermost BACK lands there directly.
        assert_eq!(app.script_stack.last().map(String::as_str), Some("MAIN"));
    }

    #[test]
    fn transport_radio_rows_are_persisted_fontmgr_variable_writes() {
        let mut app = test_app();
        for (name, value) in [("BA", 1), ("AA", 3)] {
            let action = fontmgr::MenuAction::Write {
                name: name.to_string(),
                op: Some((b'=', value)),
            };
            assert_eq!(app.activate_script_action(&action, "MNOV"), (true, false));
            assert_eq!(app.menu_vars.get(name), value);
        }
        assert_eq!(app.save_files.prefs.bytes, app.menu_vars.bytes());
    }

    #[test]
    fn pilot_delete_edit_restores_escape_and_accept_resets_the_record() {
        let dir = user_test_dir("pilot-edit");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = GameApp::new(Vfs::new(), dir.clone());
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">NAME<\n\
             xxxxxxxxxxxx~PL00\n\
             xxxxxxxxxxxx~PL01\n\
             <\n",
        ));
        app.screen = MenuScreen::Script("NAME".to_string());
        app.script_stack = vec!["NAME".to_string()];
        app.save_files.career.set_pilot_name(0, b"Old");
        app.save_files.career.career_score[0] = 77;

        app.update_script_menu("NAME", &key_tap(Key::Delete));
        assert!(app.menu_text_editor.is_some());
        let cancelled = InputState {
            events: vec![Key::KeyN, Key::Escape],
            ..Default::default()
        };
        app.update_script_menu("NAME", &cancelled);
        assert!(app.menu_text_editor.is_none());
        assert_eq!(app.save_files.career.pilot_name(0), "Old");
        assert_eq!(app.save_files.career.career_score[0], 77);

        app.update_script_menu("NAME", &key_tap(Key::Delete));
        let accepted = InputState {
            events: vec![Key::KeyN, Key::KeyE, Key::KeyW, Key::Enter],
            ..Default::default()
        };
        app.update_script_menu("NAME", &accepted);

        assert!(app.menu_text_editor.is_none());
        assert_eq!(app.save_files.career.pilot_name(0), "new");
        assert_eq!(app.save_files.career.career_score[0], 0);
        let loaded = savefiles::load(&dir);
        assert_eq!(loaded.career.pilot_name(0), "new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oracle_menu_cursor_slots_are_stored_and_restored() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MULT<\n\
             NovaWorld~NOV0\n\
             IPX Network~IPX1\n\
             Modem~MOD3\n\
             Serial~SER4\n\
             <\n",
        ));
        app.screen = MenuScreen::Script("MULT".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string(), "MULT".to_string()];

        app.update_script_menu("MULT", &key_tap(Key::ArrowDown));
        assert_eq!(app.selected, 1);
        assert_eq!(app.save_files.career.menu_state[0], 1);

        app.save_files.career.menu_state[0] = 2;
        app.enter_script_record("MULT");
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn script_view_substitutes_roster_slots_and_applies_visibility() {
        let mut app = test_app();
        app.save_files.career.set_pilot_name(0, b"Stinger");
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">NAME<v\n\
             xxxxxxxxxxxx~PL00\n\
             xxxxxxxxxxxx~PL01\n\
             <\n\
             >MAIN<\n\
             |B:7!Training Flights~MIS1\n\
             Service Record~SERV\n\
             <\n",
        ));
        let roster = app.script_view("NAME");
        assert_eq!(roster[0].expanded.plain_text(), "Stinger");
        assert_eq!(roster[1].expanded.plain_text(), "");

        app.menu_vars.set("B", 0x80);
        let main = app.script_view("MAIN");
        let tokens: Vec<&str> = main
            .iter()
            .filter_map(|line| line.action.as_ref())
            .filter_map(|action| match action {
                fontmgr::MenuAction::Token(token) => Some(token.as_str()),
                fontmgr::MenuAction::Write { .. } => None,
            })
            .collect();
        assert_eq!(tokens, ["MIS1", "SERV"]);
        app.menu_vars.set("B", 0);
        assert!(app
            .script_view("MAIN")
            .iter()
            .all(|line| line.expanded.plain_text() != "Training Flights"));
    }

    #[test]
    fn completed_campaign_rows_render_blue_and_groups_wait_for_every_child() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\n\
             |oSilver Operations~CAM1\n\
             |gGallant Venture  ~MIS2\n\
             <\n",
        ));
        let pilot = app.selected_pilot();
        for col in 1..=8 {
            app.save_files.career.grids[pilot][2 * GRID_COLS + col] = GRID_BEATEN;
        }

        let view = app.script_view("MAIN");
        let campaign = &view[1];
        assert!(campaign
            .expanded
            .spans
            .iter()
            .filter(|span| !span.text.trim().is_empty())
            .all(|span| span.color == fontmgr::TextColor::Blue));
        let silver = &view[0];
        assert!(silver
            .expanded
            .spans
            .iter()
            .filter(|span| !span.text.trim().is_empty())
            .all(|span| span.color == fontmgr::TextColor::Orange));

        for row in 3..=5 {
            for col in 1..=8 {
                app.save_files.career.grids[pilot][row * GRID_COLS + col] = GRID_BEATEN;
            }
        }
        let view = app.script_view("MAIN");
        assert!(view[0]
            .expanded
            .spans
            .iter()
            .filter(|span| !span.text.trim().is_empty())
            .all(|span| span.color == fontmgr::TextColor::Blue));
    }

    #[test]
    fn training_completion_requires_graduation_but_not_free_flight() {
        let mut app = test_app();
        let pilot = app.selected_pilot();
        assert!(!completion_action_beaten("MIS1", &app.save_files.career.grids[pilot]));
        for col in 1..=5 {
            app.save_files.career.grids[pilot][GRID_COLS + col] = GRID_BEATEN;
        }
        assert!(completion_action_beaten("MIS1", &app.save_files.career.grids[pilot]));
        assert!(!completion_action_beaten("MIS2", &app.save_files.career.grids[pilot]));
    }

    #[test]
    fn gold_and_special_operation_completion_cover_their_grid_regions() {
        let mut app = test_app();
        let pilot = app.selected_pilot();
        for row in 6..=9 {
            for col in 1..=8 {
                app.save_files.career.grids[pilot][row * GRID_COLS + col] = GRID_BEATEN;
            }
        }
        assert!(!completion_action_beaten("CAM2", &app.save_files.career.grids[pilot]));
        for col in 1..=8 {
            app.save_files.career.grids[pilot][col] = GRID_BEATEN;
        }
        assert!(completion_action_beaten("CAM2", &app.save_files.career.grids[pilot]));

        for row in 1..=6 {
            app.save_files.career.grids[pilot][row * GRID_COLS] = GRID_BEATEN;
        }
        assert!(completion_action_beaten("MISA", &app.save_files.career.grids[pilot]));
    }

    #[test]
    fn service_screen_values_use_exact_career_statistics() {
        let mut app = test_app();
        let pilot = 0;
        app.save_files.career.mark_mission_beaten(pilot, 1, 1);
        app.save_files.career.mark_mission_beaten(pilot, 2, 1);
        app.save_files.career.career_score[pilot] = 1234;
        app.save_files.career.career_kills[pilot] = 56;
        app.save_files.career.career_flight_ticks[pilot] = 60 * 3723;
        let (vars, stats) = app.service_screen_values();
        assert_eq!(vars.get("W"), 0);
        assert_eq!(vars.get("U"), 0);
        assert_eq!(stats.a, 1, "row-1 beaten byte is training");
        assert_eq!(stats.b, 1, "row-2 beaten byte is combat");
        assert_eq!(stats.s, 1234);
        assert_eq!(stats.t, 56);
        assert_eq!(stats.time_seconds, 3723);
    }

    #[test]
    fn host_control_edits_mirror_oracle_iq_save_vars_without_making_them_authoritative() {
        let mut app = test_app();
        let mut tuning = FlightTuning::from_config(None);
        app.mirror_oracle_control_vars(&tuning);
        assert_eq!(app.menu_vars.get("I"), 0);
        assert_eq!(app.menu_vars.get("Q"), tuning.assists.bits() as u8);
        assert_eq!(
            app.save_files.prefs.bytes[fontmgr::MenuVars::index("Q").unwrap()],
            tuning.assists.bits() as u8
        );
        tuning.flight_model = FlightModel::Advanced;
        tuning.assists.hover_hold = true;
        tuning.assists.vertical_stabilizer = false;
        app.mirror_oracle_control_vars(&tuning);
        assert_eq!(app.menu_vars.get("I"), 1);
        assert_eq!(app.menu_vars.get("Q"), tuning.assists.bits() as u8);
    }

    #[test]
    fn locked_campaign_activation_stays_on_the_script_menu() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MIS1<\n|c11 Fort Rucker~c1m1\n<\n",
        ));
        app.screen = MenuScreen::Script("MIS1".to_string());
        let pilot = app.selected_pilot();
        let (row, col) = mission_grid_position("c1m1").unwrap();
        app.save_files.career.grids[pilot][row * 10 + col] = GRID_LOCKED;
        let action = fontmgr::MenuAction::Token("c1m1".to_string());
        let result = app.activate_script_action(&action, "MIS1");
        assert_eq!(result, (true, false));
        assert_eq!(app.screen, MenuScreen::Script("MIS1".to_string()));
        assert_eq!(app.notice.as_deref(), Some("MISSION LOCKED"));
    }

    #[test]
    fn single_player_mission_exit_restores_the_originating_script_record() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MIS1<\n|c11 Fort Rucker~c1m1\n|c12 Second Flight~c1m2\n<\n",
        ));
        app.preflight_return = Some("MIS1".to_string());
        app.mission_token = "C1M2".to_string();
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string(), "MIS1".to_string()];

        let selection = app.restore_single_player_mission_menu();

        assert_eq!(app.screen, MenuScreen::Script("MIS1".to_string()));
        assert_eq!(selection, 1, "the completed mission's row stays highlighted");
        assert_eq!(
            app.script_stack,
            vec!["NAME".to_string(), "MAIN".to_string(), "MIS1".to_string()],
            "the existing picker path is reused rather than duplicated"
        );
    }

    #[test]
    fn single_player_mission_exit_without_a_return_record_keeps_the_main_fallback() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MIS1<\n|c11 Fort Rucker~c1m1\n<\n",
        ));
        app.preflight_return = None;

        let selection = app.restore_single_player_mission_menu();

        assert_eq!(selection, 0);
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
        assert_eq!(
            app.script_stack,
            vec!["NAME".to_string(), "MAIN".to_string()]
        );
    }

    #[test]
    fn service_record_any_input_edge_returns_to_caller_menu() {
        use cg_shell::gamepad_button as gpb;
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\nService Record~SERV\n<\n>SERV<\n|oService Record\n<\n",
        ));
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string(), "SERV".to_string()];
        app.screen = MenuScreen::Script("SERV".to_string());
        app.update_script_menu("SERV", &key_tap(Key::ScrollLock));
        assert_eq!(
            app.screen,
            MenuScreen::Script("SERV".to_string()),
            "the oracle service-record wait discards scan-code 0x46"
        );
        app.update_script_menu("SERV", &key_tap(Key::Space));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));

        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string(), "SERV".to_string()];
        app.screen = MenuScreen::Script("SERV".to_string());
        let pad_edge = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: gpb::SOUTH,
                button_events: gpb::SOUTH,
                ..Default::default()
            },
            ..Default::default()
        };
        app.update_script_menu("SERV", &pad_edge);
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
    }

    #[test]
    fn campaign_cinematic_input_skip_lands_on_service_record() {
        use cg_shell::gamepad_button as gpb;
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\nService Record~SERV\n<\n>SERV<\n|oService Record\n<\n",
        ));
        app.mode = AppMode::Cinematic(
            cinematic::CinematicPlayback::new(cinematic::synthetic_paletted_stream()).unwrap(),
        );
        app.cinematic_service_followup = true;
        let pad_edge = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: gpb::SOUTH,
                button_events: gpb::SOUTH,
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(app.advance(&pad_edge));
        assert!(matches!(app.mode, AppMode::Menu));
        assert_eq!(app.screen, MenuScreen::Script("SERV".to_string()));
        assert_eq!(
            app.script_stack,
            vec!["NAME".to_string(), "MAIN".to_string(), "SERV".to_string()]
        );

        assert!(app.advance(&InputState::default()));
        assert_eq!(app.screen, MenuScreen::Script("SERV".to_string()));
        assert!(app.advance(&key_tap(Key::Space)));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
    }

    #[test]
    fn campaign_cinematic_stream_end_is_finite_and_lands_on_service_record() {
        let mut app = test_app();
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\nService Record~SERV\n<\n>SERV<\n|oService Record\n<\n",
        ));
        app.mode = AppMode::Cinematic(
            cinematic::CinematicPlayback::new(cinematic::synthetic_paletted_stream()).unwrap(),
        );
        app.cinematic_service_followup = true;

        for _ in 0..12 {
            assert!(app.advance(&InputState::default()));
        }
        assert!(matches!(app.mode, AppMode::Menu));
        assert_eq!(app.screen, MenuScreen::Script("SERV".to_string()));
    }

    fn unique_asset_dir(test_name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "comanche-{test_name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn solid_test_pcx(width: usize, height: usize, color: u8) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[0] = 0x0a;
        out[1] = 5;
        out[2] = 1;
        out[3] = 8;
        out[8..10].copy_from_slice(&(width as u16 - 1).to_le_bytes());
        out[10..12].copy_from_slice(&(height as u16 - 1).to_le_bytes());
        let mut remaining = width * height;
        while remaining > 0 {
            let count = remaining.min(63);
            out.push(0xc0 | count as u8);
            out.push(color);
            remaining -= count;
        }
        out.push(0x0c);
        for index in 0..256u32 {
            out.extend_from_slice(&[index as u8, index as u8, index as u8]);
        }
        out
    }

    #[test]
    fn overview_token_starts_hovrview_and_skip_returns_to_calling_record() {
        let dir = unique_asset_dir("overview");
        std::fs::write(dir.join("HOVRVIEW.KDV"), cinematic::synthetic_paletted_stream()).unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_loose(dir.clone());
        let mut app = GameApp::new(vfs, dir);
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];

        let action = fontmgr::MenuAction::Token("OVER".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));
        assert!(matches!(app.mode, AppMode::Cinematic(_)));
        assert!(!app.cinematic_service_followup);
        assert!(app.cinematic_loops);

        assert!(app.advance(&key_tap(Key::Space)));
        assert!(matches!(app.mode, AppMode::Menu));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
    }

    #[test]
    fn overview_stream_end_restarts_instead_of_returning_to_menu() {
        let dir = unique_asset_dir("overview-loop");
        std::fs::write(dir.join("HOVRVIEW.KDV"), cinematic::synthetic_paletted_stream()).unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_loose(dir.clone());
        let mut app = GameApp::new(vfs, dir);
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];

        let action = fontmgr::MenuAction::Token("OVER".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));
        let empty = InputState::default();
        for _ in 0..12 {
            assert!(app.advance(&empty));
        }
        assert!(
            matches!(app.mode, AppMode::Cinematic(_)),
            "oracle 004c1d78 restarts the overview stream at end instead of exiting"
        );

        assert!(app.advance(&key_tap(Key::Space)));
        assert!(matches!(app.mode, AppMode::Menu));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
    }

    #[test]
    fn overview_token_without_video_reports_an_honest_asset_notice() {
        let mut app = test_app();
        app.screen = MenuScreen::Script("MAIN".to_string());
        let action = fontmgr::MenuAction::Token("OVER".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));
        assert!(matches!(app.mode, AppMode::Menu));
        assert_eq!(app.notice.as_deref(), Some("HOVRVIEW.KDV NOT AVAILABLE"));
    }

    #[test]
    fn credits_text_preserves_persistent_fontmgr_state() {
        let app = test_app();
        let lines = credits::parse_credits_lines(
            "|.|1|w\n|oProgrammed\nby|w\nKyle Freeman\n",
            &app.menu_fonts,
        );
        assert_eq!(lines.len(), 4);
        assert!(lines
            .iter()
            .all(|line| line.justification == fontmgr::justification::CENTER));
        assert_eq!(lines[1].expanded.spans[0].color, fontmgr::TextColor::Orange);
        assert_eq!(lines[2].expanded.spans[0].color, fontmgr::TextColor::Orange);
        assert_eq!(lines[3].expanded.spans[0].color, fontmgr::TextColor::White);
    }

    #[test]
    fn credits_scroll_terminates_after_the_document_leaves_the_top() {
        let app = test_app();
        let mut playback = credits::CreditsPlayback::new(
            "|.|1|w\n|oProgrammed\nKyle Freeman\n",
            &app.menu_fonts,
            "MAIN".to_string(),
        );
        assert_eq!(playback.scroll_offset(), 480);
        let mut frames = 0usize;
        while playback.advance() {
            frames += 1;
            assert!(frames < 1200, "short credits roll must terminate");
        }
        assert!(frames > 900, "the roll uses the oracle 30 px/s cadence");
        assert!(playback.scroll_offset() < 0);
    }

    #[test]
    fn credits_token_loads_scroll_and_input_returns_to_calling_record() {
        let dir = unique_asset_dir("credits");
        std::fs::write(
            dir.join("CREDITS.PCX"),
            solid_test_pcx(640, 480, 1),
        )
        .unwrap();
        std::fs::write(dir.join("CREDITS.TXT"), "|.|1|w\n|oProgrammed\nKyle Freeman\n").unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_loose(dir.clone());
        let mut app = GameApp::new(vfs, dir);
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];

        let action = fontmgr::MenuAction::Token("CRED".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));
        assert_eq!(app.screen, MenuScreen::Credits);
        assert!(app.credits.is_some());
        assert!(app.visuals_credits.is_some());

        let mut frame = vec![0u8; 640 * 480];
        app.draw_credits(&mut frame);
        assert!(frame.iter().any(|pixel| *pixel != 0));

        app.update_credits(&key_tap(Key::Space));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
        assert!(app.credits.is_none());
    }

    #[test]
    fn credits_token_without_assets_reports_an_honest_notice() {
        let mut app = test_app();
        app.screen = MenuScreen::Script("MAIN".to_string());
        let action = fontmgr::MenuAction::Token("CRED".to_string());
        assert_eq!(app.activate_script_action(&action, "MAIN"), (true, false));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
        assert_eq!(app.notice.as_deref(), Some("CREDITS ASSETS NOT AVAILABLE"));
    }

    /// Gamepad menu navigation: the D-pad and configured buttons are
    /// folded into the same key-event stream the keyboard menu actions
    /// produce, so pad input drives selection and activation identically.
    #[test]
    fn gamepad_dpad_axis_and_face_buttons_drive_menu_navigation() {
        use cg_shell::gamepad_button as gpb;
        // Entering the Options screen reloads the gamepad settings from
        // comanche.cfg, so the standard layout must come from a real config
        // file: unified action lines carrying the stock gamepad tokens.
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        let original_config = std::fs::read_to_string(&cfg).ok();
        std::fs::write(
            &cfg,
            "[menu]\n\
             menu_up = Up,gamepad:dpad_up\n\
             menu_down = Down,gamepad:dpad_down\n\
             menu_left = Left,gamepad:dpad_left\n\
             menu_right = Right,gamepad:dpad_right\n\
             menu_accept = Enter,gamepad:south\n\
             menu_back = Escape,gamepad:east\n\
             [gamepad]\n\
             menu_axis = left_y\n",
        )
        .expect("write test config");
        let mut app = test_app();
        assert_eq!(app.screen, MenuScreen::Main);
        let pad = |buttons: u64, events: u64, stick_y: f32| InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: cg_shell::GamepadState {
                connected: true,
                left_stick: [0.0, stick_y],
                buttons,
                button_events: events,
                ..Default::default()
            },
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        // D-pad down steps the selection once on the press; a short hold
        // does not repeat before the scroll delay elapses. The press frame
        // carries the button in both the held level and the edge set, the
        // way the shell actually delivers it.
        app.advance(&pad(gpb::DPAD_DOWN, gpb::DPAD_DOWN, 0.0));
        let selected_after_down = app.selected;
        app.advance(&pad(gpb::DPAD_DOWN, 0, 0.0));
        app.advance(&pad(gpb::DPAD_DOWN, 0, 0.0));
        let selected_after_hold = app.selected;
        app.advance(&pad(0, 0, 0.0));
        // Face buttons: south (A) accepts like Enter, east (B) backs out.
        app.advance(&pad(gpb::SOUTH, gpb::SOUTH, 0.0));
        let screen_after_accept = app.screen.clone();
        app.advance(&pad(gpb::EAST, gpb::EAST, 0.0));
        let screen_after_back = app.screen.clone();
        let selected_after_back = app.selected;
        // Stick-up past the threshold edges once, then holds silently.
        app.advance(&pad(0, 0, 0.8));
        let selected_after_stick = app.selected;
        app.advance(&pad(0, 0, 0.8));
        let selected_after_stick_hold = app.selected;
        app.advance(&pad(0, 0, 0.0));

        if let Some(original) = original_config {
            std::fs::write(&cfg, original).expect("restore pre-test comanche.cfg");
        } else {
            let _ = std::fs::remove_file(&cfg);
        }

        assert_eq!(selected_after_down, 1);
        assert_eq!(selected_after_hold, 1, "held D-pad must not auto-repeat");
        assert_eq!(screen_after_accept, MenuScreen::Options);
        assert_eq!(screen_after_back, MenuScreen::Main);
        assert_eq!(selected_after_back, 0, "screen transitions reset the selection");
        assert_eq!(selected_after_stick, 2, "stick up wraps the selection");
        assert_eq!(selected_after_stick_hold, 2);
    }

    #[test]
    fn keybind_capture_binds_gamepad_back_instead_of_cancelling() {
        use cg_shell::gamepad_button as gpb;
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        let original_config = std::fs::read_to_string(&cfg).ok();
        let mut app = test_app();
        app.keybinds = input::stock_unified_keybinds();
        app.gamepad_settings = input::stock_gamepad_settings();
        app.screen = MenuScreen::HostKeybinds;
        let action_index = cg_core::config::KEYBIND_SPECS
            .iter()
            .position(|spec| spec.action == "cyclic_forward")
            .expect("cyclic_forward keybind row");
        app.keybind_capture = Some(action_index);
        let press = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: gpb::EAST,
                button_events: gpb::EAST,
                ..Default::default()
            },
            ..Default::default()
        };

        app.advance(&press);

        if let Some(original) = original_config {
            std::fs::write(&cfg, original).expect("restore pre-test comanche.cfg");
        } else {
            let _ = std::fs::remove_file(&cfg);
        }
        assert_eq!(app.screen, MenuScreen::HostKeybinds);
        assert!(app.keybind_capture.is_none());
        assert!(
            app.keybinds
                .keys("cyclic_forward")
                .iter()
                .any(|binding| binding == "gamepad:east"),
            "the raw east-button edge must reach capture instead of becoming a translated Escape"
        );
    }

    /// The menu snapshots axis positions when capture opens. A raw trigger
    /// already sitting at normalized -1 is therefore just the baseline, not
    /// a gesture; only a near-complete pull away from it writes the binding.
    #[test]
    fn keybind_capture_uses_axis_movement_from_opening_baseline() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        let original_config = std::fs::read_to_string(&cfg).ok();
        let mut app = test_app();
        app.keybinds = input::stock_unified_keybinds();
        app.gamepad_settings = input::stock_gamepad_settings();
        app.screen = MenuScreen::HostKeybinds;
        let action_index = cg_core::config::KEYBIND_SPECS
            .iter()
            .position(|spec| spec.action == "cyclic_forward")
            .expect("cyclic_forward keybind row");
        app.keybind_selected = action_index;
        let raw_trigger_frame = |value: f32, events: Vec<Key>| {
            let mut gamepad = cg_shell::GamepadState {
                connected: true,
                ..Default::default()
            };
            gamepad.raw_axes[4] = value;
            InputState {
                events,
                gamepad,
                ..Default::default()
            }
        };

        app.advance(&raw_trigger_frame(-1.0, vec![Key::Enter]));
        assert_eq!(app.keybind_capture, Some(action_index));
        app.advance(&raw_trigger_frame(-1.0, Vec::new()));
        assert_eq!(
            app.keybind_capture,
            Some(action_index),
            "the resting trigger must remain baseline rather than capturing itself"
        );
        app.advance(&raw_trigger_frame(0.6, Vec::new()));
        assert_eq!(app.keybind_capture, Some(action_index));
        app.advance(&raw_trigger_frame(0.8, Vec::new()));

        if let Some(original) = original_config {
            std::fs::write(&cfg, original).expect("restore pre-test comanche.cfg");
        } else {
            let _ = std::fs::remove_file(&cfg);
        }
        assert!(app.keybind_capture.is_none());
        assert!(
            app.keybinds
                .keys("cyclic_forward")
                .iter()
                .any(|binding| binding == "sdl:a4+"),
            "the completed trigger pull must capture the positive raw direction"
        );
    }

    fn key_tap(key: Key) -> InputState {
        InputState {
            events: vec![key],
            ..Default::default()
        }
    }

    /// The five analog axis assignments ride the same table as the digital
    /// action rows: they follow `KEYBIND_SPECS` in order, the combined
    /// count drives the navigation ring, and each axis row resolves to its
    /// `AXIS_ROW_SPECS` entry.
    #[test]
    fn keybind_table_includes_the_analog_axis_rows() {
        assert_eq!(
            GameApp::keybind_row_count(),
            cg_core::config::KEYBIND_SPECS.len() + input::AXIS_ROW_SPECS.len()
        );
        for (position, spec) in input::AXIS_ROW_SPECS.iter().enumerate() {
            let row = cg_core::config::KEYBIND_SPECS.len() + position;
            let resolved = GameApp::axis_row_spec(row).expect("axis row spec");
            assert_eq!(resolved.action, spec.action);
            assert!(
                GameApp::axis_row_spec(position).is_none(),
                "digital row indexes must not resolve as axis rows"
            );
        }
    }

    /// Capturing an analog row writes the bare axis spelling rather than
    /// the digitized direction tokens the digital rows take, and keyboard
    /// input is rejected with a notice instead of cancelling the capture.
    /// Runs under the config lock because the write persists comanche.cfg.
    #[test]
    fn axis_row_capture_binds_bare_axis_and_rejects_keyboard() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        let original_config = std::fs::read_to_string(&cfg).ok();
        let mut app = test_app();
        app.keybinds = input::stock_unified_keybinds();
        app.gamepad_settings = input::GamepadSettings::default();
        // Start from an explicit unbinding so the capture below observes a
        // real transition rather than restating the compiled default.
        app.gamepad_settings.collective_axis = input::PadAxisBinding::unbound();
        app.screen = MenuScreen::HostKeybinds;
        let row = cg_core::config::KEYBIND_SPECS.len()
            + input::AXIS_ROW_SPECS
                .iter()
                .position(|spec| spec.action == "collective_axis")
                .expect("collective axis row");
        app.keybind_capture = Some(row);

        // A keyboard key is not an analog source: the capture stays armed
        // and the binding is untouched.
        app.advance(&key_tap(Key::KeyX));
        assert_eq!(app.keybind_capture, Some(row));
        assert!(
            app.gamepad_settings.collective_axis.is_unbound(),
            "a rejected keyboard capture leaves the binding untouched"
        );
        assert_eq!(
            app.notice.as_deref(),
            Some("ANALOG AXIS ONLY - MOVE A STICK OR THROTTLE")
        );

        // Deflecting the right stick captures the bare axis token.
        let mut stick = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                right_stick: [0.0, 0.9],
                ..Default::default()
            },
            ..Default::default()
        };
        stick.gamepad.axis_digital = cg_shell::logical_axis_digital(&stick.gamepad);
        app.advance(&stick);

        let written = std::fs::read_to_string(&cfg).ok();
        if let Some(original) = original_config {
            std::fs::write(&cfg, original).expect("restore pre-test comanche.cfg");
        } else {
            let _ = std::fs::remove_file(&cfg);
        }
        assert_eq!(app.screen, MenuScreen::HostKeybinds);
        assert!(app.keybind_capture.is_none());
        assert_eq!(
            app.gamepad_settings.collective_axis.binding_text(),
            "gamepad:right_y"
        );
        assert!(app.notice.is_none());
        let text = written.expect("axis assignment must persist comanche.cfg");
        assert!(
            text.contains("collective_axis = gamepad:right_y"),
            "{text}"
        );
    }

    /// Options → Controls is the unified control-tuning page: the analog
    /// rows flip the pad tuning state through the shared `[gamepad]`
    /// persist write, there is no enable row, and pad inversion rows keep
    /// their explicit shared-following tri-state.
    #[test]
    fn controls_page_adjusts_pad_rows_and_persists_without_enable() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_page = OptionsPage::Controls;

        // Reverse Collective follows the shared and pad inversion rows.
        app.options_selected = 6;
        app.advance(&key_tap(Key::Enter));
        assert!(app.gamepad_settings.invert_collective);
        let text = std::fs::read_to_string(&cfg).expect("inversion must persist");
        assert!(text.contains("invert_collective = true"), "{text}");
        assert!(text.contains("deadzone_percent = 6.25"), "{text}");
        assert!(
            !text.contains("enabled"),
            "no enable key may be written: {text}"
        );
        assert!(
            text.contains("pad_invert_pitch = follow")
                && text.contains("pad_invert_roll = follow")
                && text.contains("pad_invert_yaw = follow"),
            "pad inversions keep the shared-following state: {text}"
        );

        // Deadzone steps in quarter percents: one RIGHT from the 6.25
        // stock lands exactly on 6.5 percent.
        app.options_selected = 7;
        app.advance(&key_tap(Key::ArrowRight));
        assert!(
            (app.gamepad_settings.deadzone - 0.065).abs() < 1e-6,
            "deadzone after one step: {}",
            app.gamepad_settings.deadzone
        );
        let text = std::fs::read_to_string(&cfg).expect("deadzone must persist");
        assert!(text.contains("deadzone_percent = 6.5"), "{text}");

        // LEFT from an off-grid value snaps onto the grid point below the
        // nearest rounded position.
        app.gamepad_settings.deadzone = 0.05078125; // 5.078125 percent, off-grid
        app.advance(&key_tap(Key::ArrowLeft));
        assert!(
            (app.gamepad_settings.deadzone - 0.0475).abs() < 1e-6,
            "left-adjust must snap onto the grid: {}",
            app.gamepad_settings.deadzone
        );

        // Collective Rate steps one 10-bit unit per tick per adjust.
        app.options_selected = 13;
        let stock_rate = app.gamepad_settings.collective_rate;
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.gamepad_settings.collective_rate, stock_rate + 1);
        app.advance(&key_tap(Key::ArrowLeft));
        assert_eq!(app.gamepad_settings.collective_rate, stock_rate);

        // Re-entry re-reads the file: the written state survives reload.
        app.enter_options(Some(MenuScreen::Main));
        assert!(app.gamepad_settings.invert_collective);
        assert!(
            (app.gamepad_settings.deadzone - 0.0475).abs() < 1e-6,
            "deadzone reload: {}",
            app.gamepad_settings.deadzone
        );

        // ESC on the Controls page returns to the hub like every section.
        app.options_page = OptionsPage::Controls;
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.options_page, OptionsPage::Hub);
        let _ = std::fs::remove_file(&cfg);
    }

    /// The deadzone, endpoint-margin, sensitivity, and rate rows clamp at
    /// their documented ends instead of wrapping.
    #[test]
    fn gamepad_options_percent_rows_clamp_at_their_ranges() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_page = OptionsPage::Controls;

        // Deadzone ceiling is 90 percent, matching the config-load clamp.
        app.gamepad_settings.deadzone = 0.898;
        app.options_selected = 7;
        app.advance(&key_tap(Key::ArrowRight));
        assert!(
            (app.gamepad_settings.deadzone - 0.9).abs() < 1e-6,
            "deadzone must clamp at 90 percent: {}",
            app.gamepad_settings.deadzone
        );
        app.advance(&key_tap(Key::ArrowRight));
        assert!(
            (app.gamepad_settings.deadzone - 0.9).abs() < 1e-6,
            "deadzone must not pass 90 percent"
        );

        // Endpoint margin clamps at 45 percent so the endpoints never meet.
        app.gamepad_settings.collective_endpoint_margin = 0.4488;
        app.options_selected = 12;
        app.advance(&key_tap(Key::ArrowRight));
        assert!(
            (app.gamepad_settings.collective_endpoint_margin - 0.45).abs() < 1e-6,
            "margin must clamp at 45 percent: {}",
            app.gamepad_settings.collective_endpoint_margin
        );

        // Collective rate clamps at the 64-unit ceiling.
        app.gamepad_settings.collective_rate = 64;
        app.options_selected = 13;
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.gamepad_settings.collective_rate, 64);
        app.advance(&key_tap(Key::ArrowLeft));
        assert_eq!(app.gamepad_settings.collective_rate, 63);
        let _ = std::fs::remove_file(&cfg);
    }

    #[test]
    fn controls_page_pad_inversion_rows_cycle_tri_state_and_persist() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_page = OptionsPage::Controls;
        app.options_selected = 3;
        assert!(app.options_record_lines().iter().any(|(row, _)| {
            row.contains("Pad Reverse Pitch") && row.contains("FOLLOW SHARED")
        }));

        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.gamepad_settings.invert_pitch,
            crate::input::PadInversionMode::Normal
        );
        let text = std::fs::read_to_string(&cfg).expect("pad inversion must write comanche.cfg");
        assert!(text.contains("pad_invert_pitch = false"), "{text}");

        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.gamepad_settings.invert_pitch,
            crate::input::PadInversionMode::Inverted
        );
        let text = std::fs::read_to_string(&cfg).expect("pad inversion must rewrite comanche.cfg");
        assert!(text.contains("pad_invert_pitch = true"), "{text}");

        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.gamepad_settings.invert_pitch,
            crate::input::PadInversionMode::FollowShared
        );
        let text = std::fs::read_to_string(&cfg).expect("pad inversion must restore follow");
        assert!(text.contains("pad_invert_pitch = follow"), "{text}");

        app.advance(&key_tap(Key::ArrowLeft));
        assert_eq!(
            app.gamepad_settings.invert_pitch,
            crate::input::PadInversionMode::Inverted,
            "reverse cycling reaches the opposite end of the tri-state"
        );
    }

    /// The injected `OPTS` row on the retail MAIN record enters the Options
    /// screen and Back returns to that same record - the script-stack
    /// contract every other record transition follows.
    #[test]
    fn options_enters_from_main_record_token_and_back_returns() {
        let mut app = test_app();
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
        let action = fontmgr::MenuAction::Token("OPTS".to_string());
        let result = app.activate_script_action(&action, "MAIN");
        assert_eq!(result, (true, false));
        assert_eq!(app.screen, MenuScreen::Options);
        assert_eq!(
            app.options_return,
            Some(MenuScreen::Script("MAIN".to_string()))
        );
        app.back();
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
    }

    /// The prototype Main screen reaches the same Options surface; Back
    /// returns to Main because `enter_options` captured it as the return.
    #[test]
    fn options_enters_from_prototype_main_and_back_returns() {
        let mut app = test_app();
        assert_eq!(app.screen, MenuScreen::Main);
        app.selected = 1;
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.screen, MenuScreen::Options);
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Main);
    }

    /// Arrow keys move the highlight across the current page's entries and
    /// wrap; ENTER opens a section page, ESC steps back to the hub and then
    /// out of Options entirely.
    #[test]
    fn options_arrow_navigation_moves_highlight_and_escape_backs() {
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(app.options_page, OptionsPage::Hub);
        assert_eq!(app.options_selected, 0);
        app.advance(&key_tap(Key::ArrowDown));
        assert_eq!(app.options_selected, 1);
        // Walk the hub ring: seven section rows plus Back.
        for _ in 0..6 {
            app.advance(&key_tap(Key::ArrowDown));
        }
        assert_eq!(app.options_selected, 7);
        app.advance(&key_tap(Key::ArrowDown));
        assert_eq!(app.options_selected, 0, "hub selection wraps");

        // ENTER on a section row opens its page with selection reset.
        app.options_selected = 5; // Enhancements
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.options_page, OptionsPage::Enhancements);
        assert_eq!(app.options_selected, 0);
        // The page is exactly its gameplay-enhancement rows plus Back - no
        // scroll window. Rendering rows live on the Video page.
        assert_eq!(app.options_entries().len(), 6);
        for expected in 1..=5 {
            app.advance(&key_tap(Key::ArrowDown));
            assert_eq!(app.options_selected, expected);
        }
        app.advance(&key_tap(Key::ArrowDown));
        assert_eq!(app.options_selected, 0, "page selection wraps");

        // ESC returns to the hub first, then out of Options.
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Options);
        assert_eq!(app.options_page, OptionsPage::Hub);
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Main);
    }

    /// Options hub → Edit Key Bindings → Back returns to the Options hub:
    /// the keybind editor is a direct hub entry now that its configuration
    /// rows live on the categorized pages.
    #[test]
    fn options_subsections_return_to_options() {
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_selected = 4; // Edit Key Bindings
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.screen, MenuScreen::HostKeybinds);
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Options);
        assert_eq!(app.options_page, OptionsPage::Hub);

        // ESC walks hub → out.
        app.advance(&key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Main);
    }

    #[test]
    fn options_miscellaneous_scalar_preferences_persist_and_reload() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        assert!(!app.menu_map_free_pan);
        assert!(app.ground_invert_reverse_steering);
        assert_eq!(app.gameplay_tuning.enemy_count_percent, 100);

        app.options_page = OptionsPage::Controls;
        app.options_selected = 14;
        app.advance(&key_tap(Key::Enter));
        assert!(app.menu_map_free_pan);
        let text = std::fs::read_to_string(&cfg).expect("map pan toggle must write comanche.cfg");
        assert!(text.contains("map_free_pan = true"), "{text}");

        app.options_selected = 15;
        app.advance(&key_tap(Key::Enter));
        assert!(!app.ground_invert_reverse_steering);
        let text = std::fs::read_to_string(&cfg).expect("steering toggle must write comanche.cfg");
        assert!(text.contains("invert_reverse_steering = false"), "{text}");

        app.options_page = OptionsPage::Tuning;
        app.options_selected = 0;
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.gameplay_tuning.enemy_count_percent, 125);
        let text = std::fs::read_to_string(&cfg).expect("enemy count must write comanche.cfg");
        assert!(text.contains("enemy_count = 125"), "{text}");

        app.enter_options(Some(MenuScreen::Main));
        assert!(app.menu_map_free_pan);
        assert!(!app.ground_invert_reverse_steering);
        assert_eq!(app.gameplay_tuning.enemy_count_percent, 125);

        app.options_page = OptionsPage::Controls;
        let rows = app.options_record_lines();
        let map_row = rows
            .iter()
            .find(|(label, _)| label.contains("Map Free Pan"))
            .expect("map free-pan row");
        assert!(map_row.0.contains("ON"), "row shows ON: {}", map_row.0);
        let steering_row = rows
            .iter()
            .find(|(label, _)| label.contains("Invert Reverse Steer"))
            .expect("reverse-steering row");
        assert!(
            steering_row.0.contains("OFF"),
            "row shows OFF: {}",
            steering_row.0
        );

        app.options_page = OptionsPage::Tuning;
        let rows = app.options_record_lines();
        let enemy_count = rows
            .iter()
            .find(|(label, _)| label.contains("Enemy Count"))
            .expect("enemy-count row");
        assert!(
            enemy_count.0.contains("125%"),
            "row shows 125%: {}",
            enemy_count.0
        );
    }

    #[test]
    fn options_input_device_persists_uuid_and_cycles_back_to_auto() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.gamepad_devices = vec![
            cg_shell::GamepadDeviceInfo {
                id: 0,
                uuid: "00112233445566778899aabbccddeeff".to_string(),
                name: "Alpha Pad".to_string(),
                os_name: "Alpha Pad".to_string(),
                map_name: None,
            },
            cg_shell::GamepadDeviceInfo {
                id: 1,
                uuid: "ffeeddccbbaa99887766554433221100".to_string(),
                name: "Beta Stick".to_string(),
                os_name: "Beta Stick".to_string(),
                map_name: None,
            },
        ];
        app.options_page = OptionsPage::Controls;
        app.options_selected = 16;
        assert!(app.options_record_lines().iter().any(|(row, _)| {
            row.contains("Input Device") && row.contains("AUTO")
        }));

        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.gamepad_host_config.device.as_deref(),
            Some("00112233445566778899aabbccddeeff")
        );
        let text = std::fs::read_to_string(&cfg).expect("device choice must write comanche.cfg");
        assert!(
            text.contains("device = 00112233445566778899aabbccddeeff"),
            "{text}"
        );
        assert!(app.options_record_lines().iter().any(|(row, _)| {
            row.contains("Input Device") && row.contains("#0 ALPHA PAD")
        }));

        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.gamepad_host_config.device.as_deref(),
            Some("ffeeddccbbaa99887766554433221100")
        );
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.gamepad_host_config.device, None);
        let text = std::fs::read_to_string(&cfg).expect("automatic choice must write comanche.cfg");
        assert!(text.contains("device = auto"), "{text}");
    }

    #[test]
    fn options_soundbank_editor_persists_paths_and_cancel_preserves_selection() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_page = OptionsPage::SoundMusic;
        app.options_selected = 3;
        assert!(app.options_record_lines().iter().any(|(row, _)| {
            row.contains("Sound Bank") && row.contains("AUTO")
        }));

        app.advance(&key_tap(Key::Enter));
        assert!(app.options_text_edit.is_some());
        let typed = InputState {
            events: vec![
                Key::KeyC,
                Key::KeyU,
                Key::KeyS,
                Key::KeyT,
                Key::KeyO,
                Key::KeyM,
                Key::Period,
                Key::KeyS,
                Key::KeyF,
                Key::Digit2,
                Key::Enter,
            ],
            ..Default::default()
        };
        app.advance(&typed);
        assert!(app.options_text_edit.is_none());
        assert_eq!(app.soundbank_selection.as_deref(), Some("custom.sf2"));
        let text = std::fs::read_to_string(&cfg).expect("sound bank must write comanche.cfg");
        assert!(text.contains("soundfont = custom.sf2"), "{text}");

        app.advance(&key_tap(Key::Enter));
        app.advance(&InputState {
            events: vec![Key::KeyX, Key::Escape],
            ..Default::default()
        });
        assert_eq!(app.soundbank_selection.as_deref(), Some("custom.sf2"));

        let base = cfg.parent().expect("config path parent").to_path_buf();
        app.soundbank_selection = None;
        app.soundbank_candidates = vec![
            SoundbankMenuCandidate {
                path: base.join("bank-a.sf2"),
                value: "bank-a.sf2".to_string(),
                label: "BANK-A.SF2".to_string(),
            },
            SoundbankMenuCandidate {
                path: base.join("bank-b.sf2"),
                value: "bank-b.sf2".to_string(),
                label: "BANK-B.SF2".to_string(),
            },
        ];
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.soundbank_selection.as_deref(), Some("bank-a.sf2"));
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.soundbank_selection.as_deref(), Some("bank-b.sf2"));
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.soundbank_selection, None);
        let text = std::fs::read_to_string(&cfg).expect("automatic sound bank must write comanche.cfg");
        assert!(text.contains("soundfont = auto"), "{text}");
    }

    #[test]
    fn options_view_cycle_editor_reorders_removes_and_adds_modes() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(app.view_cycle, vec![0, 1, 5, 17, 4]);
        app.options_page = OptionsPage::ViewCycle;
        app.options_selected = 0;
        assert!(app.options_record_lines().iter().any(|(row, _)| {
            row.contains("Forward Cockpit #00") && row.contains("01")
        }));

        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.view_cycle, vec![1, 0, 5, 17, 4]);
        assert_eq!(app.options_selected, 1);
        let text = std::fs::read_to_string(&cfg).expect("view cycle must write comanche.cfg");
        assert!(text.contains("view_cycle = 1,0,5,17,4"), "{text}");

        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.view_cycle, vec![1, 5, 17, 4]);
        app.options_selected = 4;
        app.advance(&key_tap(Key::Enter));
        assert_eq!(app.view_cycle, vec![1, 5, 17, 4, 0]);
        let text = std::fs::read_to_string(&cfg).expect("view cycle add must write comanche.cfg");
        assert!(text.contains("view_cycle = 1,5,17,4,0"), "{text}");
    }

    #[test]
    fn options_zoom_preset_editor_normalizes_and_rejects_invalid_lists() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        app.options_page = OptionsPage::Video;
        app.options_selected = 9;
        app.advance(&key_tap(Key::Enter));
        assert!(app.options_text_edit.is_some());
        app.advance(&InputState {
            events: vec![
                Key::Home,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Delete,
                Key::Digit7,
                Key::Digit5,
                Key::Comma,
                Key::Digit2,
                Key::Digit5,
                Key::Enter,
            ],
            ..Default::default()
        });
        assert!(app.options_text_edit.is_none());
        assert_eq!(app.zoom_presets, vec![25, 75]);
        let text = std::fs::read_to_string(&cfg).expect("zoom presets must write comanche.cfg");
        assert!(text.contains("zoom_presets = 25,75"), "{text}");

        app.advance(&key_tap(Key::Enter));
        app.advance(&InputState {
            events: vec![Key::Comma, Key::KeyA, Key::Enter],
            ..Default::default()
        });
        assert!(app.options_text_edit.is_some(), "invalid input keeps the editor open");
        assert_eq!(app.zoom_presets, vec![25, 75]);
        let text = std::fs::read_to_string(&cfg).expect("config remains readable");
        assert!(text.contains("zoom_presets = 25,75"), "{text}");
    }

    /// The enhancement toggles persist through the shared `[enhancements]`
    /// keys: flipping a row writes comanche.cfg, re-entering Options reloads
    /// the file, and stock is the default when the file is absent. Runs in
    /// one test so the temporary config file cannot leak into parallel
    /// readers; the file is removed afterwards.
    #[test]
    fn options_visual_and_enhancement_toggles_persist_and_reload() {
        let _config_guard = MENU_CONFIG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = config_store::config_location().path;
        assert!(
            !cfg.exists(),
            "test requires no pre-existing resolved comanche.cfg"
        );
        let _cleanup = ConfigFileCleanup(cfg.clone());
        let mut app = test_app();
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(app.enhancements, config_store::EnhancementSettings::stock());

        // ENTER on a value row adjusts it forward - same as RIGHT. The
        // enhancement rows live on their own page now.
        app.options_page = OptionsPage::Enhancements;
        app.options_selected = 0;
        app.advance(&key_tap(Key::Enter));
        assert!(app.enhancements.enhanced_rockets);
        assert!(!app.enhancements.enhanced_cannon);
        assert!(!app.enhancements.enhanced_hellfires);
        assert_eq!(app.enhancements.terrain_distance_level, 0);
        assert_eq!(app.enhancements.object_distance_level, 0);
        let text = std::fs::read_to_string(&cfg).expect("toggle must write comanche.cfg");
        assert!(text.contains("enhanced_rockets = true"));
        assert!(text.contains("enhanced_cannon = false"));
        assert!(text.contains("enhanced_hellfires = false"));
        assert!(text.contains("terrain_distance = 0"));
        assert!(text.contains("object_distance = 0"));

        // Re-entry re-reads the file: the written value survives reload.
        app.enter_options(Some(MenuScreen::Main));
        assert!(app.enhancements.enhanced_rockets);
        assert!(!app.enhancements.enhanced_cannon);
        assert!(!app.enhancements.enhanced_hellfires);
        assert_eq!(app.enhancements.terrain_distance_level, 0);
        assert_eq!(app.enhancements.object_distance_level, 0);

        // The generated record renders the live state.
        app.options_page = OptionsPage::Enhancements;
        let rows = app.options_record_lines();
        let rockets = rows
            .iter()
            .find(|(label, _)| label.contains("Enhanced Rockets"))
            .expect("enhanced rockets row");
        assert!(rockets.0.contains("ON"), "row shows ON: {}", rockets.0);

        // The Rocket Burst row sits between the rocket and cannon rows: it
        // cycles the input preset rather than toggling, persisting each
        // step through the same document write.
        app.options_page = OptionsPage::Enhancements;
        app.options_selected = 1; // Rocket Burst
        assert_eq!(
            app.enhancements.rocket_burst_mode,
            config_store::RocketBurstMode::Single
        );
        app.advance(&key_tap(Key::Enter));
        assert_eq!(
            app.enhancements.rocket_burst_mode,
            config_store::RocketBurstMode::Pair
        );
        let text = std::fs::read_to_string(&cfg).expect("burst mode must persist");
        assert!(text.contains("rocket_burst_mode = 2x"), "{text}");
        // LEFT steps backward through the cyclic values and wraps to AUTO.
        app.advance(&key_tap(Key::ArrowLeft));
        app.advance(&key_tap(Key::ArrowLeft));
        assert_eq!(
            app.enhancements.rocket_burst_mode,
            config_store::RocketBurstMode::Auto
        );
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(
            app.enhancements.rocket_burst_mode,
            config_store::RocketBurstMode::Auto
        );
        app.options_page = OptionsPage::Enhancements;
        app.options_selected = 1; // Rocket Burst
        let rows = app.options_record_lines();
        let burst = rows
            .iter()
            .find(|(label, _)| label.contains("Rocket Burst"))
            .expect("rocket burst row");
        assert!(burst.0.contains("AUTO"), "row shows AUTO: {}", burst.0);
        // Restore stock so the rows below reason about their own keys only.
        // Re-entering Options reset the selection to the first row.
        app.options_selected = 1; // Rocket Burst
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.rocket_burst_mode,
            config_store::RocketBurstMode::Single
        );

        // The third gameplay row persists independently through the same
        // enhancement document write.
        app.options_selected = 2; // Enhanced Cannon
        app.advance(&key_tap(Key::Enter));
        assert!(app.enhancements.enhanced_cannon);
        let text = std::fs::read_to_string(&cfg).expect("enhanced cannon must persist");
        assert!(text.contains("enhanced_cannon = true"), "{text}");
        app.enter_options(Some(MenuScreen::Main));
        assert!(app.enhancements.enhanced_cannon);

        // Enhanced Hellfires is the fourth gameplay row: it persists through
        // the same document write as the other setup-resolved enhancements.
        app.options_page = OptionsPage::Enhancements;
        app.options_selected = 3; // Enhanced Hellfires
        app.advance(&key_tap(Key::Enter));
        assert!(app.enhancements.enhanced_hellfires);
        let text = std::fs::read_to_string(&cfg).expect("enhanced hellfires must persist");
        assert!(text.contains("enhanced_hellfires = true"), "{text}");
        app.enter_options(Some(MenuScreen::Main));
        assert!(app.enhancements.enhanced_hellfires);

        // The two distance channels edit independently from the Video page:
        // with terrain OFF, cycling the Object Detail row to the top level
        // writes `object_distance = 8` while `terrain_distance` stays 0.
        app.options_page = OptionsPage::Video;
        app.options_selected = 5; // Object Detail/Dist
        for _ in 0..9 {
            app.advance(&key_tap(Key::ArrowRight));
        }
        assert_eq!(app.enhancements.terrain_distance_level, 0);
        assert_eq!(app.enhancements.object_distance_level, 9);
        let text = std::fs::read_to_string(&cfg).expect("object level must persist");
        assert!(text.contains("terrain_distance = 0"), "{text}");
        assert!(text.contains("object_distance = 9"), "{text}");
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(app.enhancements.terrain_distance_level, 0);
        assert_eq!(app.enhancements.object_distance_level, 9);
        app.options_page = OptionsPage::Video;
        let rows = app.options_record_lines();
        let objects = rows
            .iter()
            .find(|(label, _)| label.contains("Object Detail"))
            .expect("object distance row");
        assert!(objects.0.contains("15X"), "row shows 15X: {}", objects.0);
        let terrain = rows
            .iter()
            .find(|(label, _)| label.contains("Terrain Distance"))
            .expect("terrain distance row");
        assert!(terrain.0.contains("OFF"), "row shows OFF: {}", terrain.0);

        // Renderer selection and its independent MSAA/FXAA rows are Video
        // menu entries. GPU is the shipping default; first cycle to CPU
        // Original so the disabled AA-row contract remains covered.
        assert_eq!(
            app.enhancements.renderer_mode,
            config_store::RendererMode::Gpu
        );
        app.options_selected = 6; // Renderer
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.renderer_mode,
            config_store::RendererMode::CpuOriginal
        );
        app.options_page = OptionsPage::Video;
        let rows = app.options_record_lines();
        let msaa_row = rows
            .iter()
            .find(|(label, _)| label.contains("GPU MSAA"))
            .expect("GPU MSAA row");
        assert!(msaa_row.0.contains("|dGPU MSAA"), "row is dim: {}", msaa_row.0);
        let fxaa_row = rows
            .iter()
            .find(|(label, _)| label.contains("GPU FXAA"))
            .expect("GPU FXAA row");
        assert!(fxaa_row.0.contains("|dGPU FXAA"), "row is dim: {}", fxaa_row.0);
        app.options_selected = 7; // GPU MSAA
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.enhancements.gpu_msaa, config_store::GpuMsaaMode::Off);
        app.options_selected = 8; // GPU FXAA
        app.advance(&key_tap(Key::ArrowRight));
        assert!(!app.enhancements.gpu_fxaa);

        // MSAA/FXAA default off and are resolved at mission construction;
        // the legacy boolean MSAA key migrates to the new mode key. The
        // renderer row cycles CPU Original -> CPU Enhanced -> GPU.
        app.options_selected = 6; // Renderer
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.renderer_mode,
            config_store::RendererMode::CpuEnhanced
        );
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.renderer_mode,
            config_store::RendererMode::Gpu
        );
        app.gpu_capabilities.msaa_2x = false;
        app.gpu_capabilities.msaa_4x = false;
        let rows = app.options_record_lines();
        let msaa_row = rows
            .iter()
            .find(|(label, _)| label.contains("GPU MSAA"))
            .expect("GPU MSAA row");
        assert!(
            msaa_row.0.contains("|dGPU MSAA"),
            "MSAA is dim when no nonzero sample count is supported: {}",
            msaa_row.0
        );
        app.gpu_capabilities.msaa_4x = true;
        app.options_selected = 7; // GPU MSAA
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.gpu_msaa,
            config_store::GpuMsaaMode::X4,
            "the conservative pre-adapter default exposes the portable 4x baseline"
        );
        app.gpu_capabilities.msaa_2x = true;
        app.enhancements.gpu_msaa = config_store::GpuMsaaMode::Off;
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(
            app.enhancements.gpu_msaa,
            config_store::GpuMsaaMode::X2,
            "an affirmative adapter query exposes 2x before 4x"
        );
        app.advance(&key_tap(Key::ArrowRight));
        assert_eq!(app.enhancements.gpu_msaa, config_store::GpuMsaaMode::X4);
        app.options_selected = 8; // GPU FXAA
        app.advance(&key_tap(Key::ArrowRight));
        assert!(app.enhancements.gpu_fxaa);
        let text = std::fs::read_to_string(&cfg).expect("GPU rows must persist");
        assert!(text.contains("renderer = gpu"), "{text}");
        assert!(text.contains("gpu_msaa = 4x"), "{text}");
        assert!(text.contains("gpu_fxaa = true"), "{text}");
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(
            app.enhancements.renderer_mode,
            config_store::RendererMode::Gpu
        );
        assert_eq!(app.enhancements.gpu_msaa, config_store::GpuMsaaMode::X4);
        assert!(app.enhancements.gpu_fxaa);

        // Show FPS lives on the Video page and persists `[video] show_fps`.
        app.options_page = OptionsPage::Video;
        app.options_selected = 3; // Show FPS
        app.advance(&key_tap(Key::ArrowRight));
        assert!(app.show_fps);
        let text = std::fs::read_to_string(&cfg).expect("show_fps must persist");
        assert!(text.contains("show_fps = true"), "{text}");
        app.enter_options(Some(MenuScreen::Main));
        assert!(app.show_fps);
        app.options_page = OptionsPage::Video;
        app.options_selected = 3;
        app.advance(&key_tap(Key::ArrowRight));
        assert!(!app.show_fps);

        std::fs::remove_file(&cfg).expect("clean up test comanche.cfg");
        app.enter_options(Some(MenuScreen::Main));
        assert_eq!(app.enhancements, config_store::EnhancementSettings::stock());
    }

    /// C7M2 is the stock briefing fixture for non-ASCII oracle plaintext:
    /// byte 0xe9 is the FNT glyph for é in "matériel", not UTF-8 damage.
    #[test]
    fn goldmine_briefing_decodes_materiel_as_a_renderable_font_byte() {
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        app.mission_token = "C7M2".to_string();
        app.enter_preflight(None);
        let flow = app.preflight_flow.as_ref().expect("C7M2 preflight");
        assert!(
            flow.briefing_text.contains("mat\u{e9}riel"),
            "briefing lost the matériel glyph: {:?}",
            flow.briefing_text
        );
        assert!(!flow.briefing_text.contains('\u{fffd}'));
        assert!(byte_chars(&flow.briefing_text).any(|byte| byte == 0xe9));
        assert!(
            app.menu_fonts
                .bank_index(0)
                .is_some_and(|font| font.glyph(0xe9).is_some()),
            "the base menu font bank must expose the é glyph"
        );
    }

    /// The oracle briefing pager has no precomputed page list:
    /// PageForward (004bda1b) advances only while the last redraw's
    /// overflow byte DAT_004bc321 is set, capped by the 21-entry page-top
    /// stack. Replay that gate through the same measure passes the
    /// renderer uses and confirm it stops exactly where the page tops
    /// stop moving, for every shipped mission briefing.
    #[test]
    fn briefing_page_forward_matches_the_oracle_page_top_walk() {
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        for campaign in 0..=9u8 {
            for mission in 0..=9u8 {
                let stem = format!("C{campaign}M{mission}");
                app.mission_token = stem.clone();
                app.enter_preflight(None);
                let Some(flow) = app.preflight_flow.as_ref() else {
                    continue;
                };
                let text = flow.briefing_text.clone();
                // Oracle page count: tops saturate once a page stops
                // overflowing; the first repeated top ends the sequence.
                let mut tops = Vec::new();
                for page in 0..64usize {
                    tops.push(crate::preflight_screens::briefing_page_top(
                        &app.menu_fonts,
                        &text,
                        page,
                    ));
                    if tops.len() >= 2 && tops[tops.len() - 1] == tops[tops.len() - 2] {
                        break;
                    }
                }
                let oracle_last_page = tops.len() - 2;
                // Walk the PageForward gate: advance while the current
                // page's measure pass overflows, capped at 21 pushes.
                let mut page = 0usize;
                loop {
                    let top =
                        crate::preflight_screens::briefing_page_top(&app.menu_fonts, &text, page);
                    let overflow =
                        crate::preflight_screens::briefing_overflow(&app.menu_fonts, &text, top);
                    if !(overflow && page < 21) {
                        break;
                    }
                    page += 1;
                }
                assert_eq!(
                    page, oracle_last_page,
                    "{stem}: overflow gate stopped at page {page}, \
                     tops saturate at {oracle_last_page} ({tops:?})"
                );
            }
        }
    }

    /// The oracle modal loop (`loadout_screen_run` 004bc380) iterates once
    /// per ~33 ms redraw+dispatch pass while the shell delivers 60 Hz
    /// quanta. Preflight input must therefore take effect on every second
    /// advance: key events on the skipped quantum buffer into the next
    /// iteration instead of driving the pan countdown at double speed.
    #[test]
    fn preflight_modal_iterates_on_every_second_quantum() {
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        app.mission_token = "C1M1".to_string();
        app.enter_preflight(None);
        // One render so the briefing overflow flag - the host stand-in for
        // DAT_004bc321 - reflects page 0. C1M1's briefing runs to page 1.
        let mut framebuffer = vec![0u8; 640 * 480];
        app.render(&mut framebuffer);
        let empty = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let key = |k| InputState {
            events: vec![k],
            ..empty.clone()
        };
        let page = |app: &GameApp| app.preflight_flow.as_ref().unwrap().briefing_page;
        // Advance 1 iterates, advance 2 skips and buffers the PageDown,
        // advance 3 iterates and applies it - one page step per two
        // quanta, the oracle's ~30 Hz modal cadence.
        app.advance(&empty);
        app.advance(&key(Key::PageDown));
        assert_eq!(page(&app), 0);
        app.advance(&empty);
        assert_eq!(page(&app), 1);
    }

    /// The briefing's «/» records answer PgUp/PgDn, so pad menu navigation
    /// - which arrives as arrow-key edges - is rewritten into the paging
    /// keys while the briefing page owns the modal. One press pages once;
    /// a held button without fresh events does not auto-repeat, matching
    /// the keyboard's edge semantics.
    #[test]
    fn gamepad_dpad_pages_the_briefing_text() {
        use cg_shell::gamepad_button as gpb;
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        app.gamepad_settings = input::stock_gamepad_settings();
        app.keybinds = input::stock_unified_keybinds();
        app.mission_token = "C1M1".to_string();
        app.enter_preflight(None);
        // One render so the briefing overflow flag reflects page 0. C1M1's
        // briefing overflows onto page 1.
        let mut framebuffer = vec![0u8; 640 * 480];
        app.render(&mut framebuffer);
        let empty = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let pad = |events: u64, stick_y: f32| InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: events,
                button_events: events,
                left_stick: [0.0, stick_y],
                ..Default::default()
            },
            ..empty.clone()
        };
        let page = |app: &GameApp| app.preflight_flow.as_ref().unwrap().briefing_page;
        app.advance(&empty);
        app.advance(&pad(gpb::DPAD_DOWN, 0.0));
        assert_eq!(page(&app), 0, "buffered quantum must not apply early");
        // Real held input keeps the button in the level set every frame;
        // only the edge bits clear. The buffered press applies on the next
        // modal iteration.
        let held = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: gpb::DPAD_DOWN,
                ..Default::default()
            },
            ..empty.clone()
        };
        app.advance(&held);
        assert_eq!(page(&app), 1, "D-pad down must page the briefing forward");
        // A short hold stays quiet: the scroll delay has not elapsed yet.
        for _ in 0..8 {
            app.advance(&held);
        }
        assert_eq!(page(&app), 1, "hold must not repeat before the scroll delay");
        // Sustained holding crosses the delay and repeats the page step.
        for _ in 0..48 {
            app.advance(&held);
        }
        let page_after_repeat = page(&app);
        assert!(
            page_after_repeat > 1,
            "sustained hold must auto-repeat after the delay, got page {page_after_repeat}"
        );
        // A stick flick pages back the same way through the axis edge.
        app.advance(&empty);
        app.advance(&pad(0, 0.9));
        app.advance(&pad(0, 0.9));
        app.advance(&empty);
        assert!(
            page(&app) < page_after_repeat,
            "stick-up must page the briefing back"
        );
    }

    /// The configured menu stick pans the map page like a held edge strip:
    /// each modal tick injects the arrow key while the stick stays
    /// deflected, so the pan scrolls 16 px per tick, and recentering only
    /// resumes once the stick recentres - the same glide every other pan
    /// input gets on release.
    #[test]
    fn gamepad_stick_pans_the_map_while_held() {
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        app.gamepad_settings = input::stock_gamepad_settings();
        app.keybinds = input::stock_unified_keybinds();
        app.mission_token = "C1M1".to_string();
        app.enter_preflight(None);
        let empty = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let stick_up = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                left_stick: [0.0, 0.9],
                ..Default::default()
            },
            ..empty.clone()
        };
        let enter = InputState {
            events: vec![Key::Enter],
            ..empty.clone()
        };
        // Enter installs the map page on the first modal iteration; its
        // press latch suppresses the pan block for five ticks, so idle
        // until it decays before measuring the stick pan.
        app.advance(&enter);
        for _ in 0..16 {
            if app
                .preflight_flow
                .as_ref()
                .is_some_and(|flow| flow.press_flash.is_none())
            {
                break;
            }
            app.advance(&empty);
            app.advance(&empty);
        }
        let flow = app.preflight_flow.as_ref().expect("preflight flow");
        assert_eq!(flow.page, crate::preflight_screens::PreflightPage::Map);
        assert!(
            flow.press_flash.is_none(),
            "press latch should have decayed"
        );
        let pan_y = flow.map_pan.1;
        // Held-stick iterations: the stick is level state, so feeding it
        // every quantum pan ticks on each second advance - three modal
        // iterations of 16 px.
        for _ in 0..6 {
            app.advance(&stick_up);
        }
        let flow = app.preflight_flow.as_ref().expect("preflight flow");
        assert_eq!(
            flow.map_pan.1,
            pan_y - 3 * 16,
            "held stick pans 16 px per modal tick"
        );
        // Stick centred: the next iterations run the oracle recenter,
        // which walks the pan back toward the selected record's centre.
        for _ in 0..8 {
            app.advance(&empty);
        }
        let flow = app.preflight_flow.as_ref().expect("preflight flow");
        assert!(
            flow.map_pan.1 > pan_y - 3 * 16,
            "recenter resumes once the stick recentres"
        );
    }

    /// The mission launch path builds its session out of the retail
    /// archive; without `Cgold.pff` mounted the test has nothing to check.
    fn asset_vfs() -> Option<Vfs> {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return None;
        }
        Some(crate::asset_stack::build_vfs(archive.to_str().unwrap()))
    }

    #[test]
    fn menu_to_mission_rebuilds_the_display_palette_when_gamma_is_unchanged() {
        let Some(vfs) = asset_vfs() else { return };
        let mut app = GameApp::new(vfs, PathBuf::new());
        let empty = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        // One ordinary menu advance consumes the current gamma index into
        // the menu palette's scaled copy - the menu side rebuilds
        // unconditionally, so `applied_gamma` equals the index when the
        // launch fires.
        app.advance(&empty);
        let gamma = bar0::gamma_index();
        assert_eq!(app.applied_gamma, gamma);
        let stale_menu_copy = *app.display_palette;
        // Jump the preflight flow to the launch edge so update_preflight
        // returns launch_now on the next advance.
        app.enter_preflight(None);
        let flow = app.preflight_flow.as_mut().expect("preflight flow");
        flow.page = crate::preflight_screens::PreflightPage::Loading;
        flow.loading_ticks = crate::preflight_screens::LOADING_TICKS - 1;
        app.advance(&empty);
        // The mission enters with the same gamma index; the display
        // palette must still be rebuilt from the mission palette instead
        // of presenting the stale gamma-scaled menu copy.
        let AppMode::Mission { palette, .. } = &app.mode else {
            panic!("preflight launch should enter mission mode");
        };
        let expected = *gamma_scaled_palette(palette.as_ref(), gamma);
        assert_eq!(*app.display_palette, expected);
        assert_ne!(*app.display_palette, stale_menu_copy);
        assert_eq!(app.applied_gamma, gamma);
    }

    #[test]
    fn debrief_playback_rebuilds_the_mission_and_preserves_the_recording() {
        let Some(vfs) = asset_vfs() else { return };
        let game_dir = user_test_dir("debrief-playback");
        std::fs::create_dir_all(&game_dir).unwrap();
        let mut app = GameApp::new(vfs, game_dir);
        app.enter_preflight(None);
        let flow = app.preflight_flow.as_mut().expect("preflight flow");
        flow.page = crate::preflight_screens::PreflightPage::Loading;
        flow.loading_ticks = crate::preflight_screens::LOADING_TICKS - 1;
        assert!(app.advance(&InputState::default()));

        let recorded_frames = {
            let AppMode::Mission { session, .. } = &mut app.mode else {
                panic!("preflight launch should enter mission mode");
            };
            session.keybinds = Keybinds::defaults();
            session
                .end_flow
                .observe_terminal(MissionEndKind::End, session.sim.tick);
            session
                .recording_snapshot()
                .expect("interactive mission recording")
                .frames
                .len()
        };

        let playback_key = InputState {
            pressed: vec![Key::Digit3],
            events: vec![Key::Digit3],
            ..InputState::default()
        };
        assert!(app.advance(&playback_key));

        let AppMode::Mission { session, .. } = &app.mode else {
            panic!("debrief playback should remain in mission mode");
        };
        assert!(session.playback_active(), "digit 3 restarts into state-6 playback");
        assert!(session.playback_entered);
        assert_eq!(session.sim.tick, 0, "playback begins before the restarted mission advances");
        assert_eq!(
            session.recording_snapshot().unwrap().frames.len(),
            recorded_frames,
            "the outgoing in-memory recording is preserved across the restart"
        );
    }

    fn user_test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "comanche-user-missions-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn write_user_archive(path: &std::path::Path, files: &[(&str, &[u8])]) {
        let mut data = vec![0u8; 20];
        let mut entries = Vec::new();
        let mut offset = 20u32;
        for (name, bytes) in files {
            entries.push((*name, offset, bytes.len() as u32));
            offset += bytes.len() as u32;
            data.extend_from_slice(bytes);
        }
        let table_offset = data.len() as u32;
        for (name, file_offset, size) in entries {
            let mut entry = [0u8; 32];
            entry[4..8].copy_from_slice(&file_offset.to_le_bytes());
            entry[8..12].copy_from_slice(&size.to_le_bytes());
            let name_bytes = name.as_bytes();
            entry[16..16 + name_bytes.len()].copy_from_slice(name_bytes);
            data.extend_from_slice(&entry);
        }
        data[..4].copy_from_slice(&20u32.to_le_bytes());
        data[4..8].copy_from_slice(b"PFF2");
        data[8..12].copy_from_slice(&(files.len() as u32).to_le_bytes());
        data[12..16].copy_from_slice(&32u32.to_le_bytes());
        data[16..20].copy_from_slice(&table_offset.to_le_bytes());
        std::fs::write(path, data).unwrap();
    }

    fn synthetic_user_mission() -> String {
        [
            "green",
            "user_c.pcx",
            "user_d.pcx",
            "user_m.pcx",
            "teramapd.pcx",
            "teramaps.pcx",
            "teramapc.pcx",
            "clouds01.pcx",
            "skygrad1.pcx",
            "SUN.3DO",
            "-",
            "25",
            "600",
            "1250",
            "20",
            "128,105",
            "128,115,110",
            "500",
            "56",
            "0",
            "0",
            "0",
            "0",
            "0",
            "1",
            "1",
            "A",
            "1",
            "0",
            "40",
            "425",
            "19",
            "0",
            "1",
            "<",
            "player",
        ]
        .join("\n")
    }

    fn user_test_app(dir: PathBuf) -> GameApp {
        let mut app = GameApp::new(Vfs::new(), dir);
        app.mnu = Some(fontmgr::MnuTables::parse(
            ">MAIN<\nLoad User Mission~USER\n<\n",
        ));
        app.screen = MenuScreen::Script("MAIN".to_string());
        app.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
        app
    }

    fn activate_token(app: &mut GameApp, token: &str, record: &str) {
        let action = fontmgr::MenuAction::Token(token.to_string());
        assert_eq!(app.activate_script_action(&action, record), (true, false));
    }

    #[test]
    fn user_mission_discovery_finds_archives_and_loose_bundles() {
        let dir = user_test_dir("discovery");
        let missions = dir.join("missions");
        let loose = missions.join("loosepack");
        std::fs::create_dir_all(&loose).unwrap();
        write_user_archive(&dir.join("RETAIL.MRF"), &[("USER.MIS", b"retail")]);
        write_user_archive(
            &missions.join("EXPORT.PFF"),
            &[("TEST01.MIS", b"one"), ("TEST02.MIS", b"two")],
        );
        write_user_archive(&dir.join("Cgold.pff"), &[("C1M1.MIS", b"stock")]);
        std::fs::write(missions.join("BAD.MRF"), b"not a pff").unwrap();
        std::fs::write(loose.join("LOOSE1.MIS"), synthetic_user_mission()).unwrap();

        let discovery = user_missions::discover_user_missions(&dir);
        let stems: Vec<&str> = discovery
            .entries
            .iter()
            .map(|entry| entry.stem.as_str())
            .collect();
        assert_eq!(stems, ["LOOSE1", "TEST01", "TEST02", "USER"]);
        assert!(!stems.contains(&"C1M1"), "stock archives stay out of the user library");
        assert!(
            discovery
                .errors
                .iter()
                .any(|error| error.contains("BAD.MRF")),
            "corrupt candidates are reported in the browser footer: {:?}",
            discovery.errors
        );
        let loose_entry = discovery
            .entries
            .iter()
            .find(|entry| entry.stem == "LOOSE1")
            .expect("loose entry");
        assert!(matches!(
            loose_entry.source,
            user_missions::UserMissionSource::LooseDir(_)
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_action_lists_missions_and_cancel_restores_the_calling_record() {
        let dir = user_test_dir("cancel");
        std::fs::create_dir_all(&dir).unwrap();
        write_user_archive(
            &dir.join("USERPACK.MRF"),
            &[("USER.MIS", synthetic_user_mission().as_bytes())],
        );
        let mut app = user_test_app(dir.clone());

        activate_token(&mut app, "USER", "MAIN");
        assert_eq!(app.screen, MenuScreen::Script("USER".to_string()));
        assert_eq!(
            app.script_stack,
            vec!["NAME".to_string(), "MAIN".to_string(), "USER".to_string()]
        );
        let tokens: Vec<String> = app
            .script_view("USER")
            .iter()
            .filter_map(|line| line.action.as_ref())
            .filter_map(|action| match action {
                fontmgr::MenuAction::Token(token) => Some(token.clone()),
                fontmgr::MenuAction::Write { .. } => None,
            })
            .collect();
        assert!(tokens.iter().any(|token| token == "UM000000"), "{tokens:?}");
        assert!(tokens.iter().any(|token| token == "UBACK"), "{tokens:?}");

        app.update_script_menu("USER", &key_tap(Key::Escape));
        assert_eq!(app.screen, MenuScreen::Script("MAIN".to_string()));
        assert_eq!(
            app.script_stack,
            vec!["NAME".to_string(), "MAIN".to_string()]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_archive_selection_mounts_override_and_enters_preflight() {
        let dir = user_test_dir("archive-preflight");
        std::fs::create_dir_all(&dir).unwrap();
        let mission = synthetic_user_mission();
        write_user_archive(
            &dir.join("EXPORT.PFF"),
            &[("TEST01.MIS", mission.as_bytes())],
        );
        let mut app = user_test_app(dir.clone());
        activate_token(&mut app, "USER", "MAIN");
        activate_token(&mut app, "UM000000", "USER");

        assert_eq!(app.screen, MenuScreen::Preflight);
        assert_eq!(app.mission_token, "TEST01");
        assert_eq!(app.preflight_token, "TEST01");
        assert!(app.preflight.is_some(), "synthetic header supplies preflight data");
        assert_eq!(app.preflight_return.as_deref(), Some("USER"));
        assert!(app.assets.user_override_exists("TEST01.MIS"));
        assert_eq!(
            app.assets.extract("TEST01.MIS").unwrap().unwrap(),
            mission.as_bytes()
        );
        app.assets.clear_user_override();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_loose_selection_mounts_the_bundle_directory() {
        let dir = user_test_dir("loose-preflight");
        let loose = dir.join("missions").join("loosepack");
        std::fs::create_dir_all(&loose).unwrap();
        let mission = synthetic_user_mission();
        std::fs::write(loose.join("LOOSE1.MIS"), &mission).unwrap();
        let mut app = user_test_app(dir.clone());
        activate_token(&mut app, "USER", "MAIN");
        activate_token(&mut app, "UM000000", "USER");

        assert_eq!(app.screen, MenuScreen::Preflight);
        assert_eq!(app.mission_token, "LOOSE1");
        assert!(app.assets.user_override_exists("LOOSE1.MIS"));
        assert_eq!(
            app.assets.extract("LOOSE1.MIS").unwrap().unwrap(),
            mission.as_bytes()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupted_user_archive_after_scan_reports_notice_and_stays_in_browser() {
        let dir = user_test_dir("corrupt-after-scan");
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("EXPORT.PFF");
        write_user_archive(
            &archive,
            &[("TEST01.MIS", synthetic_user_mission().as_bytes())],
        );
        let mut app = user_test_app(dir.clone());
        activate_token(&mut app, "USER", "MAIN");
        std::fs::write(&archive, b"corrupted after scanning").unwrap();

        activate_token(&mut app, "UM000000", "USER");
        assert_eq!(app.screen, MenuScreen::Script("USER".to_string()));
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("CANNOT OPEN")),
            "{:?}",
            app.notice
        );
        assert!(!app.assets.user_override_exists("TEST01.MIS"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_mission_exit_restores_browser_row_selection() {
        let dir = user_test_dir("restore-selection");
        std::fs::create_dir_all(&dir).unwrap();
        let mission = synthetic_user_mission();
        write_user_archive(&dir.join("A.PFF"), &[("AAAA.MIS", mission.as_bytes())]);
        write_user_archive(&dir.join("B.PFF"), &[("BBBB.MIS", mission.as_bytes())]);
        let mut app = user_test_app(dir.clone());
        activate_token(&mut app, "USER", "MAIN");
        activate_token(&mut app, "UM000001", "USER");
        assert_eq!(app.mission_token, "BBBB");

        let selection = app.restore_single_player_mission_menu();
        assert_eq!(app.screen, MenuScreen::Script("USER".to_string()));
        assert_eq!(selection, 1, "the selected browser row remains highlighted");
        app.assets.clear_user_override();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_mission_browser_pages_large_libraries() {
        let dir = user_test_dir("paging");
        let missions = dir.join("missions");
        std::fs::create_dir_all(&missions).unwrap();
        let mission = synthetic_user_mission();
        for index in 0..13 {
            std::fs::write(missions.join(format!("U{index:02}.MIS")), &mission).unwrap();
        }
        let mut app = user_test_app(dir.clone());
        activate_token(&mut app, "USER", "MAIN");
        let first_page: Vec<String> = app
            .script_view("USER")
            .iter()
            .filter_map(|line| line.action.as_ref())
            .filter_map(|action| match action {
                fontmgr::MenuAction::Token(token) => Some(token.clone()),
                fontmgr::MenuAction::Write { .. } => None,
            })
            .collect();
        assert!(first_page.iter().any(|token| token == "UNXT"), "{first_page:?}");
        assert!(!first_page.iter().any(|token| token == "UM000012"), "{first_page:?}");

        activate_token(&mut app, "UNXT", "USER");
        let second_page: Vec<String> = app
            .script_view("USER")
            .iter()
            .filter_map(|line| line.action.as_ref())
            .filter_map(|action| match action {
                fontmgr::MenuAction::Token(token) => Some(token.clone()),
                fontmgr::MenuAction::Write { .. } => None,
            })
            .collect();
        assert!(second_page.iter().any(|token| token == "UM000012"), "{second_page:?}");
        assert!(second_page.iter().any(|token| token == "UPRV"), "{second_page:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
