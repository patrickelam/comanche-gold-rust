use super::*;

/// Oracle `.REC` mission-token bytes: the lowercase four-character mission
/// token copied into the `C3rm` header, zero-padded for defensive callers.
pub(crate) fn oracle_mission_token(stem: &str) -> [u8; 4] {
    let mut token = [0u8; 4];
    for (out, byte) in token.iter_mut().zip(stem.as_bytes().iter().copied().take(4)) {
        *out = byte.to_ascii_lowercase();
    }
    token
}

/// Generation-zero live input at mission construction. The helicopter starts
/// with the keyboard collective lever at the oracle neutral detent and with
/// the lane's initial weapon/targeting-mode state.
pub(crate) fn initial_oracle_generation(
    sim: &cg_core::Sim,
    collective: i32,
) -> cg_core::OracleGenerationInput {
    cg_core::OracleGenerationInput {
        flight: FlightInput {
            collective,
            ..FlightInput::default()
        },
        weapon_class: sim.selected_weapon.index() as u8,
        target_memory_mode: sim.tm_memory_mode,
        target_priority_mode: sim.tm_priority_mode,
        ..cg_core::OracleGenerationInput::default()
    }
}

/// `demo_record_start` for an interactive single-player mission: allocate the
/// in-memory oracle recorder and write generation zero before the first
/// simulation tick. Multiplayer lanes use the packed network input path and
/// do not own a local demo recorder.
pub(crate) fn new_interactive_recorder(
    stem: &str,
    sim: &cg_core::Sim,
    collective: i32,
    camera: u8,
) -> Option<cg_core::OracleDemo> {
    if !sim.player_slots.is_empty() {
        return None;
    }
    let mut demo = cg_core::OracleDemo::new_recording(oracle_mission_token(stem));
    let generation = initial_oracle_generation(sim, collective);
    let tuning = sim
        .flight
        .as_ref()
        .map(|services| services.tuning)
        .unwrap_or_else(cg_core::FlightTuning::oracle);
    let stress = sim
        .player
        .and_then(|id| sim.objects.get(id))
        .map(|player| player.dynamics.stress)
        .unwrap_or(0);
    demo.record_semantic_input_generation(&generation, &tuning, stress, camera);
    Some(demo)
}

impl MissionSession {
    /// Current in-memory recording image. During playback the pump owns the
    /// demo because state-6 consumption writes live camera bytes back into it.
    pub(crate) fn recording_snapshot(&self) -> Option<cg_core::OracleRec> {
        if let Some(pump) = self.replay_pump.as_ref() {
            return Some(pump.demo().recording());
        }
        self.demo_recorder
            .as_ref()
            .map(cg_core::OracleDemo::recording)
    }

    pub(crate) fn recording_available(&self) -> bool {
        self.recording_snapshot()
            .is_some_and(|recording| !recording.frames.is_empty())
    }

    pub(crate) fn playback_active(&self) -> bool {
        self.replay_pump
            .as_ref()
            .is_some_and(|pump| pump.demo().state().is_playback())
    }

    fn recording_active(&self) -> bool {
        if let Some(pump) = self.replay_pump.as_ref() {
            return pump.demo().state().is_recording();
        }
        self.demo_recorder
            .as_ref()
            .is_some_and(|demo| demo.state().is_recording())
    }

    /// Enter playback in a freshly rebuilt mission. RECL/RECP/REVP all share
    /// the oracle ordering of restart first, then conversion of the in-memory
    /// recording into the selected playback state. State 2 installs the
    /// validated initial camera before the first presented frame; state 6
    /// leaves the viewer's camera live.
    pub(crate) fn begin_playback(
        &mut self,
        recording: cg_core::OracleRec,
        mode: cg_core::DemoPlaybackMode,
    ) -> Result<(), cg_core::PlaybackStartError> {
        let demo = cg_core::OracleDemo::start_playback(recording, mode)?;
        if mode == cg_core::DemoPlaybackMode::RecordedCamera {
            if let Some(camera) = demo.initial_camera() {
                self.camera_system.select_mode(camera);
            }
        }
        self.sim.install_oracle_control_latch_seed();
        self.replay_pump = Some(cg_core::OracleReplayPump::new(demo));
        self.demo_recorder = None;
        self.recording_input_backlog = InputBacklog::default();
        self.playback_entered = true;
        self.end_flow = MissionEndFlow::new();
        self.collective = 512;
        self.previous_mapper_collective = 128;
        Ok(())
    }

