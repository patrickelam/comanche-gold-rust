use super::*;

impl GameApp {
    pub(crate) fn preflight_stores(&self) -> Option<cg_mission::LoadoutStores> {
        self.preflight
            .as_ref()
            .map(|preflight| preflight.loadout.stores())
    }

    /// Resolve the configured selection to its full platform. Ground rows
    /// produce the player-ground platform here; aircraft rows wrap their
    /// profile exactly like the legacy resolution.
    pub(crate) fn selected_platform(&self) -> cg_core::PlayerPlatform {
        if !self.enhancements.allow_aircraft_selection {
            return crate::helicopters::resolve_helicopter(
                &self.helicopters,
                crate::helicopters::COMANCHE_ID,
            )
            .platform();
        }
        crate::helicopters::resolve_helicopter(&self.helicopters, &self.helicopter_selection)
            .platform()
    }

    /// Decode the `.ORD`-named overview-map PCX and nearest-remap it into
    /// the shared menu palette. The oracle negotiates the artwork palette
    /// per screen; the shared-cube palette is the host approximation, so a
    /// missing image or absent file-local palette is simply an unpainted map.
    /// Negotiation remap table for one preflight artwork file. Registered
    /// images use the usage-slot remap the oracle rebuilds at commit;
    /// unregistered images fall back to a fresh nearest-match table.
    pub(crate) fn preflight_remap_table(
        &self,
        name: &str,
        local_palette: &[[u8; 3]; 256],
    ) -> [u8; 256] {
        if let Some(usage) = self
            .visuals_preflight
            .palette_usages
            .iter()
            .find(|usage| usage.name == name)
        {
            return usage.remap;
        }
        let mut table = cg_render::palette_remap_table(local_palette, &self.visuals_preflight.palette);
        table[0] = 0;
        table
    }

    pub(crate) fn load_map_art(&mut self, name: &str) -> Option<MapArt> {
        let asset_bytes = self.assets.extract(name).ok()??;
        let image = decode_indexed_artwork(&asset_bytes).ok()?.image;
        let pixels = if let Some(local_palette) = image.palette.as_ref() {
            let table = self.preflight_remap_table(name, local_palette);
            cg_render::remap_pixels(&image.pixels, &table)
        } else {
            image.pixels.clone()
        };
        // The oracle runs every registered preflight image through the
        // `004528e0` filtered scaler at map-screen init; for the 1024²
        // overview map the 2-step window produces the 512² pan plane the
        // viewport blit wraps through.
        let blend = cg_render::build_palette_blend_table(&self.visuals_preflight.palette);
        let plane = crate::cockpit_light::scale_normal_filtered(
            &pixels, image.width, image.height, 512, 512, &blend,
        );
        Some(MapArt {
            width: image.width,
            height: image.height,
            pixels,
            plane: Some(plane),
        })
    }

    /// Load one full-screen 640×480-design indexed artwork file at the
    /// frontend's native 640×480 surface. Like the menu backdrop path this
    /// accepts both LZP1 and raw PCX containers and remaps into the
    /// negotiated preflight palette. Artwork already at 640×480 (CC_SCRN5,
    /// BUTTNS, COM3_LDN) passes through the remap untouched; smaller sources
    /// scale up with the oracle palette-pair filtered scaler.
    pub(crate) fn load_fullscreen_art(&mut self, name: &str) -> Option<MapArt> {
        let asset_bytes = self.assets.extract(name).ok()??;
        let image = decode_indexed_artwork(&asset_bytes).ok()?.image;
        let remapped = if let Some(local_palette) = image.palette.as_ref() {
            let table = self.preflight_remap_table(name, local_palette);
            cg_render::remap_pixels(&image.pixels, &table)
        } else {
            image.pixels.clone()
        };
        let blend = cg_render::build_palette_blend_table(&self.visuals_preflight.palette);
        let pixels = if image.width == 640 && image.height == 480 {
            remapped
        } else {
            crate::cockpit_light::scale_normal_filtered(
                &remapped,
                image.width,
                image.height,
                640,
                480,
                &blend,
            )
        };
        Some(MapArt {
            width: 640,
            height: 480,
            pixels,
            plane: None,
        })
    }

