use super::*;

/// Presentation-only cadence state for unconfirmed thin-client weapon
/// feedback. The local report mirrors the selected vehicle profile's cannon
/// cadence without letting the client decide ammunition, hits, damage, or
/// ordnance. Authoritative cannon state remains the only confirmed outcome.
#[derive(Debug, Default)]
pub(crate) struct FireFeedback {
    cannon_started: bool,
    cannon_tick: i64,
}

impl FireFeedback {
    fn reset(&mut self) {
        self.cannon_started = false;
        self.cannon_tick = 0;
    }

    /// Advance the local cannon-report cadence. The first eligible held
    /// quantum reports immediately, then subsequent reports reuse the same
    /// deterministic vehicle cadence window as authoritative fire
    /// acceptance. Ineligibility or trigger release re-arms the next press.
    fn cannon_report_due(
        &mut self,
        trigger_held: bool,
        eligible: bool,
        vehicle: &cg_core::vehicle::VehicleProfile,
        active_mount: usize,
    ) -> bool {
        if !trigger_held || !eligible {
            self.reset();
            return false;
        }
        if !self.cannon_started {
            self.cannon_started = true;
            self.cannon_tick = 0;
            return true;
        }
        self.cannon_tick += 1;
        cg_core::sim::cannon_fire_cadence_window(vehicle, active_mount, self.cannon_tick)
    }
}

/// Presentation-only WARNLOCK cadence for the thin client. The oracle
/// gate is an absolute 32-tick phase, but the newest coherent replica tick is
/// quantized to network update bursts and may remain unchanged for several
/// displayed quanta. This state therefore detects crossing into each absolute
/// 32-tick phase boundary on the smooth presentation clock: repeated samples
/// cannot overlap voices, burst catches up at most one missed boundary, and
/// clock slew backwards cannot replay a boundary that already fired.
#[derive(Debug, Default)]
pub(crate) struct WarnlockCadence {
    next_tick: Option<i64>,
}

impl WarnlockCadence {
    fn reset(&mut self) {
        self.next_tick = None;
    }

    fn voice_due(&mut self, tick: i64, eligible: bool) -> bool {
        if !eligible {
            self.reset();
            return false;
        }
        if let Some(next_tick) = self.next_tick {
            if tick < next_tick {
                return false;
            }
            // Fire once even if a catch-up batch or recovery jump crossed
            // several boundaries. Re-anchor to the absolute oracle phase
            // after the observed tick rather than emitting a machine-gun
            // burst of missed warning voices.
            self.next_tick = Some((tick.div_euclid(32) + 1) * 32);
            return true;
        }
        if tick.rem_euclid(32) == 0 {
            self.next_tick = Some(tick + 32);
            true
        } else {
            self.next_tick = Some((tick.div_euclid(32) + 1) * 32);
            false
        }
    }
}

impl MissionSession {
    /// Update the oracle rotor/cockpit-state instrument countdown after a
    /// simulation step. The smoothed cockpit channel adjacent to the oracle
    /// countdown remains unidentified, so the host currently supplies zero
    /// for that additive term while using the byte-decoded rotor rail and
    /// threshold. No health channel participates in this state.
    pub(crate) fn update_rotor_instrument(&mut self) {
        if let Some(player) = self.presentation_player_object() {
            self.rotor_instrument_ticks = mfd::rotor_instrument_countdown(
                self.rotor_instrument_ticks,
                player.dynamics.rotor_rail,
                0,
            );
        }
    }

    /// Mark an MFD page rectangle as opaque overlay coverage in GPU mode.
    /// The oracle rotor/damage pages fill their backgrounds with palette byte
    /// zero, which is legitimate black in indexed color but also the GPU
    /// overlay transparency key inside the world aperture.
    pub(crate) fn mark_gpu_overlay_rect_opaque(&mut self, rect: mfd::Rect) {
        if !self.gpu_world_requested() {
            return;
        }
        let width = self.frame.width as i32;
        let height = self.frame.height as i32;
        let clip_left = rect.x.max(0);
        let clip_top = rect.y.max(0);
        let clip_right = (rect.x + rect.w).min(width);
        let clip_bottom = (rect.y + rect.h).min(height);
        if clip_left >= clip_right || clip_top >= clip_bottom {
            return;
        }
        for pixel_y in clip_top..clip_bottom {
            let row = pixel_y as usize * self.frame.width;
            for pixel_x in clip_left..clip_right {
                self.gpu_overlay_coverage[row + pixel_x as usize] = 1;
            }
        }
    }

    /// Play one serialized KDA effect on an independent voice. Trigger
    /// sounds retain the single shared oracle voice; aircraft actuators do
    /// not arbitrate against it.
    pub(crate) fn play_kda_detached(&self, name: &str) {
        if let (Some(audio), Some(bytes)) = (self.audio.as_ref(), self.sound_assets.get(name)) {
            if let Some(decoded) = audio::decode_kda(bytes) {
                audio.play_pcm_detached(decoded.samples, decoded.channels, decoded.rate);
            }
        }
    }