    /// BAR1 REVP/debrief digit 3: state-6 live-camera playback.
    pub(crate) fn begin_revp_playback(
        &mut self,
        recording: cg_core::OracleRec,
    ) -> Result<(), cg_core::PlaybackStartError> {
        self.begin_playback(recording, cg_core::DemoPlaybackMode::LiveCamera)
    }

    /// TAKE/Alt+T: truncate playback at the current read offset and convert
    /// the demo back to recording without restarting the mission.
    pub(crate) fn takeover_playback(&mut self) -> bool {
        let Some(pump) = self.replay_pump.as_mut() else {
            return false;
        };
        let Some(restore) = pump.takeover() else {
            return false;
        };
        self.playback_entered = true;
        self.collective = restore.neutral_collective_internal;
        self.previous_mapper_collective = restore.neutral_collective_internal / 4;
        if let Some(slot) = cg_core::WeaponSlot::from_index(restore.weapon_class as usize) {
            self.sim.selected_weapon = slot;
        }
        // The oracle ORs byte-7 bits 0xc0 into the live targeting-mode byte
        // and byte-6 bits 0x70 into the live control-feature byte. Playback
        // normally leaves these states already matching the last consumed
        // frame; the explicit OR is still the takeover contract when the cut
        // happens at generation zero or beside a pending ring frame.
        self.sim.tm_memory_mode |= restore.targeting_mode_mask & 0x40 != 0;
        self.sim.tm_priority_mode |= restore.targeting_mode_mask & 0x80 != 0;
        self.altitude_lock_active |= restore.control_feature_mask & 0x10 != 0;
        if let Some(flight) = self.sim.flight.as_mut() {
            flight.tuning.assists.vertical_stabilizer |= restore.control_feature_mask & 0x20 != 0;
            flight.tuning.assists.hover_hold |= restore.control_feature_mask & 0x40 != 0;
        }
        // The oracle restore writes live input-mode state, while this engine
        // may still be carrying the pre-ring constructor seed in its packed
        // control latch until the consumed generation releases. Reflect the
        // restored absolute weapon class and ORed mode bits into that latch
        // as input state; otherwise the seed would immediately mask the
        // takeover restore and the first post-TAKE recording generation
        // would capture the wrong weapon class. Flight axes in the latch are
        // deliberately untouched: the pending ring frame still owns the
        // seamless control transition.
        if let Some(latch) = self.sim.oracle_control_record.as_mut() {
            latch.bytes[7] = (latch.bytes[7] & !0x07)
                | (restore.weapon_class & 0x07)
                | restore.targeting_mode_mask;
            latch.bytes[6] |= restore.control_feature_mask;
        }
        self.recording_input_backlog = InputBacklog::default();
        true
    }

    /// Queue one byte-5 special command produced by live single-player input.
    /// End-of-mission uses the input backlog's front-insertion priority.
    pub(crate) fn queue_recording_command(&mut self, command: cg_core::OracleSpecialCommand) {
        if self.mission_config.player_slot_count == 0 && self.recording_active() {
            self.recording_input_backlog.push_command(command);
        }
    }