    /// Oracle mission-token activation tail: load the preflight resources
    /// and enter the briefing → map → loadout → loading screen sequence.
    /// `return_record` is the script menu ESC on the first briefing page
    /// falls back to (the prototype tree uses its own parent chain).
    pub(crate) fn enter_preflight(&mut self, return_record: Option<String>) {
        let token = self.mission_token.clone();
        self.enter_preflight_for_token(&token, return_record);
    }

    pub(crate) fn enter_preflight_for_token(&mut self, token: &str, return_record: Option<String>) {
        // Reload the aircraft registry on every preflight entry: the
        // baked roster is immutable, but rebuilding the owned rows keeps
        // the flow independent of whatever a previous screen threaded.
        // The player's ground-driving preferences re-apply over the fresh
        // profile copies.
        self.helicopters = crate::helicopters::load_helicopter_registry();
        crate::helicopters::apply_ground_preferences(
            &mut self.helicopters,
            self.ground_invert_reverse_steering,
        );
        self.preflight = load_preflight(&mut self.assets, token);
        let ord_record = self
            .preflight
            .as_ref()
            .and_then(|preflight| preflight.ord.clone());
        let loading_text = load_inf(&mut self.assets, &token)
            .map(|inf_record| inf_record.loading_text)
            .unwrap_or_default();
        // The per-mission overview map joins the preflight palette
        // negotiation before any artwork remaps into it, mirroring the
        // oracle's per-screen working-palette build.
        if let Some(ord_entry) = ord_record.as_ref() {
            if let Ok(Some(bytes)) = self.assets.extract(&ord_entry.map_image) {
                if let Ok(art) = decode_indexed_artwork(&bytes) {
                    self.visuals_preflight
                        .prepend_palette_source(image_palette_usage(&ord_entry.map_image, &art));
                }
            }
        }
        let map_art = ord_record
            .as_ref()
            .and_then(|ord_entry| self.load_map_art(&ord_entry.map_image.clone()));
        let screen_art = self.load_fullscreen_art("CC_SCRN5.PCX");
        // Oracle loadout redraw `004bd65a` blit A copies the negotiated-
        // remap COM3_LDN rectangle (80,49,476,403) through `00451b0c` -
        // same-coords, no plane wrap or span masking.
        let loadout_art = self.load_fullscreen_art("COM3_LDN.PCX");
        let buttons_art = self.load_fullscreen_art("BUTTNS.PCX");
        let mut flow = PreflightFlow::new(ord_record.as_ref(), loading_text, map_art);
        flow.screen_art = screen_art;
        flow.loadout_art = loadout_art;
        flow.buttons_art = buttons_art;
        // The loading page's backdrop is the transition loader's static
        // CMOFLUF2 splash, already remapped into `visuals_loading`'s palette
        // by the script-art path. It is not a rendered preview of the
        // mission world.
        flow.loading_backdrop = self
            .visuals_loading
            .script_art
            .as_ref()
            .and_then(|art| art.backdrop.as_ref())
            .filter(|sprite| sprite.width == 640 && sprite.height == 480)
            .map(|sprite| sprite.pixels.clone());
        flow.free_pan = self.menu_map_free_pan;
        // Aircraft page rows in registry order. The working selection
        // defaults to the mission-authored player type record - PLAYBUFF
        // and PLAYXTRM pin the mission's Comanche variant - falling back
        // to the configured aircraft when the mission names nothing
        // recognized. A stale or unknown id lands on the Comanche exactly
        // like the launch-time resolution.
        flow.aircraft_rows = self
            .helicopters
            .iter()
            .map(|row| row.display_name.clone())
            .collect();
        let mission_default = crate::mission_setup::load_mission(&mut self.assets, token)
            .and_then(|mission| mission.ai_files.first().cloned())
            .and_then(|record| {
                crate::helicopters::mission_player_type_selection(&record).map(str::to_string)
            });
        flow.aircraft_index = mission_default
            .as_deref()
            .and_then(|id| {
                self.helicopters
                    .iter()
                    .position(|row| row.id.eq_ignore_ascii_case(id))
            })
            .or_else(|| {
                self.helicopters
                    .iter()
                    .position(|row| row.id.eq_ignore_ascii_case(&self.helicopter_selection))
            })
            .unwrap_or(0);
        // The restored selection can sit below the initial list window
        // on the long roster (aircraft plus the driveable ground rows).
        flow.scroll_aircraft_selection_into_view();
        // The enhancement toggle gates the roster page in singleplayer:
        // with aircraft selection disallowed the page leaves the
        // walk-through entirely and launch resolves the Comanche family
        // regardless of the persisted selection.
        flow.aircraft_enabled = self.enhancements.allow_aircraft_selection;
        self.preflight_flow = Some(flow);
        self.preflight_tick_phase = false;
        self.preflight_pending_events.clear();
        self.preflight_pending_mouse = cg_shell::MouseState::default();
        self.pending_launch = None;
        self.preflight_return = return_record;
        self.preflight_token = token.to_string();
        self.preflight_mp_loadout = false;
        self.preflight_loadout_aircraft = None;
        // The loadout state is rebuilt with the mission, so the platform
        // seeding lane must reset with it - otherwise re-entering preflight
        // on the same row would keep the stale counts the last walk-through
        // edited instead of reinstalling the platform default fit.
        self.preflight_loadout_index = None;
        self.screen = MenuScreen::Preflight;
        self.selected = 0;
        self.notice = None;
    }

