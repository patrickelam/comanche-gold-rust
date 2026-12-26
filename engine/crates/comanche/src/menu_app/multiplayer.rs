use super::*;

impl GameApp {
    // ---- multiplayer join / lobby ---------------------------------------

    const MP_LOBBY_ROWS: usize = 5;

    fn death_policy_label(policy: &str) -> String {
        match policy {
            "manual_respawn" => "Infinite Respawns".to_string(),
            "spectate_until_wipe" => "Spectate Until Wipe".to_string(),
            "hardcore_wipe" => "Hardcore Wipe".to_string(),
            unknown => mp_text(unknown),
        }
    }
    /// SERVER rows are server edit, CONNECT, BACK; entering the stage parks
    /// on CONNECT because the persisted host is usually already correct.
    pub(crate) const MP_SERVER_CONNECT_ROW: usize = 1;
    /// Scroll window height for the Rust-lane lobby browser; the update
    /// clamp and the generated record body share it so the drawn rows and
    /// the selectable set always agree.
    const MP_LIST_WINDOW: usize = 9;

    /// Entry point for the host's implemented cg-server/TCP lane. Retail
    /// NovaWorld/IPX/modem/serial rows navigate to their MNU script records
    /// instead of entering this generated screen; the `Choose` lane remains
    /// as a capture fallback and debugging surface. The TCP transport covers
    /// host-vs-join through the server-assigned lobby id.
    pub(crate) fn enter_multiplayer(&mut self) {
        let pilot = self.selected_pilot();
        let name = self.save_files.career.pilot_name(pilot);
        // `[net] server` is read fresh here rather than cached at startup
        // so a host persisted earlier in this same session is honored.
        let server = config_store::mp_default_server(
            config_store::load_config().as_ref(),
        );
        self.mp = Some(MpJoin {
            server,
            name: if name.is_empty() {
                "player".to_string()
            } else {
                name
            },
            editing: None,
            client: None,
            ready: false,
            roster: Vec::new(),
            status: String::new(),
            lobbies: Vec::new(),
            list_top: 0,
            lobby_id: 0,
            stage: MpStage::Server,
            lane: MpLane::Choose,
            exit_to_script: false,
            tuning: None,
            death_policy: "manual_respawn".to_string(),
            installed_mission_version: 0,
            list_job: None,
            join_job: None,
        });
        self.mp_selected = 0;
        self.screen = MenuScreen::Multiplayer;
        self.notice = None;
    }

    /// Headless-capture driver for the multiplayer screen's sub-states,
    /// reached through the `debug-menu` pseudo-records (`MP-CHOOSE`,
    /// `MP-ORACLE`, `MP-SERVER`, `MP-LIST[@addr]`, and
    /// `MP-LOBBY@addr/lobby_id/name`). The `LIST@`/`LOBBY@` forms talk to
    /// a live cg-server so captures exercise the real fetch/JOIN path;
    /// the bare `LIST` form seeds representative rows instead.
    pub(crate) fn capture_multiplayer(&mut self, spec: &str) {
        // Prefer the real retail script records when the MNU archive entry
        // is available. The generated transport mirrors below remain only
        // as an asset-missing capture fallback; interactive navigation uses
        // MNOV/MIPX/PHON/MSER directly.
        let retail_record = match spec {
            "ORACLE" | "IPIX" => Some("MIPX"),
            "NOVAWORLD" => Some("MNOV"),
            "MODEM" => Some("PHON"),
            "SERIAL" => Some("MSER"),
            _ => None,
        };
        if let Some(record) = retail_record {
            if self
                .mnu
                .as_ref()
                .and_then(|mnu| mnu.record(record))
                .is_some()
            {
                self.enter_script_record(record);
                return;
            }
        }
        self.enter_multiplayer();
        let Some(join) = self.mp.as_mut() else {
            return;
        };
        match spec {
            "CHOOSE" => {}
            // Fallback mirrors used only when the retail MNU record is
            // unavailable in the capture environment.
            "ORACLE" | "IPIX" => join.lane = MpLane::Ipix,
            "NOVAWORLD" => join.lane = MpLane::NovaWorld,
            "MODEM" => join.lane = MpLane::Modem,
            "SERIAL" => join.lane = MpLane::Serial,
            "SERVER" => {
                join.lane = MpLane::Rust;
                join.stage = MpStage::Server;
                self.mp_selected = Self::MP_SERVER_CONNECT_ROW;
            }
            _ => {
                if spec == "LIST" || spec.starts_with("LIST@") {
                    join.lane = MpLane::Rust;
                    join.stage = MpStage::List;
                    if let Some(addr) = spec.strip_prefix("LIST@") {
                        join.server = addr.to_string();
                        match crate::net_client::list_lobbies(addr) {
                            Ok(lobbies) => join.lobbies = lobbies,
                            Err(error) => join.status = error,
                        }
                    } else {
                        join.lobbies = vec![
                            crate::net_client::LobbySummary {
                                id: 1,
                                name: "Co-op: Gallant Venture".to_string(),
                                mode: "coop".to_string(),
                                state: "waiting".to_string(),
                                players: 1,
                                max_players: 4,
                                has_password: false,
                                mission_ref: "retail:C1M2".to_string(),
                            },
                            crate::net_client::LobbySummary {
                                id: 2,
                                name: "Head-2-Head: Comanche Melee".to_string(),
                                mode: "melee".to_string(),
                                state: "waiting".to_string(),
                                players: 1,
                                max_players: 2,
                                has_password: true,
                                mission_ref: "retail:C1M1".to_string(),
                            },
                            crate::net_client::LobbySummary {
                                id: 3,
                                name: "Late Night Sortie".to_string(),
                                mode: "coop".to_string(),
                                state: "running".to_string(),
                                players: 4,
                                max_players: 4,
                                has_password: false,
                                mission_ref: "retail:C1M6".to_string(),
                            },
                        ];
                    }
                } else if let Some(target) = spec.strip_prefix("LOBBY@") {
                    let mut parts = target.splitn(3, '/');
                    let addr = parts.next().unwrap_or_default().to_string();
                    let lobby_id = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let name = parts.next().unwrap_or("player").to_string();
                    join.lane = MpLane::Rust;
                    join.server = addr;
                    join.name = name;
                    join.lobby_id = lobby_id;
                    join.stage = MpStage::List;
                    Self::connect_mp_lobby(&mut self.assets, join);
                }
            }
        }
    }

