use super::*;

impl MissionSession {
    fn sensor_damage_health(player: &cg_core::Object) -> mfd::DamageHealth {
        let dynamics = &player.dynamics;
        mfd::DamageHealth {
            hull: player.hull as i32,
            engine: dynamics.engine_health,
            rotor: dynamics.rotor_health,
            avionics: dynamics.avionics_health,
            armament: dynamics.armament_health,
            stability: dynamics.stability_health,
            gear: dynamics.gear_health,
        }
    }

    fn sensor_tads_valid_target(
        &self,
        player: &cg_core::Object,
        target_lock: Option<&(cg_core::object::ObjectId, cg_core::Object)>,
    ) -> bool {
        // The oracle retests terrain LOS every frame; a memorized or
        // previously valid lock alone does not keep the TADS scene up.
        // Its 004506e7 ray raises both endpoints by type-record +0x9c
        // before sampling terrain (collision-spec §5.2). Most mission
        // structures store their object position at ground level, so
        // using raw object altitude wrongly lets the target's own
        // terrain cell block an otherwise valid lock.
        let player_endpoint_alt = player.alt + self.player_los_upper_extent();
        target_lock.is_some_and(|(target_id, target)| {
            mfd::oracle_line_of_sight_clear(
                &self.terrain,
                player.x,
                player_endpoint_alt,
                player.z,
                target.x,
                target.alt + self.target_los_upper_extent(*target_id),
                target.z,
            )
        })
    }

    pub(crate) fn sensor_tads_selection(
        &self,
        player: &cg_core::Object,
        target_lock: Option<&(cg_core::object::ObjectId, cg_core::Object)>,
    ) -> mfd::SensorTadsSelection {
        // DAT_004b3b3c is a rotor/cockpit-state countdown, not a
        // damage flash. Health participates only in the severe-system
        // scan inside `select_sensor_tads`.
        let rotor_instrument = self.rotor_instrument_ticks != 0;
        mfd::select_sensor_tads(
            self.sensor_tads_valid_target(player, target_lock),
            rotor_instrument,
            Self::sensor_damage_health(player),
        )
    }