    /// Accumulate one live input quantum and, at each twelve-tick generation
    /// boundary, pack and append its post-assist control bytes plus the live
    /// camera mode. Event counts accumulate across the generation; continuous
    /// axes and absolute mode levels are the current boundary sample.
    pub(crate) fn record_live_input_generation(
        &mut self,
        generation: &cg_core::OracleGenerationInput,
        ground: cg_core::GroundControlInput,
    ) {
        if !self.recording_active() {
            return;
        }
        self.recording_input_backlog.edges.absorb(generation);
        if (self.sim.tick + 1) % cg_core::TICKS_PER_INPUT_GENERATION != 0 {
            return;
        }

        let mut generation = *generation;
        let edges = self.recording_input_backlog.edges;
        generation.fire_events = edges.fire_events;
        generation.target_scan_events = edges.target_scan_events;
        generation.waypoint_events = edges.waypoint_events;
        generation.gear_pulse = edges.gear_pulse;
        generation.rotor_pulse = edges.rotor_pulse;
        generation.stores_pulse = edges.stores_pulse;
        generation.target_break = edges.target_break;
        generation.target_memory_scan = edges.target_memory_scan;
        generation.special_command = self.recording_input_backlog.commands.pop_front();

        let tuning = self
            .sim
            .flight
            .as_ref()
            .map(|services| services.tuning)
            .unwrap_or_else(cg_core::FlightTuning::oracle);
        let stress = self
            .sim
            .player
            .and_then(|id| self.sim.objects.get(id))
            .map(|player| player.dynamics.stress)
            .unwrap_or(0);
        let control = if self.sim.player_platform.ground().is_some() {
            cg_core::pack_ground_generation_control(&generation, ground)
        } else {
            cg_core::pack_oracle_generation_control(
                &generation,
                tuning.flight_model,
                &tuning.assists,
                stress,
            )
        };
        let camera = self.camera_system.mode();
        if let Some(pump) = self.replay_pump.as_mut() {
            pump.demo_mut().record_input_generation(control, camera);
        } else if let Some(demo) = self.demo_recorder.as_mut() {
            demo.record_input_generation(control, camera);
        }
        self.recording_input_backlog.edges.clear();
    }

    /// Release any replay generation due into the object-control latch before
    /// integrating this tick. The pump is also polled after TAKE while a
    /// consumed ring frame remains pending.
    pub(crate) fn begin_oracle_replay_tick(&mut self) {
        let live_camera = self.camera_system.mode();
        let applied = self.replay_pump.as_mut().and_then(|pump| {
            if pump.demo().state().is_playback() || pump.has_pending_frame() {
                pump.begin_tick(live_camera)
            } else {
                None
            }
        });
        if let Some(applied) = applied {
            self.sim.merge_oracle_control_frame(&applied.frame.control);
        }
    }

    /// Complete the pump's completed-tick consumption after integration.
    /// State-2 camera installs happen exactly at consumption; state-6 live
    /// camera writeback is performed inside the pump itself.
    pub(crate) fn finish_oracle_replay_tick(&mut self) {
        let live_camera = self.camera_system.mode();
        let mut camera_to_install = None;
        let mut finished = false;
        let mut clear_latch = false;
        if let Some(pump) = self.replay_pump.as_mut() {
            if let cg_core::PlaybackConsumption::Consumed { frame, .. } = pump.end_tick(live_camera) {
                if pump.demo().state() == cg_core::OracleDemoState::PlaybackRecordedCamera {
                    camera_to_install = Some(frame.camera);
                }
            }
            finished = pump.finished();
            clear_latch = pump.demo().state().is_recording() && !pump.has_pending_frame();
        }
        if let Some(camera) = camera_to_install {
            self.camera_system.select_mode(camera);
        }
        if finished {
            // End-of-buffer playback unwinds toward the menu flow in the
            // oracle. Reuse the debrief-exit command so both mission hosts
            // take their ordinary persistence/unwind path.
            self.end_flow.command = MissionEndCommand::Exit;
        }
        if clear_latch {
            // Once TAKE's last ring frame has released, live semantic input
            // owns the lane again. The reimplementation uses the latch only
            // for packed replay input, so remove it rather than letting the
            // final recorded axes mask the pilot's controls forever.
            self.sim.clear_oracle_control_latch();
        }
    }
}
