//! Mission MIDI music synthesis and streaming.
//!
//! This module is the synthesizer binding consumed by `cg_mission::MusicSequencer`.
//! The oracle delegated MIDI rendering to the operating system; here an SF2
//! bank is rendered through rustysynth when available, with fluidsynth-rs as
//! the system-DLS fallback, into an independent rodio music bus. The MPL row
//! sequencer remains the sole owner of row continuation: backend loop mode is
//! intentionally never enabled, and every end-of-sequence is reported back as
//! a logical `end_of_track()` event.
//!
//! Current limitation: channel-disable masks are carried through the
//! activation path but not applied to synthesis. Neither backend exposes
//! per-event filtering, and the stock A.MPL uses mask zero for every row, so
//! this does not affect C1M1 music. Controller-63 cue times come from the
//! parallel SMF timing parser in `midi_music`; the active backend may pass
//! that unknown controller to the synth, where it has no musical effect.

use crate::midi_music::{oracle_stream_cue_timings, parse_smf_timing, OracleCueTiming};
use cg_core::Config;
// fluidsynth is the system-DLS fallback backend and exists only where a
// system DLS can: it binds the native fluidsynth C library, which neither
// compiles nor means anything in a browser. Browser builds render music
// exclusively through rustysynth SF2 banks.
#[cfg(not(target_arch = "wasm32"))]
use fluidsynth_rs::{
    Interpolation as FluidInterpolation, Settings as FluidSettings, Synth as FluidSynth,
};
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Fixed synthesis rate for the music bus. The Windows 98 Microsoft GS
/// software synthesizer rendered at 22,050 Hz, which is also the native rate
/// of nearly every waveform in the Roland-derived bank. rodio resamples this
/// source to the host output rate together with the other mixer voices.
pub const MUSIC_SAMPLE_RATE: u32 = 22_050;
const WINDOWS98_MAXIMUM_POLYPHONY: usize = 32;

/// Small render quantum. Smaller blocks reduce switching latency; larger blocks
/// reduce mutex traffic. 128 frames is under six milliseconds at 22.05 kHz.
const BLOCK_FRAMES: usize = 128;

fn windows98_synthesizer_settings() -> SynthesizerSettings {
    let mut settings = SynthesizerSettings::new(MUSIC_SAMPLE_RATE as i32);
    settings.maximum_polyphony = WINDOWS98_MAXIMUM_POLYPHONY;
    settings.enable_reverb_and_chorus = false;
    settings
}

#[cfg(not(target_arch = "wasm32"))]
fn windows98_fluidsynth_settings() -> FluidSettings {
    FluidSettings {
        sample_rate: MUSIC_SAMPLE_RATE as f32,
        polyphony: WINDOWS98_MAXIMUM_POLYPHONY,
        interpolation: FluidInterpolation::Linear,
        reverb: false,
        chorus: false,
        limiter: false,
        ..FluidSettings::default()
    }
}

/// Development-tree SoundFont fallback: the historical path relative to the
/// engine working directory into the checkout's bundled copy. It is the last
/// SF2 discovery candidate, not a hardcoded default.
const DEV_SOUNDFONT_FALLBACK: &str = "../game/extras/sound fonts/gm.sf2";
const WINDOWS_SYSTEM_DLS: &str = r"C:\Windows\System32\drivers\gm.dls";
const MACOS_SYSTEM_DLS: &str =
    "/System/Library/Components/CoreAudio.component/Contents/Resources/gs_instruments.dls";
const DEFAULT_MUSIC_VOLUME: f32 = 0.75;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SoundBankKind {
    SoundFont,
    Dls,
}

impl SoundBankKind {
    fn label(self) -> &'static str {
        match self {
            SoundBankKind::SoundFont => "SF2",
            SoundBankKind::Dls => "DLS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SoundBankCandidate {
    path: PathBuf,
    kind: SoundBankKind,
}

/// Candidate SoundFont locations probed when no explicit sound bank is
/// configured. They intentionally precede every DLS fallback candidate.
fn soundfont_candidates_from(executable_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    candidates.push(executable_dir.join("soundfont.sf2"));
    for path in [
        "/usr/share/soundfonts/default.sf2",
        "/usr/share/sounds/sf2/default.sf2",
        "/usr/share/soundfonts/FluidR3_GM.sf2",
        "/usr/share/sounds/sf2/FluidR3_GM.sf2",
        "/usr/local/share/soundfonts/default.sf2",
    ] {
        candidates.push(PathBuf::from(path));
    }
    candidates.push(PathBuf::from(DEV_SOUNDFONT_FALLBACK));
    candidates
}

fn dls_candidates_from(executable_dir: &Path) -> Vec<PathBuf> {
    vec![
        executable_dir.join("gm.dls"),
        PathBuf::from(WINDOWS_SYSTEM_DLS),
        PathBuf::from(MACOS_SYSTEM_DLS),
    ]
}

fn soundbank_candidates_from(executable_dir: &Path) -> Vec<SoundBankCandidate> {
    soundfont_candidates_from(executable_dir)
        .into_iter()
        .map(|path| SoundBankCandidate {
            path,
            kind: SoundBankKind::SoundFont,
        })
        .chain(
            dls_candidates_from(executable_dir)
                .into_iter()
                .map(|path| SoundBankCandidate {
                    path,
                    kind: SoundBankKind::Dls,
                }),
        )
        .collect()
}

fn soundbank_candidates() -> Vec<SoundBankCandidate> {
    soundbank_candidates_from(&crate::config_store::process_paths().executable_dir)
}

pub(crate) fn existing_soundbank_paths() -> Vec<PathBuf> {
    soundbank_candidates()
        .into_iter()
        .filter(|candidate| candidate.path.is_file())
        .map(|candidate| candidate.path)
        .collect()
}

pub(crate) fn soundbanks_in_dir(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("sf2") || extension.eq_ignore_ascii_case("dls")
                    })
        })
        .collect();
    paths.sort();
    paths
}