    /// Draw one of the two byte-decoded MFD page implementations into `rect`.
    /// `player`/`target_lock` are clones because the render passes need the
    /// object arena and frame at the same time. All simulation state comes
    /// through `mission_view` - the typed presentation snapshot shared with
    /// the world render passes (modern-multiplayer spec §1); the only
    /// remaining direct sim touch is the terrain-LOS radar probe, whose
    /// oracle paint-timer byte side effect is inherently sim-coupled.
    pub(crate) fn draw_mfd_page(
        &mut self,
        page: mfd::Page,
        rect: mfd::Rect,
        pre_panel_pixels: &[u8],
        pre_panel_width: usize,
        pre_panel_height: usize,
        player: &cg_core::Object,
        target_lock: Option<(cg_core::object::ObjectId, cg_core::Object)>,
        symbology_scale: i32,
        frame_state: &PresentationFrameState<'_>,
        mission_view: &MissionView,
    ) {
        match page {
            mfd::Page::MovingMap => {
                // Oracle zoom state is a world-unit half-span, divided by the
                // actual viewport width here. The initial scalar covers about
                // 200 terrain cells to either side of ownship, much wider
                // than the prototype's 75-cell full-width approximation.
                let units_per_pixel = mfd::map_units_per_pixel(self.map_zoom, rect.w).max(1);
                let player_index = mission_view.player.map(|id| id.index);
                // Oracle WING secondary initialization stores each initialized
                // wingman object in DAT_0042e1cc, so the last WING placement in
                // spawn order is the comparison slot used by both map and radar.
                let wingman_slot = self
                    .object_models
                    .iter()
                    .filter(|binding| binding.move_verb.eq_ignore_ascii_case("WING"))
                    .map(|binding| binding.id.index)
                    .last();
                let objects: Vec<mfd::MapObject> = mission_view
                    .objects
                    .iter()
                    .map(|entry| {
                        let slot_index = entry.index;
                        let object = &entry.object;
                        let binding = first_object_binding_for_slot(
                            &self.object_models,
                            frame_state.object_binding_lookup,
                            slot_index,
                        );
                        let mission_remaining_count = object
                            .unit
                            .map(|unit| mission_view.objective_lane(unit))
                            .unwrap_or(0);
                        mfd::MapObject {
                            slot: slot_index as usize,
                            x: object.x,
                            z: object.z,
                            vx: object.vx,
                            vz: object.vz,
                            flags: object.flags,
                            // Oracle threat-line test: the reverse target
                            // link `[object*4+0x48ad80] == player_slot`.
                            // Ground-vehicle AI links are exposed through the
                            // sim; aircraft threat links remain an interface
                            // gap. Compared by slot index because the oracle
                            // target array stores slots, not generations.
                            target: entry
                                .ground_ai
                                .and_then(|ai| ai.target)
                                .map(|target| Some(target.index) == player_index)
                                .unwrap_or(false),
                            object_class: if player_index == Some(slot_index) {
                                3 // AIR - the player type-record class used for the ownship glyph.
                            } else {
                                binding
                                    .map(|binding| binding.object_class.max(0) as u8)
                                    .unwrap_or(0)
                            },
                            mission_or_player: slot_index < 10 || Some(slot_index) == wingman_slot,
                            is_self: player_index == Some(slot_index),
                            mission_tracked: mission_remaining_count != 0,
                        }
                    })
                    .collect();
                let waypoints = mission_view.player_waypoints.clone();
                let active_waypoint = mission_view.active_waypoint;
                // Map contour and object pens come from the oracle standard
                // color table, whose RGB constants are resolved through the
                // weighted halved-channel palette matcher 00417740 rather
                // than plain Euclidean RGB distance.
                let oracle_pen =
                    |rgb: [u8; 3]| mfd::oracle_nearest_palette_index(rgb, &self.palette);
                mfd::draw_moving_map_oracle(
                    &mut self.frame,
                    &self.terrain,
                    rect,
                    player.x,
                    player.z,
                    player.alt,
                    player.yaw,
                    units_per_pixel,
                    self.map_detail,
                    1 << 16,
                    [
                        oracle_pen(hud::STANDARD_COLOR_RGB[3]),
                        oracle_pen(hud::STANDARD_COLOR_RGB[9]),
                        oracle_pen(hud::STANDARD_COLOR_RGB[9]),
                        oracle_pen(hud::STANDARD_COLOR_RGB[5]),
                    ],
                );
                let map_font = self.hud_fonts.for_width(self.frame.width);
                let palette_pen = oracle_pen;
                let route_color = palette_pen([161, 161, 161]);
                let object_pens = mfd::MapObjectPens {
                    normal: palette_pen([193, 193, 193]),
                    scan_valid: palette_pen([51, 255, 51]),
                    scan_hostile: palette_pen([255, 103, 103]),
                    mission_or_player: palette_pen([51, 203, 255]),
                    self_pen: palette_pen([255, 255, 255]),
                    velocity: palette_pen([161, 161, 161]),
                    objective_backing: palette_pen([146, 86, 45]),
                    threat: palette_pen([255, 151, 79]),
                };
                mfd::draw_route_lines(
                    &mut self.frame,
                    rect,
                    player.x,
                    player.z,
                    player.yaw,
                    units_per_pixel,
                    &waypoints,
                    active_waypoint,
                    route_color,
                );
                mfd::draw_map_waypoints(
                    &mut self.frame,
                    rect,
                    player.x,
                    player.z,
                    player.yaw,
                    units_per_pixel,
                    self.map_zoom,
                    &waypoints,
                    active_waypoint,
                    map_font,
                    palette_pen([193, 193, 193]),
                    palette_pen([84, 84, 84]),
                );
                // Memory-mode corner ticks run after waypoint/mission-object
                // drawing and before ordinary object blips. cg-core has one
                // owner-independent memory representation, so using it for
                // every player slot exactly preserves the oracle quirk of
                // reading owner-0 memory indices even when the local player
                // is not slot zero.
                if mission_view.tm_memory_mode {
                    let mut memory_positions = [None; 6];
                    for (memory_position, slot) in memory_positions
                        .iter_mut()
                        .zip(mission_view.target_memory.slots.iter())
                    {
                        if slot.id.is_some() {
                            *memory_position = Some((slot.position.0, slot.position.2));
                        }
                    }
                    mfd::draw_map_memory_markers(
                        &mut self.frame,
                        rect,
                        player.x,
                        player.z,
                        player.yaw,
                        units_per_pixel,
                        self.map_zoom,
                        &memory_positions,
                        map_font,
                        palette_pen([193, 193, 193]),
                    );
                }
                let terrain_probe = |object: &mfd::MapObject| {
                    player_index
                        .map(|observer| {
                            if self.mp_mission_view.is_some() {
                                // The startup sim never ticks in thin-client
                                // mode. Its object-endpoint LOS
                                // wrapper would march between stale spawn
                                // poses, so use the replicated view for both
                                // endpoints while retaining the oracle's
                                // type-record +0x9c upper-extent raise.
                                let observer_entry = mission_view.object(observer);
                                let target_entry = mission_view.object(object.slot as u32);
                                observer_entry
                                    .zip(target_entry)
                                    .map(|(observer_entry, target_entry)| {
                                        self.sim.line_of_sight_clear(
                                            observer_entry.object.x,
                                            observer_entry.object.alt
                                                + observer_entry.collision.upper_extent,
                                            observer_entry.object.z,
                                            target_entry.object.x,
                                            target_entry.object.alt
                                                + target_entry.collision.upper_extent,
                                            target_entry.object.z,
                                        )
                                    })
                                    .unwrap_or(false)
                            } else {
                                self.sim
                                    .terrain_object_line_of_sight_clear(observer, object.slot as u32)
                            }
                        })
                        .unwrap_or(false)
                };
                mfd::draw_map_objects(
                    &mut self.frame,
                    rect,
                    player.x,
                    player.z,
                    player.yaw,
                    units_per_pixel,
                    self.map_zoom,
                    &objects,
                    map_font,
                    object_pens,
                    self.radar_terrain_mask,
                    Some(&terrain_probe),
                );
                // The white active-target bracket is a separate unconditional
                // pass after the object blips; it consumes the owner's cached
                // tracking position, not a fresh live-position read.
                let active_tracking = mission_view
                    .target_tracking_position()
                    .map(|(world_x, _altitude, world_z)| (world_x, world_z));
                mfd::draw_map_active_target_bracket(
                    &mut self.frame,
                    rect,
                    player.x,
                    player.z,
                    player.yaw,
                    units_per_pixel,
                    self.map_zoom,
                    active_tracking,
                    map_font,
                    palette_pen([255, 255, 255]),
                );
            }
            mfd::Page::SensorTads => {
                let dynamics = &player.dynamics;
                let health = Self::sensor_damage_health(player);
                match (frame_state.sensor_selection, target_lock) {
                    (mfd::SensorTadsSelection::Tads, Some((target_id, target))) => {
                        let caption = self.tads_caption(player, target_id, &target);
                        let display_name = self
                            .object_models
                            .iter()
                            .find(|binding| binding.id == target_id)
                            .map(|binding| binding.display_name.clone())
                            .unwrap_or_else(|| {
                                mfd::tads_class_string(self.target_object_class(target_id))
                                    .to_string()
                            });
                        let tads = if self.renderer_mode == RendererMode::Gpu
                            && !self.gpu_fallback_reported
                        {
                            // Interactive GPU mode draws this world inset on
                            // the hardware path. Keep the indexed backing zero
                            // so the aperture remains transparent while the
                            // caption/text layer above stays opaque.
                            self.gpu_tads_viewport = Some((rect.x, rect.y, rect.w, rect.h));
                            self.gpu_tads_target = Some(target_id);
                            Frame::new(rect.w.max(1) as usize, rect.h.max(1) as usize)
                        } else {
                            self.render_tads_frame(
                                rect.w.max(1) as usize,
                                rect.h.max(1) as usize,
                                player,
                                target_id,
                                &target,
                                mission_view,
                            )
                        };
                        mfd::blit_nearest(&mut self.frame, &tads, rect);
                        // Oracle page 1 draws the type-record display name and
                        // the fixed class/range caption as centered text-layer
                        // rows over the TADS scene. The caption bytes are
                        // exactly `CLS - NNNN ft`; the prototype's separate
                        // Euclidean `NFT` line is not part of the oracle page.
                        let pixel_scale = symbology_scale.max(1);
                        let center_x = rect.x + rect.w / 2;
                        if let Some(font) = self.hud_fonts.for_width(self.frame.width) {
                            // Oracle text passes string bytes directly to the
                            // resolution-selected FNT font; it does not use the
                            // prototype block font or uppercase conversion.
                            let name_width = measure_text(font, 0, 0, &display_name).max_x;
                            let caption_width = measure_text(font, 0, 0, &caption).max_x;
                            let name_baseline =
                                rect.y + 2 * pixel_scale + i32::from(font.baseline_offset);
                            let caption_baseline = rect.y + rect.h - 2 * pixel_scale;
                            let _ = draw_text_baseline(
                                &mut self.frame,
                                font,
                                center_x - name_width / 2,
                                name_baseline,
                                &display_name,
                                self.mfd_dark,
                            );
                            let _ = draw_text_baseline(
                                &mut self.frame,
                                font,
                                center_x - caption_width / 2,
                                caption_baseline,
                                &caption,
                                self.mfd_dark,
                            );
                        } else {
                            let frame_w = self.frame.width as i32;
                            let frame_h = self.frame.height as i32;
                            let name_width =
                                display_name.chars().count() as i32 * 4 * pixel_scale;
                            let caption_width =
                                caption.chars().count() as i32 * 4 * pixel_scale;
                            draw_text(
                                &mut self.frame.pixels,
                                frame_w,
                                frame_h,
                                &display_name,
                                center_x - name_width / 2,
                                rect.y + 2 * pixel_scale,
                                pixel_scale,
                                self.mfd_dark,
                            );
                            draw_text(
                                &mut self.frame.pixels,
                                frame_w,
                                frame_h,
                                &caption,
                                center_x - caption_width / 2,
                                rect.y + rect.h - 8 * pixel_scale,
                                pixel_scale,
                                self.mfd_dark,
                            );
                        }
                    }
                    (mfd::SensorTadsSelection::RotorInstrument, _) => {
                        if crate::cockpit_custom::rotor_instrument_fill_height(self.cockpit_style) {
                            mfd::draw_rotor_instrument_page_fill_height(
                                &mut self.frame,
                                rect,
                                dynamics.rotor_out,
                                self.mfd_bright_green,
                                self.mfd_healthy,
                            );
                        } else {
                            mfd::draw_rotor_instrument_page(
                                &mut self.frame,
                                rect,
                                dynamics.rotor_out,
                                self.mfd_bright_green,
                                self.mfd_healthy,
                            );
                        }
                        self.mark_gpu_overlay_rect_opaque(rect);
                    }
                    (mfd::SensorTadsSelection::DamageStatus, _) => {
                        if let Some(diagram) = self.player_damage_diagram.as_ref() {
                            mfd::draw_aircraft_damage_page(
                                &mut self.frame,
                                rect,
                                health,
                                diagram,
                                self.mfd_healthy,
                                self.mfd_damaged,
                                self.mfd_destroyed,
                            );
                        } else {
                            mfd::draw_damage_page(
                                &mut self.frame,
                                rect,
                                health,
                                mission_view.efams,
                                self.mfd_healthy,
                                self.mfd_damaged,
                                self.mfd_destroyed,
                            );
                        }
                        self.mark_gpu_overlay_rect_opaque(rect);
                    }
                    _ => {
                        if self.renderer_mode == RendererMode::Gpu && !self.gpu_fallback_reported {
                            // The sensor feed is a scaled copy of the pilot
                            // world. GPU mode leaves its backing transparent
                            // and redraws the same extracted scene in this
                            // rectangle as the hardware second pass.
                            self.gpu_sensor_viewport = Some((rect.x, rect.y, rect.w, rect.h));
                        } else {
                            mfd::draw_sensor_copy(
                                &mut self.frame,
                                pre_panel_pixels,
                                pre_panel_width,
                                pre_panel_height,
                                rect,
                                &self.sensor_remap,
                            );
                        }
                    }
                }
            }
        }
    }