    /// One input frame on the join/lobby screen. `join` is taken so the
    /// JOIN/poll network calls can borrow `self.assets` disjointly; it is
    /// restored unless the frame ended the screen or launched the mission.
    pub(crate) fn update_multiplayer(&mut self, input: &InputState) {
        let Some(mut join) = self.mp.take() else {
            self.back();
            return;
        };
        match join.lane {
            MpLane::Choose => {
                // The retail `>MULT<` "Multi-Player War Games" rows plus
                // the cg-server entry - the port's one implemented
                // transport. `Define Chat Macros` stays reachable through
                // the script record itself.
                const ROWS: usize = 6;
                if input::action_edge(input, &self.keybinds, MENU_UP) {
                    self.mp_selected = (self.mp_selected + ROWS - 1) % ROWS;
                }
                if input::action_edge(input, &self.keybinds, MENU_DOWN) {
                    self.mp_selected = (self.mp_selected + 1) % ROWS;
                }
                if input::action_edge(input, &self.keybinds, MENU_BACK) {
                    self.back();
                    return;
                }
                if input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
                    let mut next_selected = 0;
                    match self.mp_selected {
                        0 => {
                            join.lane = MpLane::Rust;
                            join.stage = MpStage::Server;
                            next_selected = Self::MP_SERVER_CONNECT_ROW;
                        }
                        1 => join.lane = MpLane::NovaWorld,
                        2 => join.lane = MpLane::Ipix,
                        3 => join.lane = MpLane::Modem,
                        4 => join.lane = MpLane::Serial,
                        _ => {
                            self.back();
                            return;
                        }
                    }
                    self.mp_selected = next_selected;
                }
            }
            lane @ (MpLane::NovaWorld | MpLane::Ipix | MpLane::Modem | MpLane::Serial) => {
                self.update_mp_transport(&mut join, input, lane);
            }
            MpLane::Rust => {
                self.poll_mp_network_jobs(&mut join);
                if join.editing.is_some() {
                    let editing_server = join.client.is_none() && join.stage == MpStage::Server;
                    let target = if editing_server {
                        &mut join.server
                    } else {
                        &mut join.name
                    };
                    let mut committed = false;
                    for key in input.events.iter().copied() {
                        match key {
                            Key::Escape => join.editing = None,
                            Key::Enter | Key::NumpadEnter => {
                                join.editing = None;
                                committed = true;
                            }
                            Key::Backspace => {
                                target.pop();
                            }
                            _ => {
                                if let Some(byte) = mp_key_ascii(key) {
                                    if target.len() < 63 {
                                        target.push(byte as char);
                                    }
                                }
                            }
                        }
                    }
                    // Committing the server field locks it in and fires the
                    // automatic lobby fetch - the player never asks for it.
                    if committed && editing_server && !join.server.trim().is_empty() {
                        fetch_mp_lobbies(&mut join);
                    } else if committed && !editing_server {
                        let name = if join.name.trim().is_empty() {
                            "player".to_string()
                        } else {
                            join.name.trim().to_string()
                        };
                        join.name = name.clone();
                        if let Some(client) = join.client.as_mut() {
                            if let Err(error) = client.set_player_name(&name) {
                                join.status = error;
                            }
                        }
                    }
                    self.mp = Some(join);
                    return;
                }
                if join.client.is_some() {
                    self.update_mp_lobby(&mut join, input);
                } else {
                    self.update_mp_form(&mut join, input);
                }
            }
        }
        if matches!(self.mode, AppMode::Menu) {
            // Loadout selection temporarily swaps the frontend into the
            // preflight screens while the joined client must remain alive;
            // START consumes `join` before this point, so retaining the state
            // here is safe for every menu transition.
            self.mp = Some(join);
        }
    }

    /// SERVER stage: editable server row + CONNECT + BACK. CONNECT (or
    /// committing the server field with ENTER) auto-fetches the lobby
    /// list and advances to List.
    pub(crate) fn update_mp_server(&mut self, join: &mut MpJoin, input: &InputState) {
        const ROWS: usize = 3;
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.mp_selected = (self.mp_selected + ROWS - 1) % ROWS;
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.mp_selected = (self.mp_selected + 1) % ROWS;
        }
        if input::action_edge(input, &self.keybinds, MENU_BACK) {
            self.mp_server_exit(join);
            return;
        }
        if !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        match self.mp_selected {
            0 => join.editing = Some(0),
            1 => fetch_mp_lobbies(join),
            _ => self.mp_server_exit(join),
        }
    }

    /// Outermost BACK of the server wizard: back to the launching script
    /// record for the `>MULT<` server row, or to the war-games hub when
    /// the wizard was entered through it.
    pub(crate) fn mp_server_exit(&mut self, join: &mut MpJoin) {
        join.list_job = None;
        join.join_job = None;
        if join.exit_to_script {
            self.back();
        } else {
            join.lane = MpLane::Choose;
            self.mp_selected = mp_choose_index(MpLane::Rust);
        }
    }

    /// Normalize the player-facing callsign used by every join path.
    fn mp_join_name(join: &mut MpJoin) -> String {
        let name = if join.name.trim().is_empty() {
            "player".to_string()
        } else {
            join.name.trim().to_string()
        };
        join.name = name.clone();
        name
    }

    /// Seat a successfully connected client in the menu state. The mission
    /// bundle has already crossed the network inside `NetClient`; only the
    /// local verified-byte install remains here so a fast START cannot
    /// outrun the VFS layer.
    fn finish_mp_lobby_connect(
        assets: &mut Vfs,
        join: &mut MpJoin,
        client: crate::net_client::NetClient,
    ) -> bool {
        match crate::mission_session::install_mission_bundle(assets, &client) {
            Ok(_) => {
                let _ = config_store::persist_mp_server(&join.server);
                join.status = format!(
                    "JOINED {}  SLOT {}",
                    client.accept.lobby_name, client.accept.slot
                );
                join.roster = client.accept.roster.clone();
                join.ready = false;
                join.death_policy = client.accept.death_policy.clone();
                join.installed_mission_version = client.mission_sync_version();
                join.client = Some(client);
                true
            }
            Err(error) => {
                join.status = error;
                false
            }
        }
    }

    /// Open the selected waiting lobby synchronously for debug captures.
    /// Interactive menu selection uses `start_mp_lobby_connect` instead so
    /// a slow server or mission transfer cannot freeze input/rendering.
    fn connect_mp_lobby(assets: &mut Vfs, join: &mut MpJoin) -> bool {
        let name = Self::mp_join_name(join);
        match crate::net_client::NetClient::connect_with_impairment(
            &join.server,
            join.lobby_id,
            &name,
            "",
            cli_net_impairment(),
        ) {
            Ok(client) => Self::finish_mp_lobby_connect(assets, join, client),
            Err(error) => {
                join.status = if error.contains("already running") {
                    "THAT LOBBY IS IN MISSION - PICK A WAITING ONE".to_string()
                } else {
                    error
                };
                false
            }
        }
    }

    /// Start an interactive lobby join on a worker. The worker performs the
    /// JOIN round trip and initial mission-bundle transfer; completion is
    /// harvested by `poll_mp_network_jobs` without consuming menu quanta.
    fn start_mp_lobby_connect(join: &mut MpJoin) {
        if join.join_job.is_some() {
            join.status = "JOIN ALREADY IN PROGRESS".to_string();
            return;
        }
        join.list_job = None;
        let name = Self::mp_join_name(join);
        let server = join.server.clone();
        let lobby_id = join.lobby_id;
        let impairment = cli_net_impairment();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::net_client::NetClient::connect_with_impairment(
                &server,
                lobby_id,
                &name,
                "",
                impairment,
            );
            let _ = tx.send((server, lobby_id, result));
        });
        join.join_job = Some(rx);
        join.status = "JOINING LOBBY - DOWNLOADING MISSION...".to_string();
    }

    /// Harvest completed nonblocking browse/join workers. Late results are
    /// keyed by the exact server/lobby and ignored after the player backs
    /// out, edits the server, or enters another session.
    pub(crate) fn poll_mp_network_jobs(&mut self, join: &mut MpJoin) {
        let list_result = join
            .list_job
            .as_ref()
            .map(|job| job.rx.try_recv());
        match list_result {
            Some(Ok((server, result))) => {
                join.list_job = None;
                if server == join.server
                    && join.lane == MpLane::Rust
                    && join.client.is_none()
                    && join.join_job.is_none()
                {
                    match result {
                        Ok(lobbies) => {
                            // A reachable host becomes the `[net] server` default.
                            let _ = config_store::persist_mp_server(&join.server);
                            join.status = if lobbies.is_empty() {
                                "NO LOBBIES ON SERVER".to_string()
                            } else {
                                format!(
                                    "{} LOBBY{}",
                                    lobbies.len(),
                                    if lobbies.len() == 1 { "" } else { "IES" }
                                )
                            };
                            join.lobbies = lobbies;
                            join.list_top = 0;
                            join.stage = MpStage::List;
                            join.lobby_id = 0;
                            self.mp_selected = 0;
                        }
                        Err(error) => {
                            join.status = format!("{} - fix server and press ENTER", error);
                            join.lobbies.clear();
                            join.stage = MpStage::Server;
                        }
                    }
                }
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                join.list_job = None;
                join.status = "LOBBY LIST REFRESH STOPPED".to_string();
            }
            _ => {}
        }

        let join_result = join
            .join_job
            .as_ref()
            .map(|rx| rx.try_recv());
        match join_result {
            Some(Ok((server, lobby_id, result))) => {
                join.join_job = None;
                if server == join.server
                    && lobby_id == join.lobby_id
                    && join.lane == MpLane::Rust
                    && join.stage == MpStage::List
                    && join.client.is_none()
                {
                    match result {
                        Ok(client) => {
                            if Self::finish_mp_lobby_connect(&mut self.assets, join, client) {
                                self.mp_selected = 0;
                            }
                        }
                        Err(error) => {
                            join.status = if error.contains("already running") {
                                "THAT LOBBY IS IN MISSION - PICK A WAITING ONE".to_string()
                            } else {
                                error
                            };
                        }
                    }
                }
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                join.join_job = None;
                join.status = "JOIN WORKER STOPPED".to_string();
            }
            _ => {}
        }
    }

    /// Asset-missing capture fallback for a transport submenu. Interactive
    /// retail navigation uses the real MNU records; this mirror keeps debug
    /// captures meaningful when those records are unavailable.
    pub(crate) fn update_mp_transport(&mut self, join: &mut MpJoin, input: &InputState, lane: MpLane) {
        let rows = mp_transport_rows(lane);
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.mp_selected = (self.mp_selected + rows.len() - 1) % rows.len();
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.mp_selected = (self.mp_selected + 1) % rows.len();
        }
        let back = input::action_edge(input, &self.keybinds, MENU_BACK);
        if !back && !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        if back || self.mp_selected == rows.len() - 1 {
            if join.exit_to_script {
                // Launched from the `>MULT<` record: return to it (it is
                // still the top of the script stack).
                self.back();
            } else {
                join.lane = MpLane::Choose;
                self.mp_selected = mp_choose_index(lane);
            }
            return;
        }
        join.status = format!("{} LINK NOT IMPLEMENTED", mp_transport_title(lane));
    }

    /// LIST stage: lobby rows (scroll window) + REFRESH + BACK. ENTER on a
    /// lobby stores its server-assigned id and joins with the selected pilot
    /// name - the id itself is never shown or editable.
    pub(crate) fn update_mp_list(&mut self, join: &mut MpJoin, input: &InputState) {
        const WINDOW: usize = GameApp::MP_LIST_WINDOW;
        let rows = join.lobbies.len() + 2; // + REFRESH + BACK
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.mp_selected = (self.mp_selected + rows - 1) % rows;
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.mp_selected = (self.mp_selected + 1) % rows;
        }
        // Keep the selection inside the scroll window.
        if self.mp_selected < join.list_top {
            join.list_top = self.mp_selected;
        } else if self.mp_selected >= join.list_top + WINDOW {
            join.list_top = self.mp_selected + 1 - WINDOW;
        }
        if input::action_edge(input, &self.keybinds, MENU_BACK) {
            join.list_job = None;
            join.join_job = None;
            join.stage = MpStage::Server;
            self.mp_selected = Self::MP_SERVER_CONNECT_ROW;
            return;
        }
        if !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        if self.mp_selected < join.lobbies.len() {
            let lobby = &join.lobbies[self.mp_selected];
            if lobby.state == "running" {
                join.status = format!("'{}' IS IN MISSION - PICK A WAITING LOBBY", lobby.name);
                return;
            }
            join.lobby_id = lobby.id;
            join.status.clear();
            Self::start_mp_lobby_connect(join);
        } else if self.mp_selected == join.lobbies.len() {
            if join.join_job.is_some() {
                join.status = "JOIN ALREADY IN PROGRESS".to_string();
            } else {
                fetch_mp_lobbies(join);
                self.mp_selected = 0;
            }
        } else {
            join.list_job = None;
            join.join_job = None;
            join.stage = MpStage::Server;
            self.mp_selected = Self::MP_SERVER_CONNECT_ROW;
        }
    }

    pub(crate) fn update_mp_form(&mut self, join: &mut MpJoin, input: &InputState) {
        match join.stage {
            MpStage::Server => self.update_mp_server(join, input),
            MpStage::List => self.update_mp_list(join, input),
        }
    }

    /// Enter the ordinary preflight sequence as a lobby loadout editor.
    /// The mission bytes are the synchronized lobby bundle rather than the
    /// single-player menu selection; completion returns to the lobby.
    pub(crate) fn enter_mp_loadout_editor(&mut self, join: &mut MpJoin) {
        let Some((slot, mission_ref, synced)) = join.client.as_ref().map(|client| {
            (
                client.slot(),
                client.accept.mission_ref.clone(),
                client.mission_assets_synced(),
            )
        }) else {
            join.status = "Join a lobby before selecting a loadout".to_string();
            return;
        };
        if !synced {
            join.status = "Loadout blocked - mission bundle is not synchronized".to_string();
            return;
        }
        let install_result = join.client.as_ref().map(|client| {
            crate::mission_session::install_mission_bundle(&mut self.assets, client)
        });
        let bundle_names = match install_result {
            Some(Ok(names)) => names,
            Some(Err(error)) => {
                join.status = format!("MISSION install failed: {error}");
                return;
            }
            None => {
                join.status = "Lobby connection lost".to_string();
                return;
            }
        };
        let Some(stem) = crate::mission_session::lobby_mission_stem(&mission_ref, &bundle_names)
        else {
            join.status = format!("cannot resolve mission stem for {mission_ref}");
            return;
        };
        let own_loadout = join
            .roster
            .iter()
            .find(|entry| entry.slot == slot)
            .and_then(|entry| entry.loadout);
        let allow_aircraft = join
            .client
            .as_ref()
            .map(|client| client.accept.allow_aircraft_selection)
            .unwrap_or(false);
        let own_aircraft = join
            .roster
            .iter()
            .find(|entry| entry.slot == slot)
            .and_then(|entry| entry.aircraft.clone());
        self.enter_preflight_for_token(&stem, None);
        if let (Some(preflight), Some(stores)) = (self.preflight.as_mut(), own_loadout) {
            preflight.loadout.apply_stores(stores);
        }
        if self.preflight.is_none() {
            self.preflight_flow = None;
            self.preflight_mp_loadout = false;
            self.screen = MenuScreen::Multiplayer;
            join.status = format!("mission preflight data unavailable for {stem}");
            return;
        }
        self.preflight_mp_loadout = true;
        if let Some(flow) = self.preflight_flow.as_mut() {
            flow.loading_interstitial = false;
        }
        // Aircraft selection is a lobby permission. When allowed, the
        // preflight walk keeps its aircraft page - the rows come from the
        // baked roster every peer and the server compile identically, so
        // every peer picks from exactly the ids the server resolves. The
        // working selection initializes from the server-mirrored roster
        // entry rather than the local single-player selection.
        if allow_aircraft {
            self.helicopters = crate::helicopters::embedded_multiplayer_registry();
            if let Some(flow) = self.preflight_flow.as_mut() {
                flow.aircraft_rows = self
                    .helicopters
                    .iter()
                    .map(|row| row.display_name.clone())
                    .collect();
                let selection = own_aircraft
                    .unwrap_or_else(|| crate::helicopters::COMANCHE_ID.to_string());
                self.helicopter_selection = selection.clone();
                flow.aircraft_index = self
                    .helicopters
                    .iter()
                    .position(|row| row.id.eq_ignore_ascii_case(&selection))
                    .unwrap_or(0);
                flow.aircraft_enabled = true;
                flow.aircraft_preview = None;
                flow.loadout_band = None;
            }
        } else if let Some(flow) = self.preflight_flow.as_mut() {
            flow.aircraft_enabled = false;
        }
        join.status = "Select loadout - completion returns to the lobby".to_string();
    }

    /// Leave the multiplayer loadout editor. `publish` is the normal
    /// completion path; the ESC path keeps the server roster unchanged.
    pub(crate) fn exit_mp_loadout_preflight(&mut self, publish: bool) {
        let stores = self.preflight_stores();
        if let Some(join) = self.mp.as_mut() {
            if publish {
                match (stores, join.client.as_mut()) {
                    (Some(stores), Some(client)) => match client.send_loadout(stores) {
                        Ok(()) => {
                            join.status = "Loadout published - ready flags reset".to_string();
                            join.ready = false;
                        }
                        Err(error) => join.status = error,
                    },
                    (None, _) => join.status = "Loadout data unavailable".to_string(),
                    (_, None) => join.status = "Lobby connection lost".to_string(),
                }
                // Aircraft selection publishes independently of stores.
                // The server normalizes the Comanche to an absent roster
                // field, so the comparison does the same before deciding
                // whether anything actually changed - a no-change walk
                // through the editor must not reset every ready flag.
                let selection = self.helicopter_selection.trim().to_ascii_lowercase();
                let normalized = if selection == crate::helicopters::COMANCHE_ID {
                    None
                } else {
                    Some(selection.clone())
                };
                let mirrored = join
                    .client
                    .as_ref()
                    .and_then(|client| {
                        join.roster
                            .iter()
                            .find(|entry| entry.slot == client.slot())
                            .and_then(|entry| entry.aircraft.clone())
                    })
                    .map(|id| id.to_ascii_lowercase());
                if join
                    .client
                    .as_ref()
                    .map(|client| client.accept.allow_aircraft_selection)
                    .unwrap_or(false)
                    && normalized != mirrored
                {
                    if let Some(client) = join.client.as_mut() {
                        match client.send_aircraft(&selection) {
                            Ok(()) => {
                                join.status = "Aircraft published - ready flags reset".to_string();
                                join.ready = false;
                            }
                            Err(error) => join.status = error,
                        }
                    }
                }
            }
        }
        self.preflight = None;
        self.preflight_flow = None;
        self.pending_launch = None;
        self.preflight_mp_loadout = false;
        self.preflight_pending_events.clear();
        self.preflight_pending_mouse = cg_shell::MouseState::default();
        self.screen = MenuScreen::Multiplayer;
        self.mp_selected = 1;
    }

    pub(crate) fn update_mp_lobby(&mut self, join: &mut MpJoin, input: &InputState) {
        let mut client = join.client.take().unwrap();
        match client.poll_start(std::time::Duration::ZERO) {
            Ok(Some(start)) => {
                // Preserve the join context (server/name/lane) before the
                // client is consumed by the multiplayer session: a debrief
                // exit lands back on this lobby screen so the same server
                // can be rejoined for a rematch - the oracle's command
                // 0x0e returns to the multiplayer session flow.
                self.mp_return = Some(MpJoin {
                    server: join.server.clone(),
                    name: join.name.clone(),
                    editing: None,
                    client: None,
                    ready: false,
                    roster: join.roster.clone(),
                    status: String::new(),
                    lobbies: Vec::new(),
                    list_top: 0,
                    lobby_id: join.lobby_id,
                    stage: MpStage::List,
                    lane: join.lane,
                    exit_to_script: join.exit_to_script,
                    tuning: join.tuning,
                    death_policy: join.death_policy.clone(),
                    installed_mission_version: join.installed_mission_version,
                    list_job: None,
                    join_job: None,
                });
                if let Err(error) = self.mp_launch(client, start) {
                    join.status = error;
                }
                return;
            }
            Ok(None) => {}
            Err(error) => {
                join.status = error;
                return;
            }
        }
        let local_slot = client.slot();
        for event in client.events.drain(..) {
            if let crate::net_client::NetEvent::LobbyState(snapshot) = event {
                join.roster = crate::net_client::parse_roster(&snapshot["roster"]);
                // The roster is server truth for the local ready flag: the
                // post-mission reset clears every slot's flag, and a READY
                // sent before that transition is wiped by the same reset -
                // mirror the own-slot entry so the toggle can never sit
                // stale ON against the server's record.
                if let Some(entry) = join.roster.iter().find(|e| e.slot == local_slot) {
                    join.ready = entry.ready;
                    join.name = entry.name.clone();
                }
                // Live admin tuning edits arrive on every snapshot; a
                // malformed payload keeps the last good display rather
                // than blanking the lobby screen.
                if let Ok(t) =
                    crate::net_client::parse_gameplay_tuning(&snapshot["gameplay_tuning"])
                {
                    join.tuning = t;
                }
                if let Some(death_policy) = snapshot["death_policy"].as_str() {
                    join.death_policy = death_policy.to_string();
                }
            }
        }
        // Install only a bundle whose transfer hash verification completed
        // (the version increments solely on that path). Failed downloads
        // therefore stay visible without replacing or supplementing the
        // previously mounted assets with stale files.
        if client.mission_sync_version() != join.installed_mission_version {
            match crate::mission_session::install_mission_bundle(&mut self.assets, &client) {
                Ok(_) => {
                    join.installed_mission_version = client.mission_sync_version();
                    join.status = format!("MISSION synchronized: {}", client.accept.mission_ref);
                }
                Err(error) => join.status = format!("MISSION install failed: {error}"),
            }
        }
        join.client = Some(client);
        if input::action_edge(input, &self.keybinds, MENU_UP) {
            self.mp_selected = (self.mp_selected + Self::MP_LOBBY_ROWS - 1) % Self::MP_LOBBY_ROWS;
        }
        if input::action_edge(input, &self.keybinds, MENU_DOWN) {
            self.mp_selected = (self.mp_selected + 1) % Self::MP_LOBBY_ROWS;
        }
        if input::action_edge(input, &self.keybinds, MENU_BACK) {
            mp_leave_to_list(join);
            return;
        }
        if !input::action_edge(input, &self.keybinds, MENU_ACCEPT) {
            return;
        }
        match self.mp_selected {
            0 => {
                if let Some(client) = join.client.as_mut() {
                    let ready = !join.ready;
                    if ready && !client.mission_assets_synced() {
                        join.status =
                            "Ready blocked - mission bundle is not synchronized".to_string();
                    } else {
                        match client.set_ready(ready) {
                            Ok(()) => {
                                join.ready = ready;
                                join.status = format!(
                                    "READY {} REQUEST SENT",
                                    if ready { "ON" } else { "OFF" }
                                );
                            }
                            Err(error) => join.status = error,
                        }
                    }
                }
            }
            1 => self.enter_mp_loadout_editor(join),
            2 => {
                if let Some(reason) = Self::mp_start_block_reason(&join) {
                    join.status = format!("Start blocked - {reason}");
                } else if let Some(client) = join.client.as_mut() {
                    match client.request_start() {
                        Ok(()) => join.status = "START REQUEST SENT".to_string(),
                        Err(error) => join.status = error,
                    }
                }
            }
            3 => join.editing = Some(3),
            _ => mp_leave_to_list(join),
        }
    }

    /// START received - consume the joined client into a multiplayer session
    /// and swap the frontend into mission mode.
    pub(crate) fn mp_launch(
        &mut self,
        client: crate::net_client::NetClient,
        start: crate::net_client::StartInfo,
    ) -> Result<(), String> {
        let bundle_names =
            crate::mission_session::install_mission_bundle(&mut self.assets, &client)?;
        let stem =
            crate::mission_session::lobby_mission_stem(&client.accept.mission_ref, &bundle_names)
                .ok_or_else(|| {
                format!(
                    "cannot resolve mission stem for {}",
                    client.accept.mission_ref
                )
            })?;
        let net = crate::net_client::NetSession::new(client, &start);
        let (width, height) = mission_resolution(None);
        // START-locked per-lane aircraft in sim-lane order. The lobby
        // permission gates application: a lobby without aircraft selection
        // never carries roster aircraft, but default-deny keeps a forged
        // or migrated roster from applying airframes the lobby forbade.
        let lane_aircraft: Vec<Option<String>> = if start.allow_aircraft_selection {
            net.slot_lanes
                .iter()
                .map(|slot| {
                    start
                        .roster
                        .iter()
                        .find(|entry| entry.slot == *slot)
                        .and_then(|entry| entry.aircraft.clone())
                })
                .collect()
        } else {
            vec![None; net.slot_lanes.len()]
        };
        let (mut session, palette) = crate::mission_setup::build_mission_session_multiplayer_with_aircraft(
            &mut self.assets,
            &stem,
            width,
            height,
            None,
            net.player_count() as u32,
            net.local_lane,
            &net.modifiers,
            &lane_aircraft,
        );
        // START roster loadouts are lane-local sim state. Apply them after
        // lane initialization but before the first multiplayer quantum; the
        // construction path also writes them into each lane's respawn snapshot.
        for (lane, slot) in net.slot_lanes.iter().copied().enumerate() {
            if let Some(stores) = start
                .roster
                .iter()
                .find(|entry| entry.slot == slot)
                .and_then(|entry| entry.loadout)
            {
                session
                    .sim
                    .set_player_slot_loadout(lane, stores, net.modifiers.ammo_multiplier);
            }
        }
        // The lobby's START-locked visual permission gates the local
        // `[enhancements]` render-distance presets: `build_mission_session_inner`
        // applies the host config unconditionally, so a lobby that does not
        // permit the preset must zero both channels here. Presentation only -
        // the levels never enter network input or authoritative state.
        if !net.allow_enhanced_render_distance {
            session.terrain_distance_level = 0;
            session.object_distance_level = 0;
        }
        session.renderer_mode = configured_renderer();
        session.apply_preference_block(&self.save_files.prefs);
        install_mission_audio(&mut session, &mut self.assets);
        self.stop_menu_music();
        self.mode = AppMode::Mission {
            session,
            palette,
            net: Some(net),
        };
        self.applied_gamma = u8::MAX;
        Ok(())
    }

    /// Why the joined lobby's client-initiated START is blocked. Besides
    /// the server's unanimous-ready threshold, every seated player must
    /// have acknowledged the current mission hash and this client must hold
    /// those exact verified bytes; the web admin can force-start only after
    /// that same synchronization gate clears.
    pub(crate) fn mp_start_block_reason(join: &MpJoin) -> Option<&'static str> {
        let client = join.client.as_ref()?;
        if client.mission_download_active() {
            return Some("downloading the updated mission bundle");
        }
        if client.mission_sync_error().is_some() {
            return Some("mission bundle synchronization failed");
        }
        if !client.mission_assets_synced() {
            return Some("local mission bundle is not synchronized");
        }
        if join.roster.iter().any(|entry| !entry.mission_synced) {
            return Some("waiting for all players to synchronize the mission");
        }
        let min = usize::from(client.accept.min_players.max(1));
        if join.roster.len() < min || !join.roster.iter().all(|entry| entry.ready) {
            return Some("waiting for all players to ready");
        }
        None
    }

    pub(crate) fn mp_start_blocked(join: &MpJoin) -> bool {
        Self::mp_start_block_reason(join).is_some()
    }

    /// Generated record body for the multiplayer screen in the retail
    /// `>MULT<`-family idiom: a centered `|1|o` orange title, a `|<|-`
    /// separator that also parks justification on left, two-space-indented
    /// `|g` items, and `|0` footer lines. Each row returns its label plus
    /// the update-side row index it answers to, so the oracle item
    /// highlight tracks `mp_selected` exactly.
    pub(crate) fn mp_record_lines(&self, join: &MpJoin) -> Vec<(String, Option<usize>)> {
        let mut lines: Vec<(String, Option<usize>)> = Vec::new();
        match join.lane {
            MpLane::Choose => {
                // Retail `>MULT<` rows plus the cg-server entry; the
                // retail `Define Chat Macros` row stays on the script
                // record that fronts this screen.
                lines.push(("|.|1|oMulti-Player War Games".to_string(), None));
                lines.push(("|<|-".to_string(), None));
                for (index, name) in [
                    "Comanche Gold Server",
                    "NovaWorld",
                    "IPX Network",
                    "Modem",
                    "Serial",
                ]
                .iter()
                .enumerate()
                {
                    lines.push((format!("  |g{name}"), Some(index)));
                }
                lines.push(("|-".to_string(), None));
                lines.push(("  |wBack".to_string(), Some(5)));
            }
            lane @ (MpLane::NovaWorld | MpLane::Ipix | MpLane::Modem | MpLane::Serial) => {
                // Asset-missing capture fallback mirroring the transport
                // submenu rows; real interactive navigation uses the MNU
                // records themselves.
                lines.push((format!("|.|1|o{}", mp_transport_title(lane)), None));
                lines.push(("|<|-".to_string(), None));
                let rows = mp_transport_rows(lane);
                for (index, name) in rows.iter().enumerate() {
                    let color = if index == rows.len() - 1 { "|w" } else { "|g" };
                    lines.push((format!("  {color}{name}"), Some(index)));
                }
            }
            MpLane::Rust if join.client.is_none() => match join.stage {
                MpStage::Server => {
                    lines.push(("|.|1|oComanche Gold Server".to_string(), None));
                    lines.push(("|<|-".to_string(), None));
                    let cursor = if join.editing == Some(0) { "_" } else { "" };
                    lines.push((
                        format!("  |gServer|b {}{}", mp_text(&join.server), cursor),
                        Some(0),
                    ));
                    lines.push(("|-".to_string(), None));
                    lines.push(("  |gConnect".to_string(), Some(1)));
                    lines.push(("  |wBack".to_string(), Some(2)));
                    lines.push((
                        "|.|0|r'ENTER' edits the highlighted field".to_string(),
                        None,
                    ));
                }
                MpStage::List => {
                    lines.push((format!("|.|1|oLobbies on {}", mp_text(&join.server)), None));
                    lines.push(("|<|-".to_string(), None));
                    if join.lobbies.is_empty() {
                        lines.push(("  |d(no lobbies on this server)".to_string(), None));
                    }
                    for (row, lobby) in join
                        .lobbies
                        .iter()
                        .enumerate()
                        .skip(join.list_top)
                        .take(Self::MP_LIST_WINDOW)
                    {
                        let running = lobby.state == "running";
                        let color = if running { "|d" } else { "|g" };
                        let pw = if lobby.has_password { " [pw]" } else { "" };
                        lines.push((
                            format!(
                                "  {}{}|b {} {}/{} {}{}",
                                color,
                                mp_text(&lobby.name),
                                mp_text(&lobby.mode),
                                lobby.players,
                                lobby.max_players,
                                if running { "in mission" } else { "waiting" },
                                pw
                            ),
                            Some(row),
                        ));
                    }
                    lines.push(("|-".to_string(), None));
                    lines.push(("  |gRefresh".to_string(), Some(join.lobbies.len())));
                    lines.push(("  |wBack".to_string(), Some(join.lobbies.len() + 1)));
                }
            },
            MpLane::Rust => {
                // Joined-lobby view: the roster mirrors the server's
                // LOBBY_STATE snapshot; only the action rows are items.
                let title = join
                    .client
                    .as_ref()
                    .map(|client| client.accept.lobby_name.clone())
                    .unwrap_or_else(|| "Lobby".to_string());
                lines.push((format!("|.|1|o{}", mp_text(&title)), None));
                lines.push(("|<|-".to_string(), None));
                if let Some(client) = join.client.as_ref() {
                    lines.push((
                        format!("  |bMission|w {}", mp_text(&client.accept.mission_ref)),
                        None,
                    ));
                    lines.push((
                        format!("  |bRespawn rule|w {}", Self::death_policy_label(&join.death_policy)),
                        None,
                    ));
                    if client.mission_download_active() {
                        lines.push(("  |yDownloading updated mission bundle…".to_string(), None));
                    } else if let Some(error) = client.mission_sync_error() {
                        lines.push((format!("  |yMission sync failed: {}", mp_text(error)), None));
                    } else if !client.mission_assets_synced() {
                        lines.push(("  |yMission bundle is not synchronized".to_string(), None));
                    }
                }
                for entry in &join.roster {
                    let flag = if !entry.mission_synced {
                        "|ySYNC"
                    } else if entry.ready {
                        "|gREADY"
                    } else {
                        "|d----"
                    };
                    lines.push((
                        format!(
                            "  |w{}|b  slot {}  {}  |w{}  |d{}",
                            mp_text(&entry.name),
                            entry.slot,
                            flag,
                            aircraft_summary(entry.aircraft.as_deref()),
                            loadout_summary(entry.loadout)
                        ),
                        None,
                    ));
                }
                // Effective gameplay tuning (admin-set, START-locked):
                // shown to every client; only stock lobbies print nothing.
                if let Some(tuning) = join.tuning {
                    use cg_core::sim::{weapon_toggle, GroupTuning, TuningSide};
                    let mut any = false;
                    for side in TuningSide::ALL {
                        let g: &GroupTuning = tuning.group(side);
                        if g.is_stock() {
                            continue;
                        }
                        any = true;
                        let mut weapons = String::new();
                        for (bit, name) in weapon_toggle::NAMES {
                            if g.disabled_weapons & bit != 0 {
                                if !weapons.is_empty() {
                                    weapons.push(',');
                                }
                                weapons.push_str(name);
                            }
                        }
                        lines.push((
                            format!(
                                "  |y{}: hp{}% rng{}% ammo{}%{}",
                                side.label(),
                                g.health_percent,
                                g.range_percent,
                                g.ammo_percent,
                                if weapons.is_empty() {
                                    String::new()
                                } else {
                                    format!("  off:[{weapons}]")
                                }
                            ),
                            None,
                        ));
                    }
                    if !any {
                        lines.push(("  |dTuning: stock".to_string(), None));
                    }
                }
                lines.push(("|-".to_string(), None));
                lines.push((
                    format!("  |gReady: {}", if join.ready { "On" } else { "Off" }),
                    Some(0),
                ));
                let own_loadout = join
                    .client
                    .as_ref()
                    .and_then(|client| {
                        join.roster
                            .iter()
                            .find(|entry| entry.slot == client.slot())
                    })
                    .and_then(|entry| entry.loadout);
                lines.push((
                    format!("  |gSelect Loadout: |w{}", loadout_summary(own_loadout)),
                    Some(1),
                ));
                if Self::mp_start_blocked(join) {
                    lines.push(("  |dStart Mission".to_string(), Some(2)));
                    lines.push(("  |d(waiting for all players to ready)".to_string(), None));
                } else {
                    lines.push(("  |gStart Mission".to_string(), Some(2)));
                }
                let cursor = if join.editing == Some(3) { "_" } else { "" };
                lines.push((
                    format!("  |gPlayer Name: |w{}{}", mp_text(&join.name), cursor),
                    Some(3),
                ));
                lines.push(("  |wLeave Lobby".to_string(), Some(4)));
            }
        }
        if !join.status.is_empty() {
            lines.push((format!("|.|0|r{}", mp_text(&join.status)), None));
        }
        lines
    }

    /// Expand generated `(label, item_index)` record rows into line views,
    /// threading persistent FONTMGR font/color/justification state exactly
    /// like `script_view` does for retail records - the native renderer
    /// consumes both interchangeably. Shared by the multiplayer and Options
    /// host screens.
    pub(crate) fn expand_generated_lines(&self, rows: &[(String, Option<usize>)]) -> Vec<ScriptLineView> {
        let context = fontmgr::EscapeContext::new(&self.menu_vars);
        let mut lines = Vec::new();
        let mut font_digit = 0u8;
        let mut text_color = fontmgr::TextColor::White;
        let mut justification = fontmgr::justification::LEFT;
        for (label, item_index) in rows {
            let initial_font_digit = font_digit;
            let (line_justification, next_justification) =
                fontmgr::scan_justification(label, justification);
            let (expanded, next_font_digit, next_color) =
                fontmgr::expand_line_with_state(label, &context, font_digit, text_color);
            font_digit = next_font_digit;
            text_color = next_color;
            justification = next_justification;
            lines.push(ScriptLineView {
                expanded,
                action: None,
                item_index: *item_index,
                initial_font_digit,
                justification: line_justification,
            });
        }
        lines
    }

    pub(crate) fn mp_view(&self, join: &MpJoin) -> Vec<ScriptLineView> {
        self.expand_generated_lines(&self.mp_record_lines(join))
    }

    /// Native 640×480 multiplayer render. The retail `>MULT<`/`>MIPX<`/
    /// `>NETX<`/`>MP01<` records are left-docked script menus, so the
    /// generated record body goes through the same native frame/span
    /// renderer the script records use - backdrop, smoked panel, oracle
    /// text ramps, and the bordered selection box included.
    pub(crate) fn draw_multiplayer_native(&self, out: &mut [u8]) {
        let Some(join) = self.mp.as_ref() else {
            out.fill(0);
            return;
        };
        let lines = self.mp_view(join);
        self.draw_native_menu_lines(out, &lines, [b'<', 0], self.mp_selected);
    }

    pub(crate) fn draw_multiplayer(&self, out: &mut [u8]) {
        // Script-mode surface: the retail MP records render in the
        // oracle's 640×480 menus mode; the 320×200 branch below is the
        // fallback surface, exactly as in `draw_script_menu`.
        if out.len() == 640 * 480 {
            self.draw_multiplayer_native(out);
            return;
        }
        out.fill(0);
        fill_rect(out, 320, 200, 0, 0, 320, 200, 6);
        fill_rect(out, 320, 200, 4, 8, 312, 184, 0);
        fill_rect(out, 320, 200, 6, 10, 308, 22, 6);
        draw_centered(out, 320, 200, "MULTIPLAYER", 17, 1, 4);
        let Some(join) = self.mp.as_ref() else {
            draw_centered(out, 320, 200, "JOIN STATE UNAVAILABLE", 100, 1, 1);
            return;
        };
        match join.lane {
            MpLane::Choose => {
                draw_centered(out, 320, 200, "MULTI-PLAYER WAR GAMES", 56, 1, 1);
                let rows = [
                    "COMANCHE GOLD SERVER",
                    "NOVAWORLD",
                    "IPX NETWORK",
                    "MODEM",
                    "SERIAL",
                    "BACK",
                ];
                for (row, text) in rows.iter().enumerate() {
                    let y = 66 + row as i32 * 16;
                    if row == self.mp_selected {
                        fill_rect(out, 320, 200, 40, y - 2, 240, 11, 2);
                        draw_centered(out, 320, 200, text, y, 1, 4);
                    } else {
                        draw_centered(
                            out,
                            320,
                            200,
                            text,
                            y,
                            1,
                            if row == rows.len() - 1 { 2 } else { 1 },
                        );
                    }
                }
                draw_centered(out, 320, 200, "ENTER SELECT  ESC BACK", 178, 1, 2);
                return;
            }
            lane @ (MpLane::NovaWorld | MpLane::Ipix | MpLane::Modem | MpLane::Serial) => {
                draw_centered(
                    out,
                    320,
                    200,
                    &mp_transport_title(lane).to_uppercase(),
                    48,
                    1,
                    1,
                );
                draw_centered(out, 320, 200, "RETAIL TRANSPORT", 66, 1, 2);
                let rows = mp_transport_rows(lane);
                for (row, text) in rows.iter().enumerate() {
                    let y = 76 + row as i32 * 16;
                    if row == self.mp_selected {
                        fill_rect(out, 320, 200, 40, y - 2, 240, 11, 2);
                        draw_centered(out, 320, 200, text, y, 1, 4);
                    } else {
                        draw_centered(
                            out,
                            320,
                            200,
                            text,
                            y,
                            1,
                            if row == rows.len() - 1 { 2 } else { 1 },
                        );
                    }
                }
                draw_centered(out, 320, 200, "ENTER SELECT  ESC BACK", 178, 1, 2);
                if !join.status.is_empty() {
                    draw_centered(out, 320, 200, &join.status, 164, 1, 5);
                }
                return;
            }
            MpLane::Rust => {}
        }
        if join.client.is_none() {
            match join.stage {
                MpStage::Server => {
                    draw_centered(out, 320, 200, "COMANCHE GOLD SERVER", 30, 1, 1);
                    let shown = if join.editing == Some(0) {
                        format!("SERVER    {}_", join.server)
                    } else {
                        format!("SERVER    {}", join.server)
                    };
                    let color = if join.editing == Some(0) { 5 } else { 1 };
                    if self.mp_selected == 0 {
                        fill_rect(out, 320, 200, 30, 78, 260, 11, 2);
                        draw_centered(out, 320, 200, &shown, 80, 1, 4);
                    } else {
                        draw_centered(out, 320, 200, &shown, 80, 1, color);
                    }
                    let rows = ["CONNECT", "BACK"];
                    for (i, text) in rows.iter().enumerate() {
                        let y = 110 + i as i32 * 14;
                        let sel = self.mp_selected == i + 1;
                        if sel {
                            fill_rect(out, 320, 200, 30, y - 2, 260, 11, 2);
                            draw_centered(out, 320, 200, text, y, 1, 4);
                        } else {
                            draw_centered(out, 320, 200, text, y, 1, 1);
                        }
                    }
                    draw_centered(
                        out,
                        320,
                        200,
                        "ENTER EDIT SERVER - CONNECT FETCHES LOBBIES",
                        178,
                        1,
                        2,
                    );
                    if !join.status.is_empty() {
                        draw_centered(out, 320, 200, &join.status, 164, 1, 5);
                    }
                    return;
                }
                MpStage::List => {
                    draw_centered(
                        out,
                        320,
                        200,
                        &format!("LOBBIES ON {}", join.server),
                        30,
                        1,
                        1,
                    );
                    const WINDOW: usize = 9;
                    let shown = join.lobbies.len().saturating_sub(join.list_top).min(WINDOW);
                    for (row, lobby) in join.lobbies.iter().skip(join.list_top).take(shown).enumerate()
                    {
                        let row = join.list_top + row;
                        let y = 48 + (row - join.list_top) as i32 * 12;
                        let players = format!("{}/{}", lobby.players, lobby.max_players);
                        let pw = if lobby.has_password { " [PW]" } else { "" };
                        let running = lobby.state == "running";
                        let state_tag = if running { "IN MISSION" } else { "WAITING" };
                        let text = format!(
                            "{:<14} {:<4} {:<5} {}{}",
                            lobby.name, lobby.mode, players, state_tag, pw
                        );
                        let idle_color = if running { 2 } else { 1 };
                        if row == self.mp_selected {
                            fill_rect(out, 320, 200, 8, y - 2, 304, 11, 2);
                            draw_centered(out, 320, 200, &text, y, 1, 4);
                        } else {
                            draw_centered(out, 320, 200, &text, y, 1, idle_color);
                        }
                    }
                    if join.lobbies.is_empty() {
                        draw_centered(out, 320, 200, "(no lobbies - REFRESH or go BACK)", 90, 1, 2);
                    }
                    let base = 48 + shown as i32 * 12;
                    let action_rows = ["REFRESH", "BACK"];
                    for (i, text) in action_rows.iter().enumerate() {
                        let y = base + 8 + i as i32 * 12;
                        let row_index = join.lobbies.len() + i;
                        if row_index == self.mp_selected {
                            fill_rect(out, 320, 200, 8, y - 2, 304, 11, 2);
                            draw_centered(out, 320, 200, text, y, 1, 4);
                        } else {
                            draw_centered(out, 320, 200, text, y, 1, 2);
                        }
                    }
                    draw_centered(out, 320, 200, "ENTER SELECT  ESC BACK", 178, 1, 2);
                    if !join.status.is_empty() {
                        draw_centered(out, 320, 200, &join.status, 164, 1, 5);
                    }
                    return;
                }
            }
        }
        draw_centered(out, 320, 200, &join.status, 40, 1, 1);
        let mut roster_y = 56;
        for entry in &join.roster {
            let flag = if entry.ready { "READY" } else { "----" };
            draw_centered(
                out,
                320,
                200,
                &format!(
                    "SLOT {}  {:<8} {} {} {}",
                    entry.slot,
                    entry.name,
                    flag,
                    aircraft_summary(entry.aircraft.as_deref()),
                    loadout_summary(entry.loadout)
                ),
                roster_y,
                1,
                1,
            );
            roster_y += 10;
        }
        let start_blocked = Self::mp_start_blocked(join);
        let own_loadout = join
            .client
            .as_ref()
            .and_then(|client| {
                join.roster
                    .iter()
                    .find(|entry| entry.slot == client.slot())
            })
            .and_then(|entry| entry.loadout);
        let rows = [
            if join.ready {
                "READY: ON".to_string()
            } else {
                "READY: OFF".to_string()
            },
            format!("LOADOUT: {}", loadout_summary(own_loadout)),
            "START MISSION".to_string(),
            format!(
                "PLAYER NAME: {}{}",
                join.name,
                if join.editing == Some(3) { "_" } else { "" }
            ),
            "LEAVE LOBBY".to_string(),
        ];
        for (row, text) in rows.iter().enumerate() {
            let row_y = 132 + row as i32 * 10;
            if row == self.mp_selected {
                fill_rect(out, 320, 200, 72, row_y - 2, 176, 10, 2);
                draw_centered(out, 320, 200, text, row_y, 1, 4);
            } else {
                // START stays selectable but renders dim until the
                // unanimous-ready gate clears, matching the record path.
                let color = if row == 2 && start_blocked { 2 } else { 1 };
                draw_centered(out, 320, 200, text, row_y, 1, color);
            }
        }
        draw_centered(out, 320, 200, "ENTER SELECT/EDIT  ESC LEAVE", 190, 1, 2);
    }
}