pub(crate) fn soundbank_kind_label_for_path(path: &Path) -> &'static str {
    soundbank_kind_for_path(path).label()
}

fn soundbank_kind_for_path(path: &Path) -> SoundBankKind {
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dls"))
    {
        return SoundBankKind::Dls;
    }
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("sf2"))
    {
        return SoundBankKind::SoundFont;
    }
    let mut header = [0u8; 12];
    if std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header))
        .is_ok()
        && &header[8..12] == b"DLS "
    {
        SoundBankKind::Dls
    } else {
        SoundBankKind::SoundFont
    }
}

pub(crate) fn soundbank_config_value(config: Option<&Config>) -> Option<String> {
    config
        .and_then(|c| {
            c.get("sound-music", "soundfont")
                .or_else(|| c.get("audio", "soundfont"))
                .or_else(|| c.get("audio", "soundbank"))
        })
        .map(str::trim)
        .filter(|value| {
            !value.is_empty() && !matches!(value.to_ascii_lowercase().as_str(), "auto" | "none")
        })
        .map(str::to_string)
}

/// User-facing music output settings from `[audio]` in comanche.cfg.
#[derive(Debug, Clone)]
pub struct MusicAudioConfig {
    /// Explicit SF2/DLS bank path. `None` uses ordered discovery.
    pub soundbank: Option<PathBuf>,
    /// Linear music-bus gain clamped to 0.0..=1.0.
    pub volume: f32,
}

impl MusicAudioConfig {
    pub fn from_config(config: Option<&Config>, config_base_dir: &std::path::Path) -> Self {
        // `soundfont` is the canonical spelling in `[sound-music]`. The
        // pre-reorganization `[audio]` section and its `soundbank` spelling
        // remain read-only migration sources. Either may name an SF2 or DLS
        // file. Relative paths belong to the config file's directory.
        // Empty, `auto`, and `none` all mean automatic discovery, so a
        // fully materialized config can show the key explicitly without
        // pinning a bank path.
        let soundbank = soundbank_config_value(config)
            .map(|value| crate::config_store::resolve_config_relative_path(config_base_dir, &value));
        // Music volume is a save-file preference edited on the Options
        // Sound & Music page, not a config key; this initial gain is the
        // fallback for sessions that never received a preference block.
        MusicAudioConfig {
            soundbank,
            volume: DEFAULT_MUSIC_VOLUME,
        }
    }
}

enum MidiClipData {
    RustySynth(Arc<MidiFile>),
    #[cfg(not(target_arch = "wasm32"))]
    FluidSynth(Arc<[u8]>),
}

/// One loaded music slot: backend-specific synthesis representation plus the
/// independently extracted logical controller-63 phrase-boundary times.
struct MidiClip {
    midi: MidiClipData,
    cue_timings: Vec<OracleCueTiming>,
    /// Time of the final event the oracle actually writes to the stream.
    /// This can precede the SMF end-of-track tick; the Windows stream closes
    /// when that final emitted buffer drains rather than waiting for meta
    /// end-of-track padding.
    stream_end_time: f64,
}

enum MusicSynthBackend {
    RustySynth(MidiFileSequencer),
    #[cfg(not(target_arch = "wasm32"))]
    FluidSynth(FluidSynth),
}

impl MusicSynthBackend {
    fn kind(&self) -> SoundBankKind {
        match self {
            MusicSynthBackend::RustySynth(_) => SoundBankKind::SoundFont,
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(_) => SoundBankKind::Dls,
        }
    }

    fn prepare_clip(&mut self, bytes: &[u8]) -> Result<MidiClipData, String> {
        match self {
            MusicSynthBackend::RustySynth(_) => {
                let mut cursor = std::io::Cursor::new(bytes);
                let midi = MidiFile::new(&mut cursor).map_err(|error| error.to_string())?;
                Ok(MidiClipData::RustySynth(Arc::new(midi)))
            }
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(synth) => {
                synth.restart();
                let loaded = synth.load_midi(bytes);
                synth.restart();
                loaded.map_err(|error| error.to_string())?;
                Ok(MidiClipData::FluidSynth(Arc::from(bytes)))
            }
        }
    }

