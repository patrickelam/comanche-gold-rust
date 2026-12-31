use crate::{audio, music_audio};
use rodio::Source as _;

pub(super) struct MissionAudio {
    _stream: rodio::OutputStream,
    handle: rodio::OutputStreamHandle,
    /// One host channel backing the oracle's single trigger-audio allocation.
    /// The runtime decides when it is free; this sink is never used as a FIFO
    /// arbitration mechanism.
    trigger_sink: rodio::Sink,
    /// Independent continuous MIDI music bus. Kept separate from the trigger
    /// allocation and detached effect voices so music never participates in
    /// trigger arbitration or rotor-loop gain control.
    music_sink: Option<rodio::Sink>,
    /// Logical oracle sixteen-voice allocator used by direct reports that
    /// require exact interrupt and per-voice sequential queue behavior.
    voice_pool: std::cell::RefCell<audio::OracleMixerVoices>,
    /// Rodio backing sinks for allocated oracle mixer voices. A voice-slot
    /// victim is stopped before replacement; each live sink plays one
    /// `OracleChainSource` whose segment queue is the physical counterpart
    /// of that voice's oracle sample ring.
    voice_sinks: std::cell::RefCell<std::collections::HashMap<usize, rodio::Sink>>,
    /// Physical chain state behind each live oracle voice sink, paired with
    /// the completion count the logical mirror has already consumed. The
    /// chain source increments `completed` exactly when each segment's final
    /// output frame is emitted, so the logical ring pops entries at their
    /// individual physical boundaries like the oracle mixer drain.
    voice_chains: std::cell::RefCell<
        std::collections::HashMap<
            usize,
            (
                std::sync::Arc<std::sync::Mutex<audio::OracleChainShared>>,
                u64,
            ),
        >,
    >,
    /// Shared sound-effects mixer state. Logical oracle voice entries retain
    /// their unscaled positional control bytes for allocation/activity; the
    /// physical sources consult this state when rendering amplitude.
    mixer: std::sync::Arc<audio::SharedSfxMixer>,
    /// Last observed ownship cannon-rounds level; `None` until the first
    /// published interactive sample establishes the baseline.
    ownship_cannon_level: std::cell::Cell<Option<i64>>,
}

impl MissionAudio {
    pub(super) fn new() -> Option<Self> {
        let (stream, handle) = rodio::OutputStream::try_default()
            .map_err(|error| eprintln!("mission audio output stream unavailable: {error}"))
            .ok()?;
        let trigger_sink = rodio::Sink::try_new(&handle)
            .map_err(|error| eprintln!("mission audio sink unavailable: {error}"))
            .ok()?;
        let mixer = std::sync::Arc::new(audio::SharedSfxMixer::default());
        // Oracle trigger voice parameter 0xc000: centred control/pan byte 0,
        // volume byte 0xc0. The audible sink scalar is the oracle mixer's
        // centered output coefficient after sound-preference scaling, not the
        // raw byte divided by 0xff.
        trigger_sink.set_volume(mixer.output_center_gain(49152, audio::SfxCategory::Speech));
        Some(MissionAudio {
            _stream: stream,
            handle,
            trigger_sink,
            music_sink: None,
            voice_pool: std::cell::RefCell::new(audio::OracleMixerVoices::default()),
            voice_sinks: std::cell::RefCell::new(std::collections::HashMap::new()),
            voice_chains: std::cell::RefCell::new(std::collections::HashMap::new()),
            mixer,
            ownship_cannon_level: std::cell::Cell::new(None),
        })
    }

    /// Replace the shared digitized-sound mixer state. Live object loops read
    /// the shared state on their next output frame. Fixed chain segments keep
    /// their commit-time category control scaling (matching the oracle mixer's
    /// commit-oriented voice patching), while the post-chain oracle G master
    /// remains dynamic through the shared mixer. The trigger sink is a
    /// persistent host channel and is refreshed immediately.
    pub(super) fn set_sfx_mixer(&self, mixer: audio::SfxMixer) {
        self.mixer.store(mixer);
        self.trigger_sink.set_volume(
            self.mixer
                .output_center_gain(49152, audio::SfxCategory::Speech),
        );
    }

    /// Adjust the independent in-game MIDI music bus. This is the oracle's
    /// Windows-synth-line gain analogue; it is deliberately not part of the
    /// digitized sixteen-voice mixer. Oracle zero pauses the stream rather
    /// than merely rendering silence, so the playlist position resumes where
    /// it stopped when M becomes nonzero.
    pub(super) fn set_music_volume(&self, gain: f32) {
        if let Some(sink) = self.music_sink.as_ref() {
            let gain = gain.clamp(0.0, 1.0);
            sink.set_volume(gain);
            if gain == 0.0 {
                sink.pause();
            } else {
                sink.play();
            }
        }
    }