    /// Immediate unconfirmed ownship cannon report for the thin
    /// client. The authoritative constructor deliberately has no spawn-time
    /// mixer sample, so waiting for the replicated cannon-ammunition lane
    /// makes the first audible report arrive only after a server round trip.
    /// This local report follows the selected vehicle's cannon cadence and
    /// uses only replicated eligibility state (selection, live hull,
    /// armament serviceability, nonzero ammunition). It is presentation
    /// prediction only: no ammunition lane is mutated, no ordnance is
    /// spawned, and the server remains the sole decider of whether a shot
    /// actually occurred. Authoritative world updates therefore do not need
    /// to republish the cannon lane for audio in thin-client mode.
    pub(crate) fn service_fire_feedback(&mut self, trigger_held: bool) {
        // Ground platforms never use the unconfirmed feedback voice: their
        // discharge constructors submit the positional direct-fire report
        // per accepted authoritative shot (the oracle mixer submission the
        // helicopter class-0 path lacks), so the correct ownship report
        // already arrives with the world stream. The feedback voice would
        // double every shot - and it is the wrong report besides, since the
        // cadence window and staged sample both come from the aircraft
        // fallback profile rather than the ground roster.
        if self.mission_config.platform.ground().is_some() {
            self.fire_feedback.reset();
            return;
        }
        let Some(view) = self.mp_mission_view.as_ref() else {
            self.fire_feedback.reset();
            return;
        };
        let player_serviceable = view
            .player_object()
            .map(|entry| entry.object.alive && entry.object.dynamics.armament_health > 0)
            .unwrap_or(false);
        let active_cannon_mount = view
            .player_object()
            .map(|entry| usize::from(entry.object.dynamics.active_cannon_mount))
            .unwrap_or(0);
        // Weapon selection is an input edge too. Use the packed local class
        // when present so select-and-fire feedback does not wait for the
        // authoritative lane to round-trip; this remains presentation-only
        // and does not make the selection authoritative.
        let selected_weapon = self.mp_weapon_slot.unwrap_or(view.selected_weapon);
        let eligible = selected_weapon == cg_core::WeaponSlot::Cannon
            && player_serviceable
            && view.weapons.cannon != 0
            && !view.mission_ended;
        if !self.fire_feedback.cannon_report_due(
            trigger_held,
            eligible,
            &self.mission_config.vehicle,
            active_cannon_mount,
        ) {
            return;
        }
        let Some(sample) = audio::ownship_cannon_sample() else {
            return;
        };
        if let Some(audio_device) = self.audio.as_ref() {
            audio_device.play_ownship_cannon_report((*sample).clone());
        }
    }

    /// Consume presentation effects emitted by the sim. This is separate
    /// from `tick` so headless pre-roll paths advance trigger-audio state
    /// exactly like the interactive loop instead of leaving the shared voice
    /// provisionally busy forever.
    pub(crate) fn handle_effects(&mut self) {
        let thin_client = self.mp_mission_view.is_some();
        let effects: Vec<cg_mission::Effect> = if thin_client {
            self.mp_mission_view
                .as_ref()
                .map(|view| view.events.effects.clone())
                .unwrap_or_default()
        } else {
            self.sim.drain_effects()
        };
        for effect in effects {
            match effect {
                cg_mission::Effect::Text { id } => {
                    if let Some(text) = self.inf.as_ref().and_then(|inf| inf.text(id)) {
                        self.message = Some((text.to_string(), 900));
                    }
                    // trig_act_TEXT 00464408 also submits the numbered
                    // confirmation beep (sound 0x29, control 0x6400, rate
                    // 0x10000) through sound_play on an ordinary voice.
                    // Its asset is not part of the trigger preload set, so
                    // playback is best-effort here.
                    if let (Some(audio), Some(bytes)) =
                        (self.audio.as_ref(), self.sound_assets.get("BEEP2.WAV"))
                    {
                        // trig_act_TEXT 00464408 submits sound 0x29 through
                        // sound_play on an ordinary mixer voice at control
                        // 0x6400 and the default rate - an oracle pool voice,
                        // not an unlimited detached stream.
                        if let Some(decoded) = audio::decode_wav(bytes) {
                            let entry = audio::VoiceQueueEntry::new(
                                audio::VoiceSampleRef::Numbered(41),
                                100 << 8,
                                0,
                            );
                            audio.play_oracle_voice_sequence(vec![(entry, decoded)]);
                        }
                    }
                }
                cg_mission::Effect::PlaySound { asset, trigger } => {
                    let name = asset.as_str_lossy();
                    let key = name.to_ascii_uppercase();
                    // The embedded script's fast-with-gear-down advisory
                    // (OCV017) is meaningless on airframes whose gear cannot
                    // retract: the pilot can never act on it. The trigger
                    // evaluation itself is left alone - only the report is
                    // muted for them.
                    if key == "OCV017.WAV" && !self.sim.player_vehicle.retractable_gear {
                        continue;
                    }
                    if trigger {
                        let duration_ticks =
                            match (self.audio.as_ref(), self.sound_assets.get(&key)) {
                                (Some(audio), Some(bytes)) => audio.play_trigger(bytes.clone()),
                                (None, Some(bytes)) => audio::duration_ticks(bytes),
                                (_, None) => None,
                            };
                        if !thin_client {
                            if let Some(triggers) = self.sim.triggers.as_mut() {
                                if let Some(decoded_ticks) = duration_ticks {
                                // The serialized channel started inside
                                // this step's trigger evaluation, which
                                // sees the post-increment mission tick -
                                // the same value the post-step `sim.tick`
                                // reports here.
                                triggers.trigger_sound_started(
                                    serialized_voice_busy_ticks(decoded_ticks),
                                    self.sim.tick,
                                );
                                // Host voice reports are wall-clock audio
                                // state; networked sessions must keep the
                                // deterministic duration deadline instead.
                                if !mp_session_active(&self.active_mp_session) {
                                    triggers.set_trigger_voice_active(true);
                                }
                            } else {
                                triggers.trigger_sound_unplayed();
                            }
                            }
                        }
                        if duration_ticks.is_none() {
                            println!("trigger sound missing/unavailable: {name}");
                        }
                    } else if let (Some(audio), Some(bytes)) =
                        (self.audio.as_ref(), self.sound_assets.get(&key))
                    {
                        audio.play_detached_asset(&key, bytes.clone());
                    } else {
                        println!("sound missing/unavailable: {name}");
                    }
                }
                cg_mission::Effect::FlashHud {
                    slot,
                    duration_ticks,
                } => {
                    println!("hud flash slot {slot} for {duration_ticks} ticks");
                }
                _ => {}
            }
        }
    }