    fn play(&mut self, clip: &MidiClip) {
        match self {
            MusicSynthBackend::RustySynth(sequencer) => {
                if let MidiClipData::RustySynth(midi) = &clip.midi {
                    sequencer.play(midi, false);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(synth) => {
                if let MidiClipData::FluidSynth(bytes) = &clip.midi {
                    synth.restart();
                    if synth.load_midi(bytes).is_err() {
                        synth.restart();
                    }
                }
            }
        }
    }

    fn stop(&mut self) {
        match self {
            MusicSynthBackend::RustySynth(sequencer) => sequencer.stop(),
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(synth) => synth.restart(),
        }
    }

    // The interleaved scratch buffer exists for the fluidsynth backend's
    // native output layout; rustysynth renders planar, so on wasm (where
    // fluidsynth is compiled out) the parameter is intentionally unused.
    fn render(&mut self, left: &mut [f32], right: &mut [f32], _interleaved: &mut [f32]) {
        match self {
            MusicSynthBackend::RustySynth(sequencer) => sequencer.render(left, right),
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(synth) => {
                synth.render(_interleaved);
                for frame in 0..left.len() {
                    left[frame] = _interleaved[frame * 2];
                    right[frame] = _interleaved[frame * 2 + 1];
                }
            }
        }
    }

    fn position(&self) -> f64 {
        match self {
            MusicSynthBackend::RustySynth(sequencer) => sequencer.get_position(),
            #[cfg(not(target_arch = "wasm32"))]
            MusicSynthBackend::FluidSynth(synth) => {
                synth.sample_clock() as f64 / f64::from(MUSIC_SAMPLE_RATE)
            }
        }
    }
}

fn load_soundbank(path: &Path, kind: SoundBankKind) -> Result<MusicSynthBackend, String> {
    match kind {
        SoundBankKind::SoundFont => {
            let mut soundfont_file = std::fs::File::open(path)
                .map_err(|error| format!("SF2 sound bank {}: {error}", path.display()))?;
            let sound_font = SoundFont::new(&mut soundfont_file)
                .map_err(|error| format!("SF2 sound bank {}: {error}", path.display()))?;
            let sound_font = Arc::new(sound_font);
            let settings = windows98_synthesizer_settings();
            let synthesizer = Synthesizer::new(&sound_font, &settings)
                .map_err(|error| format!("SF2 synthesizer {}: {error}", path.display()))?;
            Ok(MusicSynthBackend::RustySynth(MidiFileSequencer::new(
                synthesizer,
            )))
        }
        #[cfg(not(target_arch = "wasm32"))]
        SoundBankKind::Dls => {
            let bytes = std::fs::read(path)
                .map_err(|error| format!("DLS sound bank {}: {error}", path.display()))?;
            let mut synth = FluidSynth::new(windows98_fluidsynth_settings());
            synth
                .load_soundfont(&bytes)
                .map_err(|error| format!("DLS sound bank {}: {error}", path.display()))?;
            Ok(MusicSynthBackend::FluidSynth(synth))
        }
        // Browsers have no system DLS and no fluidsynth: a DLS bank is a
        // configuration error there, surfaced explicitly rather than as a
        // missing-file mystery.
        #[cfg(target_arch = "wasm32")]
        SoundBankKind::Dls => Err(format!(
            "DLS sound bank {}: DLS banks are unsupported in the browser build; configure an SF2 soundfont",
            path.display()
        )),
    }
}

/// Playback core shared with the real-time rodio source. All mutation of the
/// synthesizer happens under this mutex; activations are cheap control
/// operations while sample rendering owns the lock only for one small block.
struct PlaybackCore {
    backend: MusicSynthBackend,
    _active_slot: Option<u32>,
    /// Channel-disable mask associated with the active MPL entry. Retained as
    /// part of the activation state even though backend channel muting is not
    /// implemented.
    _active_mask: u32,
    cue_timings: Vec<OracleCueTiming>,
    stream_end_time: f64,
    next_cue_frontier: usize,
    next_cue: usize,
    end_reported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MusicRenderEvent {
    /// The stream-buffer frontier has recognized a controller-63 buffer.
    /// This is the oracle's eligibility test point for mode-2 transitions.
    CueFrontier,
    /// The controller-63 event has become audible and, if armed at its
    /// frontier, terminates the current logical row.
    Cue,
    End,
}

/// Musical render events crossing the real-time boundary. A queue preserves
/// cue/end ordering when both fall inside one small render block.
struct SharedMusicState {
    core: Mutex<PlaybackCore>,
    events: Mutex<VecDeque<MusicRenderEvent>>,
}

fn lock_core(state: &SharedMusicState) -> MutexGuard<'_, PlaybackCore> {
    state
        .core
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_events(state: &SharedMusicState) -> MutexGuard<'_, VecDeque<MusicRenderEvent>> {
    state
        .events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl PlaybackCore {
    fn play(&mut self, slot: u32, mask: u32, clip: &MidiClip) {
        self.backend.play(clip);
        self._active_slot = Some(slot);
        self._active_mask = mask;
        self.cue_timings = clip.cue_timings.clone();
        self.stream_end_time = clip.stream_end_time;
        self.next_cue_frontier = 0;
        self.next_cue = 0;
        self.end_reported = false;
    }

    fn stop(&mut self) {
        self.backend.stop();
        self._active_slot = None;
        self._active_mask = 0;
        self.cue_timings.clear();
        self.stream_end_time = 0.0;
        self.next_cue_frontier = 0;
        self.next_cue = 0;
        self.end_reported = true;
    }
}

/// Infinite stereo rodio source which continuously renders the currently
/// active MIDI slot. It emits silence before activation, after stopping, and
/// during end-of-track handoff gaps.
pub struct MidiMusicSource {
    state: Arc<SharedMusicState>,
    left: Vec<f32>,
    right: Vec<f32>,
    interleaved: Vec<f32>,
    /// Interleaved stereo cursor; `2 * BLOCK_FRAMES` means the next sample
    /// request must render a fresh block.
    cursor: usize,
}

impl MidiMusicSource {
    fn new(state: Arc<SharedMusicState>) -> Self {
        MidiMusicSource {
            state,
            left: vec![0.0; BLOCK_FRAMES],
            right: vec![0.0; BLOCK_FRAMES],
            interleaved: vec![0.0; 2 * BLOCK_FRAMES],
            cursor: 2 * BLOCK_FRAMES,
        }
    }

    fn render_block(&mut self) {
        let mut core = lock_core(&self.state);
        core.backend
            .render(&mut self.left, &mut self.right, &mut self.interleaved);
        if core._active_slot.is_some() {
            let position = core.backend.position();
            loop {
                let frontier_time = core
                    .cue_timings
                    .get(core.next_cue_frontier)
                    .map(|cue| cue.recognition_time);
                let cue_time = core.cue_timings.get(core.next_cue).map(|cue| cue.time);
                let emit_frontier = match (frontier_time, cue_time) {
                    (Some(frontier), Some(cue)) => frontier <= cue,
                    (Some(_), None) => true,
                    (None, Some(_)) => false,
                    (None, None) => break,
                };
                if emit_frontier {
                    if position + 0.000_001 < frontier_time.expect("frontier time") {
                        break;
                    }
                    core.next_cue_frontier += 1;
                    lock_events(&self.state).push_back(MusicRenderEvent::CueFrontier);
                } else {
                    if position + 0.000_001 < cue_time.expect("cue time") {
                        break;
                    }
                    core.next_cue += 1;
                    lock_events(&self.state).push_back(MusicRenderEvent::Cue);
                }
            }
            if !core.end_reported && position + 0.000_001 >= core.stream_end_time {
                core.end_reported = true;
                lock_events(&self.state).push_back(MusicRenderEvent::End);
            }
        }
    }
}

impl Iterator for MidiMusicSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.cursor >= 2 * BLOCK_FRAMES {
            self.render_block();
            self.cursor = 0;
        }
        let frame = self.cursor / 2;
        let sample = if self.cursor & 1 == 0 {
            self.left[frame]
        } else {
            self.right[frame]
        };
        self.cursor += 1;
        // Keep the music bus itself in normalized rodio range. The configured
        // sink gain is applied downstream; final mixing with effects remains
        // rodio's ordinary shared-output behavior.
        Some(sample.clamp(-1.0, 1.0))
    }
}

impl rodio::Source for MidiMusicSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        2
    }

    fn sample_rate(&self) -> u32 {
        MUSIC_SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// Host-side driver which translates logical MPL activations and physical MIDI
/// render events in both directions. It is deliberately owned by the mission
/// session, not the sink: trigger/effect/rotor audio and music remain separate.
pub struct MidiMusicDriver {
    state: Arc<SharedMusicState>,
    midi_files: HashMap<u32, MidiClip>,
    backend_kind: SoundBankKind,
    volume: f32,
    observed_generation: u64,
    /// Set when a cue frontier passed while transition mode 2 had a pending
    /// row. Once set, later frontiers in the old clip cannot occur in the
    /// oracle because the stream has entered end-of-row drain.
    cue_transition_armed: bool,
}

impl MidiMusicDriver {
    /// Load the selected sound bank and every MIDI member named by the playlist.
    /// Missing or malformed MIDI members are reported as warnings and leave their
    /// slots silent; sound-bank failure disables music because no synthesis is possible.
    pub fn load_from_assets(
        assets: &mut dyn cg_asset::AssetSource,
        playlist: &cg_mission::Playlist,
        config: &MusicAudioConfig,
    ) -> Result<(Self, Vec<String>), String> {
        Self::load_from_assets_inner(assets, playlist, config)
    }

    /// Load a playlist as music only. Kept as a named entry point for
    /// non-mission callers (the credits roll) even though the ownship
    /// cannon staging it once excluded now lives in mission session setup,
    /// where the player vehicle profile selects the report asset.
    pub fn load_music_only_from_assets(
        assets: &mut dyn cg_asset::AssetSource,
        playlist: &cg_mission::Playlist,
        config: &MusicAudioConfig,
    ) -> Result<(Self, Vec<String>), String> {
        Self::load_from_assets_inner(assets, playlist, config)
    }

    fn load_from_assets_inner(
        assets: &mut dyn cg_asset::AssetSource,
        playlist: &cg_mission::Playlist,
        config: &MusicAudioConfig,
    ) -> Result<(Self, Vec<String>), String> {
        let mut warnings = Vec::new();
        let mut backend = if let Some(path) = &config.soundbank {
            let kind = soundbank_kind_for_path(path);
            load_soundbank(path, kind)?
        } else {
            let candidates = soundbank_candidates();
            let mut errors = Vec::new();
            let mut discovered = None;
            for candidate in &candidates {
                if !candidate.path.is_file() {
                    continue;
                }
                match load_soundbank(&candidate.path, candidate.kind) {
                    Ok(loaded) => {
                        discovered = Some(loaded);
                        break;
                    }
                    Err(error) => {
                        warnings.push(format!("sound bank candidate skipped: {error}"));
                        errors.push(error);
                    }
                }
            }
            discovered.ok_or_else(|| {
                let checked = candidates
                    .iter()
                    .map(|candidate| {
                        format!("{} [{}]", candidate.path.display(), candidate.kind.label())
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                if errors.is_empty() {
                    format!("no music sound bank found (checked {checked}; set [sound-music] soundfont)")
                } else {
                    format!(
                        "no usable music sound bank (checked {checked}): {}",
                        errors.join("; ")
                    )
                }
            })?
        };

        let mut midi_files = HashMap::new();
        let mut seen = HashSet::new();
        for &(slot, ref filename) in &playlist.slots {
            if !seen.insert(slot) {
                continue;
            }
            match assets.extract(filename) {
                Ok(Some(bytes)) => {
                    let timing = match parse_smf_timing(&bytes) {
                        Ok(timing) => timing,
                        Err(error) => {
                            warnings.push(format!(
                                "music slot {slot} {filename}: cue timing parse: {error}"
                            ));
                            continue;
                        }
                    };
                    match backend.prepare_clip(&bytes) {
                        Ok(midi) => {
                            midi_files.insert(
                                slot,
                                MidiClip {
                                    midi,
                                    cue_timings: oracle_stream_cue_timings(&timing.stream_events),
                                    stream_end_time: timing
                                        .stream_events
                                        .last()
                                        .map(|event| event.time)
                                        .unwrap_or(0.0),
                                },
                            );
                        }
                        Err(error) => warnings
                            .push(format!("music slot {slot} {filename}: MIDI parse: {error}")),
                    }
                }
                Ok(None) => warnings.push(format!(
                    "music slot {slot} {filename}: absent from asset stack"
                )),
                Err(error) => warnings.push(format!(
                    "music slot {slot} {filename}: extract error {error}"
                )),
            }
        }

        let backend_kind = backend.kind();
        let core = PlaybackCore {
            backend,
            _active_slot: None,
            _active_mask: 0,
            cue_timings: Vec::new(),
            stream_end_time: 0.0,
            next_cue_frontier: 0,
            next_cue: 0,
            end_reported: true,
        };
        let state = Arc::new(SharedMusicState {
            core: Mutex::new(core),
            events: Mutex::new(VecDeque::new()),
        });

        let driver = MidiMusicDriver {
            state,
            midi_files,
            backend_kind,
            volume: config.volume,
            observed_generation: 0,
            cue_transition_armed: false,
        };
        Ok((driver, warnings))
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn backend_label(&self) -> &'static str {
        self.backend_kind.label()
    }

    /// Update the host music-bus gain. This mirrors the oracle's writable
    /// Windows synth-line volume state; the synthesis stream itself is not
    /// restarted or otherwise disturbed.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    pub fn loaded_slots(&self) -> usize {
        self.midi_files.len()
    }

    /// Construct another independent iterator view of the shared render core.
    /// The normal runtime uses exactly one, appended to the music sink.
    pub fn source(&self) -> MidiMusicSource {
        MidiMusicSource::new(Arc::clone(&self.state))
    }

    /// Synchronize the logical mission sequencer with physical render events
    /// and then start/restart/stop the active slot if its generation changed.
    pub fn sync(&mut self, sequencer: &mut cg_mission::MusicSequencer) {
        let events: Vec<MusicRenderEvent> = {
            let mut pending = lock_events(&self.state);
            pending.drain(..).collect()
        };
        // Events already in the queue belong to the physically playing clip.
        // If mission logic changed the logical generation before this sync,
        // that clip is being replaced and its late frontier/cue/end reports
        // must not act on the new row.
        let stale_activation = sequencer.generation() != self.observed_generation;
        if stale_activation {
            self.cue_transition_armed = false;
        } else {
            'render_events: for event in events {
                match event {
                    MusicRenderEvent::CueFrontier => {
                        if !self.cue_transition_armed && sequencer.cue_transition_available() {
                            self.cue_transition_armed = true;
                        }
                    }
                    MusicRenderEvent::Cue => {
                        if self.cue_transition_armed {
                            self.cue_transition_armed = false;
                            let generation = sequencer.generation();
                            sequencer.end_of_track();
                            if sequencer.generation() != generation {
                                break 'render_events;
                            }
                        }
                    }
                    MusicRenderEvent::End => {
                        self.cue_transition_armed = false;
                        let generation = sequencer.generation();
                        sequencer.end_of_track();
                        if sequencer.generation() != generation {
                            break 'render_events;
                        }
                    }
                }
            }
        }

        let generation = sequencer.generation();
        if generation == self.observed_generation {
            return;
        }
        self.observed_generation = generation;
        self.cue_transition_armed = false;
        let mut core = lock_core(&self.state);
        match sequencer.active_slot {
            Some((slot, mask)) => {
                if let Some(clip) = self.midi_files.get(&slot) {
                    core.play(slot, mask, clip);
                    // Zero-time frontier recognition happens inside the
                    // oracle stream start/restart path before mission logic
                    // gets another tick. Consume those frontiers now rather
                    // than letting a row queued before the first render block
                    // retroactively use a cue the oracle has already missed.
                    let immediate_frontiers = clip
                        .cue_timings
                        .iter()
                        .take_while(|cue| cue.recognition_time <= 0.000_001)
                        .count();
                    core.next_cue_frontier = immediate_frontiers;
                    for _ in 0..immediate_frontiers {
                        if !self.cue_transition_armed && sequencer.cue_transition_available() {
                            self.cue_transition_armed = true;
                        }
                    }
                } else {
                    core.stop();
                }
            }
            None => core.stop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundbank_discovery_prefers_every_sf2_before_dls_fallback() {
        let executable_dir = Path::new("portable-install");
        let candidates = soundbank_candidates_from(executable_dir);
        let soundfont_count = soundfont_candidates_from(executable_dir).len();
        assert_eq!(
            candidates.first().map(|candidate| &candidate.path),
            Some(&executable_dir.join("soundfont.sf2"))
        );
        assert!(candidates[..soundfont_count]
            .iter()
            .all(|candidate| candidate.kind == SoundBankKind::SoundFont));
        assert!(candidates[soundfont_count..]
            .iter()
            .all(|candidate| candidate.kind == SoundBankKind::Dls));
        assert_eq!(
            candidates[soundfont_count].path,
            executable_dir.join("gm.dls")
        );
        assert!(candidates
            .iter()
            .any(|candidate| candidate.path == Path::new(WINDOWS_SYSTEM_DLS)));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.path == Path::new(MACOS_SYSTEM_DLS)));
    }

    #[test]
    fn windows98_profile_disables_effects_and_limits_polyphony() {
        let settings = windows98_synthesizer_settings();
        assert_eq!(settings.sample_rate, MUSIC_SAMPLE_RATE as i32);
        assert_eq!(settings.maximum_polyphony, WINDOWS98_MAXIMUM_POLYPHONY);
        assert!(!settings.enable_reverb_and_chorus);

        let fluid = windows98_fluidsynth_settings();
        assert_eq!(fluid.sample_rate, MUSIC_SAMPLE_RATE as f32);
        assert_eq!(fluid.polyphony, WINDOWS98_MAXIMUM_POLYPHONY);
        assert_eq!(fluid.interpolation, FluidInterpolation::Linear);
        assert!(!fluid.reverb);
        assert!(!fluid.chorus);
        assert!(!fluid.limiter);
    }

    #[test]
    fn audio_config_defaults_and_migration() {
        let base = std::path::Path::new("config-dir");
        let default = MusicAudioConfig::from_config(None, base);
        assert_eq!(default.soundbank, None);
        assert_eq!(default.volume, DEFAULT_MUSIC_VOLUME);

        // Canonical `[sound-music] soundfont` wins.
        let cfg = Config::parse("[sound-music]\nsoundfont = custom.sf2\n");
        let custom = MusicAudioConfig::from_config(Some(&cfg), base);
        assert_eq!(custom.soundbank, Some(base.join("custom.sf2")));
        assert_eq!(custom.volume, DEFAULT_MUSIC_VOLUME);

        // `auto` and empty values mean discovery, so the key can be
        // materialized without pinning a path.
        let auto = Config::parse("[sound-music]\nsoundfont = auto\n");
        assert_eq!(MusicAudioConfig::from_config(Some(&auto), base).soundbank, None);
        let empty = Config::parse("[sound-music]\nsoundfont = \n");
        assert_eq!(MusicAudioConfig::from_config(Some(&empty), base).soundbank, None);

        // Legacy `[audio]` spellings migrate: `soundfont` before `soundbank`.
        let legacy = Config::parse("[audio]\nsoundfont = legacy.sf2\n");
        assert_eq!(
            MusicAudioConfig::from_config(Some(&legacy), base).soundbank,
            Some(base.join("legacy.sf2"))
        );
        let bank_only = Config::parse("[audio]\nsoundbank = custom.dls\n");
        assert_eq!(
            MusicAudioConfig::from_config(Some(&bank_only), base).soundbank,
            Some(base.join("custom.dls"))
        );
        // When both legacy spellings exist the canonical-name spelling wins.
        let both = Config::parse("[audio]\nsoundbank = custom.dls\nsoundfont = preferred.sf2\n");
        assert_eq!(
            MusicAudioConfig::from_config(Some(&both), base).soundbank,
            Some(base.join("preferred.sf2"))
        );

        let absolute = std::env::temp_dir().join("comanche-test-absolute.sf2");
        let absolute_config = Config::parse(&format!(
            "[sound-music]\nsoundfont = {}\n",
            absolute.to_string_lossy()
        ));
        let absolute_custom = MusicAudioConfig::from_config(Some(&absolute_config), base);
        assert_eq!(absolute_custom.soundbank, Some(absolute));
    }

    struct MemoryAssets {
        entries: HashMap<String, Vec<u8>>,
    }

    impl cg_asset::AssetSource for MemoryAssets {
        fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, cg_asset::pff::PffError> {
            for (key, bytes) in &self.entries {
                if key.eq_ignore_ascii_case(name) {
                    return Ok(Some(bytes.clone()));
                }
            }
            Ok(None)
        }

        fn exists(&mut self, name: &str) -> bool {
            self.entries
                .keys()
                .any(|key| key.eq_ignore_ascii_case(name))
        }
    }

    fn format0_midi(track: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"MThd");
        bytes.extend_from_slice(&6u32.to_be_bytes());
        bytes.extend_from_slice(&0u16.to_be_bytes()); // format 0
        bytes.extend_from_slice(&1u16.to_be_bytes()); // one track
        bytes.extend_from_slice(&96u16.to_be_bytes()); // ticks/quarter
        bytes.extend_from_slice(b"MTrk");
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend_from_slice(track);
        bytes
    }

    /// One-note format-0 SMF: 96 ticks/quarter, note on at tick zero,
    /// note off at tick 96 (0.5 s at the default tempo), then end-of-track
    /// padding. The padding deliberately checks that row continuation follows
    /// the oracle's final streamed event rather than the SMF meta end time.
    fn one_note_midi() -> Vec<u8> {
        format0_midi(&[
            0x00, 0xc0, 0x00, // program change, piano
            0x00, 0x90, 60, 96, // note on
            0x60, 0x80, 60, 64, // delta 96, note off
            0x60, 0xff, 0x2f, 0x00, // delta 96, end of track
        ])
    }

    /// Synthetic cue-bearing SMF: controller 63 at tick 96 (0.5 s) and
    /// end-of-track at tick 192 (1.0 s). The bytes are constructed here and
    /// are not extracted game data.
    fn cue_midi() -> Vec<u8> {
        format0_midi(&[
            0x00, 0xc0, 0x00, 0x00, 0x90, 60, 96, 0x60, 0xb0, 0x3f,
            0x00, // delta 96, sequencer cue
            0x30, 0x80, 60, 64, // delta 48, note off after the cue
            0x30, 0xff, 0x2f, 0x00, // delta 48, end of track
        ])
    }

    fn vlq(mut value: u32) -> Vec<u8> {
        let mut bytes = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value != 0 {
            bytes.push(((value & 0x7f) | 0x80) as u8);
            value >>= 7;
        }
        bytes.reverse();
        bytes
    }

    /// Cue whose stream-buffer frontier is later than stream startup but
    /// well before its audible position. More than 675 ordinary events fill
    /// the four prefilled 85-event normal buffers and the first 335-event
    /// reconstruction-buffer refill; the cue is therefore written when the
    /// zero-length first normal buffer is recycled. Its frontier is recognized
    /// at the second normal buffer's completion (tick 48, 0.25 s), while the
    /// cue itself sounds at tick 240 (1.25 s).
    fn deep_cue_midi() -> Vec<u8> {
        let mut track = Vec::new();
        let mut current_tick = 0u32;
        track.extend(vlq(0));
        track.extend_from_slice(&[0xc0, 0x00]);
        for index in 1..=680u32 {
            let tick = match index {
                1..=84 => 0,
                85..=169 => 48,
                170..=254 => 96,
                255..=339 => 144,
                _ => 192,
            };
            track.extend(vlq(tick - current_tick));
            current_tick = tick;
            track.extend_from_slice(&[0xb0, 0x01, 0x00]);
        }
        track.extend(vlq(240 - current_tick));
        track.extend_from_slice(&[0xb0, 0x3f, 0x00]);
        track.extend(vlq(48));
        track.extend_from_slice(&[0xff, 0x2f, 0x00]);
        format0_midi(&track)
    }

    fn render_interleaved_samples(source: &mut MidiMusicSource, count: usize) {
        for _ in 0..count {
            source.next().expect("music source is infinite");
        }
    }

    const TEST_MPL: &str = "T1.MID,1
T2.MID,2
<
1,0
1,0
<
1,0
2,0
<
1,0
2,0
<
1,0
2,0
<
1,0
2,0
<
1,0
2,0
<
1,0
2,0
<
1,0
2,0
<
";

    #[test]
    fn end_of_sequence_advances_pad_into_flight_and_renders_audio() {
        let soundfont = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/extras/sound fonts/gm.sf2");
        if !soundfont.exists() {
            return;
        }
        let midi = one_note_midi();
        let mut assets = MemoryAssets {
            entries: HashMap::from([
                ("T1.MID".to_string(), midi.clone()),
                ("T2.MID".to_string(), midi),
            ]),
        };
        let playlist = cg_mission::parse_mpl(TEST_MPL).expect("test MPL parses");
        let config = MusicAudioConfig {
            soundbank: Some(soundfont),
            volume: 1.0,
        };
        let (mut driver, warnings) =
            MidiMusicDriver::load_from_assets(&mut assets, &playlist, &config)
                .expect("test soundfont and MIDI load");
        assert!(
            warnings.is_empty(),
            "unexpected load warnings: {warnings:?}"
        );

        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        sequencer.start_mission();
        assert_eq!(sequencer.active_slot, Some((1, 0)));
        driver.sync(&mut sequencer);

        let mut source = driver.source();
        let mut nonzero = false;
        // Render one wall-clock second of stereo frames. The note ends at
        // 0.5 s, so the sequence end must have been published within this span.
        for _ in 0..(MUSIC_SAMPLE_RATE as usize * 2) {
            let sample = source.next().expect("music source is infinite");
            nonzero |= sample.abs() > 0.000_001;
        }
        assert!(nonzero, "soundfont synthesis produced audible samples");
        assert_eq!(lock_events(&driver.state).len(), 1, "end event published");

        driver.sync(&mut sequencer);
        assert_eq!(
            sequencer.active_row(),
            Some(1),
            "pad end activates the queued flight row"
        );
        assert_eq!(sequencer.active_slot, Some((2, 0)));
    }

    #[test]
    fn dls_fallback_backend_advances_and_renders_audio() {
        let soundbank = [Path::new(WINDOWS_SYSTEM_DLS), Path::new(MACOS_SYSTEM_DLS)]
            .into_iter()
            .find(|path| path.is_file());
        let Some(soundbank) = soundbank else {
            return;
        };
        let midi = one_note_midi();
        let mut assets = MemoryAssets {
            entries: HashMap::from([
                ("T1.MID".to_string(), midi.clone()),
                ("T2.MID".to_string(), midi),
            ]),
        };
        let playlist = cg_mission::parse_mpl(TEST_MPL).expect("test MPL parses");
        let config = MusicAudioConfig {
            soundbank: Some(soundbank.to_path_buf()),
            volume: 1.0,
        };
        let (mut driver, warnings) =
            MidiMusicDriver::load_from_assets(&mut assets, &playlist, &config)
                .expect("system DLS and MIDI load");
        assert!(
            warnings.is_empty(),
            "unexpected load warnings: {warnings:?}"
        );

        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        sequencer.start_mission();
        driver.sync(&mut sequencer);
        let mut source = driver.source();
        let mut nonzero = false;
        for _ in 0..(MUSIC_SAMPLE_RATE as usize * 2) {
            let sample = source.next().expect("music source is infinite");
            nonzero |= sample.abs() > 0.000_001;
        }
        assert!(nonzero, "DLS synthesis produced audible samples");
        assert_eq!(lock_events(&driver.state).len(), 1, "end event published");
        driver.sync(&mut sequencer);
        assert_eq!(sequencer.active_slot, Some((2, 0)));
    }

    #[test]
    fn controller63_already_emitted_at_startup_is_missed() {
        let soundfont = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/extras/sound fonts/gm.sf2");
        if !soundfont.exists() {
            return;
        }
        let mut assets = MemoryAssets {
            entries: HashMap::from([
                ("T1.MID".to_string(), cue_midi()),
                ("T2.MID".to_string(), one_note_midi()),
            ]),
        };
        let playlist = cg_mission::parse_mpl(TEST_MPL).expect("test MPL parses");
        let config = MusicAudioConfig {
            soundbank: Some(soundfont),
            volume: 1.0,
        };
        let (mut driver, warnings) =
            MidiMusicDriver::load_from_assets(&mut assets, &playlist, &config)
                .expect("test soundfont and MIDI load");
        assert!(
            warnings.is_empty(),
            "unexpected load warnings: {warnings:?}"
        );

        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        sequencer.start_mission();
        driver.sync(&mut sequencer);
        assert_eq!(sequencer.active_slot, Some((1, 0)));
        // This small clip's cue is in the initial stream-buffer fill. The
        // oracle recognizes that frontier as the stream starts, before this
        // later adaptive queue exists, so the audible cue cannot use it.
        sequencer.queue_row(2, 0x8000_0002);

        let mut source = driver.source();
        // 0.6 s is past the 0.5 s audible cue but before the 0.75 s
        // stream end, isolating cue loss from natural end-of-track takeover.
        render_interleaved_samples(&mut source, MUSIC_SAMPLE_RATE as usize * 6 / 5);
        driver.sync(&mut sequencer);
        assert_eq!(
            sequencer.active_row(),
            Some(0),
            "an already-emitted cue is permanently missed even though it becomes audible later"
        );
    }

    #[test]
    fn dls_controller63_frontier_and_audible_cue_ordering_is_preserved() {
        let soundbank = [Path::new(WINDOWS_SYSTEM_DLS), Path::new(MACOS_SYSTEM_DLS)]
            .into_iter()
            .find(|path| path.is_file());
        let Some(soundbank) = soundbank else {
            return;
        };
        let mut assets = MemoryAssets {
            entries: HashMap::from([
                ("T1.MID".to_string(), deep_cue_midi()),
                ("T2.MID".to_string(), one_note_midi()),
            ]),
        };
        let playlist = cg_mission::parse_mpl(TEST_MPL).expect("test MPL parses");
        let config = MusicAudioConfig {
            soundbank: Some(soundbank.to_path_buf()),
            volume: 1.0,
        };
        let (mut driver, warnings) =
            MidiMusicDriver::load_from_assets(&mut assets, &playlist, &config)
                .expect("system DLS and cue MIDI load");
        assert!(
            warnings.is_empty(),
            "unexpected load warnings: {warnings:?}"
        );

        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        sequencer.start_mission();
        driver.sync(&mut sequencer);
        sequencer.queue_row(2, 0x8000_0002);

        let mut source = driver.source();
        render_interleaved_samples(&mut source, MUSIC_SAMPLE_RATE as usize * 3 / 5);
        driver.sync(&mut sequencer);
        assert_eq!(sequencer.active_row(), Some(0));
        render_interleaved_samples(&mut source, MUSIC_SAMPLE_RATE as usize * 2);
        driver.sync(&mut sequencer);
        assert_eq!(sequencer.active_row(), Some(2));
        assert_eq!(sequencer.active_slot, Some((2, 0)));
    }

    #[test]
    fn controller63_frontier_arms_but_audible_cue_advances_mode2_queue() {
        let soundfont = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/extras/sound fonts/gm.sf2");
        if !soundfont.exists() {
            return;
        }
        let mut assets = MemoryAssets {
            entries: HashMap::from([
                ("T1.MID".to_string(), deep_cue_midi()),
                ("T2.MID".to_string(), one_note_midi()),
            ]),
        };
        let playlist = cg_mission::parse_mpl(TEST_MPL).expect("test MPL parses");
        let config = MusicAudioConfig {
            soundbank: Some(soundfont),
            volume: 1.0,
        };
        let (mut driver, warnings) =
            MidiMusicDriver::load_from_assets(&mut assets, &playlist, &config)
                .expect("test soundfont and MIDI load");
        assert!(
            warnings.is_empty(),
            "unexpected load warnings: {warnings:?}"
        );

        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        sequencer.start_mission();
        driver.sync(&mut sequencer);
        assert_eq!(sequencer.active_slot, Some((1, 0)));
        sequencer.queue_row(2, 0x8000_0002); // combat row, adaptive replace/transition mode

        let mut source = driver.source();
        // 0.3 s is past the 0.25 s recognition frontier but before the
        // 1.25 s audible cue. Frontier recognition alone must not switch rows.
        render_interleaved_samples(&mut source, MUSIC_SAMPLE_RATE as usize * 3 / 5);
        driver.sync(&mut sequencer);
        assert_eq!(
            sequencer.active_row(),
            Some(0),
            "cue frontier recognition arms the transition but does not itself switch rows"
        );

        // Reach 1.3 s of stereo playback (two interleaved samples per frame).
        render_interleaved_samples(&mut source, MUSIC_SAMPLE_RATE as usize * 2);
        driver.sync(&mut sequencer);
        assert_eq!(
            sequencer.active_row(),
            Some(2),
            "the armed audible cue activates queued combat row"
        );
        assert_eq!(sequencer.active_slot, Some((2, 0)));
    }

    #[test]
    fn stock_a_mpl_midis_are_accepted_by_fluidsynth_dls_backend() {
        let soundbank = [Path::new(WINDOWS_SYSTEM_DLS), Path::new(MACOS_SYSTEM_DLS)]
            .into_iter()
            .find(|path| path.is_file());
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        let (Some(soundbank), true) = (soundbank, archive.exists()) else {
            return;
        };
        let mut backend = load_soundbank(soundbank, SoundBankKind::Dls)
            .expect("system DLS loads through fluidsynth-rs");
        let file = std::fs::File::open(&archive).unwrap();
        let mut pff = cg_asset::pff::Pff::open(file).unwrap();
        let mpl = pff.extract("A.MPL").unwrap().expect("A.MPL in archive");
        let playlist = cg_mission::parse_mpl(&String::from_utf8_lossy(&mpl)).unwrap();
        assert!(!playlist.slots.is_empty());
        for (_, filename) in playlist.slots {
            let bytes = pff
                .extract(&filename)
                .unwrap()
                .unwrap_or_else(|| panic!("{filename} in archive"));
            backend
                .prepare_clip(&bytes)
                .unwrap_or_else(|error| panic!("{filename} accepted by fluidsynth-rs: {error}"));
        }
    }

    #[test]
    fn stock_a_mpl_midis_are_rustysynth_smf_files() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !path.exists() {
            return;
        }
        let file = std::fs::File::open(&path).unwrap();
        let mut pff = cg_asset::pff::Pff::open(file).unwrap();
        let mpl = pff.extract("A.MPL").unwrap().expect("A.MPL in archive");
        let playlist = cg_mission::parse_mpl(&String::from_utf8_lossy(&mpl)).unwrap();
        assert!(!playlist.slots.is_empty());
        for (_, filename) in playlist.slots {
            let bytes = pff
                .extract(&filename)
                .unwrap()
                .unwrap_or_else(|| panic!("{filename} in archive"));
            let timing = parse_smf_timing(&bytes)
                .unwrap_or_else(|error| panic!("{filename} cue timing parses: {error}"));
            if filename == "GAFLIGHT.MID" {
                assert_eq!(timing.division, 240);
                assert_eq!(timing.cue_ticks, vec![7_680, 7_680, 13_440, 17_280]);
                assert_eq!(timing.end_tick, 23_040);
                let cue_timings = oracle_stream_cue_timings(&timing.stream_events);
                assert_eq!(cue_timings.len(), 4);
                let want = [
                    (16.2712, 12.2034),
                    (16.2712, 13.705519895833),
                    (28.4746, 24.3241728125),
                    (36.6102, 32.175874270833),
                ];
                for (cue, &(want_time, want_recognition)) in cue_timings.iter().zip(&want) {
                    assert!((cue.time - want_time).abs() < 0.000_001);
                    assert!((cue.recognition_time - want_recognition).abs() < 0.000_001);
                }
                let stream_end = timing
                    .stream_events
                    .last()
                    .map(|event| event.time)
                    .unwrap_or(0.0);
                assert!((stream_end - 48.800888).abs() < 0.000_001);
            }
            let mut cursor = std::io::Cursor::new(bytes.as_slice());
            let midi = MidiFile::new(&mut cursor)
                .unwrap_or_else(|error| panic!("{filename} parses as SMF: {error}"));
            assert!(midi.get_length() > 0.0, "{filename} has positive duration");
        }
    }
}