    /// Feed one input frame to the preflight screen sequence. Returns the
    /// update_menu contract: (keep_running, launch_mission). The mouse
    /// state drives the oracle control-record hit rectangles.
    ///
    /// The oracle modal loop iterates once per ~33 ms redraw+dispatch pass
    /// while the shell delivers 60 Hz quanta, so the flow is fed on every
    /// second quantum - the pan countdown, press latch, and page stepping
    /// all tick inside that pass and would run 2× fast at the raw quantum
    /// rate. Input arriving on the skipped quanta is buffered and merged
    /// into the next iteration in arrival order.
    pub(crate) fn update_preflight(
        &mut self,
        input: &InputState,
        mouse: &cg_shell::MouseState,
    ) -> (bool, bool) {
        self.preflight_tick_phase = !self.preflight_tick_phase;
        self.preflight_pending_mouse.press_edges |= mouse.press_edges;
        self.preflight_pending_mouse.release_edges |= mouse.release_edges;
        self.preflight_pending_mouse.wheel.0 += mouse.wheel.0;
        self.preflight_pending_mouse.wheel.1 += mouse.wheel.1;
        if !self.preflight_tick_phase {
            self.preflight_pending_events
                .extend(input.events.iter().copied());
            return (true, false);
        }
        let mut events = std::mem::take(&mut self.preflight_pending_events);
        events.extend(input.events.iter().copied());
        let mut merged_input = input.clone();
        merged_input.events = events;
        // Briefing paging answers PgUp/PgDn (the «/» records), but pad menu
        // navigation - D-pad and stick alike - arrives as arrow-key edges.
        // Rewrite the vertical arrows into the paging keys on this page so
        // the pad scrolls the briefing text; the arrows have no other
        // briefing control, so keyboard arrows gain the same paging.
        if matches!(
            self.preflight_flow.as_ref().map(|flow| flow.page),
            Some(crate::preflight_screens::PreflightPage::Briefing)
        ) {
            for event in merged_input.events.iter_mut() {
                if *event == Key::ArrowUp {
                    *event = Key::PageUp;
                } else if *event == Key::ArrowDown {
                    *event = Key::PageDown;
                }
            }
        }
        // Analog-stick map pan: the oracle predates gamepads, so held stick
        // deflection expresses the same arrow keys the map edge strips
        // answer - one nudge per modal tick while deflected, scrolling
        // smoothly, then the usual recenter glide on release. Scoped to
        // the map page so stick-Y's menu edge cannot double-fire paging.
        if matches!(
            self.preflight_flow.as_ref().map(|flow| flow.page),
            Some(crate::preflight_screens::PreflightPage::Map)
        ) {
            match input::menu_stick_pan_dir(&input.gamepad, &self.gamepad_settings) {
                (dx, 0) if dx > 0 => merged_input.events.push(Key::ArrowRight),
                (dx, 0) if dx < 0 => merged_input.events.push(Key::ArrowLeft),
                (0, dy) if dy > 0 => merged_input.events.push(Key::ArrowUp),
                (0, dy) if dy < 0 => merged_input.events.push(Key::ArrowDown),
                _ => {}
            }
        }
        let mut merged_mouse = *mouse;
        merged_mouse.press_edges |= self.preflight_pending_mouse.press_edges;
        merged_mouse.release_edges |= self.preflight_pending_mouse.release_edges;
        // pending_mouse already absorbed this quantum's wheel above.
        merged_mouse.wheel = self.preflight_pending_mouse.wheel;
        self.preflight_pending_mouse = cg_shell::MouseState::default();
        let outcome = {
            // Disjoint field borrows: the flow mutates loadout while
            // reading the immutable record tables for pan/pick/selection.
            let (jim, loadout) = match self.preflight.as_mut() {
                Some(preflight) => (preflight.jim.as_ref(), Some(&mut preflight.loadout)),
                None => (None, None),
            };
            match self.preflight_flow.as_mut() {
                Some(flow) => flow.update(loadout, jim, &merged_input, &merged_mouse),
                None => {
                    if input::action_edge(&merged_input, &self.keybinds, MENU_ACCEPT) {
                        PreflightOutcome::Launch
                    } else if input::action_edge(&merged_input, &self.keybinds, MENU_BACK) {
                        PreflightOutcome::ExitPreflight
                    } else {
                        PreflightOutcome::None
                    }
                }
            }
        };
        // Aircraft housekeeping: write selection changes through to the
        // configured aircraft (persisting them beside the other menu
        // settings), and refresh the portrait/band renders whenever the
        // flow's invalidation leaves them empty. The registry and the flow
        // rows share their ordering by construction at preflight entry.
        // The band renders regardless of the current page because the
        // loadout screen consumes it even when the aircraft page never
        // opens (single-aircraft registry or a quick NEXT walk-through).
        // The selection itself is session state only: it is part of the
        // loadout flow and nothing of it persists to comanche.cfg.
        if let Some(flow) = self.preflight_flow.as_mut() {
            let index = flow
                .aircraft_index
                .min(self.helicopters.len().saturating_sub(1));
            if let Some(definition) = self.helicopters.get(index) {
                let aircraft_id = definition.id.to_string();
                let default_ordnance = definition.profile.default_ordnance_loadout;
                if !self.helicopter_selection.eq_ignore_ascii_case(&definition.id) {
                    self.helicopter_selection = definition.id.clone();
                }
                // A load failure still caches - as a zero-width sentinel
                // the renderer skips - so a missing model does not retry
                // the full asset walk every tick.
                let empty_art = || MapArt {
                    width: 0,
                    height: 0,
                    pixels: Vec::new(),
                    plane: None,
                };
                let mut render_into = |width, height, attitude, zoom, raise| {
                    crate::aircraft_preview::render_aircraft_preview(
                        &mut self.assets,
                        definition.model_asset(),
                        &self.visuals_preflight.palette,
                        width,
                        height,
                        18,
                        attitude,
                        zoom,
                        raise,
                        0,
                        false,
                    )
                    .map(|rendered| MapArt {
                        width: rendered.width,
                        height: rendered.height,
                        pixels: rendered.pixels,
                        plane: None,
                    })
                };
                if flow.aircraft_preview.is_none() {
                    flow.aircraft_preview = Some(
                        render_into(280, 210, crate::aircraft_preview::PreviewAttitude::THREE_QUARTER, 100, 0)
                            .unwrap_or_else(&empty_art),
                    );
                }
                if flow.loadout_band.is_none() {
                    // The loadout screen's large nose-on render replaces the
                    // oracle's static armed-Comanche backdrop (COM3_LDN)
                    // for every non-Comanche airframe: the static artwork
                    // IS a Comanche, so keeping it behind another type
                    // misrepresents the selection. Comanche-family rows
                    // keep the oracle artwork - no render is generated
                    // and the static path persists untouched.
                    let comanche_family =
                        matches!(definition.id.as_str(), "comanche" | "buff" | "xtrm");
                    if comanche_family {
                        flow.loadout_band = Some(empty_art());
                    } else {
                        flow.loadout_band = Some(
                            render_into(
                                476,
                                403,
                                crate::aircraft_preview::PreviewAttitude::FRONT,
                                definition.preview_zoom,
                                definition.preview_raise,
                            )
                            .unwrap_or_else(&empty_art),
                        );
                    }
                }
                flow.loadout_atgm = definition.ground.is_some_and(|ground| {
                    ground
                        .weapons
                        .iter()
                        .any(|entry| entry.discharge == cg_core::GroundDischargeKind::Atgm)
                });
                // The loadout follows the platform fit: switching to a
                // fixed-geometry helicopter drops any external stores and
                // closes the EFAMS boundary exactly like the oracle toggle,
                // and the hardpoint table sizes to the airframe's pylons.
                // Ground vehicles carry no EFAMS boundary; a loadout-fit
                // vehicle exposes its roster hardpoint count with the
                // family allow-flags as store caps, seeded to the roster
                // default loadout on each selection change, while a
                // fixed-table vehicle shows an empty fit exactly like a
                // zero-hardpoint airframe.
                if let Some(preflight) = self.preflight.as_mut() {
                    match definition.ground {
                        Some(ground) => {
                            let base_hardpoints = ground
                                .loadout
                                .map(|loadout| usize::from(loadout.hardpoints))
                                .unwrap_or(0);
                            preflight.loadout.set_efams_capable(false);
                            preflight.loadout.set_hardpoint_geometry(base_hardpoints, 0);
                            // A disallowed ground family caps at zero, which
                            // refuses every increment of that family regardless
                            // of free hardpoint slots.
                            if let Some(loadout) = ground.loadout {
                                let allow = |allowed| if allowed { u16::MAX } else { 0 };
                                preflight.loadout.set_store_caps([
                                    allow(loadout.hellfires_allowed),
                                    allow(loadout.stingers_allowed),
                                    allow(loadout.rockets_allowed),
                                ]);
                            } else {
                                preflight.loadout.set_store_caps([u16::MAX; 3]);
                            }
                        }
                        None => configure_preflight_loadout_airframe(
                            &mut preflight.loadout,
                            definition.profile,
                        ),
                    }
                    // Selection-change seeding. A loadout-fit ground vehicle's
                    // default is its roster table; an aircraft installs its
                    // authored starting package after geometry and caps are in
                    // place, or restores the mission-header targets when it has
                    // no package. Fixed-loadout missions keep their authored
                    // stores because their controls never initialize.
                    if self.preflight_loadout_index != Some(index) {
                        self.preflight_loadout_index = Some(index);
                        match definition.ground {
                            Some(ground) => {
                                self.preflight_loadout_aircraft = None;
                                if ground.loadout.is_some() {
                                    let lane_rounds = |slot: cg_core::WeaponSlot| {
                                        ground
                                            .weapons
                                            .iter()
                                            .find(|entry| entry.slot == slot)
                                            .map(|entry| entry.capacity.clamp(0, i64::from(u8::MAX)) as u8)
                                            .unwrap_or(0)
                                    };
                                    let rockets = lane_rounds(cg_core::WeaponSlot::Rockets);
                                    let stingers = lane_rounds(cg_core::WeaponSlot::Stingers);
                                    let hellfires = lane_rounds(cg_core::WeaponSlot::Hellfires);
                                    preflight
                                        .loadout
                                        .set_target_counts([hellfires, stingers, rockets]);
                                    preflight.loadout.apply_stores(cg_mission::LoadoutStores {
                                        rockets,
                                        stingers,
                                        hellfires,
                                        show_efams: false,
                                    });
                                } else {
                                    preflight.loadout.restore_mission_targets();
                                }
                            }
                            None => {
                                if self.preflight_loadout_aircraft.as_deref() != Some(aircraft_id.as_str()) {
                                    if preflight.loadout.controls_initialized() {
                                        if let Some(default) = default_ordnance {
                                            let byte_lane =
                                                |value: i64| value.clamp(0, i64::from(u8::MAX)) as u8;
                                            preflight.loadout.set_default_targets(
                                                byte_lane(default.hellfires),
                                                byte_lane(default.stingers),
                                                byte_lane(default.rockets),
                                            );
                                        } else {
                                            preflight.loadout.restore_mission_default_targets();
                                        }
                                        preflight.loadout.reset_to_defaults();
                                    }
                                    self.preflight_loadout_aircraft = Some(aircraft_id.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        // Build the launch session underneath the static loading splash so
        // the countdown does not pay the construction cost on its final tick.
        if outcome == PreflightOutcome::None
            && !self.preflight_mp_loadout
            && self.pending_launch.is_none()
            && self
                .preflight_flow
                .as_ref()
                .is_some_and(|flow| flow.page == crate::preflight_screens::PreflightPage::Loading)
        {
            self.build_pending_launch();
        }
        match outcome {
            PreflightOutcome::Launch => {
                self.preflight_pending_events.clear();
                if self.preflight_mp_loadout {
                    self.exit_mp_loadout_preflight(true);
                    (true, false)
                } else {
                    (true, true)
                }
            }
            PreflightOutcome::ExitPreflight => {
                self.preflight_pending_events.clear();
                self.pending_launch = None;
                if self.preflight_mp_loadout {
                    self.exit_mp_loadout_preflight(false);
                } else {
                    self.back();
                }
                (true, false)
            }
            PreflightOutcome::None => (true, false),
        }
    }

    /// Build the mission session when the preflight flow reaches the
    /// loading page. The oracle's transition loader has already installed
    /// the static CMOFLUF2 splash before mission data reads begin, so no
    /// world-preview session is needed here.
    pub(crate) fn build_pending_launch(&mut self) {
        let (width, height) = mission_resolution(None);
        let token = self.preflight_token.clone();
        let stores = self.preflight_stores();
        let platform = self.selected_platform();
        let (mut session, palette) = crate::mission_setup::build_mission_session_with_platform(
            &mut self.assets,
            &token,
            width,
            height,
            stores,
            platform,
        );
        session.renderer_mode = configured_renderer();
        session.apply_preference_block(&self.save_files.prefs);
        // Oracle `|$@` debrief title expansion: the selected career pilot.
        session.pilot_name = self
            .save_files
            .career
            .pilot_name(self.save_files.career.selected_pilot as usize);
        self.pending_launch = Some((session, palette));
    }

    pub(crate) fn draw_preflight(&self, out: &mut [u8]) {
        out.fill(0);
        let Some(flow) = self.preflight_flow.as_ref() else {
            fill_rect(out, 640, 480, 0, 0, 640, 480, 6);
            draw_centered(out, 640, 480, "PREFLIGHT DATA UNAVAILABLE", 232, 1, 1);
            return;
        };
        let loadout = self.preflight.as_ref().map(|preflight| &preflight.loadout);
        let ord = self
            .preflight
            .as_ref()
            .and_then(|preflight| preflight.ord.as_ref());
        let jim = self
            .preflight
            .as_ref()
            .and_then(|preflight| preflight.jim.as_ref());
        let visuals = if flow.page == crate::preflight_screens::PreflightPage::Loading {
            &self.visuals_loading
        } else {
            &self.visuals_preflight
        };
        flow.render(
            loadout,
            ord,
            jim,
            &self.preflight_token,
            out,
            &visuals.chrome,
            &self.menu_fonts,
            &visuals.text_ramps,
        );
    }
}