    /// Sound-number table entries consumed by the weapon/lock audio paths.
    fn numbered_sound_asset(sound_number: u8) -> Option<&'static str> {
        match sound_number {
            2 => Some("INSIDE.WAV"),
            4 => Some("WATEREXP.WAV"),
            6 => Some("EXPLODE.WAV"),
            7 => Some("GUN.WAV"),
            8 => Some("GEAR.KDA"),
            9 => Some("DOOR.KDA"),
            10 => Some("TANKBOOM.WAV"),
            17 => Some("HITBYMIS.WAV"),
            12 => Some("CANNON.WAV"),
            13 => Some("WARNTORQ.WAV"),
            14 => Some("WARNLOCK.WAV"),
            18 => Some("MISSILE.WAV"),
            19 => Some("ARTIL.WAV"),
            20 => Some("CPLT029.WAV"),
            21 => Some("BASE012.WAV"),
            37 => Some("COMANCHE.WAV"),
            38 => Some("WING061.WAV"),
            40 => Some("TANK.WAV"),
            _ => None,
        }
    }

    /// Whether an authoritative positional cannon report belongs to the
    /// local player's own aircraft. Ownship fire already has the oracle's
    /// flat centered report (plus thin-client trigger prediction), so the
    /// world-space copy is presentation feedback only for other players.
    fn is_ownship_cannon_report(
        event: &cg_core::sim::PositionalSoundEvent,
        local_player: Option<cg_core::ObjectId>,
        vehicle: &cg_core::VehicleProfile,
    ) -> bool {
        let (sound_number, range_class) = vehicle.cannon_positional_sound();
        event.source.is_some()
            && event.source == local_player
            && event.spec.sound_number == sound_number
            && event.spec.range_class == range_class
    }

    /// Consume direct-fire positional one-shots emitted by constructors.
    /// Distance uses the byte-decoded positional attenuation, bearing pan,
    /// and playback-rate services rather than the flat non-trigger effect path.
    ///
    /// The events arrive as typed presentation data (modern-multiplayer
    /// spec §1): the consume-once drain out of the sim is the caller's
    /// host-boundary concern, so this consumer never touches the sim and a
    /// network replica can feed the same handler.
    pub(crate) fn handle_positional_sound_events(
        &mut self,
        events: &[cg_core::sim::PositionalSoundEvent],
    ) {
        let local_player = self
            .mp_mission_view
            .as_ref()
            .and_then(|view| view.player)
            .or(self.sim.player);
        for event in events {
            if Self::is_ownship_cannon_report(event, local_player, &self.mission_config.vehicle) {
                continue;
            }
            let Some(name) = Self::numbered_sound_asset(event.spec.sound_number) else {
                continue;
            };
            let delta_x = event.x - self.cam.x;
            let delta_z = event.z - self.cam.z;
            let delta_alt = event.alt - self.cam.alt;
            let Some(distance) = audio::positional_distance_octagonal(
                delta_x,
                delta_z,
                delta_alt,
                event.spec.range_class as u32,
            )
            else {
                continue;
            };
            let Some(volume_byte) = audio::positional_volume_byte(
                delta_x,
                delta_z,
                delta_alt,
                event.spec.range_class as u32,
            )
            else {
                continue;
            };
            if volume_byte == 0 {
                continue;
            }
            // FUN_0040db62/0040db7e feed the vector-angle service ECX =
            // cam.x−obj.x and EAX = cam.alt−obj.alt - the oracle's
            // vertical-plane bearing quirk, not the horizontal (dx, dz)
            // pair the distance and volume chain consumes. Signs follow
            // the oracle's camera-minus-object deltas.
            let bearing = cg_core::helicopter_dynamics::oracle_vector_angle(
                (self.cam.x - event.x) as i32,
                (self.cam.alt - event.alt) as i32,
            );
            let pan = audio::positional_pan_byte(bearing, self.cam.angle);
            if let (Some(audio), Some(bytes)) = (self.audio.as_ref(), self.sound_assets.get(name)) {
                // The numbered table mixes WAV members (loader-normalized to
                // mono SAMP) with native SAMP payloads; try both decoders.
                if let Some(decoded) = audio::decode_wav(bytes).or_else(|| audio::decode_kda(bytes))
                {
                    // Positional constructor reports are ordinary oracle mixer
                    // voices, not unlimited independent host streams. Routing
                    // them through the sixteen-voice allocator is especially
                    // important for rapid cannon fire: an equal-volume voice
                    // already playing the same sample is selected and
                    // interrupted instead of stacking another copy.
                    //
                    // Oracle tail 0040dc59..0040dc76 submits the embedded
                    // silence template at the distance-table rate - the
                    // speed-of-sound delay - then queues the real sample at
                    // the pitch rate. `0040db7e` reports pitch 0; the
                    // `0040db62` SAR-pitch draw is not yet carried by the sim
                    // event, so those reports currently play at the oracle
                    // default rate.
                    let entries = audio::positional_one_shot_entries(
                        event.spec.sound_number,
                        ((volume_byte as u16) << 8) | pan as u16,
                        audio::positional_rate_q16(distance),
                        0,
                    );
                    let delay = audio::DecodedSample {
                        samples: vec![0.0; audio::ARTILLERY_GAP_FRAMES],
                        channels: 1,
                        rate: audio::ARTILLERY_GAP_RATE,
                    };
                    audio.play_oracle_voice_sequence(vec![
                        (entries[0], delay),
                        (entries[1], decoded),
                    ]);
                }
            }
        }
    }

    /// Resolve and consume constructor direct-voice reports. Sample decoding
    /// happens at the host boundary; cg-core carries only the byte-decoded
    /// event identity, preserving simulation independence from asset bytes.
    ///
    /// Like [`MissionSession::handle_positional_sound_events`], the events
    /// are typed presentation data drained once by the caller.
    pub(crate) fn handle_direct_voice_events(
        &mut self,
        events: &[cg_core::sim::DirectVoiceEvent],
    ) {
        for event in events {
            match event {
                cg_core::sim::DirectVoiceEvent::ArtilleryLaunchReport => {
                    let entries = audio::artillery_launch_report_entries();
                    let mut sequence = Vec::with_capacity(entries.len());
                    let mut complete = true;
                    for entry in entries {
                        let decoded = match entry.sample {
                            audio::VoiceSampleRef::EmbeddedArtilleryGap => {
                                Some(audio::DecodedSample {
                                    samples: vec![0.0; audio::ARTILLERY_GAP_FRAMES],
                                    channels: 1,
                                    rate: audio::ARTILLERY_GAP_RATE,
                                })
                            }
                            audio::VoiceSampleRef::Numbered(number) => {
                                Self::numbered_sound_asset(number)
                                    .and_then(|name| self.sound_assets.get(name))
                                    .and_then(|bytes| audio::decode_wav(bytes))
                            }
                            audio::VoiceSampleRef::Invalid => None,
                        };
                        let Some(decoded) = decoded else {
                            complete = false;
                            break;
                        };
                        sequence.push((entry, decoded));
                    }
                    if complete {
                        if let Some(audio) = self.audio.as_ref() {
                            audio.play_oracle_voice_sequence(sequence);
                        }
                    }
                }
                cg_core::sim::DirectVoiceEvent::WingmanHandoffAcknowledge => {
                    let decoded = Self::numbered_sound_asset(38)
                        .and_then(|name| self.sound_assets.get(name))
                        .and_then(|bytes| audio::decode_wav(bytes));
                    if let (Some(audio), Some(decoded)) = (self.audio.as_ref(), decoded) {
                        // Class-5 acceptance calls the direct sound service
                        // with eax=0x26 and cl=0x20/ch=0xc0 - packed oracle
                        // control 0xc020 at the default playback rate.
                        let entry = audio::VoiceQueueEntry::new(
                            audio::VoiceSampleRef::Numbered(38),
                            (192 << 8) | 32,
                            0,
                        );
                        audio.play_oracle_voice_sequence(vec![(entry, decoded)]);
                    }
                }
            }
        }
    }

    /// Persistent positional-loop scanner for constructor-bound ordnance.
    /// Voices are keyed by packed object key and sample identity, updated in
    /// place while the object lives, and stopped when the binding or object
    /// disappears. Range attenuation, scanner bearing, and the radial-rate
    /// chain follow oracle scanner 004b2978 byte-for-byte.
    ///
    /// All simulation state arrives through the typed `MissionView`: the
    /// loop-binding table, strict-generation object resolution, and player
    /// velocity are exactly the channels a network replica must mirror.
    pub(crate) fn update_object_sound_loops(&mut self, mission_view: &MissionView) {
        let loops: Vec<(u64, cg_core::ObjectSoundLoop)> = mission_view
            .object_sound_loops
            .iter()
            .map(|(&key, &spec)| (key, spec))
            .collect();
        let mut live_keys = std::collections::HashSet::new();
        for (key, spec) in loops {
            if spec.range_class == 0 {
                continue;
            }
            let index = (key >> 32) as u32;
            let generation = key as u32;
            let id = cg_core::object::ObjectId { index, generation };
            // `objects.get` resolves by slot index alone - the oracle has
            // no generations. A dead ordnance object's slot is commonly
            // re-occupied by the kill's own fire/smoke/debris/wreck
            // constructors, so the binding must verify the occupant is
            // still the exact generation that owns the loop. Without this
            // check a reused slot keeps MISSILE.WAV droning at the wreck.
            let Some(entry) = mission_view.object(id.index) else {
                continue;
            };
            let object = &entry.object;
            if !object.alive || object.generation != generation {
                continue;
            }
            let Some(volume_byte) = audio::positional_volume_byte(
                object.x - self.cam.x,
                object.z - self.cam.z,
                object.alt - self.cam.alt,
                spec.range_class as u32,
            ) else {
                continue;
            };
            // Scanner 004b2978 passes camera-minus-object deltas to the
            // vector-angle service (x in ECX, z in EAX). This same bearing
            // drives both the pan byte and the Doppler sine/cosine index.
            let scanner_bearing = cg_core::helicopter_dynamics::oracle_vector_angle(
                (self.cam.x - object.x) as i32,
                (self.cam.z - object.z) as i32,
            );
            // Player-driven ground vehicles are an extension case the stock
            // scanner never faced: most of their first-person cameras sit
            // exactly above the hull origin, making the horizontal bearing
            // degenerate and its pan byte spuriously yaw-dependent. Center
            // that one loop; every remote/stock object keeps the byte-exact
            // positional scanner pan.
            let local_ground_player = mission_view.player == Some(id)
                && object.behavior == cg_core::object::Behavior::Vehicle;
            let pan = if local_ground_player {
                0
            } else {
                audio::positional_pan_byte(scanner_bearing, self.cam.angle)
            };
            // Oracle cockpit camera velocity lanes DAT_004b3b8c/90 are
            // copies of the tracked aircraft's horizontal velocities.
            // The scanner multiplies object-minus-camera horizontal
            // velocity by the bearing sine/cosine table entries, sums the
            // signed high32 halves, triples and arithmetic-shifts by five,
            // then adds the object's base pitch as one absolute 16.16
            // mixer rate. There is deliberately no physical speed-of-sound
            // constant, vertical-velocity term, clamp, or floating-point
            // radial approximation.
            let (camera_vx, camera_vz) = mission_view
                .player_object()
                .map(|entry| (entry.object.vx as i32, entry.object.vz as i32))
                .unwrap_or((0, 0));
            let rate_q16 = audio::object_loop_doppler_rate_q16(
                spec.base_pitch,
                scanner_bearing,
                object.vx as i32,
                object.vz as i32,
                camera_vx,
                camera_vz,
            );
            if !audio::object_loop_doppler_rate_accepted(rate_q16) {
                continue;
            }
            live_keys.insert(key);

            // A persistent object binding whose sample number changed - or
            // whose oracle mixer slot was stolen by a higher-priority
            // allocation - is broken and immediately reallocated in the same
            // scanner pass.
            let sample = audio::VoiceSampleRef::Numbered(spec.sound_number);
            let control = ((volume_byte as u16) << 8) | pan as u16;
            let mut binding_valid = false;
            if let Some((sound_number, voice_index, _)) = self.object_loop_voices.get(&key) {
                binding_valid = *sound_number == spec.sound_number
                    && self.audio.as_ref().is_some_and(|audio| {
                        audio.oracle_loop_binding_matches(*voice_index, sample)
                    });
            }
            if !binding_valid {
                if let Some((old_sound_number, voice_index, _)) =
                    self.object_loop_voices.remove(&key)
                {
                    if let Some(audio) = self.audio.as_ref() {
                        audio.release_oracle_loop_voice(
                            voice_index,
                            audio::VoiceSampleRef::Numbered(old_sound_number),
                        );
                    }
                }
                let Some(name) = Self::numbered_sound_asset(spec.sound_number) else {
                    continue;
                };
                let decoded = self
                    .sound_assets
                    .get(name)
                    .and_then(|bytes| audio::decode_wav(bytes));
                let voice = decoded.and_then(|decoded| {
                    let entry = audio::VoiceQueueEntry::new(sample, control, rate_q16 as u32);
                    self.audio.as_ref()?.play_oracle_mixer_loop(entry, decoded)
                });
                if let Some((voice_index, control_state)) = voice {
                    self.object_loop_voices
                        .insert(key, (spec.sound_number, voice_index, control_state));
                }
            }
            if let Some((_, voice_index, control_state)) = self.object_loop_voices.get(&key) {
                control_state.store(control, std::sync::atomic::Ordering::Relaxed);
                if let Some(audio) = self.audio.as_ref() {
                    audio.set_object_loop_voice_state(*voice_index, volume_byte, rate_q16 as u32);
                }
            }
        }
        let stale_keys: Vec<u64> = self
            .object_loop_voices
            .keys()
            .copied()
            .filter(|key| !live_keys.contains(key))
            .collect();
        for key in stale_keys {
            if let Some((sound_number, voice_index, _)) = self.object_loop_voices.remove(&key) {
                if let Some(audio) = self.audio.as_ref() {
                    audio.release_oracle_loop_voice(
                        voice_index,
                        audio::VoiceSampleRef::Numbered(sound_number),
                    );
                }
            }
        }
    }

    /// Byte-decoded cockpit lock warning: while the player paint byte is
    /// nonzero, WARNLOCK.WAV is an independent direct voice once every 32
    /// update ticks. It is neither positional nor trigger/instructor audio.
    /// A destroyed airframe keeps `alive` for the death-cam wreck but has
    /// no cockpit - the warning gates on hull as well as the slot flag.
    /// Typed-view form: paint byte, player hull liveness, and tick are all
    /// presentation snapshot channels.
    pub(crate) fn update_lock_warning_audio(&mut self, mission_view: &MissionView) {
        let Some(player_id) = mission_view.player else {
            self.warnlock_cadence.reset();
            return;
        };
        let alive = mission_view
            .object_by_generation(player_id)
            .map(|entry| entry.object.alive && entry.object.hull > 0)
            .unwrap_or(false);
        let paint_timer = mission_view.object(player_id.index).map(|e| e.paint).unwrap_or(0);
        let eligible = player_id.index < 10 && alive && paint_timer != 0;
        let due = if let Some(clock_tick) = mission_view.presentation_clock_tick {
            self.warnlock_cadence.voice_due(clock_tick, eligible)
        } else {
            self.warnlock_cadence.reset();
            audio::warnlock_voice_due(mission_view.tick, player_id.index, alive, paint_timer)
        };
        if !due {
            return;
        }
        if let (Some(audio), Some(bytes)) =
            (self.audio.as_ref(), self.sound_assets.get("WARNLOCK.WAV"))
        {
            audio.play_detached(bytes.clone());
        }
    }

    /// Cockpit torque warning: while the byte-decoded gauge warning channel
    /// is active, WARNTORQ.WAV repeats as an independent direct voice. The
    /// oracle's `sound_play` call site for sound 13 is not yet byte-decoded
    /// ([OPEN] in damage-model-spec §7.3), so the trigger condition anchors
    /// on the channel that is decoded: the `004afcae` torque gauge flashes
    /// its warning colour while stress exceeds 0x1db, and the voice agrees
    /// with the indication the pilot sees. The 32-tick repetition phase
    /// borrows the warnlock cadence shape as a host choice pending byte
    /// evidence; it is quantum-burst-safe in thin-client mode for the same
    /// reason. Hull gating mirrors the lock warning - a wreck has no
    /// cockpit.
    ///
    /// Ownship-only by construction: the inputs are the presentation
    /// snapshot's local player object, which is the replicated own lane in
    /// thin-client mode, so one player's overtorque can never voice on a
    /// peer. Nothing about this warning is transmitted; the server only
    /// replicates honest per-lane stress state.
    pub(crate) fn update_torque_warning_audio(&mut self, mission_view: &MissionView) {
        let Some(entry) = mission_view.player_object() else {
            self.warntorq_cadence.reset();
            return;
        };
        let object = &entry.object;
        let eligible = audio::torque_warning_eligible(object.alive, object.hull, object.dynamics.stress);
        let due = if let Some(clock_tick) = mission_view.presentation_clock_tick {
            self.warntorq_cadence.voice_due(clock_tick, eligible)
        } else {
            self.warntorq_cadence.reset();
            audio::warntorq_voice_due(
                mission_view.tick,
                object.alive,
                object.hull,
                object.dynamics.stress,
            )
        };
        if !due {
            return;
        }
        // Diagnostics for the multiplayer audience investigation: the stress
        // physics ceiling sits near 462, so any fire at all - and especially
        // the stress value, collective, and rotor lanes observed - is the
        // decisive evidence for whether client-predicted stress diverges
        // from the authoritative integration.
        eprintln!(
            "warntorq fire: tick={} stress={} collective_eff={} rotor_out={:#x} torque_inputs obj={}/{} alive={} hull={}",
            mission_view.tick,
            object.dynamics.stress,
            object.dynamics.collective_eff,
            object.dynamics.rotor_out,
            entry.index,
            entry.generation,
            object.alive,
            object.hull,
        );
        if let (Some(audio), Some(bytes)) =
            (self.audio.as_ref(), self.sound_assets.get("WARNTORQ.WAV"))
        {
            audio.play_detached(bytes.clone());
        }
    }

    /// Consume effects for headless replay without depending on wall-clock
    /// audio playback. Trigger-voice ownership still follows the oracle's
    /// single-voice arbitration, but the busy interval is derived entirely
    /// from deterministic asset decode lengths. The third return lane carries
    /// the asset names of consumed trigger PLAY/TEXT sounds so replay tracing
    /// can surface them as `audio_event` rows.
    pub(crate) fn handle_effects_deterministic(
        &mut self,
    ) -> (
        Vec<cg_core::sim::PositionalSoundEvent>,
        Vec<cg_core::sim::DirectVoiceEvent>,
        Vec<TriggerSoundRow>,
    ) {
        // Positional constructor events and direct-voice reports are
        // presentation-only. Drain them in headless replay too so the
        // per-tick channels cannot accumulate.
        let positional = self.sim.drain_positional_sound_events();
        let direct = self.sim.drain_direct_voice_events();
        let mut trigger_sounds = Vec::new();
        for effect in self.sim.drain_effects() {
            match effect {
                cg_mission::Effect::Text { id } => {
                    if let Some(text) = self.inf.as_ref().and_then(|inf| inf.text(id)) {
                        self.message = Some((text.to_string(), 900));
                    }
                    // trig_act_TEXT 00464408 submits sound number 0x29
                    // (beep2.wav) through sound_play unconditionally; the
                    // oracle capture records it as a sound_play row with
                    // sound_number 41.
                    trigger_sounds.push(TriggerSoundRow::Numbered(41));
                }
                cg_mission::Effect::PlaySound {
                    asset,
                    trigger: true,
                } => {
                    trigger_sounds.push(TriggerSoundRow::Serialized(asset.as_str_lossy()));
                    let key = asset.as_str_lossy().to_ascii_uppercase();
                    let duration_ticks = self
                        .sound_assets
                        .get(&key)
                        .and_then(|bytes| audio::duration_ticks(bytes));
                    if let Some(triggers) = self.sim.triggers.as_mut() {
                        if let Some(decoded_ticks) = duration_ticks {
                            // The PLAY latched inside this step's trigger
                            // evaluation, which sees the post-increment
                            // mission tick - the same value the post-step
                            // `sim.tick` reports here.
                            triggers.trigger_sound_started(
                                serialized_voice_busy_ticks(decoded_ticks),
                                self.sim.tick,
                            );
                            triggers.clear_trigger_voice_host_report();
                        } else {
                            triggers.trigger_sound_unplayed();
                        }
                    }
                }
                _ => {}
            }
        }
        (positional, direct, trigger_sounds)
    }

    /// Attach render assemblies to destruction replacement objects created
    /// after mission load. COLL/TIPS spawn a separate ground-aligned object
    /// using the adjacent dead type; oracle slot reuse means bindings must be
    /// tracked by the slot's current type, not just by original POS handles.
    pub(crate) fn sync_dynamic_object_render_bindings(&mut self) {
        sync_dynamic_object_render_bindings_into(
            &self.sim,
            &mut self.object_models,
            &self.dead_object_templates,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{FireFeedback, MissionSession, WarnlockCadence};

    #[test]
    fn ownship_cannon_report_filter_preserves_remote_and_npc_reports() {
        let local = cg_core::ObjectId { index: 0, generation: 1 };
        let remote = cg_core::ObjectId { index: 1, generation: 1 };
        let vehicle = cg_core::VehicleProfile::COMANCHE;
        let event = cg_core::PositionalSoundEvent {
            spec: cg_core::PositionalSoundSpec { sound_number: 12, range_class: 2 },
            x: 0,
            z: 0,
            alt: 0,
            source: Some(local),
        };
        assert!(MissionSession::is_ownship_cannon_report(&event, Some(local), &vehicle));
        assert!(!MissionSession::is_ownship_cannon_report(
            &cg_core::PositionalSoundEvent { source: Some(remote), ..event },
            Some(local),
            &vehicle,
        ));
        assert!(!MissionSession::is_ownship_cannon_report(
            &cg_core::PositionalSoundEvent { source: None, ..event },
            Some(local),
            &vehicle,
        ));
        assert!(!MissionSession::is_ownship_cannon_report(
            &cg_core::PositionalSoundEvent {
                spec: cg_core::PositionalSoundSpec { sound_number: 6, range_class: 0 },
                ..event
            },
            Some(local),
            &vehicle,
        ));

        let gun_vehicle = cg_core::VehicleProfile {
            cannon_sound: "GUN.WAV",
            ..cg_core::VehicleProfile::COMANCHE
        };
        let gun_event = cg_core::PositionalSoundEvent {
            spec: cg_core::PositionalSoundSpec { sound_number: 7, range_class: 2 },
            ..event
        };
        assert!(MissionSession::is_ownship_cannon_report(&gun_event, Some(local), &gun_vehicle));
    }

    #[test]
    fn cannon_feedback_reports_immediately_then_every_eighth_quantum() {
        let mut feedback = FireFeedback::default();
        let vehicle = cg_core::vehicle::VehicleProfile::COMANCHE;
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
        for _ in 0..7 {
            assert!(!feedback.cannon_report_due(true, true, &vehicle, 0));
        }
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
    }

    #[test]
    fn cannon_feedback_rearms_after_release_or_ineligibility() {
        let mut feedback = FireFeedback::default();
        let vehicle = cg_core::vehicle::VehicleProfile::COMANCHE;
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
        assert!(!feedback.cannon_report_due(true, true, &vehicle, 0));
        assert!(!feedback.cannon_report_due(false, true, &vehicle, 0));
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
        assert!(!feedback.cannon_report_due(true, false, &vehicle, 0));
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
    }

    #[test]
    fn cannon_feedback_uses_fast_multi_mount_vehicle_cadence() {
        let mut feedback = FireFeedback::default();
        let vehicle = cg_aircraft::gazelle::profile();
        assert!(feedback.cannon_report_due(true, true, &vehicle, 0));
        // The Gazelle's twin 4x cannons are phase-staggered by half a
        // window, so one mount or the other reaches a cadence boundary on
        // every subsequent quantum.
        for quantum in 0..8 {
            assert!(
                feedback.cannon_report_due(true, true, &vehicle, 0),
                "quantum {quantum} should carry a cannon report"
            );
        }
    }

    #[test]
    fn warnlock_presentation_cadence_deduplicates_repeated_burst_samples() {
        let mut cadence = WarnlockCadence::default();
        assert!(!cadence.voice_due(30, true));
        assert!(!cadence.voice_due(30, true));
        // A coherent update burst can jump directly from 30 to 36. The
        // crossed tick-32 boundary fires once, then repeated samples of the
        // same final tick cannot overlap additional voices in later quanta.
        assert!(cadence.voice_due(36, true));
        for _ in 0..6 {
            assert!(!cadence.voice_due(36, true));
        }
        assert!(!cadence.voice_due(42, true));
    }

    #[test]
    fn warnlock_presentation_cadence_preserves_absolute_32_tick_phase() {
        let mut cadence = WarnlockCadence::default();
        assert!(cadence.voice_due(0, true));
        for tick in 1..32 {
            assert!(!cadence.voice_due(tick, true), "unexpected voice at tick {tick}");
        }
        assert!(cadence.voice_due(32, true));
        // Revisiting a boundary after fractional-clock backward slew must not
        // replay the voice.
        assert!(!cadence.voice_due(31, true));
        assert!(!cadence.voice_due(32, true));
        assert!(cadence.voice_due(64, true));
    }

    #[test]
    fn warnlock_presentation_cadence_large_recovery_jump_fires_once() {
        let mut cadence = WarnlockCadence::default();
        assert!(!cadence.voice_due(1, true));
        assert!(cadence.voice_due(100, true));
        assert!(!cadence.voice_due(101, true));
        assert!(!cadence.voice_due(127, true));
        assert!(cadence.voice_due(128, true));
    }

    #[test]
    fn warnlock_presentation_cadence_rearms_when_lock_clears() {
        let mut cadence = WarnlockCadence::default();
        assert!(!cadence.voice_due(1, true));
        assert!(!cadence.voice_due(20, false));
        // If the pre-clear next boundary survived, tick 33 would immediately
        // be late and fire off-phase. Resetting re-anchors to boundary 64.
        assert!(!cadence.voice_due(33, true));
        assert!(!cadence.voice_due(63, true));
        assert!(cadence.voice_due(64, true));
    }
}