    /// Attach the continuous synthesizer source to its own sink. The source is
    /// infinite and emits silence until the mission music driver activates a
    /// playlist slot; sink volume is the configured independent music-bus gain.
    pub(super) fn install_music(&mut self, driver: &music_audio::MidiMusicDriver) -> bool {
        if self.music_sink.is_some() {
            return true;
        }
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            return false;
        };
        sink.set_volume(driver.volume());
        if driver.volume() == 0.0 {
            sink.pause();
        }
        sink.append(driver.source());
        self.music_sink = Some(sink);
        true
    }

    /// Independent non-trigger effect voice (weapon fire, explosions) at the
    /// full centered oracle control volume. The output scalar is computed
    /// through the oracle mixer chain after the shared sound-preference and
    /// category scaling; it is not a raw linear byte normalization.
    pub(super) fn play_detached(&self, bytes: Vec<u8>) {
        self.play_detached_oracle(bytes, u8::MAX, audio::SfxCategory::Effects);
    }

    /// Independent non-trigger voice whose source category is recovered from
    /// its asset identity when the numbered-sound table is not available.
    pub(super) fn play_detached_asset(&self, name: &str, bytes: Vec<u8>) {
        self.play_detached_oracle(bytes, u8::MAX, audio::SfxCategory::for_asset_name(name));
    }

    /// Independent non-trigger voice with an oracle control-volume byte and
    /// source category. Pan byte zero is the centered mono prototype path.
    pub(super) fn play_detached_oracle(
        &self,
        bytes: Vec<u8>,
        volume_byte: u8,
        category: audio::SfxCategory,
    ) {
        let control = (volume_byte as u16) << 8;
        self.play_detached_gain(bytes, self.mixer.output_center_gain(control, category));
    }

    /// Independent non-trigger effect voice with a scalar mixer gain. This
    /// low-level escape hatch is retained for prototype paths whose oracle
    /// packed-control provenance is not yet decoded; new callers should use
    /// `play_detached_oracle` so scaling remains in oracle control-byte domain.
    pub(super) fn play_detached_gain(&self, bytes: Vec<u8>, gain: f32) {
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            return;
        };
        let cursor = std::io::Cursor::new(bytes);
        let Ok(decoder) = rodio::Decoder::new(cursor) else {
            return;
        };
        sink.set_volume(gain.clamp(0.0, 1.0));
        sink.append(decoder);
        sink.detach();
    }

    /// Whether the host trigger channel still has audible or queued sample
    /// data - the closest rodio analogue of the oracle's mixer-voice scan.
    pub(super) fn trigger_voice_active(&self) -> bool {
        !self.trigger_sink.empty()
    }

    /// Start a serialized trigger sound and return its duration in fixed
    /// 60 Hz sim ticks. The runtime owns deferral; this channel only reports
    /// how long the emitted sample occupies the logical oracle voice.
    pub(super) fn play_trigger(&self, bytes: Vec<u8>) -> Option<i64> {
        let cursor = std::io::Cursor::new(bytes);
        let decoder = rodio::Decoder::new(cursor).ok()?;
        let duration = decoder.total_duration()?;
        self.trigger_sink.append(decoder);
        self.trigger_sink.play();
        let ticks = (duration.as_secs_f64() * cg_core::TICK_HZ as f64).ceil() as i64;
        Some(ticks.max(1))
    }

    /// Advance logical voice state by the physical chain completion signal.
    /// The oracle mixer drain pops exactly one ring entry when a sample's
    /// position counter terminates and commits the next sample in the same
    /// output pass; the host chain source records each segment completion at
    /// its final output frame, so each unconsumed completion pops one
    /// logical entry here. Commit-side activity mirrors the oracle's packed
    /// volume byte update in `00401ded`.
    fn refresh_oracle_voice_activity(&self) {
        let mut pool = self.voice_pool.borrow_mut();
        let mut sinks = self.voice_sinks.borrow_mut();
        let mut chains = self.voice_chains.borrow_mut();
        for index in 0..audio::ORACLE_MIXER_VOICE_COUNT {
            let physically_active = sinks.get(&index).is_some_and(|sink| !sink.empty());
            if !physically_active {
                // Retire the finished sink as well as the logical mirror so
                // dead rodio sinks cannot accumulate behind reused slots.
                sinks.remove(&index);
                pool.voice_mut(index).retire_physical_chain();
                pool.set_activity(index, 0);
                chains.remove(&index);
                continue;
            }
            let Some((shared, consumed)) = chains.get_mut(&index) else {
                continue;
            };
            let completed = shared.lock().unwrap().completed;
            while *consumed < completed {
                *consumed += 1;
                match pool.voice_mut(index).finish_current() {
                    audio::VoiceQueueAdvance::Next(entry)
                    | audio::VoiceQueueAdvance::RestartedLoop(entry) => {
                        pool.set_activity(index, entry.volume());
                    }
                    audio::VoiceQueueAdvance::Idle => {
                        pool.set_activity(index, 0);
                    }
                }
            }
            if pool.activity(index) == 0 {
                if let Some(entry) = pool.voice(index).active() {
                    pool.set_activity(index, entry.volume());
                }
            }
        }
    }

    /// Advance logical oracle voice state at the host frame boundary, then
    /// service the ownship cannon fire report. The service runs ahead of the
    /// simulation quantum in the interactive loop, so a shot accepted during
    /// the previous tick is voiced here with one host-tick latency.
    pub(super) fn service_oracle_voice_activity(&self) {
        self.refresh_oracle_voice_activity();
        self.service_ownship_fire_report();
    }

    /// Ownship cannon fire report. The byte-decoded player class-0
    /// constructor submits nothing to the digitized mixer (its noise byte
    /// feeds the force-feedback latch), so the interactive host derives
    /// fire from the public cannon-rounds lane republished by the sim
    /// sampler. Any decrease is one accepted shot. The report is an
    /// independent overlapping voice at full centered control volume - a
    /// flat ownship voice, not a world-positioned attenuation. Without a
    /// staged asset (no interactive asset pass, or CANNON.WAV missing) the
    /// report stays silent exactly as before.
    fn service_ownship_fire_report(&self) {
        let level = audio::ownship_cannon_rounds();
        let previous = self.ownship_cannon_level.replace(level);
        let (Some(level), Some(previous)) = (level, previous) else {
            return;
        };
        if !audio::ownship_cannon_shot(previous, level) {
            return;
        }
        let Some(sample) = audio::ownship_cannon_sample() else {
            return;
        };
        self.play_ownship_cannon_report((*sample).clone());
    }

    /// Apply the current activity byte and playback rate to a persistent
    /// object-loop voice without exposing the mixer or sink bookkeeping.
    pub(super) fn set_object_loop_voice_state(
        &self,
        voice_index: usize,
        volume_byte: u8,
        rate_q16: u32,
    ) {
        self.voice_pool
            .borrow_mut()
            .set_activity(voice_index, volume_byte);
        if let Some(sink) = self.voice_sinks.borrow().get(&voice_index) {
            sink.set_speed((rate_q16 as f32 / (1 << 16) as f32).max(0.000_001));
            sink.play();
        }
    }

    /// Convert one decoded asset into a physical oracle chain segment. Mono
    /// inputs step through the byte-exact oracle position machine inside the
    /// chain source; stereo inputs are mixed down first because the oracle
    /// voice stepper is mono. The SAMP rate-shift class is recovered from
    /// the decoded rate exactly for the stock 44100-divisor asset rates.
    fn oracle_chain_segment(
        &self,
        entry: audio::VoiceQueueEntry,
        decoded: audio::DecodedSample,
    ) -> audio::OracleChainSegment {
        let mono = if decoded.channels == 1 {
            decoded.samples
        } else {
            decoded
                .samples
                .chunks_exact(2)
                .map(|pair| (pair[0] + pair[1]) * 0.5)
                .collect()
        };
        let rate_q16 = if entry.rate_q16 == 0 {
            1 << 16
        } else {
            entry.rate_q16
        };
        let category = match entry.sample {
            audio::VoiceSampleRef::Numbered(number) => audio::SfxCategory::for_sound_number(number),
            audio::VoiceSampleRef::EmbeddedArtilleryGap => audio::SfxCategory::Speech,
            audio::VoiceSampleRef::Invalid => audio::SfxCategory::Effects,
        };
        audio::OracleChainSegment {
            input: std::sync::Arc::new(mono),
            rate_shift: audio::oracle_rate_shift_for_rate(decoded.rate),
            // Logical voice state keeps entry.control unscaled for allocation
            // and queue identity. Only this physical render segment carries
            // the host category-scaled control byte into the oracle amplitude
            // chain; the oracle G master is applied after that chain by the
            // chain source itself.
            control: self.mixer.category_control(entry.control, category),
            rate_q16,
        }
    }

    /// Play the invented ownship cannon report as an independent overlapping
    /// oracle-chain voice. The oracle allocator deliberately prefers an
    /// already-active same-sample voice when activities tie, and `sound_play`
    /// interrupts that victim. That is correct for byte-decoded constructor
    /// reports, but it clips every rapid cannon tail into the next shot. The
    /// ownship report has no oracle mixer submission to reproduce - the
    /// oracle routes it to force feedback instead - so the host gives each
    /// shot its own detached chain while preserving the oracle segment
    /// stepping and amplitude chain.
    pub(super) fn play_ownship_cannon_report(&self, decoded: audio::DecodedSample) {
        let entry = audio::VoiceQueueEntry::new(
            audio::VoiceSampleRef::Numbered(audio::OWNSHIP_CANNON_SOUND_NUMBER),
            audio::OWNSHIP_CANNON_CONTROL,
            audio::OWNSHIP_CANNON_RATE_Q16,
        );
        let segment = self.oracle_chain_segment(entry, decoded);
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            return;
        };
        sink.append(audio::OracleChainSource::independent_one_shot_with_sound_mixer(
            segment,
            std::sync::Arc::clone(&self.mixer),
        ));
        sink.play();
        sink.detach();
    }

    /// Play a constructor/radio sequence through the oracle mixer allocator
    /// and per-voice queue. Allocation scans the sixteen logical voices by
    /// activity byte, steals/interrupts the victim, clears its prior chain, and
    /// appends follow-on samples FIFO. Queue-full rejections are silent drops,
    /// matching 00401bbc's carry-return behavior. Physical playback is one
    /// chained source per voice: segments transition gaplessly at their exact
    /// oracle position-counter boundaries with fresh per-segment positions,
    /// and each completion pops the logical ring entry individually.
    pub(super) fn play_oracle_voice_sequence(
        &self,
        sequence: Vec<(audio::VoiceQueueEntry, audio::DecodedSample)>,
    ) -> bool {
        let mut sequence = sequence.into_iter();
        let Some((first_entry, first_decoded)) = sequence.next() else {
            return false;
        };
        self.refresh_oracle_voice_activity();
        let mut pool = self.voice_pool.borrow_mut();
        let Some(voice_index) = pool.sound_play(first_entry, first_entry.volume()) else {
            return false;
        };
        let mut sinks = self.voice_sinks.borrow_mut();
        let mut chains = self.voice_chains.borrow_mut();
        if let Some(old) = sinks.remove(&voice_index) {
            old.stop();
        }
        chains.remove(&voice_index);
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            pool.voice_mut(voice_index).retire_physical_chain();
            pool.set_activity(voice_index, 0);
            return false;
        };
        let shared =
            std::sync::Arc::new(std::sync::Mutex::new(audio::OracleChainShared::default()));
        shared
            .lock()
            .unwrap()
            .segments
            .push_back(self.oracle_chain_segment(first_entry, first_decoded));
        for (entry, decoded) in sequence {
            match pool.voice_mut(voice_index).submit(entry) {
                audio::VoiceQueueSubmit::Queued | audio::VoiceQueueSubmit::Started => {
                    shared
                        .lock()
                        .unwrap()
                        .segments
                        .push_back(self.oracle_chain_segment(entry, decoded));
                }
                audio::VoiceQueueSubmit::Full | audio::VoiceQueueSubmit::InvalidSample => {}
            }
        }
        sink.append(audio::OracleChainSource::with_sound_mixer(
            std::sync::Arc::clone(&shared),
            std::sync::Arc::clone(&self.mixer),
        ));
        sink.play();
        sinks.insert(voice_index, sink);
        chains.insert(voice_index, (shared, 0));
        true
    }

    /// Whether a mixer slot still carries the persistent loop binding used
    /// by one object scanner entry. A one-shot allocation can steal the same
    /// slot; in that case the object binding must be treated as broken rather
    /// than updating the replacement sound.
    pub(super) fn oracle_loop_binding_matches(
        &self,
        voice_index: usize,
        sample: audio::VoiceSampleRef,
    ) -> bool {
        self.voice_pool
            .borrow()
            .voice(voice_index)
            .loop_sample()
            .is_some_and(|entry| entry.sample == sample)
    }

    /// Stop and retire a persistent object-loop voice if this object still
    /// owns its logical binding. Stolen slots are already stopped/replaced by
    /// the allocating path and must not be cleared twice.
    pub(super) fn release_oracle_loop_voice(
        &self,
        voice_index: usize,
        sample: audio::VoiceSampleRef,
    ) {
        if !self.oracle_loop_binding_matches(voice_index, sample) {
            return;
        }
        if let Some(sink) = self.voice_sinks.borrow_mut().remove(&voice_index) {
            sink.stop();
        }
        self.voice_chains.borrow_mut().remove(&voice_index);
        let mut pool = self.voice_pool.borrow_mut();
        pool.voice_mut(voice_index).retire_physical_chain();
        pool.set_activity(voice_index, 0);
    }

    /// Allocate one persistent positional object loop through the oracle
    /// sixteen-voice scanner/stealing model. The returned atomic control word
    /// is the live mixer pan/volume state updated by the object scanner.
    pub(super) fn play_oracle_mixer_loop(
        &self,
        entry: audio::VoiceQueueEntry,
        decoded: audio::DecodedSample,
    ) -> Option<(usize, std::sync::Arc<std::sync::atomic::AtomicU16>)> {
        // The oracle sample loader converts stereo input to a mono SAMP
        // payload at load time (audio-assets spec §3); mirror that conversion
        // here instead of rejecting the binding. Stock mission loop assets
        // are all mono, so this only affects non-stock/stereo material.
        let mono_samples = if decoded.channels == 1 {
            decoded.samples
        } else {
            decoded
                .samples
                .chunks_exact(2)
                .map(|pair| (pair[0] + pair[1]) * 0.5)
                .collect()
        };
        self.refresh_oracle_voice_activity();
        let mut pool = self.voice_pool.borrow_mut();
        let voice_index = pool.sound_voice_steal(entry, entry.volume())?;
        drop(pool);
        let mut sinks = self.voice_sinks.borrow_mut();
        if let Some(old) = sinks.remove(&voice_index) {
            old.stop();
        }
        self.voice_chains.borrow_mut().remove(&voice_index);
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            let mut pool = self.voice_pool.borrow_mut();
            pool.voice_mut(voice_index).retire_physical_chain();
            pool.set_activity(voice_index, 0);
            return None;
        };
        let control = std::sync::Arc::new(std::sync::atomic::AtomicU16::new(entry.control));
        let category = match entry.sample {
            audio::VoiceSampleRef::Numbered(number) => audio::SfxCategory::for_sound_number(number),
            _ => audio::SfxCategory::Effects,
        };
        sink.append(audio::OracleMixerLoopSource::new_categorized(
            mono_samples,
            decoded.rate,
            control.clone(),
            std::sync::Arc::clone(&self.mixer),
            category,
        ));
        sink.play();
        sinks.insert(voice_index, sink);
        Some((voice_index, control))
    }

    /// Independent non-trigger voice for an already-decoded PCM buffer.
    /// Gain is the centered full-scale oracle mixer coefficient after the
    /// shared digitized-sound preference/category scaling.
    pub(super) fn play_pcm_detached(&self, samples: Vec<f32>, channels: u16, rate: u32) {
        self.play_pcm_detached_oracle(samples, channels, rate, u8::MAX, audio::SfxCategory::Effects);
    }

    /// PCM detachment variant whose amplitude remains in oracle control-byte
    /// domain until the byte-exact mixer-chain conversion.
    pub(super) fn play_pcm_detached_oracle(
        &self,
        samples: Vec<f32>,
        channels: u16,
        rate: u32,
        volume_byte: u8,
        category: audio::SfxCategory,
    ) {
        let Ok(sink) = rodio::Sink::try_new(&self.handle) else {
            return;
        };
        sink.set_volume(
            self.mixer
                .output_center_gain((volume_byte as u16) << 8, category),
        );
        sink.append(rodio::buffer::SamplesBuffer::new(channels, rate, samples));
        sink.detach();
    }

    /// Loop a decoded PCM buffer. Mono sources are centred by rodio's
    /// channel conversion, matching the oracle mixer pan byte 0.
    pub(super) fn play_looped_pcm(
        &self,
        samples: Vec<f32>,
        channels: u16,
        rate: u32,
    ) -> Option<rodio::Sink> {
        let sink = rodio::Sink::try_new(&self.handle).ok()?;
        sink.set_volume(0.0);
        let source = rodio::buffer::SamplesBuffer::new(channels, rate, samples);
        sink.append(source.repeat_infinite());
        Some(sink)
    }
}