    /// Per-object radius copied from type record +0xa8 by ordinary object
    /// spawn (`DAT_00445ae0[obj]`). TADS pullback uses this authored radius,
    /// not a mesh scan: for tall thin towers the scan radius would put the
    /// camera far outside the oracle framing.
    pub(crate) fn target_radius_world(&self, id: cg_core::object::ObjectId) -> i64 {
        self.object_models
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.cull_radius.max(1))
            .unwrap_or(1)
    }

    pub(crate) fn target_vertical_center(&self, id: cg_core::object::ObjectId) -> i64 {
        self.object_models
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.vertical_center)
            .unwrap_or(0)
    }

    fn target_los_upper_extent(&self, id: cg_core::object::ObjectId) -> i64 {
        self.object_models
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.upper_extent)
            .unwrap_or(0)
    }

    fn player_los_upper_extent(&self) -> i64 {
        self.player_model
            .as_ref()
            .and_then(|part| part.body_model())
            .map(|part| type_collision_profile(part).upper_extent)
            .unwrap_or(0)
    }

    /// Player type-record +0x94 vertical camera/eye offset - the same
    /// `(upper+lower) sar 1` center cached per object for
    /// `target_vertical_center`.
    pub(crate) fn player_vertical_center(&self) -> i64 {
        self.player_model
            .as_ref()
            .and_then(|part| part.body_model())
            .map(|part| {
                let profile = type_collision_profile(part);
                (profile.upper_extent + profile.lower_extent) >> 1
            })
            .unwrap_or(0)
    }

    pub(crate) fn player_radius_world(&self) -> i64 {
        self.player_model
            .as_ref()
            .and_then(|part| part.body_model())
            .map(|part| type_collision_profile(part).coarse_radius)
            .unwrap_or(0)
    }

    /// Oracle `DAT_0042e1cc`: the tracked-object slot for the F11/F12
    /// team-mate views is the last WING-initialized object, identical to the
    /// slot the map/radar page uses for its wingman comparison glyph.
    pub(crate) fn operative_wingman_id(&self) -> Option<cg_core::object::ObjectId> {
        self.object_models
            .iter()
            .filter(|binding| binding.move_verb.eq_ignore_ascii_case("WING"))
            .map(|binding| binding.id)
            .last()
    }

    /// Team-mate view candidates in cycle order: the operative wingman
    /// first (the oracle `DAT_0042e1cc` slot), then every other player
    /// lane's helicopter - the multiplayer wingmen. The local lane is
    /// excluded; single-player yields at most the wingman entry.
    fn teammate_candidates(&self) -> Vec<cg_core::object::ObjectId> {
        let mut candidates = Vec::new();
        if let Some(wingman) = self.operative_wingman_id() {
            candidates.push(wingman);
        }
        if let Some(view) = self.mp_mission_view.as_ref() {
            for (slot, lane) in view.player_slots.iter().enumerate() {
                if slot as u32 == view.local_player_slot {
                    continue;
                }
                if let Some(object) = lane.object {
                    if !candidates.contains(&object) {
                        candidates.push(object);
                    }
                }
            }
        } else {
            for (slot, lane) in self.sim.player_slots.iter().enumerate() {
                if slot as u32 == self.sim.local_player_slot {
                    continue;
                }
                if let Some(object) = lane.object {
                    if !candidates.contains(&object) {
                        candidates.push(object);
                    }
                }
            }
        }
        candidates
    }

    /// Advance the team-mate cycle to the next candidate. Called on every
    /// team-mate mode selection so repeated F11/F12 presses walk the
    /// wingman/remote-player roster instead of re-selecting the wingman.
    pub(crate) fn advance_teammate_cycle(&mut self) {
        let count = self.teammate_candidates().len();
        if count != 0 {
            self.teammate_cycle = (self.teammate_cycle + 1).rem_euclid(count as i64);
        }
    }

    /// Step the non-oracle camera view cycle one stop. Team-mate modes
    /// listed in the cycle expand into one stop per team-mate candidate:
    /// stepping through them walks the wingman/remote-player roster edge to
    /// edge before the cycle moves on to the next listed mode, so a
    /// multiplayer lobby's pilots each appear as their own stop. Returns the
    /// mode to select, or `None` when the step was consumed inside the
    /// team-mate roster (the active mode already tracks the new target
    /// through the per-frame snapshot) or the cycle is empty.
    pub(crate) fn cycle_view_step(&mut self, forward: bool) -> Option<u8> {
        if self.view_cycle.is_empty() {
            return None;
        }
        let current = self.camera_system.mode();
        let teammate_listed = matches!(
            current,
            camera::MODE_TEAM_MATE | camera::MODE_EXTERNAL_TEAM_MATE
        ) && self.view_cycle.contains(&current);
        if teammate_listed {
            let count = self.teammate_candidates().len().max(1);
            let index = if self.teammate_cycle < 0 {
                0usize
            } else {
                (self.teammate_cycle as usize) % count
            };
            if forward && index + 1 < count {
                self.teammate_cycle = index as i64 + 1;
                return None;
            }
            if !forward && index > 0 {
                self.teammate_cycle = index as i64 - 1;
                return None;
            }
        }
        let target = camera::cycle_mode(&self.view_cycle, current, forward)?;
        if matches!(
            target,
            camera::MODE_TEAM_MATE | camera::MODE_EXTERNAL_TEAM_MATE
        ) {
            // Entering a team-mate mode through the cycle seeds the roster
            // endpoint the step direction implies: forward enters at the
            // first candidate, backward at the last. The direct-selection
            // advance path does not run for cycle-driven selection, so this
            // position is exactly what the first frame tracks.
            let count = self.teammate_candidates().len();
            if count != 0 {
                self.teammate_cycle = if forward { 0 } else { count as i64 - 1 };
            }
        }
        Some(target)
    }

    /// Object id of the currently cycled team-mate target, applying the
    /// same cycle-order rules as `selected_teammate_snapshot`.
    pub(crate) fn selected_teammate_id(&self) -> Option<cg_core::object::ObjectId> {
        let candidates = self.teammate_candidates();
        if candidates.is_empty() {
            return None;
        }
        let index = if self.teammate_cycle < 0 {
            0
        } else {
            (self.teammate_cycle as usize) % candidates.len()
        };
        Some(candidates[index])
    }

    /// Snapshot of the currently cycled team-mate target. Before the first
    /// team-mate selection (`teammate_cycle < 0`) this is candidate zero -
    /// the wingman - preserving the single-target oracle behavior.
    pub(crate) fn selected_teammate_snapshot(&self) -> Option<camera::ObjectSnapshot> {
        self.selected_teammate_id()
            .and_then(|id| self.camera_object_snapshot(id))
    }

    /// Camera snapshot for one object slot with the type-record fields the
    /// object row does not carry: the +0x94 vertical eye offset and the
    /// authored per-object radius (`edi*4+0x445ae0`) the enemy/team-mate
    /// pullbacks multiply by two.
    pub(crate) fn camera_object_snapshot(
        &self,
        id: cg_core::object::ObjectId,
    ) -> Option<camera::ObjectSnapshot> {
        let object = if let Some(view) = self.mp_mission_view.as_ref() {
            view.object_by_generation(id).map(|entry| entry.object.clone())
        } else {
            self.sim
                .objects
                .get(id)
                .filter(|object| object.generation == id.generation)
                .cloned()
        }?;
        let mut snapshot = camera::ObjectSnapshot::from(&object);
        snapshot.table_index = id.index;
        snapshot.vertical_offset = self.target_vertical_center(id);
        snapshot.radius = self.target_radius_world(id);
        Some(snapshot)
    }

    fn target_object_class(&self, id: cg_core::object::ObjectId) -> i32 {
        self.object_models
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.object_class)
            .unwrap_or(0)
    }

    /// Clamped octant range and unsigned-high-word conversion feeding the
    /// oracle caption at 004b3ba2. Both radii are subtracted in sequence with
    /// a signed clamp after each subtraction, exactly as at 004b4f3b-56.
    fn tads_caption(
        &self,
        player: &cg_core::Object,
        target_id: cg_core::object::ObjectId,
        target: &cg_core::Object,
    ) -> String {
        let z_delta = cg_render::object_delta32(player.z - target.z) as i32;
        let x_delta = cg_render::object_delta32(player.x - target.x) as i32;
        let measured = mfd::oracle_angle_distance(z_delta, x_delta);
        let mut clamped = measured
            .distance
            .wrapping_sub(self.target_radius_world(target_id) as i32);
        if clamped < 0 {
            clamped = 0;
        }
        clamped = clamped.wrapping_sub(self.player_radius_world() as i32);
        if clamped < 0 {
            clamped = 0;
        }
        mfd::format_tads_caption(
            self.target_object_class(target_id),
            mfd::tads_range_units(clamped),
        )
    }

    /// Render the byte-decoded TADS scene page into a small indexed frame.
    /// The scene is a real terrain+object render from the target-camera
    /// geometry, not a recolored copy of the pilot framebuffer.
    fn render_tads_frame(
        &self,
        width: usize,
        height: usize,
        player: &cg_core::Object,
        target_id: cg_core::object::ObjectId,
        target: &cg_core::Object,
        mission_view: &MissionView,
    ) -> Frame {
        let mut out = Frame::new(width.max(1), height.max(1));
        out.blend_table = Some(self.blend_table.clone());
        out.shade_table = self.shade_table.clone();
        let radius = self.target_radius_world(target_id);
        // TADS anchors at object position plus type-record +0x94 - the
        // binder's `(upper_extent + lower_extent) sar 1` vertical center -
        // before backing away by three object radii. Towers otherwise frame
        // only their base or place the camera inside the first slope.
        let target_vertical_offset = self.target_vertical_center(target_id);
        let tads = mfd::tads_camera(
            target.x,
            target.z,
            target.alt,
            target_vertical_offset,
            radius,
            player.x,
            player.z,
            player.alt,
        );
        // Oracle TADS/inset projection scalar DAT_00429882 = 0x1c71c700.
        const TADS_ZOOM_SCALAR: u32 = cg_mission::oracle_angle_degrees(40);
        // Terrain keeps the zero-pitch center reference; the voxel renderer
        // applies TADS pitch through the terrain CA ray-height chain.
        let horizon = out.height as i32 / 2;
        // The shared renderer now uses the oracle object-culler convention
        // directly: yaw zero looks along negative z. The byte-decoded TADS
        // pullback places the camera on the opposite side of the target, so
        // its yaw is consumed without a host-side half-circle compensation.
        let render_yaw = tads.yaw;
        let camera = Camera {
            x: tads.x,
            z: tads.z,
            alt: tads.alt,
            angle: render_yaw,
            roll: 0,
            horizon,
        };
        // Oracle narrow-inset mip bias (byte decode at 004b4f9d..004b4fcf):
        // when the inset viewport is at most half the framebuffer row pitch
        // wide, DAT_004291b0 is replaced by `(quality >> 3) * 3` - exactly
        // 3/8 with shift-first truncation - for the inset render only.
        let base_mip_quality = self.effective_mip_quality();
        let mip_quality = if 2 * width <= self.frame.width {
            (base_mip_quality >> 3) * 3
        } else {
            base_mip_quality
        };
        let params = RenderParams {
            mip_quality,
            negative_mip_cap_quality: self.negative_mip_cap_quality(mip_quality),
            object_fog_distance_cells: self.params.object_fog_distance_cells,
            fov_num: TADS_ZOOM_SCALAR,
            fov_den: 0,
            camera_pitch: tads.pitch as u32,
            cloud_scroll_x: (mission_view.tick as i32).wrapping_mul(1 << 17),
            ..Default::default()
        };
        render_full(
            &mut out,
            &self.terrain,
            &camera,
            &params,
            self.sky.as_ref(),
            self.clouds.as_ref(),
        );

        let (projection_kx, projection_ky) = cg_render::poly::projection_coefficients_zoom(
            out.width as i64,
            out.height as i64,
            TADS_ZOOM_SCALAR,
            0,
        );
        let object_pitch8 = cg_render::camera::presentation_object_pitch_displacement8(
            out.width as i64,
            out.height as i64,
            TADS_ZOOM_SCALAR,
            0,
            0,
            tads.pitch as u32,
        );
        let poly_camera = cg_render::poly::PolyCamera {
            x: tads.x,
            y: tads.alt,
            z: tads.z,
            yaw: render_yaw,
            object_lighting: Some(cg_render::poly::ObjectLighting {
                sun_pitch_angle: self.sun_pitch_angle,
                sun_bearing: self.sun_bearing,
                terrain_scale_bits: self.terrain.scale_bits() as i32,
                terrain_occlusion: Some(self.terrain_occlusion.clone()),
                use_mmx: true,
            }),
            kx: projection_kx,
            ky: projection_ky,
            center_x8: out.width as i64 * 128,
            // Oracle object center arithmetic keeps viewport height in 8.8
            // form (`h<<7`) before adding DAT_00429936. Do not truncate odd
            // inset heights through the integer terrain horizon first.
            center_y8: out.height as i64 * 128 + object_pitch8 as i64,
            shear_pivot_y8: out.height as i64 * 128,
            depth_scale: cg_render::object_depth_scale_normalized(
                out.width as i64,
                out.height as i64,
                TADS_ZOOM_SCALAR,
                0,
                0,
            ),
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        };
        let yaw_cos = cg_render::voxel_cos(render_yaw);
        let yaw_sin = cg_render::voxel_sin(render_yaw);
        let mut draw_order: Vec<(i64, usize)> = Vec::new();
        for (slot_index, binding) in self.object_models.iter().enumerate() {
            let Some(entry) = mission_view.object_by_generation(binding.id) else {
                continue;
            };
            let object = &entry.object;
            if !object.alive
                || !mission_view.binding_matches_type(
                    binding.id.index,
                    binding.type_index,
                    binding.dead_type_index,
                )
            {
                continue;
            }
            let delta_x = cg_render::object_delta32(object.x - poly_camera.x);
            let delta_z = cg_render::object_delta32(object.z - poly_camera.z);
            // Oracle visibility depth is `-dz*cos(yaw) - dx*sin(yaw)`.
            draw_order.push((
                (-(delta_x * yaw_sin + delta_z * yaw_cos)) >> 30,
                slot_index,
            ));
        }
        draw_order.sort_by_key(|&(forward, _)| std::cmp::Reverse(forward));
        // The inset byte chain measures DAT_004299c9 against the backing
        // framebuffer width, not this small offscreen buffer's own width.
        let lod_depth_scale =
            object_lod_depth_scale(TADS_ZOOM_SCALAR, self.frame.width as i64, out.width as i64);
        let view_plane_scale = object_view_plane_scale(TADS_ZOOM_SCALAR, 0);
        for &(_, slot_index) in &draw_order {
            let binding = &self.object_models[slot_index];
            let Some(entry) = mission_view.object_by_generation(binding.id) else {
                continue;
            };
            render_object_binding(
                &mut out,
                binding,
                &entry.object,
                entry.structure_animation_frame,
                &poly_camera,
                mission_view.tick,
                mission_view.wind.strength,
                None,
                entry.ground_ai,
                entry.aircraft_ai,
                mission_view.player_lane_efams(binding.id),
                lod_depth_scale,
                view_plane_scale,
                self.object_range_scale(),
            );
        }

        // Oracle inset rendering is the ordinary scene compositor with only
        // the ownship object hidden. Its object-table plot passes therefore
        // include live ordnance and impact-effect objects; they are not pilot-
        // view overlays. Add that population to the independent TADS frame so
        // cannon tracers and spark/explosion flipbooks are visible at the
        // target while fire is landing.
        let ordnance_objects: Vec<OrdnanceVisualObject> = mission_view
            .objects
            .iter()
            .filter(|entry| {
                let object = &entry.object;
                object.alive
                    && (object.behavior.is_ordnance()
                        || object.behavior == cg_core::object::Behavior::Effect
                        || object.behavior == cg_core::object::Behavior::Debris)
            })
            .map(|entry| {
                let object_index = entry.index;
                let object = &entry.object;
                OrdnanceVisualObject {
                object_index,
                behavior: object.behavior,
                flags: object.flags,
                x: object.x,
                y: object.alt,
                z: object.z,
                vx: object.vx,
                vy: object.vy,
                vz: object.vz,
                age: object.age,
                yaw: object.yaw,
                pitch: object.pitch,
                roll: object.roll,
                damage: object.damage,
                blast_radius: object.blast_radius,
                effect_role: entry.effect_role,
                effect_frame: entry.effect_frame,
                }
            })
            .collect();
        let ordnance_camera = cg_render::effects::OrdnanceProjection::from_poly_camera(&poly_camera);
        let ordnance_assets = OrdnanceVisualAssets {
            rocket_h: self.ordnance_assets.rocket_h.as_deref(),
            rocket_l: self.ordnance_assets.rocket_l.as_deref(),
            bullet: self.ordnance_assets.bullet.as_deref(),
            trail: self.ordnance_assets.trail.as_deref(),
            flare: self.ordnance_assets.flare.as_deref(),
            dirtboom: self.ordnance_assets.dirtboom.as_deref(),
            dust: self.ordnance_assets.dust.as_deref(),
            flames: self.ordnance_assets.flames.as_deref(),
            deb01: self.ordnance_assets.deb01.as_deref(),
            emb01: self.ordnance_assets.emb01.as_deref(),
            airboom: self.ordnance_assets.airboom.as_deref(),
            wetu: self.ordnance_assets.wetu.as_deref(),
            nuke2: self.ordnance_assets.nuke2.as_deref(),
            sparks: self.ordnance_assets.sparks.as_deref(),
            smoke: self.ordnance_assets.smoke.as_deref(),
        };
        let ordnance_scale = (out.width / 384).max(1) as i32;
        draw_ordnance_visual_objects(
            &mut out,
            &poly_camera,
            &ordnance_camera,
            &ordnance_objects,
            &ordnance_assets,
            self.ordnance_colors,
            ordnance_scale,
            lod_depth_scale,
            view_plane_scale,
            self.object_range_scale(),
            None,
        );
        out
    }
}

#[cfg(all(test, feature = "asset-tests"))]
mod tests {
    use super::*;

    fn remote_player_tads_frame(efams: bool) -> Option<Frame> {
        let Some(mut vfs) = crate::session_tests::regression_asset_vfs() else {
            return None;
        };
        let (session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs,
            "C1M1",
            320,
            200,
            None,
            2,
            0,
            &crate::net_client::LobbyModifiers::default(),
        );
        let remote_id = session
            .sim
            .player_slot_object(1)
            .expect("two-player session has a remote pilot");
        let mut mission_view = MissionView::from_sim(&session.sim);
        mission_view.player_slots[1].efams = efams;
        let player = mission_view
            .player_object()
            .expect("local player exists in the view")
            .object
            .clone();
        let target = mission_view
            .object_by_generation(remote_id)
            .expect("remote pilot exists in the view")
            .object
            .clone();
        Some(session.render_tads_frame(96, 64, &player, remote_id, &target, &mission_view))
    }

    #[test]
    fn tads_object_pass_consumes_remote_player_lane_efams() {
        let Some(without_efams) = remote_player_tads_frame(false) else {
            return;
        };
        let with_efams = remote_player_tads_frame(true)
            .expect("assets present for the first TADS EFAMS frame but not its repeat");
        let changed = without_efams
            .pixels
            .iter()
            .zip(&with_efams.pixels)
            .filter(|(before, after)| before != after)
            .count();
        assert!(
            changed > 10,
            "remote lane EFAMS must visibly alter the TADS object pass; changed={changed}"
        );
    }
}
