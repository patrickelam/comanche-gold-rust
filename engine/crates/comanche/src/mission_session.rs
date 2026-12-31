use crate::cockpit_light::CockpitPanel;
use crate::draw2d::{draw_centered, draw_fnt_centered, draw_hud_centered, draw_text, fill_rect};
use crate::input::FlightInputIntegrator;
use crate::cli_config::RendererMode;
use crate::mission_audio::MissionAudio;
use crate::mission_end::{
    mission_end_kind, objective_end_key_pressed, MissionEndCommand, MissionEndFlow, MissionEndKind,
    MissionEndPhase,
};
use crate::mission_objects::PlayerModel;
use crate::mission_objects::{
    cycle_render_distance_level, first_object_binding_for_slot, first_object_binding_indices_by_slot,
    articulated_player_visual_object, object_lod_depth_scale,
    object_view_plane_scale, render_object_binding, render_player_ownship,
    sync_dynamic_object_render_bindings_into,
    sync_dynamic_object_render_bindings_view, visibility_plot_slot_scaled, ObjectRangeScale,
    ObjectRenderBinding,
};
use crate::mission_setup::{build_mission_session_sized, install_mission_audio};
use crate::mission_setup::{composite_cockpit, nearest_palette_index, type_collision_profile};
use crate::mission_visuals::newest_ordnance_candidate;
use crate::mission_visuals::{
    draw_ordnance_visual_objects, OrdnanceAssets, OrdnanceVisualAssets, OrdnanceVisualObject,
    RenderTiming,
};
use crate::net_client;
use crate::{audio, bar0, camera, cockpit_light, hud, input, mfd, music_audio, music_input};
use cg_asset::AssetSource;
use cg_core::config::{ALTITUDE_LOCK_ENTRY, CHAT_CHEAT, MP_RESPAWN, SIM_PAUSE};
use cg_core::{
    FlightInput, Keybinds, CYCLIC_LIMIT_OVERRIDE, DEBRIEF_EXIT, DEBRIEF_PLAYBACK, DEBRIEF_RESTART,
    FIRE, MISSION_END, MISSION_EXIT, REPLAY_TAKEOVER, TARGET_BREAK, TARGET_CYCLE,
    TEAM_MATE_ORDERS,
};
use cg_render::text::{draw_text as draw_fnt_text, draw_text_baseline, measure_text};
use cg_render::{
    render_full, render_sun_lens_flare, Camera, CloudLayer, Frame, RenderParams, SkyGradient,
    Terrain,
};
use cg_shell::{FrameSource, InputState};

#[path = "mission_session/audio.rs"]
mod audio_runtime;
mod cheats;
mod debrief;
mod mfd_tads;
mod multiplayer;
mod pause;
mod replay;
pub(crate) mod rocket_burst;
mod types;
mod view;

pub(crate) use audio_runtime::{FireFeedback, WarnlockCadence};
pub(crate) use cheats::*;
pub(crate) use replay::*;
pub(crate) use types::*;
pub(crate) use view::*;

/// Accumulator and latest averaged snapshot of shell-reported CPU frame
/// stage timing for the `--fps` diagnostic readout. Frames accumulate over
/// a one-second window parallel to the FPS counter; the averaged snapshot
/// is what `render` draws, so the on-screen text is stable rather than
/// flickering per frame. Diagnostic presentation only - nothing here feeds
/// simulation or canonical rendering.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FrameTimingAccum {
    window_start: Option<std::time::Instant>,
    frames: u32,
    advance: std::time::Duration,
    render: std::time::Duration,
    gpu_world: std::time::Duration,
    convert_upload: std::time::Duration,
    present: std::time::Duration,
    total: std::time::Duration,
    /// Last completed one-second averages in microseconds, in stage order:
    /// advance, render, gpu_world, convert_upload, present, total.
    pub(crate) averaged_us: Option<[u64; 6]>,
}

impl FrameTimingAccum {
    pub(crate) fn record(&mut self, timing: cg_shell::PresentedFrameTiming) {
        self.record_at(timing, std::time::Instant::now());
    }

    /// `now` is a parameter rather than a direct clock read so the windowing
    /// arithmetic is testable; production callers use [`Self::record`].
    pub(crate) fn record_at(
        &mut self,
        timing: cg_shell::PresentedFrameTiming,
        now: std::time::Instant,
    ) {
        let window_start = *self.window_start.get_or_insert(now);
        self.frames += 1;
        self.advance += timing.advance;
        self.render += timing.render;
        self.gpu_world += timing.gpu_world;
        self.convert_upload += timing.convert_upload;
        self.present += timing.present;
        self.total += timing.total;
        if now.duration_since(window_start) >= std::time::Duration::from_secs(1) {
            let frames = u128::from(self.frames.max(1));
            let micros = |duration: std::time::Duration| (duration.as_micros() / frames) as u64;
            self.averaged_us = Some([
                micros(self.advance),
                micros(self.render),
                micros(self.gpu_world),
                micros(self.convert_upload),
                micros(self.present),
                micros(self.total),
            ]);
            *self = FrameTimingAccum {
                averaged_us: self.averaged_us,
                ..FrameTimingAccum::default()
            };
        }
    }
}

/// Whether a dead `spectate_until_wipe` lane should leave the crash
/// cinematic for the temporary team-mate spectator camera.
fn spectator_teammate_camera_active(
    player_dead: bool,
    spectate_until_wipe: bool,
    mission_ended: bool,
    wreck_agl: i64,
    sequence_ticks: u64,
) -> bool {
    player_dead
        && spectate_until_wipe
        && !mission_ended
        && camera::death_cinematic_mode(wreck_agl, sequence_ticks, false) == camera::MODE_SPIN
}

pub(crate) struct MissionSession {
    pub(crate) terrain: std::rc::Rc<Terrain>,
    pub(crate) sim: cg_core::Sim,
    pub(crate) keybinds: Keybinds,
    pub(crate) input_integrator: FlightInputIntegrator,
    pub(crate) gamepad_settings: input::GamepadSettings,
    /// Hold-to-scroll state for gamepad menu navigation inside BAR0:
    /// per-direction hold counters driving the delay-then-repeat cadence.
    pub(crate) menu_pad_nav: input::MenuPadNav,
    pub(crate) camera_system: camera::CameraSystem,
    /// Ordered camera modes the non-oracle view-cycle input steps through.
    /// Local presentation data - `[camera] view_cycle` in comanche.cfg, or
    /// `camera::DEFAULT_VIEW_CYCLE` when unconfigured.
    pub(crate) view_cycle: Vec<u8>,
    /// Magnification percentages the non-oracle zoom-preset input steps
    /// through, sorted ascending - `[zoom] zoom_presets` in comanche.cfg, or
    /// `camera::DEFAULT_ZOOM_PRESETS` when unconfigured.
    pub(crate) zoom_presets: Vec<u32>,
    /// Next preset the stepper selects. Manual zooming never moves this
    /// cursor; the first press after any manual adjustment re-enters the
    /// list at whatever position the cursor already holds.
    pub(crate) zoom_preset_index: usize,
    pub(crate) collective: i32,
    /// Oracle byte6 bit 0x10 live-input altitude-lock state.
    pub(crate) altitude_lock_active: bool,
    /// Alt+K/L numeric entry mode. While present its key events are consumed
    /// before ordinary gameplay dispatch.
    pub(crate) altitude_modal: Option<input::AltitudeEntryModal>,
    /// Oracle `>MATE` team-mate orders modal. While present its numeric keys
    /// are consumed before ordinary gameplay dispatch; flight input continues.
    pub(crate) wingman_orders_modal: bool,
    /// Previous user-owned mapper collective byte used by the oracle's
    /// altitude-lock cancellation test (a change larger than 8).
    pub(crate) previous_mapper_collective: i32,
    /// Rocket burst-mode input preset (`[enhancements] rocket_burst_mode`).
    /// Host input mapping only: the mode reshapes local trigger input into
    /// ordinary oracle fire-event counts, so it needs no sim, replay, or
    /// lobby authority and may be cycled freely mid-flight in any session.
    pub(crate) rocket_burst_mode: crate::config_store::RocketBurstMode,
    /// Stateful mapper for the burst preset - one emission decision per
    /// input quantum.
    pub(crate) rocket_burst: rocket_burst::RocketBurstInput,
    /// Smoothed player pitch used by the forward cockpit panel slide.
    pub(crate) panel_pitch_smoothed: i32,
    /// TD-box target persistence timer (oracle DAT_004aedc4 analogue).
    pub(crate) target_persistence_timer: i32,
    pub(crate) target_persistence_id: Option<cg_core::object::ObjectId>,
    /// Oracle DAT_004b3b3c rotor/cockpit-state instrument countdown. It is
    /// explicitly not a damage-event latch.
    pub(crate) rotor_instrument_ticks: i32,
    /// Oracle `DAT_004b3b88`: the previous housekeeping pass's
    /// `DAT_004aa640` radar-AGL sample (object alt − terrain height).
    pub(crate) hud_agl_sample: i32,
    /// Oracle `DAT_004b3b98`: 1/16-EMA of the stored AGL sample.
    pub(crate) hud_agl_ema: i32,
    /// Oracle `DAT_004b3b9c`: eight times the last EMA step; the `004b069f`
    /// `<` marker deflection input on the ALT readout box.
    pub(crate) hud_agl_marker: i32,
    pub(crate) base_horizon: i32,
    pub(crate) cam: Camera,
    pub(crate) frame: Frame,
    /// Reused overscanned world frame for CPU Enhanced roll compositing.
    /// The allocation is resized around the current roll magnitude; the
    /// direct CPU Original path never touches it.
    pub(crate) enhanced_roll_frame: Frame,
    /// Reused backing store for the pre-cockpit sensor image. Ownership is
    /// moved into a local during render so the live framebuffer can mutate
    /// independently; only capacity persists across frames.
    pub(crate) pre_panel_scratch: Vec<u8>,
    /// Shared mission-palette translucency table for polygon deferred blend
    /// classes. Kept outside the rotated/cropped frame because crop creation
    /// intentionally owns pixel/depth buffers while tables are immutable.
    pub(crate) blend_table: std::sync::Arc<Vec<u8>>,
    /// Shared mission atmosphere primary shade table. Polygon fog receives
    /// the CloudLayer slice directly; effect helpers read this immutable copy
    /// through their frame target for hi-color filter textures.
    pub(crate) shade_table: Option<std::sync::Arc<Vec<u8>>>,
    pub(crate) params: RenderParams,
    /// Non-oracle `[enhancements]` render-distance preset levels
    /// (0 = stock, see `RENDER_DISTANCE_SCALE`). `terrain_distance_level`
    /// scales the terrain raycaster mip-quality scalar; `object_distance_level`
    /// scales the object visibility range (cull window, LOD transitions,
    /// matching object fog). The channels are independent Options rows.
    /// Both are presentation-only modes: they never touch sim state, AI
    /// visibility, collision, RNG, or replay digests.
    pub(crate) terrain_distance_level: u8,
    pub(crate) object_distance_level: u8,
    pub(crate) sky: Option<SkyGradient>,
    pub(crate) clouds: Option<CloudLayer>,
    /// Oracle precipitation state selected by mission-header line 33
    /// (`snowfall`: exactly 1 snow, exactly 2 rain, otherwise disabled).
    pub(crate) weather: cg_render::WeatherSystem,
    /// Shared oracle visual-LFSR state consumed by weather respawns. Keeping
    /// it separate from the system mirrors the oracle global stream so future
    /// visual-effect consumers interleave in byte order.
    pub(crate) weather_visual_rng: cg_render::WeatherVisualRng,
    /// Raw `.SKY` star table plus the oracle's persistent twinkle LFSR.
    pub(crate) star_field: Option<Vec<u8>>,
    pub(crate) star_twinkle_seed: u32,
    /// Mission `Moon-Sun Object` 3DO with palettes resolved into the mission
    /// master palette. Drawn as a screen-space sky billboard before terrain.
    pub(crate) celestial_object: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// Oracle DAT_00457fa8: the header object's filename starts with S/s.
    /// This gates the sun-only lens-flare chain independently of whether the
    /// celestial object model itself loaded.
    pub(crate) celestial_is_sun: bool,
    /// Mission-placed render assemblies keyed by sim object handle.
    pub(crate) object_models: Vec<ObjectRenderBinding>,
    /// Type-level adjacent dead/rubble assemblies used when COLL/TIPS spawn
    /// their separate replacement objects dynamically during destruction.
    pub(crate) dead_object_templates: std::collections::HashMap<u32, ObjectRenderBinding>,
    /// Mission-header Line-Of-Sight byte `DAT_0043621e`: nonzero enables
    /// terrain masking of radar and moving-map object blips.
    pub(crate) radar_terrain_mask: bool,
    /// Theater-selected high-detail player model used by external camera
    /// modes: the oracle COMA plot for PLAYER.AI, or the generic articulated
    /// assembly path for host-added helicopters.
    pub(crate) player_model: Option<PlayerModel>,
    /// Cached generated systems diagram for a non-Comanche ownship. None for
    /// PLAYER.AI, whose byte-decoded oracle vector scripts are authoritative.
    pub(crate) player_damage_diagram: Option<mfd::AircraftDamageDiagram>,
    // player world-unit position captured per tick for the poly camera
    pub(crate) player_world: (i64, i64, i64),
    pub(crate) inf: Option<cg_mission::InfResources>,
    pub(crate) message: Option<(String, i32)>,
    /// Byte-decoded terminal-banner/debrief input state surrounding the
    /// trigger latches. Kept in the host because the oracle consumes the
    /// corresponding keys in the mission input/render shell, not in physics.
    pub(crate) end_flow: MissionEndFlow,
    /// Parsed WC3.MNU debrief records (`>STAT`, `>MPS1`/`>MPS2`,
    /// `>COP1`/`>COP2`) captured at session construction. `None` when the
    /// retail script is absent from the asset stack - the debrief falls
    /// back to plain centered text in that case.
    pub(crate) debrief_pages: Option<crate::mission_end::DebriefPages>,
    /// Selected career pilot display name backing the oracle `|$@` string
    /// slot in the `>STAT` title. Empty for direct/CLI mission launches,
    /// which have no career context.
    pub(crate) pilot_name: String,
    /// BAR0 escape-overlay state. `Some` means the overlay owns player input;
    /// the simulation continues to advance and render behind the translucent bar.
    pub(crate) pause: Option<bar0::PauseOverlay>,
    /// Runtime copy of FONTMGR variable X bit 0 from the host preference
    /// image. Retail startup normally clears it; when set it exposes BAR5.
    pub(crate) edit_menu_enabled: bool,
    /// Mission-header type byte at oracle DAT_00436221. The cheat matcher is
    /// disabled only when this byte is exactly 1 (the melee mission type);
    /// it is not a runtime count of connected players.
    pub(crate) mission_type_byte: u8,
    /// Oracle `DAT_004be5fc` analogue: count of accepted typed cheat phrases.
    /// Mission scoring is zeroed whenever this is nonzero. BAR5 editor tokens
    /// do not increment it in the oracle dispatch.
    pub(crate) cheat_counter: u32,
    /// Single-player chat/cheat line-entry buffer. The oracle reuses the
    /// multiplayer chat entry path: unmodified scan 0x13 (R) opens the line,
    /// Enter matches the fixed phrase table, and Escape cancels it.
    pub(crate) cheat_entry: Option<String>,
    /// Engagement state of the host-only mercenary toggle. The oracle tag-7
    /// scan ORs 0x80 into 0x40-flagged objects once; the toggle-off scan
    /// clears 0x80 from dual-flagged objects. The bool is the row's display
    /// state - objects spawned after activation never carry the dual flag
    /// either way, exactly like the oracle one-shot scan. Freeze time and
    /// invisibility need no such latch: their sim lanes are binary states
    /// (the oracle decay is deliberately absent in cg-core), so the menu
    /// reads engagement directly from the sim.
    pub(crate) cheat_mercenary_active: bool,
    /// Windows Pause/Break sim-freeze latch. This is the only mission input
    /// state that suppresses simulation quanta; it opens no menu chrome.
    pub(crate) sim_frozen: bool,
    /// BAR0 `ABRT` end-of-mission command awaiting the next simulation
    /// input quantum. Single-player consumes it as the semantic analogue of
    /// packed command 0x0f; multiplayer publishes it in the input record.
    /// The BAR0 handler runs outside either staging scope, so the pending
    /// latch carries the command across that boundary.
    pub(crate) end_mission_command_pending: bool,
    /// Oracle demo recorder owned directly while the live mission is being
    /// recorded. During playback ownership moves into `replay_pump` so the
    /// pump can consume and mutate camera bytes; after TAKE the same pump
    /// remains the recorder owner to preserve its input-ring frame.
    pub(crate) demo_recorder: Option<cg_core::OracleDemo>,
    /// Active replay pump for REVP/RECP playback. Kept after TAKE until any
    /// consumed-but-unapplied ring frame has released into the sim.
    pub(crate) replay_pump: Option<cg_core::OracleReplayPump>,
    /// Edge counts and special commands accumulated between the oracle's
    /// five-generation-per-second recording boundaries.
    pub(crate) recording_input_backlog: InputBacklog,
    /// Oracle scoring gate: any session entered through playback - or any
    /// mission that uses playback - can no longer mint career progress.
    pub(crate) playback_entered: bool,
    /// Latched multiplayer respawn request under the `manual_respawn`
    /// death policy: set by the MP_RESPAWN key edge while the local hull
    /// is dead, re-emitted on every input quantum until the lane
    /// revives so a request that lands inside the 0xc-tick death dwell
    /// is not lost.
    pub(crate) mp_respawn_requested: bool,
    /// One-shot guard for the local-pilot "shot down" notice - set on the
    /// dead rising edge, cleared when the lane revives.
    pub(crate) mp_death_noticed: bool,
    /// User-selected camera mode captured on the dead rising edge under
    /// `spectate_until_wipe`. The forced team-mate spectator view is
    /// session-local presentation state; if a lane ever revives or the
    /// session is rebuilt, this value prevents that temporary override
    /// from becoming the pilot's persistent camera choice.
    pub(crate) mp_spectator_camera_restore_mode: Option<u8>,
    /// Last weapon class packed into the multiplayer input record. Byte 7
    /// carries an absolute selection, while locally visible weapon state is
    /// authoritative server output that necessarily lags input production.
    /// Packing that lagged state directly would turn the wire value into a
    /// feedback loop that re-asserts stale selections. Carrying the last
    /// packed choice forward keeps the record stable until the next edge.
    pub(crate) mp_weapon_slot: Option<cg_core::WeaponSlot>,
    /// Same carry-forward for the absolute target-memory/priority mode
    /// bits in byte 7 - they are seeded from lane state that lags the
    /// packed record by server replication latency.
    pub(crate) mp_tm_memory_mode: Option<bool>,
    pub(crate) mp_tm_priority_mode: Option<bool>,
    /// Count of `NetSession::peer_left` entries already surfaced to the
    /// pilot - each newly departed lobby slot raises one transient
    /// "player left" message instead of silently freezing on the wire.
    pub(crate) mp_peer_left_reported: usize,
    /// Networked roster display names indexed by sim lane, refreshed from
    /// the staged multiplayer session each quantum for the debrief ranking
    /// rows. Presentation-only - never feeds the sim.
    pub(crate) mp_roster_names: Vec<String>,
    /// Oracle `DAT_004b3ba0` death-latch analogue - the mission tick at
    /// which the local player hull first reached zero, or -1 while the
    /// hull is alive. Session-owned so a rebuilt session can never
    /// inherit a stale death tick from a previous mission; it clears
    /// itself on the first alive observation.
    pub(crate) player_dead_since: i64,
    /// The host's multiplayer session staged for the duration of one
    /// `advance_pointer_net` call - the owned form of the oracle's global
    /// input-mapper → transport linkage. Every mission input body
    /// consumes it exactly like the oracle mapper consumes its global
    /// network object; outside the staging scope the slot is empty.
    pub(crate) active_mp_session: Option<net_client::NetSession>,
    /// Immutable mission-load configuration copied out of the startup Sim
    /// at construction - the authoritative source for mission-static data
    /// in thin-client mode where `self.sim` never steps.
    pub(crate) mission_config: MissionConfig,
    /// Edge-triggered inputs and one-shot commands withheld until networked
    /// input publication is possible. Emptied only when a wire record is
    /// actually published, so fire/scan/command edges are consumed exactly
    /// once even while baseline or prediction state is unavailable.
    pub(crate) mp_input_backlog: InputBacklog,
    /// Interactive thin-client diagnostics - accumulated per
    /// quantum and flushed to the netplay log every 120 frames. Kept off
    /// the simulation path entirely.
    pub(crate) mp_diag_frames: u64,
    pub(crate) mp_diag_advance_micros: u128,
    pub(crate) mp_diag_advance_max_micros: u128,
    pub(crate) mp_diag_render_micros: u128,
    pub(crate) mp_diag_corr_max: i64,
    /// Start of the publication/prediction quantum awaiting its
    /// rendered-frame completion. Diagnostic only; never read by simulation
    /// or protocol logic.
    pub(crate) mp_input_visible_start: Option<std::time::Instant>,
    pub(crate) mp_diag_input_visible_micros: u128,
    pub(crate) mp_diag_input_visible_max_micros: u128,
    pub(crate) mp_diag_input_visible_count: u64,
    /// Last completed presented-frame timestamp and aggregate inter-frame
    /// intervals for the same diagnostic window.
    pub(crate) mp_last_frame_complete: Option<std::time::Instant>,
    pub(crate) mp_diag_frame_interval_micros: u128,
    pub(crate) mp_diag_frame_interval_max_micros: u128,
    pub(crate) mp_diag_frame_interval_count: u64,
    pub(crate) mp_diag_frame_interval_over_25ms: u64,
    /// Thin-client presentation snapshot for the current quantum.
    /// When present this is the authoritative source for camera, world,
    /// HUD/MFD, effects, and audio; the local startup Sim remains static
    /// mission configuration and is not stepped.
    pub(crate) mp_mission_view: Option<std::rc::Rc<MissionView>>,
    /// Number of fixed quanta in the current presented-frame batch and the
    /// quantum index currently being advanced. The shell installs the batch
    /// size once per frame; direct/headless callers leave the batch at one.
    /// Queued network service runs only on the final quantum so input
    /// production in earlier catch-up quanta is never postponed by a burst.
    pub(crate) presented_quanta_total: u32,
    pub(crate) presented_quanta_index: u32,
    /// Previous presented camera pose used only by opt-in continuity
    /// diagnostics. Never read by simulation, prediction, or protocol logic.
    pub(crate) diag_prev_camera_pose: Option<camera::CameraPose>,
    /// Presentation-only cadence for unconfirmed local weapon-fire feedback
    /// in thin-client mode. It never writes ammunition, ordnance, damage, or any
    /// other authoritative state.
    pub(crate) fire_feedback: audio_runtime::FireFeedback,
    /// Presentation-only WARNLOCK boundary state used only when the
    /// replicated view carries a smooth presentation-clock tick. Single-player keeps the
    /// oracle's exact stateless modulo-tick gate.
    pub(crate) warnlock_cadence: audio_runtime::WarnlockCadence,
    /// Presentation-only WARNTORQ boundary state, the torque warning's
    /// instance of the same quantum-burst-safe 32-tick cadence shape. The
    /// threshold it gates is own-lane stress from the typed view; nothing
    /// about the warning is network state.
    pub(crate) warntorq_cadence: audio_runtime::WarnlockCadence,
    /// Escape-menu transition awaiting consumption by the host that owns the
    /// asset source. Kept distinct from the debrief command because BAR0
    /// `EXIT` quits the game rather than returning to the frontend.
    pub(crate) host_request: Option<MissionHostRequest>,
    pub(crate) waypoint_names: Vec<String>,
    /// Mission-header palette adaptation triple `(gamma, saturation, RGB
    /// gains)` retained so `resize_video` can repack the cockpit token
    /// streams at a new framebuffer resolution without reloading the
    /// mission header.
    pub(crate) cockpit_adaptation: (u8, u8, [u8; 3]),
    pub(crate) cockpit_style: crate::cli_config::CockpitStyle,
    /// Pilot seat lateral displacement in model-attachment units from the
    /// flown airframe's vehicle profile. Drives the horizontal panel-art
    /// displacement and the matching live-display rectangle shift so
    /// side-by-side airframes present the panel off-center opposite the
    /// pilot's seat.
    pub(crate) seat_lateral_offset: i32,
    pub(crate) cockpit: Option<CockpitPanel>,
    pub(crate) cockpit_left: Option<CockpitPanel>,
    pub(crate) cockpit_right: Option<CockpitPanel>,
    pub(crate) cockpit_close: Option<CockpitPanel>,
    /// Mission sun state consumed by the cockpit lighting evaluator. The
    /// bearing global has no located direct writer because its retail value
    /// is initialized data at oracle DAT_00424280, not BSS zero.
    pub(crate) sun_pitch_angle: u32,
    pub(crate) sun_bearing: u32,
    /// Little-endian byte image of the oracle 256×256 packed-dword terrain
    /// self-shadow working grid.
    pub(crate) terrain_occlusion: std::sync::Arc<[u8]>,
    pub(crate) hud_fonts: hud::HudFonts,
    /// FONTMGR bank entries 0..=3 used by BAR0's `|0` font escape after the
    /// resolution-class offset: HELV8/HELV12/HELV24/HUD5.
    pub(crate) menu_bar_fonts: [Option<cg_asset::FntFont>; 4],
    pub(crate) hud_colors: hud::HudColors,
    pub(crate) hud_color: u8,
    pub(crate) hud_color_mode: hud::HudColorMode,
    /// Mission palette retained so configured HUD color cycling resolves the
    /// same oracle standard RGB pairs through the active palette.
    pub(crate) palette: Box<[[u8; 3]; 256]>,
    /// Cyclic HMD detail state `DAT_00412633`. The byte-exposed static
    /// initializer is zero; any retail nonzero startup default must come from
    /// an indirect configuration copy that has not yet been isolated.
    pub(crate) hud_detail: u8,
    pub(crate) mfd_color: u8,
    pub(crate) mfd_dark: u8,
    /// Oracle standard-table bright green 33ff33 used by the dynamic rotor
    /// instrument bars. It is fixed hardware-page color, not cyclic HUD color.
    pub(crate) mfd_bright_green: u8,
    /// Oracle fixed damage-page palette entries: dark green 1d921d, amber
    /// faf03f, salmon ff6767. They do not follow the cyclic HUD color mode.
    pub(crate) mfd_healthy: u8,
    pub(crate) mfd_damaged: u8,
    pub(crate) mfd_destroyed: u8,
    pub(crate) mfd_pages: mfd::PageState,
    /// Oracle per-player moving-map zoom scalar at 0x4aa2f8. This is the
    /// world-unit half-span divided by viewport width during rendering.
    pub(crate) map_zoom: i64,
    /// Bits 0x18 of the oracle control byte, decoded to detail mode 0..2.
    pub(crate) map_detail: u8,
    /// Team-mate view target cycle position: -1 before the first F11/F12
    /// press, otherwise an index into [`MissionSession::teammate_candidates`]
    /// (wingman first, then remote player slots). Each team-mate mode
    /// selection advances it so repeated presses walk the roster.
    pub(crate) teammate_cycle: i64,
    /// Oracle 0x451840 luminance-to-palette translation table for the
    /// monochrome sensor framebuffer copy.
    pub(crate) sensor_remap: [u8; 256],
    /// Palette-resolved ordnance effect pen colours.
    pub(crate) ordnance_colors: cg_render::effects::OrdnanceColors,
    /// Extracted oracle ordnance/effect models - projectile bodies, effect
    /// flipbook quads, the GLUE smoke ribbon, the motor flare card, and the
    /// cannon bullet - each with palette-resolved face textures.
    pub(crate) ordnance_assets: OrdnanceAssets,
    pub(crate) sound_assets: std::collections::HashMap<String, Vec<u8>>,
    pub(crate) audio: Option<MissionAudio>,
    /// Digitized-sound mixer state from preference variable G plus host
    /// category trims. The session keeps a copy so scalar prototype paths
    /// (notably the ownship rotor sink) use the same state as oracle voices.
    pub(crate) sfx_mixer: audio::SfxMixer,
    /// Oracle persisted-volume row activations awaiting consumption by the
    /// host that owns `C3.SAV`. The mission machine must not write the save
    /// image directly; menu_app applies these to its authoritative copy and
    /// then calls back into the session for live application.
    pub(crate) pending_preference_audio: Vec<bar0::PauseCommand>,
    /// BAR3/BAR4 writes awaiting host-owned `comanche.cfg` persistence. The
    /// mission machine mutates live control state only; hosts perform file IO
    /// and then rebuild/retain the session according to their own flow.
    pub(crate) control_config_dirty: bool,
    /// BAR2 `|Y.4` blade-visibility write awaiting host-owned `comanche.cfg`
    /// persistence. Live state belongs to the camera system; file IO belongs
    /// to the host shell.
    pub(crate) camera_config_dirty: bool,
    /// Selected target framebuffer resolution shown by BAR0 VIDEO. The row
    /// commits live: hosts rebuild the framebuffer/cockpit art in place and
    /// persist the choice, matching the oracle's mid-flight video rebuild.
    pub(crate) configured_resolution: (usize, usize),
    pub(crate) video_config_dirty: bool,
    /// BAR6 host-only GPU/CPU renderer write awaiting host-owned
    /// `comanche.cfg` persistence. Live presentation state belongs to the
    /// session; file IO belongs to the host shell.
    pub(crate) gpu_renderer_config_dirty: bool,
    /// BAR6 host-only anti-aliasing write awaiting host-owned `comanche.cfg`
    /// persistence. Live presentation state belongs to the session; file IO
    /// belongs to the host shell.
    pub(crate) anti_aliasing_config_dirty: bool,
    /// BAR6 host-only terrain/object distance write awaiting host-owned
    /// `comanche.cfg` persistence. These levels scale presentation visibility
    /// only; they never enter the deterministic simulation or network input.
    pub(crate) render_distance_config_dirty: bool,
    /// Live copies of the oracle eight-step audio rows. They mirror the
    /// applied preference block and let BAR2 adjustments affect the running
    /// mixer immediately even though the save image itself is host-owned.
    pub(crate) sound_volume_index: u8,
    pub(crate) in_game_music_index: u8,
    pub(crate) menu_music_index: u8,
    /// Oracle in-game music gain derived from preference variable M when a
    /// preference block has been applied. `None` means the legacy host config
    /// value remains in effect for direct/headless construction paths.
    pub(crate) mission_music_gain_override: Option<f32>,
    /// Ownship-loop sink, created lazily once the rotor first turns.
    /// Volume tracks rotor output each tick - the oracle's positional-loop
    /// pipeline is the exact model, this is the prototype. The loop asset is
    /// view dependent: INSIDE.WAV for interior tracked views and COMANCHE.WAV
    /// otherwise. ROTOR.KDA is the generic sound-3 rotor loop table entry,
    /// not the caseD ownship exterior selection.
    pub(crate) rotor_loop: Option<rodio::Sink>,
    /// Numbered sound identity backing `rotor_loop`; zero means no voice has
    /// been started yet. The sink is restarted only when camera tracking
    /// changes this identity.
    pub(crate) rotor_loop_sound_number: u8,
    /// Constant quiet propulsion bed for player-driven ground vehicles. This
    /// is deliberately separate from the positional object motion loop: the
    /// motion layer is speed-responsive and drops out at zero speed, while
    /// this host-local layer represents the running engine.
    pub(crate) ground_engine_loop: Option<rodio::Sink>,
    /// Numbered sound identity backing `ground_engine_loop`; zero means no
    /// voice has been started yet.
    pub(crate) ground_engine_loop_sound_number: u8,
    /// Persistent positional ordnance loops keyed by the sim's packed object
    /// key. Each entry is the host analogue of one oracle mixer voice bound
    /// to an object/sample pair; values are `(sound_number, voice, control)`.
    /// The physical sink itself lives in MissionAudio's per-voice slot so a
    /// one-shot allocation can steal and stop it centrally.
    pub(crate) object_loop_voices:
        std::collections::HashMap<u64, (u8, usize, std::sync::Arc<std::sync::atomic::AtomicU16>)>,
    /// Mission music: MPL sequencer plus adaptive controller. The optional
    /// driver is installed for interactive mission sessions when the SoundFont
    /// and MIDI members are available; headless/test sessions may run the same
    /// logical state machine without synthesis.
    pub(crate) music_sequencer: Option<cg_mission::MusicSequencer>,
    pub(crate) music_adaptive: Option<cg_mission::AdaptiveMusic>,
    pub(crate) music_driver: Option<music_audio::MidiMusicDriver>,
    /// Player hull at spawn - the adaptive music dire threshold is two
    /// thirds of initial hp.
    pub(crate) player_initial_hp: i64,
    /// Latest simulation-half camera pose. Written by `advance`, consumed
    /// by `render` - the fixed-timestep split point.
    pub(crate) view: camera::CameraPose,
    /// `--fps` diagnostic readout state: presented-frame count in the
    /// current one-second window and the last completed measurement.
    pub(crate) show_fps: bool,
    pub(crate) fps_window_start: std::time::Instant,
    pub(crate) fps_frames: u32,
    pub(crate) fps_value: u32,
    /// Shell-reported per-stage CPU frame timing: accumulation for the
    /// current one-second window plus the last completed per-frame averages
    /// drawn beneath the FPS readout. Diagnostic presentation only.
    pub(crate) frame_timing: FrameTimingAccum,
    /// Compile-time DAT_00460b34 lane values after the oracle's post-load
    /// reconciliation: DEST markers have been replaced by the initial unit
    /// census, while KILL operands remain their byte count. Death bookkeeping
    /// is applied dynamically by subtracting the sim kill count.
    /// Interactive presentation backend selected by the Video options. GPU is
    /// the preferred default; both backends affect only shell presentation
    /// hooks and never the simulation or canonical headless framebuffer bytes.
    pub(crate) renderer_mode: RendererMode,
    /// MSAA mode for the hardware world renderer.
    pub(crate) gpu_msaa: crate::config_store::GpuMsaaMode,
    /// FXAA post-process selection for the hardware world renderer.
    pub(crate) gpu_fxaa: bool,
    /// Sample counts supported by the active presentation adapter/format.
    /// Until the shell reports capabilities, only the portable 1x/4x baseline
    /// is exposed; 2x appears after an affirmative adapter query.
    pub(crate) gpu_capabilities: cg_shell::GpuDisplayCapabilities,
    /// Lazily created hardware world renderer owned by this mission session.
    /// Dropping/rebuilding the session drops every mission-specific GPU
    /// texture with it.
    pub(crate) gpu_renderer: Option<crate::mission_gpu::GpuWorldRenderer>,
    /// Set after a reported GPU presentation failure; the session then keeps
    /// the CPU path rather than repeatedly presenting an incomplete world.
    pub(crate) gpu_fallback_reported: bool,
    /// Single-player request for the shell to exclude the next GPU-backend
    /// transition's presentation interval from fixed-step simulation time.
    /// The renderer upload is synchronous, so without that timebase shift
    /// the accumulator would treat the stall as elapsed gameplay time and
    /// fast-forward catch-up quanta afterward.
    pub(crate) presentation_time_pause_pending: bool,
    /// Source-space world aperture used by the GPU presentation path.
    pub(crate) gpu_overlay_viewport: (i32, i32, i32, i32),
    /// Explicit cockpit-panel paint coverage for the indexed GPU overlay.
    /// Palette byte zero is a legitimate shaded cockpit color, so coverage
    /// cannot be inferred from color alone.
    pub(crate) gpu_overlay_coverage: Vec<u8>,
    /// Nonzero nearest-black palette byte substituted for covered cockpit
    /// pixels whose oracle shade-table result is zero. The shell's indexed
    /// shader can then keep treating literal zero as the transparency key.
    pub(crate) gpu_black_index: u8,
    /// Source-space target-lock TADS inset recorded while the CPU overlay is
    /// drawn. The hardware pass uses it as a second scissored world viewport.
    pub(crate) gpu_tads_viewport: Option<(i32, i32, i32, i32)>,
    pub(crate) gpu_tads_target: Option<cg_core::object::ObjectId>,
    /// Source-space pilot-view sensor-feed inset. This shares the hardware
    /// second-pass slot with TADS because the MFD selects at most one of
    /// those image variants in a frame.
    pub(crate) gpu_sensor_viewport: Option<(i32, i32, i32, i32)>,
    /// Most recent render-pass timing breakdown, consumed by debug-frame.
    pub(crate) last_render_timing: RenderTiming,
}

impl MissionSession {
    /// Advance the object simulation and the oracle precipitation motion hook
    /// together. Headless/replay drivers use the same wrapper as interactive
    /// input so weather cadence does not depend on the presentation path.
    pub(crate) fn step_simulation(&mut self, inputs: &cg_core::SimInputs) {
        self.sim.step(inputs);
        self.weather
            .tick(self.sim.wind.vector_x, self.sim.wind.vector_z);
    }

    /// Presentation-plane player object: predicted/authoritative state-sync
    /// state when the thin client is active, otherwise the local simulation object.
    /// The clone is deliberate: input-half glue must not hold a borrow across
    /// mutable session/audio/camera operations.
    pub(crate) fn presentation_player_object(&self) -> Option<cg_core::Object> {
        self.mp_mission_view
            .as_ref()
            .and_then(|view| view.player_object())
            .map(|entry| entry.object.clone())
            .or_else(|| {
                self.sim
                    .player
                    .and_then(|id| self.sim.objects.get(id))
                    .cloned()
            })
    }

    /// Camera-relative positional volume for an ownship propulsion loop. The
    /// source object must be the same presentation-plane object that drives
    /// camera/instrument state; in thin-client mode the startup `Sim` never ticks
    /// and therefore cannot supply external-camera attenuation.
    pub(crate) fn ownship_loop_positional_volume_byte(&self) -> Option<u8> {
        self.presentation_player_object().and_then(|player| {
            audio::positional_volume_byte(
                player.x - self.cam.x,
                player.z - self.cam.z,
                player.alt - self.cam.alt,
                audio::ROTOR_LOOP_RANGE_CLASS as u32,
            )
        })
    }

    pub(crate) fn presentation_tick(&self) -> i64 {
        self.mp_mission_view
            .as_ref()
            .map(|view| view.tick)
            .unwrap_or(self.sim.tick)
    }

    pub(crate) fn presentation_mission_end_kind(&self) -> Option<MissionEndKind> {
        if let Some(view) = self.mp_mission_view.as_ref() {
            return match view.mission_state {
                1 => Some(MissionEndKind::Win),
                2 => Some(MissionEndKind::End),
                3 => {
                    let hull = view.player_object().map(|entry| entry.object.hull).unwrap_or(0);
                    if hull < 1 {
                        Some(MissionEndKind::PlayerDown)
                    } else {
                        Some(MissionEndKind::Lose)
                    }
                }
                _ if view.mission_ended => Some(MissionEndKind::End),
                _ => None,
            };
        }
        mission_end_kind(&self.sim)
    }

    /// Consume a host transition requested by BAR0. Menu-shell and direct
    /// mission hosts interpret restart differently because only they own the
    /// asset source needed to rebuild the mission machine.
    pub(crate) fn take_host_request(&mut self) -> Option<MissionHostRequest> {
        self.host_request.take()
    }

    /// Drain BAR0 activations for the oracle-persisted audio rows G/M/GA.
    /// The host owns the authoritative preference image and its opportunistic
    /// write; applying them here would invert that ownership boundary.
    pub(crate) fn take_preference_audio_commands(&mut self) -> Vec<bar0::PauseCommand> {
        std::mem::take(&mut self.pending_preference_audio)
    }

    /// Consume the host-config write flags raised by BAR0 CONTROL/OPTIONS,
    /// DETAIL camera rows, or VIDEO rows. File IO remains with the
    /// interactive host.
    pub(crate) fn take_config_persistence_flags(
        &mut self,
    ) -> (bool, bool, bool, bool, bool, bool) {
        (
            std::mem::take(&mut self.control_config_dirty),
            std::mem::take(&mut self.camera_config_dirty),
            std::mem::take(&mut self.video_config_dirty),
            std::mem::take(&mut self.gpu_renderer_config_dirty),
            std::mem::take(&mut self.anti_aliasing_config_dirty),
            std::mem::take(&mut self.render_distance_config_dirty),
        )
    }

    /// Rebuild the live framebuffer and resolution-scaled cockpit art at
    /// `configured_resolution`, mid-flight. Presentation-only: the sim,
    /// object arena, and multiplayer network state are untouched, and the MFD
    /// viewport rects re-derive from `frame` dimensions every render pass.
    /// Used by hosts when BAR6's VIDEO row commits a new resolution.
    pub(crate) fn resize_video(&mut self, assets: &mut dyn AssetSource) {
        let (width, height) = self.configured_resolution;
        if (width, height) == (self.frame.width, self.frame.height) {
            return;
        }
        let mut frame = Frame::new(width.max(64), height.max(64));
        frame.blend_table = Some(self.blend_table.clone());
        frame.shade_table = self.shade_table.clone();
        self.frame = frame;
        self.base_horizon = (crate::cockpit_custom::viewport_rects_for_style(
            self.cockpit_style,
            width as i32,
            height as i32,
            self.seat_lateral_offset,
        )
        .forward_world
        .h
            / 2)
        .max(1);
        self.cam.horizon = self.base_horizon;
        let palette: &[[u8; 3]; 256] = &self.palette;
        let blend_table: &[u8] = &self.blend_table;
        let adaptation = self.cockpit_adaptation;
        self.cockpit = crate::mission_setup::load_forward_cockpit_panel(
            assets,
            palette,
            blend_table,
            adaptation,
            width,
            height,
            self.cockpit_style,
            &self.hud_fonts,
            self.seat_lateral_offset,
        );
        self.cockpit_left = crate::mission_setup::load_cockpit_pair_named(
            assets,
            palette,
            blend_table,
            adaptation,
            "CC_LT.PCX",
            "CC_LTZ.PCX",
            width,
            height,
            false,
        );
        self.cockpit_right = crate::mission_setup::load_cockpit_pair_named(
            assets,
            palette,
            blend_table,
            adaptation,
            "CC_RT.PCX",
            "CC_RTZ.PCX",
            width,
            height,
            false,
        );
        self.cockpit_close = crate::mission_setup::load_cockpit_pair_named(
            assets,
            palette,
            blend_table,
            adaptation,
            "CC_WIN.PCX",
            "CC_WINZ.PCX",
            width,
            height,
            false,
        );
    }

    /// Copy the live flight tuning used for config persistence. Sessions
    /// without a helicopter flight model retain oracle defaults rather than
    /// dropping the control keys from the file.
    pub(crate) fn flight_tuning_snapshot(&self) -> cg_core::FlightTuning {
        self.sim
            .flight
            .as_ref()
            .map(|flight| flight.tuning)
            .unwrap_or_else(cg_core::FlightTuning::oracle)
    }

    /// Apply the audio-related bytes of the 64-byte oracle preference image.
    /// G is the single digitized-sound master and, like M, uses the oracle's
    /// OS-mixer `setting × 0x2000` conversion; GA is consumed by the frontend
    /// menu-music path rather than here. Updating G preserves any host-only
    /// runtime category trims already present in the mixer.
    pub(crate) fn apply_preference_block(&mut self, prefs: &cg_core::savegame::PreferenceBlock) {
        self.edit_menu_enabled =
            prefs.bytes[cg_core::savegame::PREF_EDIT_MENU_ENABLE_INDEX] & 1 != 0;
        self.sound_volume_index = prefs.sound_volume_index();
        self.in_game_music_index = prefs.in_game_music_index();
        self.menu_music_index = prefs.menu_music_index();
        self.sfx_mixer = self
            .sfx_mixer
            .with_master_volume_index(prefs.sound_volume_index());
        if let Some(audio) = self.audio.as_ref() {
            audio.set_sfx_mixer(self.sfx_mixer);
        }
        let music_gain = audio::in_game_music_output_gain(prefs.in_game_music_index());
        self.mission_music_gain_override = Some(music_gain);
        if let Some(driver) = self.music_driver.as_mut() {
            driver.set_volume(music_gain);
        }
        if let Some(audio) = self.audio.as_ref() {
            audio.set_music_volume(music_gain);
        }
    }

    /// Eight-step host mixing-control trim for one source category. This is
    /// intentionally outside `PreferenceBlock`: the oracle image contains no
    /// per-category digitized-sound bytes to persist.
    pub(crate) fn set_sfx_category_index(&mut self, category: audio::SfxCategory, index: u8) {
        self.sfx_mixer = self.sfx_mixer.with_category_index(category, index);
        if let Some(audio) = self.audio.as_ref() {
            audio.set_sfx_mixer(self.sfx_mixer);
        }
    }

    pub(crate) fn sfx_category_index(&self, category: audio::SfxCategory) -> u8 {
        audio::volume_scale_byte_index(self.sfx_mixer.category_scale(category))
    }

    /// Cyclic eight-step adjustment used by the live BAR2 host trim rows.
    /// Category state intentionally remains runtime-only because the oracle
    /// preference image has no per-category digitized-sound bytes.
    pub(crate) fn cycle_sfx_category(&mut self, category: audio::SfxCategory, forward: bool) {
        let next = cycle_volume_index(self.sfx_category_index(category), forward);
        self.set_sfx_category_index(category, next);
    }

}

impl MissionSession {
    /// Terrain raycaster mip-quality scalar for this frame. The stock value
    /// is the oracle `DAT_004291b0` chain baked into `self.params`; the
    /// Terrain Distance preset scales it by the level factor, stretching
    /// every signed ray-mip transition distance outward.
    pub(crate) fn effective_mip_quality(&self) -> u32 {
        let scale = self.terrain_range_scale();
        ((self.params.mip_quality as u64 * scale.num / scale.den).min(u32::MAX as u64)) as u32
    }

    /// Enhanced-terrain-only screen-space LOD cap for the negative-mip
    /// (sub-cell) ladder, in the same quality-scalar units as the context's
    /// `mip_quality`. Dividing the context quality back down by the terrain
    /// range scale yields exactly the stock-quality reach for sub-cell
    /// refinement: enhanced Terrain Distance keeps stretching the positive
    /// mip ladder (distant terrain detail) while sub-cell smoothing -
    /// imperceptible beyond the stock reach - stops extending. At stock
    /// level the cap equals the context quality and the renderer's
    /// less-than test disables the mechanism outright, keeping the oracle
    /// ladder bit-exact.
    pub(crate) fn negative_mip_cap_quality(&self, context_mip_quality: u32) -> u32 {
        let scale = self.terrain_range_scale();
        ((context_mip_quality as u64 * scale.den / scale.num).min(u32::MAX as u64)) as u32
    }

    /// Terrain-channel range scale behind `effective_mip_quality`.
    fn terrain_range_scale(&self) -> ObjectRangeScale {
        ObjectRangeScale::for_level(self.terrain_distance_level)
    }

    /// Object-channel range scale consumed by `visibility_plot_slot_scaled`:
    /// STOCK is the byte-exact oracle cull/LOD chain; preset levels expand
    /// the cull window and attenuate the LOD depth scale by the level factor.
    fn object_range_scale(&self) -> ObjectRangeScale {
        ObjectRangeScale::for_level(self.object_distance_level)
    }

    /// Distance-fog full-haze distance in terrain cells for the object fog
    /// row. Stock is `RenderParams::object_fog_distance_cells`; the
    /// object-distance preset scales it by the level factor so objects
    /// remain coherent with the stretched object visibility range.
    fn object_fog_max_dist(&self) -> i32 {
        let scale = self.object_range_scale();
        ((self.params.object_fog_distance_cells as i64 * scale.num as i64 / scale.den as i64)
            .clamp(i32::MIN as i64, i32::MAX as i64)) as i32
    }

    /// Panel-slid aperture height without any chin-window extension. This is
    /// the fan zero-anchor reference: the voxel ray fan centers on the
    /// aperture vertical center, so the camera horizon must stay anchored
    /// here even when transparent lower-panel openings extend the clipped
    /// aperture to the frame bottom.
    fn unextended_aperture_height(&self) -> i32 {
        let panel_slide =
            mfd::forward_panel_slide(self.panel_pitch_smoothed, self.frame.height as i32);
        crate::cockpit_custom::viewport_rects_for_style(
            self.cockpit_style,
            self.frame.width as i32,
            self.frame.height as i32,
            self.seat_lateral_offset,
        )
        .forward_world
        .h
            + panel_slide
    }

    /// Pilot-eye aperture height for world projection. Chin-window layouts
    /// clip the extended aperture but keep the unextended aperture as the
    /// optical reference; every other viewport uses its clipped height.
    pub(crate) fn optical_aperture_height(&self, clipped_aperture_height: i32) -> i32 {
        if self.camera_system.mode() == camera::MODE_FORWARD_COCKPIT
            && crate::cockpit_custom::aperture_extends_to_frame_bottom(self.cockpit_style)
        {
            self.unextended_aperture_height()
        } else {
            clipped_aperture_height
        }
    }

    /// Fill never-written holes in the chin-window aperture extension rows.
    /// The voxel fan leaves zero bytes in columns whose rays terminate
    /// early, so transparent lower-panel openings would otherwise show raw
    /// black holes with canopy frame members hanging over void. Smearing the
    /// nearest written pixel downward in the same screen column continues
    /// close terrain (or sky) plausibly. Confined to rows below the
    /// unextended aperture bottom: oracle-aperture rows are never touched,
    /// so layouts without the extension keep byte-exact behavior.
    fn fill_aperture_extension_holes(&mut self) {
        if self.camera_system.mode() != camera::MODE_FORWARD_COCKPIT
            || !crate::cockpit_custom::aperture_extends_to_frame_bottom(self.cockpit_style)
        {
            return;
        }
        let width = self.frame.width as i32;
        let height = self.frame.height as i32;
        let viewport = crate::cockpit_custom::viewport_rects_for_style(
            self.cockpit_style,
            width,
            height,
            self.seat_lateral_offset,
        )
        .forward_world;
        let fill_top = viewport.y + self.unextended_aperture_height();
        if fill_top >= height {
            return;
        }
        let x0 = viewport.x.max(0);
        let x1 = (viewport.x + viewport.w).min(width);
        for x in x0..x1 {
            // Seed with the nearest written pixel at or above the extension
            // boundary; columns whose aperture content is entirely holes
            // stay untouched.
            let mut last = 0u8;
            let mut seeded = false;
            let mut y = fill_top - 1;
            while y >= viewport.y {
                let value = self.frame.pixels[(y * width + x) as usize];
                if value != 0 {
                    last = value;
                    seeded = true;
                    break;
                }
                y -= 1;
            }
            if !seeded {
                continue;
            }
            for y in fill_top..height {
                let index = (y * width + x) as usize;
                if self.frame.pixels[index] == 0 {
                    self.frame.pixels[index] = last;
                } else {
                    last = self.frame.pixels[index];
                }
            }
        }
    }

    /// Current world aperture in source-framebuffer pixels. Forward cockpit
    /// uses the byte-exact fixed-top/panel-slid-height aperture; every other
    /// viewport shape currently presents world through the whole frame.
    /// Cockpit layouts with transparent chin/foot windows extend the clipped
    /// aperture to the frame bottom: the ray seeds stay anchored to the
    /// unextended viewport metrics, so the extension rows continue the
    /// linear scanline fan geometrically unchanged.
    pub(crate) fn world_viewport_rect(&self) -> mfd::Rect {
        // Ground platforms have no cockpit artwork or aperture: their
        // camera-1 gunner view presents the world through the whole frame
        // like every external mode. Without this gate the helicopter
        // panel aperture shrinks the world to a small rect and the rest
        // of the frame stays unpainted - the all-grey screen.
        let ground_gunner_view = self.mission_config.platform.ground().is_some();
        if self.camera_system.mode() == camera::MODE_FORWARD_COCKPIT && !ground_gunner_view {
            let mut rect = crate::cockpit_custom::viewport_rects_for_style(
                self.cockpit_style,
                self.frame.width as i32,
                self.frame.height as i32,
                self.seat_lateral_offset,
            )
            .forward_world;
            rect.h = self.unextended_aperture_height();
            if crate::cockpit_custom::aperture_extends_to_frame_bottom(self.cockpit_style) {
                rect.h = self.frame.height as i32 - rect.y;
            }
            rect
        } else {
            mfd::Rect {
                x: 0,
                y: 0,
                w: self.frame.width as i32,
                h: self.frame.height as i32,
            }
        }
    }
}

impl FrameSource for MissionSession {
    fn frame_size(&self) -> (usize, usize) {
        (self.frame.width, self.frame.height)
    }

    fn begin_presented_quanta(&mut self, quanta: u32) {
        self.begin_presented_quanta_schedule(quanta);
    }

    fn advance(&mut self, input: &InputState) -> bool {
        self.advance_pointer(input, &cg_shell::MouseState::default())
    }

    /// One 60 Hz input quantum with the complete pointer/keyboard frame.
    /// `advance` supplies an empty `MouseState`; the shell's real cursor and
    /// button state arrive through `advance_pointer` - the oracle polls the
    /// cursor/button globals alongside, not inside, its key queue - and
    /// BAR0's cells and rows are clickable through the same token path.
    fn advance_pointer(&mut self, input: &InputState, mouse: &cg_shell::MouseState) -> bool {
        let presented = self.advance_presented_quantum();
        let presented_total = presented.total;
        let final_presented_quantum = presented.final_quantum;
        // Xbox-style pad menu control is host input translation, not sim
        // input: Start expresses the mission-exit edge, and while BAR0 is
        // open the configured vertical/A/B menu bindings express the same key
        // events as their keyboard counterparts before BAR0 consumes them.
        // The horizontal pad edges are returned raw so BAR0 can keep the
        // D-pad on option values and the shoulder buttons on tab steps.
        let (mission_pad_input, bar0_pad_edges) = input::mission_menu_gamepad_input(
            input,
            &self.keybinds,
            &self.gamepad_settings,
            &mut self.menu_pad_nav,
            self.pause.is_some(),
        );
        let input = mission_pad_input.as_ref().unwrap_or(input);

        // BAR0 is part of the mission loop itself in the oracle, not a menu-
        // shell wrapper. While it is active the overlay owns player input, but
        // ownership of input is not a simulation freeze: the world continues
        // to advance and render behind the translucent bar. The first ESC edge
        // only opens the overlay; because that edge is consumed here, it cannot
        // also close the freshly opened menu. A later ESC edge reaches
        // `pause.update`, whose `_ESC` path closes the overlay.
        // A byte-5 special command produced by this tick's modal/edge input
        // while networked: the single-player paths write sim state directly,
        // on the wire the command must travel inside the packed record so
        // every client replays it identically.
        let mut mp_command: Option<cg_core::OracleSpecialCommand> = None;
        let pause_toggle = input::action_edge(input, &self.keybinds, SIM_PAUSE);
        let pause_consumed = pause_toggle && !mp_session_active(&self.active_mp_session);
        if pause_consumed {
            self.sim_frozen = !self.sim_frozen;
        }

        let menu_captured_input: InputState;
        let mut input = input;
        let mut menu_owned_input = false;
        if self.pause.is_some() {
            menu_owned_input = true;
            // The options snapshot is taken before the mutable borrow: it is
            // the same live read the state column draws, and `update` needs
            // it for the oracle conditional-text gates (`|I=0<`).
            let options = self.pause_options_state();
            let command = self
                .pause
                .as_mut()
                .map(|pause| {
                    if bar0_pad_edges.has_horizontal() {
                        pause.update_with_pad(
                            input,
                            &self.keybinds,
                            &options,
                            mouse,
                            Some(bar0_pad_edges),
                        )
                    } else {
                        pause.update(input, &self.keybinds, &options, mouse)
                    }
                })
                .unwrap_or(bar0::PauseCommand::None);
            self.apply_pause_command(command);
            if matches!(self.host_request, Some(MissionHostRequest::ExitGame)) {
                return false;
            }
        } else if input::action_edge(input, &self.keybinds, MISSION_EXIT)
            && self.altitude_modal.is_none()
            && !self.wingman_orders_modal
            && self.end_flow.phase == MissionEndPhase::Running
        {
            self.pause = Some(bar0::PauseOverlay::new(self.edit_menu_enabled));
            menu_owned_input = true;
        }
        if menu_owned_input {
            // Menu focus consumes the complete player-input frame. The world
            // still receives a simulation quantum, but it is a neutral one:
            // held cyclic/collective, weapon, camera, and gamepad inputs do
            // not leak through the open menu.
            menu_captured_input = InputState {
                pressed: Vec::new(),
                events: Vec::new(),
                quit: input.quit,
                gamepad: Default::default(),
                mouse_buttons: 0,
                mouse_button_events: 0,
            };
            input = &menu_captured_input;
        }

        // Pause/Break is the real sim-freeze control. The freeze-toggle edge
        // itself is consumed without advancing time on either transition, so
        // the frozen interval has an exact whole-quantum boundary. Menu chrome
        // above remains responsive while frozen; ordinary mission input does
        // not run because no simulation quantum is formed.
        // The freeze early-out is single-player-only. A networked client
        // cannot freeze the server epoch and must keep publishing input,
        // servicing replication, and presenting the continuing world.
        // Physical MIDI streaming is a real-time oracle service independent
        // of the Pause/Break simulation freeze. Drain render callbacks and
        // apply row continuation before the freeze early-out; the adaptive
        // scan/update below remains simulation-tick owned and correctly does
        // not run while frozen.
        if let (Some(seq), Some(driver)) = (
            self.music_sequencer.as_mut(),
            self.music_driver.as_mut(),
        ) {
            driver.sync(seq);
        }
        if (self.sim_frozen || pause_toggle) && !mp_session_active(&self.active_mp_session) {
            return true;
        }

        // State-6 playback leaves camera/menu input live but locks gameplay
        // controls until TAKE converts the recording back to live input.
        let replay_input_locked = self.playback_active();

        // Scan 0x13 (R) enters the oracle multiplayer-chat line. The open
        // branch compares only BL=0x13 and separately rejects the keyboard
        // BIOS control-key bit (`test byte ptr [004b7f80],2`): Shift and Alt
        // chords still open the line, Ctrl+R does not. In single player the
        // completion path is the fixed cheat-string matcher. The line owns
        // keypress events while continuous flight input continues, exactly
        // like the other mission modals.
        let cheat_was_active = self.cheat_entry.is_some();
        let ctrl_down =
            input.down(cg_shell::Key::ControlLeft) || input.down(cg_shell::Key::ControlRight);
        if !cheat_was_active
            && !replay_input_locked
            && input::action_edge(input, &self.keybinds, CHAT_CHEAT)
            && !ctrl_down
            && self.altitude_modal.is_none()
            && !self.wingman_orders_modal
            && self.end_flow.phase == MissionEndPhase::Running
        {
            self.cheat_entry = Some(String::new());
        }
        let mut cheat_commit = None;
        if cheat_was_active {
            let mut cancel = false;
            let mut commit = false;
            if let Some(buffer) = self.cheat_entry.as_mut() {
                let shift =
                    input.down(cg_shell::Key::ShiftLeft) || input.down(cg_shell::Key::ShiftRight);
                for &key in &input.events {
                    match key {
                        cg_shell::Key::Escape => cancel = true,
                        cg_shell::Key::Enter | cg_shell::Key::NumpadEnter => commit = true,
                        cg_shell::Key::Backspace => {
                            buffer.pop();
                        }
                        _ => {
                            // DAT_004be60c starts at one for the player-byte
                            // prefix and the line accepts while it is below
                            // 0x3e, leaving 61 user bytes. The oracle line
                            // editor rejects the FONTMGR control characters
                            // '|', '<', '>', and '~' after ASCII translation.
                            if buffer.len() < 61 {
                                if let Some(byte) = cheat_key_ascii(key, shift) {
                                    if !matches!(byte, b'|' | b'<' | b'>' | b'~') {
                                        buffer.push(byte as char);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if cancel {
                self.cheat_entry = None;
            } else if commit {
                cheat_commit = self.cheat_entry.take();
            }
        }
        if let Some(text) = cheat_commit {
            self.accept_cheat_entry(&text);
        }
        let cheat_modal_capturing = cheat_was_active || self.cheat_entry.is_some();

        // M enters the oracle `>MATE` team-mate orders modal. The modal owns
        // keypress events while continuous flight input continues through the
        // mapper. The key edge that opens it is deliberately not reprocessed
        // as the same frame's close key.
        let team_orders_edge = input::action_edge(input, &self.keybinds, TEAM_MATE_ORDERS);
        let wingman_modal_was_active = self.wingman_orders_modal;
        if !wingman_modal_was_active
            && !replay_input_locked
            && !cheat_modal_capturing
            && team_orders_edge
            && self.altitude_modal.is_none()
            && self.end_flow.phase == MissionEndPhase::Running
        {
            self.wingman_orders_modal = true;
        }
        let mut wingman_order = None;
        if wingman_modal_was_active {
            let mut close = false;
            for &key in &input.events {
                if let Some(order) = input::wingman_order_digit(key) {
                    wingman_order = Some(order);
                    close = true;
                } else if matches!(
                    key,
                    cg_shell::Key::Escape | cg_shell::Key::Enter | cg_shell::Key::NumpadEnter
                ) || input::action_event_matches(
                    input,
                    &self.keybinds,
                    TEAM_MATE_ORDERS,
                    key,
                ) {
                    close = true;
                }
            }
            if close {
                self.wingman_orders_modal = false;
            }
        }
        let wingman_modal_capturing = wingman_modal_was_active || self.wingman_orders_modal;

        // Alt+K/L enter the oracle's numeric altitude-entry mode. While that
        // mode exists, keypress events belong to the modal rather than to the
        // ordinary weapon/collective/menu dispatch; continuous held-state
        // flight input remains visible to the mapper. The combined chord is
        // its own bindable action (`altitude_lock_entry`), separate from the
        // unmodified altitude-lock set/toggle keys.
        let alt_down = input.down(cg_shell::Key::AltLeft) || input.down(cg_shell::Key::AltRight);
        let altitude_entry_edge = input::action_edge(input, &self.keybinds, ALTITUDE_LOCK_ENTRY);
        let altitude_set_edge = input::action_edge(input, &self.keybinds, "altitude_lock_set");
        let altitude_toggle_edge =
            input::action_edge(input, &self.keybinds, "altitude_lock_toggle");
        let modal_was_active = self.altitude_modal.is_some();
        if !modal_was_active && !replay_input_locked && !wingman_modal_capturing && altitude_entry_edge {
            self.altitude_modal = Some(input::AltitudeEntryModal::default());
        }
        let modal_capturing =
            self.altitude_modal.is_some() || wingman_modal_capturing || cheat_modal_capturing;
        let mut modal_commit = None;
        let mut modal_cancelled = false;
        if let Some(modal) = self.altitude_modal.as_mut() {
            for &key in &input.events {
                match modal.handle_key(key) {
                    input::AltitudeEntryResult::Open => {}
                    input::AltitudeEntryResult::Cancelled => modal_cancelled = true,
                    input::AltitudeEntryResult::Commit(value) => modal_commit = Some(value),
                }
            }
        }
        if modal_cancelled || modal_commit.is_some() {
            self.altitude_modal = None;
        }
        if let Some(value) = modal_commit {
            let parameter = input::altitude_command_parameter(value);
            let command = cg_core::OracleSpecialCommand {
                tag: cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET,
                parameter,
            };
            if mp_session_active(&self.active_mp_session) {
                mp_command = Some(command);
            } else {
                if let Some(player) = self.sim.player.and_then(|id| self.sim.objects.get_mut(id)) {
                    player.dynamics.external_altitude_target = parameter as i32;
                }
                self.queue_recording_command(command);
            }
            self.altitude_lock_active = true;
        }

        let filtered_input;
        let input = if modal_capturing {
            filtered_input = InputState {
                pressed: input.pressed.clone(),
                events: Vec::new(),
                quit: input.quit,
                gamepad: input.gamepad,
                mouse_buttons: input.mouse_buttons,
                mouse_button_events: 0,
            };
            &filtered_input
        } else {
            input
        };

        // Unmodified K posts the current clearance channel as command 0x0d;
        // unmodified L toggles byte6 bit 0x10. Alt-modified forms never reach
        // this path because they own the numeric modal above.
        if !modal_capturing && !replay_input_locked && !alt_down && altitude_set_edge {
            // The posted clearance channel is live ownship state: in
            // thin-client mode it must come from the predicted/replicated view, not the
            // unstepped startup sim.
            let current_agl = self
                .presentation_player_object()
                .map(|player| player.dynamics.agl)
                .unwrap_or(0);
            let command = cg_core::OracleSpecialCommand {
                tag: cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET,
                parameter: current_agl as u32,
            };
            if mp_session_active(&self.active_mp_session) {
                mp_command = Some(command);
            } else {
                if let Some(player) = self.sim.player.and_then(|id| self.sim.objects.get_mut(id)) {
                    player.dynamics.external_altitude_target = current_agl;
                }
                self.queue_recording_command(command);
            }
            self.altitude_lock_active = true;
        }
        if !modal_capturing && !replay_input_locked && !alt_down && altitude_toggle_edge {
            self.altitude_lock_active = !self.altitude_lock_active;
        }

        // Keyboard cyclic/fantail pass through the held-time integrator;
        // oracle units remain cg-core's business. Gamepad analog input is
        // direct proportional control bypassing the integrator - the same
        // split the oracle makes between its keyboard updater and joystick
        // reader. The per-axis merge is the oracle's byte-decoded rule: the
        // keyboard value wins whenever nonzero, otherwise the gamepad axis.
        let axes = self.input_integrator.update(input, &self.keybinds);
        let gamepad_axes_raw = input::gamepad_axes(&input.gamepad, &self.gamepad_settings);
        let axes = FlightInput {
            pitch: input::merge_axis(axes.pitch, gamepad_axes_raw.pitch),
            roll: input::merge_axis(axes.roll, gamepad_axes_raw.roll),
            yaw: input::merge_axis(axes.yaw, gamepad_axes_raw.yaw),
            ..axes
        };
        let gamepad = input.gamepad;
        let gamepad_active = gamepad.connected;

        // Camera views, zoom, and freelook are action-table commands. Every
        // camera-table mode is independently bindable; the oracle F-key row is
        // only the shipped default, not a hard-coded input path. Direct mode
        // selection wins over the non-oracle cycle step when both land on the
        // same frame.
        let mut selected_mode = input::camera_mode_event(input, &self.keybinds);
        let mut cycle_stepped = false;
        if selected_mode.is_none() {
            let cycle_next = input::action_edge(input, &self.keybinds, "view_cycle_next");
            let cycle_prev = input::action_edge(input, &self.keybinds, "view_cycle_previous");
            if cycle_next || cycle_prev {
                // Cycle-driven selection owns the team-mate roster position
                // itself; the direct-selection advance below must not run on
                // top of it.
                selected_mode = self.cycle_view_step(cycle_next || !cycle_prev);
                cycle_stepped = true;
            }
        }
        if let Some(mode) = selected_mode {
            if !cycle_stepped
                && matches!(
                    mode,
                    camera::MODE_TEAM_MATE | camera::MODE_EXTERNAL_TEAM_MATE
                )
            {
                self.advance_teammate_cycle();
            }
            self.camera_system.select_mode(mode);
        }
        let (zoom_in, zoom_out, zoom_fine) = input::optical_zoom_input(input, &self.keybinds);
        self.camera_system.zoom_tick(zoom_in, zoom_out, zoom_fine);
        // Zoom-preset stepper: each edge selects the next configured
        // magnification percentage outright rather than nudging the scalar,
        // so a single mapped control jumps straight to gunsight magnification.
        if input::action_edge(input, &self.keybinds, "zoom_preset_step") && !self.zoom_presets.is_empty()
        {
            let index = self.zoom_preset_index % self.zoom_presets.len();
            let scalar = camera::zoom_preset_scalar(
                self.zoom_presets[index],
                self.sim.player_platform.max_zoom_x100(),
            );
            self.camera_system.set_zoom_scalar(scalar);
            self.zoom_preset_index = (index + 1) % self.zoom_presets.len();
        }
        // The moving-map zoom commands are continuous control-byte bits, not
        // edge-triggered counts. Oracle order evaluates zoom-out bit 0x04
        // before zoom-in bit 0x02 when both are present.
        if input::action_down(input, &self.keybinds, "mfd_zoom_out") {
            self.map_zoom = mfd::map_zoom_out(self.map_zoom);
        }
        if input::action_down(input, &self.keybinds, "mfd_zoom_in") {
            self.map_zoom = mfd::map_zoom_in(self.map_zoom);
        }
        // `I` adds 0x08 to the packed detail bits and wraps after 0x10,
        // cycling detail modes 0 -> 1 -> 2 -> 0.
        if input::action_edge(input, &self.keybinds, "map_detail") {
            self.map_detail = (self.map_detail + 1) % 3;
        }
        let (fl_yaw_left, fl_yaw_right, fl_pitch_down, fl_pitch_up, fl_recenter) =
            input::freelook_input(input, &self.keybinds);
        self.camera_system.freelook_tick(
            fl_yaw_left,
            fl_yaw_right,
            fl_pitch_down,
            fl_pitch_up,
            fl_recenter,
        );

        // TAKE/Alt+T is a mission-input key parallel to the camera table:
        // playback stops at the current read offset and the same input loop
        // resumes live control without a mission restart.
        if replay_input_locked && input::action_edge(input, &self.keybinds, REPLAY_TAKEOVER) {
            self.takeover_playback();
        }

        // HMD color is byte-decoded cyclic state. Resolve the new standard
        // color pair through the mission palette on each configured edge.
        if input::action_edge(input, &self.keybinds, "hud_color") {
            self.hud_color_mode.cycle();
            if self.hud_color_mode.mode == 3 {
                // Mode 3 is a distinct zero-entry state in the oracle bytes,
                // not a white/light-gray mode-0 alias.
                self.hud_colors.primary = 0;
                self.hud_colors.secondary = 0;
            } else {
                let (primary_rgb, secondary_rgb) = self.hud_color_mode.rgb();
                self.hud_colors.primary = nearest_palette_index(primary_rgb, &self.palette);
                self.hud_colors.secondary = nearest_palette_index(secondary_rgb, &self.palette);
            }
            self.hud_color = self.hud_colors.primary;
        }
        // HMD detail state is configurable shell state. The HUD renderer
        // consumes it using the byte-decoded detail groups of hud-geometry
        // spec §9.
        if input::action_edge(input, &self.keybinds, "hud_detail") {
            self.hud_detail = (self.hud_detail + 1) & 3;
        }

        // Oracle keyboard collective is a persistent lever. Configured preset
        // actions select the byte-decoded detents in 10-bit throttle units.
        for &key in &input.events {
            if let Some(value) = input::collective_detent_event(input, &self.keybinds, key) {
                self.collective = value;
            }
        }
        // Collective rate actions fly the persistent lever up/down at the
        // configured rate (a rotorcraft throttle lever has no analog home
        // on a digital input); they are unbound by default and exist for
        // gamepad buttons or user keyboard chords.
        if input::action_down(input, &self.keybinds, "collective_up") {
            self.collective =
                (self.collective + self.gamepad_settings.collective_rate).min(1_023);
        }
        if input::action_down(input, &self.keybinds, "collective_down") {
            self.collective = (self.collective - self.gamepad_settings.collective_rate).max(0);
        }
        if gamepad_active {
            // A configured collective axis is position-style and
            // authoritative: it overrides the lever every tick.
            if let Some(lever) =
                input::gamepad_collective_lever(&gamepad, &self.gamepad_settings)
            {
                self.collective = lever;
            }
        }
        // Collective up/down are momentary endpoint overrides: they do not
        // rewrite the persistent lever selected by the detents. The down
        // branch dominates when both endpoint actions are held.
        let collective_up = input::action_down(input, &self.keybinds, "collective_momentary_up");
        let collective_down = input::action_down(input, &self.keybinds, "collective_momentary_down");
        let mut collective_axis = self.collective;
        if collective_up {
            collective_axis = 1_023;
        }
        if collective_down {
            collective_axis = 0;
        }
        // Altitude-lock cancellation is owned by the input mapper, not the
        // collective controller: a user-lever change greater than eight output
        // byte units, or either momentary endpoint, clears byte6 bit 0x10.
        let mapper_collective_byte = (collective_axis / 4).clamp(0, 255);
        if collective_up
            || collective_down
            || (mapper_collective_byte - self.previous_mapper_collective).abs() > 8
        {
            self.altitude_lock_active = false;
        }
        self.previous_mapper_collective = mapper_collective_byte;

        // cg-core does not yet expose a live-input byte6-bit-0x10 channel.
        // Reproduce its observable control result at the shell boundary: with
        // the Vertical Stabilizer present, force the internal target to the
        // external target and feed a neutral stick so ordinary stick deflection
        // cannot perturb it; without the stabilizer, evaluate the byte-decoded
        // feedback controller here and pass its collective byte through the
        // manual path. The K/L command parameter itself is written into the
        // same public dynamics field consumed by replay command 0x0d.
        let mut output_collective_axis = collective_axis;
        let stabilizer_present = if self.mission_config.player_slot_count != 0 {
            // Networked sessions never step the startup sim, so its flight
            // tuning is frozen mission-load configuration - including any
            // dead pause-menu writes. The immutable mission config is the
            // authoritative copy.
            self.mission_config
                .flight_tuning
                .map(|tuning| {
                    tuning.assists.vertical_stabilizer
                        || tuning.flight_model == cg_core::FlightModel::Easy
                })
                .unwrap_or(true)
        } else {
            self.sim
                .flight
                .as_ref()
                .map(|services| {
                    services.tuning.assists.vertical_stabilizer
                        || services.tuning.flight_model == cg_core::FlightModel::Easy
                })
                .unwrap_or(true)
        };
        if self.altitude_lock_active {
            if stabilizer_present {
                if let Some(player) = self.sim.player.and_then(|id| self.sim.objects.get_mut(id)) {
                    player.dynamics.target = player.dynamics.external_altitude_target;
                }
                output_collective_axis = 512;
            } else if let Some(player) = self.presentation_player_object() {
                // The feedback controller consumes live ownship dynamics:
                // the replicated view's predicted/replicated object in networked
                // mode, the stepped sim object in single-player.
                let state = player.dynamics;
                let target = state.external_altitude_target;
                let eff_altitude_byte = (-(state.agl.wrapping_sub(target)) >> 12)
                    .wrapping_add((state.agl_prev.wrapping_sub(state.agl)) >> 6)
                    .wrapping_add(128)
                    .clamp(0, 255);
                output_collective_axis = eff_altitude_byte * 4;
            }
        }

        // The configurable cyclic-limit override travels with the input frame
        // so the control-processing layer can reverse the limiter. Oracle scan
        // normalization makes either Shift key feed the right-Shift slot.
        let axes = FlightInput {
            collective: output_collective_axis,
            right_shift: input::action_down_oracle_shift_normalized(
                input,
                &self.keybinds,
                CYCLIC_LIMIT_OVERRIDE,
            ),
            ..axes
        };

        // Oracle discrete weapon/target commands are edge-triggered semantic
        // actions. Direct selection precedence is fixed action order only when
        // the user deliberately assigns the same key to multiple actions.
        let mut weapon_select = None;
        if input::action_edge(input, &self.keybinds, "select_cannon") {
            weapon_select = Some(cg_core::WeaponSlot::Cannon);
        }
        if input::action_edge(input, &self.keybinds, "select_rockets") {
            weapon_select = Some(cg_core::WeaponSlot::Rockets);
        }
        if input::action_edge(input, &self.keybinds, "select_stingers") {
            weapon_select = Some(cg_core::WeaponSlot::Stingers);
        }
        if input::action_edge(input, &self.keybinds, "select_hellfires") {
            weapon_select = Some(cg_core::WeaponSlot::Hellfires);
        }
        if input::action_edge(input, &self.keybinds, "select_artillery") {
            weapon_select = Some(cg_core::WeaponSlot::Artillery);
        }
        if input::action_edge(input, &self.keybinds, "select_wingman") {
            weapon_select = Some(cg_core::WeaponSlot::Wingman);
        }
        let mut weapon_cycle = 0i32;
        if input::action_edge(input, &self.keybinds, "weapon_cycle_next") {
            weapon_cycle += 1;
        }
        // A pause-toggle edge consumed this tick must not also cycle the
        // weapon class: in multiplayer the freeze early-out does not run,
        // so without the suppression one physical press could do both.
        if input::action_edge(input, &self.keybinds, "weapon_cycle_previous") && !pause_consumed {
            weapon_cycle -= 1;
        }

        // Weapon availability is mission-loadout state, not live ammunition.
        // Gate direct selection before it reaches cg-core's semantic command
        // channel. Bracket cycling is resolved here because the oracle's
        // asymmetric six/seven-candidate search is input-mapper behavior;
        // the resulting class is then passed as an absolute selection.
        // In multiplayer `self.sim` is the unstepped startup Sim:
        // its selected weapon never advances, so cycling from it computes
        // the same candidate on every press and repeated next/previous
        // presses appear dead. The cycle base must be the last packed
        // choice (which accumulates chained presses immediately), then the
        // authoritative view, then the live sim state for single-player.
        // Availability is mission loadout. In thin-client mode the view's copy
        // is the authoritative lane projection; networked sessions read
        // the frozen mission config before the first view exists (cheat
        // writes land on dead sim lanes there). Single-player keeps the
        // live sim value - the GPS-Hellfires cheat mutates the capacity
        // lane mid-mission.
        let availability = self
            .mp_mission_view
            .as_ref()
            .map(|view| view.weapon_capacity)
            .unwrap_or_else(|| {
                if self.mission_config.player_slot_count != 0 {
                    self.mission_config.weapon_capacity
                } else {
                    self.sim.weapon_capacity
                }
            });
        weapon_select = weapon_select.filter(|&slot| input::weapon_available(&availability, slot));
        if weapon_cycle != 0 {
            let base = weapon_select
                .or(self.mp_weapon_slot)
                .or_else(|| self.mp_mission_view.as_ref().map(|view| view.selected_weapon))
                .unwrap_or_else(|| self.sim.selected_weapon);
            if let Some(candidate) =
                input::oracle_weapon_cycle_candidate(base, weapon_cycle, &availability)
            {
                weapon_select = Some(candidate);
            }
        }
        weapon_cycle = 0;

        let target_cycle = input::action_edge(input, &self.keybinds, TARGET_CYCLE);
        let target_break = input::action_edge(input, &self.keybinds, TARGET_BREAK);
        // W waypoint-cycle press counts (targeting-spec §11): typematic
        // repeats count like the oracle's count byte; the sim queues them
        // and drains one 0x20 quantum every four ticks.
        let waypoint_cycle_events =
            input::action_press_count(input, &self.keybinds, "waypoint_cycle");
        let tm_heading = input::action_edge(input, &self.keybinds, "target_memory_heading");
        let tm_priority = input::action_edge(input, &self.keybinds, "target_memory_priority");
        let tm_toggle = input::action_edge(input, &self.keybinds, "target_mode_toggle");
        // Oracle Tab semantics are represented as two independently bound
        // actions: unmodified TM-HOLD queues the immediate memory rebuild;
        // the modified memory-mode action does not. The defaults reproduce
        // Tab versus Ctrl/Alt+Tab without hard-coding those physical keys.
        let tm_hold_modified = input::action_edge(input, &self.keybinds, "target_memory_mode");
        let tm_hold_plain =
            input::action_edge(input, &self.keybinds, "target_hold") && !tm_hold_modified;

        // Non-oracle convenience: the burst-cycle action steps the rocket
        // burst input preset mid-flight. This is host input mapping only -
        // nothing here enters the sim beyond the resulting ordinary fire
        // events - so cycling is safe in every session type, multiplayer
        // included. The transient message is the in-flight feedback; the
        // targeted write keeps the menu's Enhancements row in sync.
        if input::action_edge(input, &self.keybinds, "rocket_burst_cycle") {
            self.rocket_burst_mode = self.rocket_burst_mode.cycle(true);
            self.rocket_burst.reset();
            let _ = crate::config_store::persist_rocket_burst_mode(self.rocket_burst_mode);
            self.message = Some((
                format!("ROCKETS: {}", self.rocket_burst_mode.label()),
                120,
            ));
        }

        // Fire mirrors the keyboard split between the held level
        // (continuous state) and the per-press count (edge events) across
        // every bound input type.
        let raw_fire_edges = input::action_press_count(input, &self.keybinds, FIRE);
        let fire = input::action_down(input, &self.keybinds, FIRE);
        // The burst preset reshapes rocket fire events before recording,
        // multiplayer packing, and single-player stepping all consume them.
        // Selection resolution mirrors the weapon-cycle base: an explicit
        // edge this quantum wins, then the last packed multiplayer choice,
        // then the authoritative view or live sim state. The bay gate reads
        // the same rail position the HUD colors its count readout with.
        let burst_weapon = weapon_select
            .or(self.mp_weapon_slot)
            .or_else(|| self.mp_mission_view.as_ref().map(|view| view.selected_weapon))
            .unwrap_or(self.sim.selected_weapon);
        let stores_rail = self
            .mp_mission_view
            .as_ref()
            .map(|view| view.stores_rail)
            .unwrap_or(self.sim.stores_rail);
        // The bay gate is a helicopter airframe mechanism. Ground platforms
        // carry no bay at all, but `player_vehicle` falls back to the
        // Comanche profile for them - reading `internal_bay` there would
        // close the gate permanently (the rail machine never runs on a
        // ground lane, so `stores_rail` never leaves zero) and burst/auto
        // modes would fire one rocket and hold the rest of the queue
        // hostage for the whole mission.
        let bayless_platform = self.sim.player_platform.ground().is_some()
            || !self.sim.player_vehicle.internal_bay;
        let bay_open = bayless_platform || stores_rail >= rocket_burst::BAY_RAIL_OPEN;
        let burst_mode = self.rocket_burst_mode;
        let fire_edges = self.rocket_burst.fire_events(
            burst_mode,
            raw_fire_edges,
            fire,
            burst_weapon == cg_core::WeaponSlot::Rockets,
            bay_open,
        );

        // Oracle actuator keys are edge-triggered one-tick control-byte
        // pulses. Sound 8 is GEAR.KDA and sound 9 DOOR.KDA in the serialized
        // sound table; both start when their mechanism starts moving.
        let rotor_toggle = input::action_edge(input, &self.keybinds, "rotor_engine");
        let gear_toggle = input::action_edge(input, &self.keybinds, "landing_gear");
        let stores_toggle = input::action_edge(input, &self.keybinds, "bay_doors");
        // Fixed-gear airframes have no actuator at all: the sim drops the
        // toggle pulse and the host must not play the mechanism sound.
        // Bayless airframes likewise have no door mechanism. Ground
        // platforms have neither mechanism, and their `player_vehicle`
        // Comanche fallback must not invent one.
        let aircraft_platform = self.sim.player_platform.ground().is_none();
        if !replay_input_locked && gear_toggle && aircraft_platform && self.sim.player_vehicle.retractable_gear {
            self.play_kda_detached("GEAR.KDA");
        }
        if !replay_input_locked && stores_toggle && aircraft_platform && self.sim.player_vehicle.internal_bay {
            self.play_kda_detached("DOOR.KDA");
        }

        // Mirror the oracle's active-voice scan into the trigger runtime
        // before its 32-tick evaluation. Decoded duration covers hosts that
        // cannot report completion; here rodio queue completion is authoritative.
        // Networked missions cannot use the host scan for deterministic
        // trigger state: `trigger_sink.empty()` drains on wall-clock audio
        // time. They instead use the duration deadline installed by
        // `trigger_sound_started`; `trigger_voice_host_active` stays false.
        // In thin-client mode the startup sim never steps, so its trigger lanes
        // and the instructor-voice flag are dead state - every write below
        // is inert, and the scan is skipped entirely.
        if self.mp_mission_view.is_none() {
            let mp_networked = mp_session_active(&self.active_mp_session);
            let trigger_voice_active = if mp_networked {
                self.sim.triggers.as_ref().is_some_and(|triggers| {
                    triggers.trigger_voice_active_by_duration(self.sim.tick)
                })
            } else {
                match self.audio.as_ref() {
                    Some(audio) => audio.trigger_voice_active(),
                    None => self.sim.triggers.as_ref().is_some_and(|triggers| {
                        triggers.trigger_voice_active_by_duration(self.sim.tick)
                    }),
                }
            };
            if let Some(triggers) = self.sim.triggers.as_mut() {
                if !mp_networked {
                    triggers.set_trigger_voice_active(trigger_voice_active);
                }
            }
            // Non-trigger radio constructors scan the same active instructor
            // sample before starting a direct report. Keep that presentation
            // input current before the weapon constructor half of the sim tick.
            self.sim.instructor_mixer_voice_active = trigger_voice_active;
        }

        // Drain oracle voice-chain completion boundaries once per host
        // frame so the logical sixteen-voice mirror pops chained entries at
        // their individual physical completion, not at whole-chain end.
        if let Some(audio) = self.audio.as_ref() {
            audio.service_oracle_voice_activity();
        }

        // End/debrief keys are contextual. Gate them with the context active
        // before this simulation quantum: the oracle mapper tests the win/lose
        // latches when E is sampled, so an E arriving on the same tick that a
        // trigger first raises a latch cannot look backwards and count early.
        // Alt+E remains the rotor actuator chord; only the unmodified-E path
        // is the objective-end command. The configurable overlap test keeps
        // that default distinction without hard-coding scan 0x12 here.
        let objective_banner_armed = self.end_flow.phase == MissionEndPhase::ObjectiveBanner;
        let debrief_armed = self.end_flow.in_debrief();
        let end_pressed =
            objective_banner_armed && objective_end_key_pressed(input, &self.keybinds);
        let restart_pressed =
            debrief_armed && input::action_edge(input, &self.keybinds, DEBRIEF_RESTART);
        let exit_pressed =
            debrief_armed && input::action_edge(input, &self.keybinds, DEBRIEF_EXIT);
        let playback_pressed =
            debrief_armed && input::action_edge(input, &self.keybinds, DEBRIEF_PLAYBACK);

        if !mp_session_active(&self.active_mp_session) {
            if let Some(order) = wingman_order {
                self.queue_recording_command(cg_core::OracleSpecialCommand {
                    tag: cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER,
                    parameter: order,
                });
            }
        }

        if mp_session_active(&self.active_mp_session) {
            // Network ingress is deferred until after input production and
            // prediction below: no inbound burst may run before stick response
            // on the display thread. Lifecycle state harvested by the prior
            // service pass is still consumed here.
            // `MISSION_RESULT` is the server-decided terminal outcome: this
            // client already shares the terminal world state, so the local
            // debrief opens with the matching kind rather than stalling for a
            // local E. A bare `running → waiting` with no result is an
            // out-of-band lobby reset - abort to the lobby screen with the
            // connection intact.
            let (mission_result, lobby_reset) = with_mp_session(
                &mut self.active_mp_session,
                |net_session| (net_session.mission_result, net_session.lobby_reset),
            )
            .unwrap_or_default();
            if let Some((_result_tick, state)) = mission_result {
                let kind = self.presentation_mission_end_kind().unwrap_or(match state {
                    1 => MissionEndKind::Win,
                    3 => MissionEndKind::Lose,
                    _ => MissionEndKind::End,
                });
                self.end_flow.observe_terminal(kind, self.presentation_tick());
            }
            if lobby_reset && mission_result.is_none() {
                self.host_request = Some(MissionHostRequest::LobbyReset);
                return false;
            }
            if mission_result.is_none() && !lobby_reset {
                // Peer departures surface once each as a transient notice.
                // The server neutralizes the departed lane's continuous input
                // while draining any queued exactly-once edge commands.
                let peer_left_names: Vec<String> = with_mp_session(
                    &mut self.active_mp_session,
                    |net_session| {
                        let start = self.mp_peer_left_reported.min(net_session.peer_left.len());
                        net_session.peer_left[start..]
                            .iter()
                            .map(|slot| {
                                net_session
                                    .roster
                                    .iter()
                                    .find(|entry| entry.slot == *slot)
                                    .map(|entry| entry.name.clone())
                                    .unwrap_or_else(|| format!("PILOT {}", u32::from(*slot) + 1))
                            })
                            .collect()
                    },
                )
                .unwrap_or_default();
                if !peer_left_names.is_empty() {
                    self.mp_peer_left_reported += peer_left_names.len();
                    self.message = Some((
                        format!("{} LEFT THE MISSION", peer_left_names.join(", ")),
                        900,
                    ));
                }
                // Manual-respawn latch: while the local hull reads dead under
                // the lobby's `manual_respawn` policy, the MP_RESPAWN key edge
                // arms a request re-emitted on every quantum until the lane
                // revives - a press inside the 0xc-tick death dwell is not
                // lost. The server applies the packed command in authoritative
                // tick order and replication returns the revived lane state.
                let local_dead = self
                    .mp_mission_view
                    .as_ref()
                    .and_then(|view| view.player_object())
                    .map(|entry| !entry.object.alive || entry.object.hull <= 0)
                    .unwrap_or_else(|| {
                        self.sim
                            .player
                            .and_then(|id| self.sim.objects.get(id))
                            .map(|object| !object.alive || object.hull <= 0)
                            .unwrap_or(false)
                    });
                // Death edge notice: retail multiplayer's wreck-cam had no
                // "you died" signal at all - the HUD simply vanished. The
                // cinematic camera now covers the fall, and this transient
                // names the event. Under `manual_respawn` the respawn
                // prompt below overwrites it the same frame, which is the
                // more actionable message; other policies keep this one.
                if local_dead && !self.mp_death_noticed {
                    self.mp_death_noticed = true;
                    self.message = Some(("YOU WERE SHOT DOWN".to_string(), 900));
                } else if !local_dead {
                    self.mp_death_noticed = false;
                }
                let manual_respawn = with_mp_session(
                    &mut self.active_mp_session,
                    |net_session| net_session.modifiers.death_policy == "manual_respawn",
                )
                .unwrap_or(false);
                if local_dead && manual_respawn {
                    if input::action_edge(input, &self.keybinds, MP_RESPAWN) {
                        self.mp_respawn_requested = true;
                    }
                    if !self.mp_respawn_requested {
                        let key = prompt_key_label(&self.keybinds, MP_RESPAWN, "T");
                        let pad_hint =
                            prompt_pad_hint(&self.keybinds, MP_RESPAWN);
                        self.message = Some((format!("PRESS {key}{pad_hint} TO RESPAWN"), 900));
                    }
                } else {
                    self.mp_respawn_requested = false;
                    if self
                        .message
                        .as_ref()
                        .is_some_and(|(text, _)| text.ends_with("TO RESPAWN"))
                    {
                        self.message = None;
                    }
                }
                let input_predict_start = std::time::Instant::now();
                // The local lane's input generation is packed into the
                // oracle's 8-byte control record exactly as the recording
                // mapper produces it, published to the server, and predicted
                // locally in the same presented quantum. Targeting-mode bits
                // are absolute levels on the wire, so the semantic key
                // transitions are applied to the lane's current modes locally
                // first. Absolute mode bits carry forward from the last packed
                // record rather than authoritative state that lags input
                // production - see `mp_weapon_slot`.
                let mut tm_memory_mode = self.mp_tm_memory_mode.unwrap_or_else(|| {
                    self.mp_mission_view
                        .as_ref()
                        .map(|view| view.tm_memory_mode)
                        .unwrap_or_else(|| self.sim.tm_memory_mode)
                });
                let mut tm_priority_mode = self.mp_tm_priority_mode.unwrap_or_else(|| {
                    self.mp_mission_view
                        .as_ref()
                        .map(|view| view.tm_priority_mode)
                        .unwrap_or_else(|| self.sim.tm_priority_mode)
                });
                if tm_heading {
                    tm_memory_mode = false;
                    tm_priority_mode = false;
                }
                if tm_priority {
                    tm_priority_mode = true;
                    tm_memory_mode = false;
                }
                if tm_toggle {
                    if !tm_memory_mode {
                        tm_priority_mode = !tm_priority_mode;
                    }
                    tm_memory_mode = false;
                }
                if tm_hold_plain || tm_hold_modified {
                    tm_memory_mode = true;
                }
                self.mp_tm_memory_mode = Some(tm_memory_mode);
                self.mp_tm_priority_mode = Some(tm_priority_mode);
                // A latched manual-respawn request takes the packed-command
                // slot ahead of wingman orders (a dead lane cannot meaningfully
                // reorder the flight); the end-of-mission command below still
                // wins when both are pending.
                if self.mp_respawn_requested && mp_command.is_none() {
                    mp_command = Some(cg_core::OracleSpecialCommand {
                        tag: cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST,
                        parameter: 0,
                    });
                }
                if mp_command.is_none() {
                    mp_command = wingman_order.map(|parameter| cg_core::OracleSpecialCommand {
                        tag: cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER,
                        parameter,
                    });
                }
                // End-of-mission wins the single packed-command slot: the
                // debrief-E command and a queued ABRT both emit tag 0x0f so
                // the server simulation latches `mission_ended`. The local E
                // only fires in the ObjectiveBanner phase; ABRT rides the
                // pending latch out of the BAR0 scope.
                if end_pressed || self.end_mission_command_pending {
                    mp_command = Some(cg_core::OracleSpecialCommand {
                        tag: cg_core::OracleControlFrame::COMMAND_END_MISSION,
                        parameter: 0,
                    });
                    self.end_mission_command_pending = false;
                }
                // One-shot commands enter the publication backlog rather
                // than a single packed slot: while the frontier suppresses
                // publication, several input quanta can each contribute a
                // command, and the wire format's one-command-per-record
                // limit means they must be emitted in order on successive
                // records. `push_command` front-inserts end-of-mission -
                // the terminal priority command in the ordinary mapper.
                // The manual-respawn latch never queues: it is re-evaluated
                // at publication time so the request rides every record
                // until the lane revives.
                if let Some(command) = mp_command {
                    if command.tag != cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST {
                        self.mp_input_backlog.push_command(command);
                    }
                }
                // Absolute weapon class for the packed record: an explicit
                // selection edge wins, otherwise the last packed choice is
                // re-asserted. `sim.selected_weapon` cannot be the fallback -
                // it reflects a record consumed before this one was produced,
                // which makes the wire value oscillate on the delay period.
                let mp_weapon = weapon_select.or(self.mp_weapon_slot).unwrap_or_else(|| {
                    self.mp_mission_view
                        .as_ref()
                        .map(|view| view.selected_weapon)
                        .unwrap_or_else(|| self.sim.selected_weapon)
                });
                self.mp_weapon_slot = Some(mp_weapon);
                let tuning = self
                    .mission_config
                    .flight_tuning
                    .unwrap_or_else(cg_core::FlightTuning::oracle);
                let stress = self
                    .mp_mission_view
                    .as_ref()
                    .and_then(|view| view.player_object())
                    .map(|entry| entry.object.dynamics.stress)
                    .or_else(|| {
                        self.sim
                            .player
                            .and_then(|id| self.sim.objects.get(id))
                            .map(|player| player.dynamics.stress)
                    })
                    .unwrap_or(0);
                let generation = cg_core::OracleGenerationInput {
                    flight: axes,
                    fire_events: fire_edges.min(15) as u8,
                    target_scan_events: target_cycle as u8,
                    waypoint_events: waypoint_cycle_events.min(3) as u8,
                    trigger_held: fire,
                    ctrl_held: ctrl_down,
                    altitude_lock: self.altitude_lock_active,
                    gear_pulse: gear_toggle,
                    rotor_pulse: rotor_toggle,
                    stores_pulse: stores_toggle,
                    weapon_class: mp_weapon.index() as u8,
                    target_break,
                    target_memory_scan: tm_hold_plain,
                    target_memory_mode: tm_memory_mode,
                    target_priority_mode: tm_priority_mode,
                    map_zoom_in: input::action_down(input, &self.keybinds, "mfd_zoom_in"),
                    map_zoom_out: input::action_down(input, &self.keybinds, "mfd_zoom_out"),
                    map_mode: (self.map_detail as u8) << 3,
                    special_command: None,
                    ..Default::default()
                };
                // Edge inputs accumulate into the publication backlog every
                // quantum - published or not - so fire/scan/actuator pulses
                // survive an arbitrarily long peer stall exactly once.
                // Continuous axes, held triggers, and absolute mode levels
                // are deliberately excluded: they are resampled fresh at the
                // eventual publication boundary, which is also where current
                // stress enters the assist curve - records are never
                // pre-packed against stale sim state just to fill the wire
                // window.
                self.mp_input_backlog.edges.absorb(&generation);
                let publish_due = with_mp_session(
                    &mut self.active_mp_session,
                    |net_session| {
                        net_session.active()
                            && net_session.replica.baseline_ready()
                            && net_session.predictor.predicted_object().is_some()
                    },
                )
                .unwrap_or(false);
                let mut publish_job: Option<([u8; 8], bool)> = None;
                if publish_due {
                    let mut generation = generation;
                    let edges = self.mp_input_backlog.edges;
                    generation.fire_events = edges.fire_events;
                    generation.target_scan_events = edges.target_scan_events;
                    generation.waypoint_events = edges.waypoint_events;
                    generation.gear_pulse = edges.gear_pulse;
                    generation.rotor_pulse = edges.rotor_pulse;
                    generation.stores_pulse = edges.stores_pulse;
                    generation.target_break = edges.target_break;
                    generation.target_memory_scan = edges.target_memory_scan;
                    let queued_command = self.mp_input_backlog.commands.front().copied();
                    generation.special_command = queued_command.or_else(|| {
                        self.mp_respawn_requested.then(|| cg_core::OracleSpecialCommand {
                            tag: cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST,
                            parameter: 0,
                        })
                    });
                    // Ground platforms reinterpret the packed control bytes
                    // (player-ground-vehicles spec §3): the helicopter
                    // pilot-assist mapper is bypassed entirely and bytes
                    // 0..3 carry the arcade driving axes. Every peer decodes
                    // by the lane's platform, never a global flag.
                    let record = if self.mission_config.platform.ground().is_some() {
                        let ground = input::ground_control_input(
                            input,
                            &self.keybinds,
                            &self.gamepad_settings,
                        );
                        cg_core::pack_ground_generation_control(&generation, ground)
                    } else {
                        cg_core::pack_oracle_generation_control(
                            &generation,
                            tuning.flight_model,
                            &tuning.assists,
                            stress,
                        )
                    };
                    publish_job = Some((record.bytes, queued_command.is_some()));
                }
                // Publish at most one input generation. The packed record is
                // sent to the authoritative server and locally predicted
                // immediately in the same presented quantum.
                let advance_start = std::time::Instant::now();
                let direct_terrain = self.terrain.clone();
                let contact_terrain = self.terrain.clone();
                let direct_height = move |x: i32, z: i32| {
                    direct_terrain.direct_height_world(x, z)
                };
                let contact_height = move |x: i32, z: i32| {
                    contact_terrain.height_world(x, z)
                };
                let (wind_x, wind_z) = self
                    .mp_mission_view
                    .as_ref()
                    .map(|view| (view.wind.vector_x, view.wind.vector_z))
                    .unwrap_or((
                        self.mission_config.wind.vector_x,
                        self.mission_config.wind.vector_z,
                    ));
                let environment = crate::prediction::PredictionEnvironment {
                    direct_height: &direct_height,
                    contact_height: &contact_height,
                    wind_x: wind_x,
                    wind_z: wind_z,
                    enhanced_rockets: self.mission_config.enhanced_rockets,
                    vehicle: self.mission_config.vehicle,
                    platform: self.mission_config.platform,
                    ground_lock_active: self
                        .mp_mission_view
                        .as_ref()
                        .map(|view| view.current_target.is_some())
                        .unwrap_or(false),
                };
                if !self.publish_and_predict_input(
                    publish_job,
                    &environment,
                    input_predict_start,
                    advance_start,
                ) {
                    return false;
                }
                // Network service now runs after input publication/prediction
                // and only on the final quantum that can affect this presented
                // frame. Earlier catch-up quanta therefore make immediate
                // stick progress even when a split world-update burst is
                // waiting; the final service pass is wall-clock bounded and
                // leaves leftovers queued fairly for subsequent frames.
                if final_presented_quantum
                    && !self.service_network_and_view(&environment, presented_total)
                {
                    return false;
                }
                self.flush_frame_diagnostics();
                self.copy_roster_names();
                self.tick_weather();
            } else {
                // The epoch ended (mission result or lobby reset): no new
                // authoritative input quantum exists for the client to
                // publish. Presentation keeps breathing behind the debrief
                // until the exit key.
                self.tick_weather();
            }
        } else {
            let end_mission_command =
                end_pressed || std::mem::take(&mut self.end_mission_command_pending);
            if end_mission_command {
                self.queue_recording_command(cg_core::OracleSpecialCommand {
                    tag: cg_core::OracleControlFrame::COMMAND_END_MISSION,
                    parameter: 0,
                });
            }

            // Live recording consumes the same generation-level input shape
            // as multiplayer packing. Byte-7 mode bits are absolute levels,
            // so apply this quantum's semantic key transitions to the lane's
            // current modes before sampling the boundary state.
            let mut tm_memory_mode = self.sim.tm_memory_mode;
            let mut tm_priority_mode = self.sim.tm_priority_mode;
            if tm_heading {
                tm_memory_mode = false;
                tm_priority_mode = false;
            }
            if tm_priority {
                tm_priority_mode = true;
                tm_memory_mode = false;
            }
            if tm_toggle {
                if !tm_memory_mode {
                    tm_priority_mode = !tm_priority_mode;
                }
                tm_memory_mode = false;
            }
            if tm_hold_plain || tm_hold_modified {
                tm_memory_mode = true;
            }
            // Ground platforms read their driving controls from the semantic
            // ground lane; aircraft never consume it, so sampling is
            // unconditional and platform-inert for helicopter sessions.
            let ground = input::ground_control_input(input, &self.keybinds, &self.gamepad_settings);
            let generation = cg_core::OracleGenerationInput {
                flight: axes,
                fire_events: fire_edges.min(15) as u8,
                target_scan_events: target_cycle as u8,
                waypoint_events: waypoint_cycle_events.min(3) as u8,
                trigger_held: fire,
                ctrl_held: ctrl_down,
                altitude_lock: self.altitude_lock_active,
                gear_pulse: gear_toggle,
                rotor_pulse: rotor_toggle,
                stores_pulse: stores_toggle,
                weapon_class: weapon_select.unwrap_or(self.sim.selected_weapon).index() as u8,
                target_break,
                target_memory_scan: tm_hold_plain,
                target_memory_mode: tm_memory_mode,
                target_priority_mode: tm_priority_mode,
                map_zoom_in: input::action_down(input, &self.keybinds, "mfd_zoom_in"),
                map_zoom_out: input::action_down(input, &self.keybinds, "mfd_zoom_out"),
                map_mode: (self.map_detail as u8) << 3,
                special_command: None,
            };
            self.record_live_input_generation(&generation, ground);

            let playback_active = self.playback_active();
            self.begin_oracle_replay_tick();
            if playback_active {
                // Packed post-assist replay input is injected below the
                // semantic mapper. Live stick/weapon input is deliberately
                // not double-processed while the recording owns the lane.
                self.step_simulation(&cg_core::SimInputs::default());
            } else {
                self.step_simulation(&cg_core::SimInputs {
                    flight: axes,
                    trigger: fire,
                    trigger_events: fire_edges,
                    weapon_select,
                    weapon_cycle,
                    target_cycle,
                    target_break,
                    tm_heading,
                    tm_priority,
                    tm_toggle,
                    tm_hold: tm_hold_plain,
                    tm_hold_modified,
                    rotor_toggle,
                    gear_toggle,
                    stores_toggle,
                    wingman_order,
                    waypoint_cycle_events,
                    end_mission_command,
                    oracle_control: None,
                    ground,
                });
            }
            self.finish_oracle_replay_tick();
        }

        let presentation_update_start = std::time::Instant::now();
        // Forward cockpit panel slide uses a smoothed signed copy of player
        // pitch: state += (pitch-state)>>5 in oracle angular units.
        if let Some(player) = self.presentation_player_object() {
            let pitch = player.pitch as i32;
            self.panel_pitch_smoothed = self
                .panel_pitch_smoothed
                .wrapping_add(pitch.wrapping_sub(self.panel_pitch_smoothed) >> 5);
        }

        // Oracle `004b3bd0` housekeeping, gated on player slot < 10
        // (`DAT_004a7d8c` valid): `DAT_004b3b98` is the 1/16-EMA of the
        // stored `DAT_004b3b88` radar-AGL sample; `DAT_004b3b9c` is eight
        // times the step and drives the `004b069f` '<' marker. The fresh
        // `DAT_004aa640` (alt − terrain) is stored for the next pass.
        let player_slot_below_ten = self
            .mp_mission_view
            .as_ref()
            .and_then(|view| view.player)
            .map(|id| id.index < 10)
            .or_else(|| self.sim.player.map(|id| id.index < 10))
            .unwrap_or(false);
        if player_slot_below_ten {
            if let Some(player) = self.presentation_player_object() {
                let agl_ema = self.hud_agl_ema;
                let ema_step = ((((agl_ema.wrapping_mul(15).wrapping_add(self.hud_agl_sample)) as u32)
                    >> 4) as i32)
                    .wrapping_sub(agl_ema);
                self.hud_agl_ema = agl_ema.wrapping_add(ema_step);
                self.hud_agl_marker = ema_step.wrapping_mul(8);
                self.hud_agl_sample = player.dynamics.agl;
            }
        }

        // TD-box persistence: target loss or change reloads 0x16; while the
        // same target persists the timer decrements once per update to zero.
        let current_target = if self.mp_mission_view.is_some() {
            self.mp_mission_view
                .as_ref()
                .and_then(|view| view.current_target)
        } else {
            self.sim.current_target
        };
        if current_target != self.target_persistence_id {
            self.target_persistence_id = current_target;
            self.target_persistence_timer = 22;
        } else if current_target.is_some() {
            self.target_persistence_timer = (self.target_persistence_timer - 1).max(0);
        } else {
            self.target_persistence_timer = 22;
        }
        // Depot service feedback: the oracle resupply cascade calls the
        // positional one-shot helper 0040db7e with AX=0x0e05 - sound 14
        // (WARNLOCK.WAV), range class 5 - whenever one family accepts a
        // rearm quantum. It is a real positional report: distance fold,
        // bearing pan, silence-delay tail, and oracle voice allocation all
        // apply like any other 0040db7e submission.
        // In thin-client mode the pulse flag and the ownship position both come
        // from the presentation view; the unstepped startup sim never raises
        // either.
        let rearm_service_pulse = self
            .mp_mission_view
            .as_ref()
            .map(|view| view.rearm_service_pulse)
            .unwrap_or(self.sim.rearm_service_pulse);
        if rearm_service_pulse {
            let report = self
                .presentation_player_object()
                .and_then(|player| {
                    let delta_x = player.x - self.cam.x;
                    let delta_z = player.z - self.cam.z;
                    let delta_alt = player.alt - self.cam.alt;
                    let distance = audio::positional_distance_octagonal(
                        delta_x,
                        delta_z,
                        delta_alt,
                        5,
                    )?;
                    let volume_byte = audio::positional_volume_byte(
                        delta_x,
                        delta_z,
                        delta_alt,
                        5,
                    )?;
                    if volume_byte == 0 {
                        return None;
                    }
                    // Same vertical-plane bearing convention as the other
                    // 0040db62/0040db7e reports.
                    let bearing = cg_core::helicopter_dynamics::oracle_vector_angle(
                        (self.cam.x - player.x) as i32,
                        (self.cam.alt - player.alt) as i32,
                    );
                    let pan_byte = audio::positional_pan_byte(bearing, self.cam.angle);
                    Some((distance, ((volume_byte as u16) << 8) | pan_byte as u16))
                });
            if let (Some(audio), Some(bytes), Some((distance, control))) = (
                self.audio.as_ref(),
                self.sound_assets.get("WARNLOCK.WAV"),
                report,
            ) {
                if let Some(decoded) = audio::decode_wav(bytes) {
                    let entries = audio::positional_one_shot_entries(
                        14,
                        control,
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
        if let Some(kind) = self.presentation_mission_end_kind() {
            self.end_flow.observe_terminal(kind, self.presentation_tick());
        }
        // A packed 0x0f latched by ANY lane's record - a remote pilot's
        // debrief-E or ABRT - is the same end-of-mission command a local E
        // would emit: it closes the objective banner without waiting for
        // local input, so every peer's debrief context opens identically.
        let presentation_mission_ended = self
            .mp_mission_view
            .as_ref()
            .map(|view| view.mission_ended)
            .unwrap_or_else(|| self.sim.mission_ended());
        if presentation_mission_ended && self.end_flow.phase == MissionEndPhase::ObjectiveBanner {
            self.end_flow.phase = MissionEndPhase::Debrief;
        }
        // Networked death never enters the single-player wreck/debrief
        // sequence - the oracle keeps DAT_004b3ba0 clear for
        // DAT_0040eb48 >= 2 and the caseD respawn turn re-seats the hull.
        // A lose-state latch observed while the local hull still reads
        // dead must not park the flow in DeathSequence: a multiplayer
        // respawn revives the hull at altitude long before the
        // wreck-rest/low-AGL gate could ever pass, which would soft-lock
        // the debrief keys.
        let multiplayer_lane_count = self
            .mp_mission_view
            .as_ref()
            .map(|view| view.player_slots.len())
            .unwrap_or(self.mission_config.player_slot_count);
        if multiplayer_lane_count >= 2 && self.end_flow.phase == MissionEndPhase::DeathSequence
        {
            self.end_flow.phase = MissionEndPhase::Debrief;
        }
        let player_agl = self
            .presentation_player_object()
            .map(|player| player.dynamics.agl)
            .unwrap_or(0);
        self.end_flow.advance(
            end_pressed,
            restart_pressed,
            exit_pressed,
            playback_pressed,
            self.presentation_tick(),
            player_agl,
        );
        self.update_rotor_instrument();
        self.handle_effects();
        self.service_fire_feedback(fire);
        if let Some((_, frames)) = self.message.as_mut() {
            *frames -= 1;
            if *frames <= 0 {
                self.message = None;
            }
        }

        // The ownship loop is started after camera dispatch below because
        // its numbered sample is a camera-state selection in the oracle.
        // Rotor output still needs to be sampled before that render-state
        // section for the prototype amplitude update.
        let rotor = self
            .presentation_player_object()
            .map(|player| player.dynamics.rotor_out)
            .unwrap_or(0);
        // Mission music adaptive state machine. The sequencer/state
        // transitions are byte-exact (music-spec.md); the optional synthesis
        // driver observes generation-tagged slot activations and feeds physical
        // end-of-sequence events back into the same logical continuation path.
        // cg-core owns the oracle scan timers and player-kill latch; this host
        // only reads those lanes and clears the latch when the adaptive machine
        // consumes the little-win insert.
        if let (Some(seq), Some(adaptive)) =
            (self.music_sequencer.as_mut(), self.music_adaptive.as_mut())
        {
            let input = if let Some(view) = self.mp_mission_view.as_ref() {
                cg_mission::MusicInput {
                    player_hp: view
                        .player_object()
                        .map(|entry| entry.object.hull)
                        .unwrap_or(0),
                    initial_hp: self.player_initial_hp,
                    // Combat/alert scanner timers and the player-kill latch are
                    // authority-side oracle lanes not yet projected individually.
                    // Their musical effect is bounded to a calmer adaptive mix;
                    // no gameplay decision is inferred client-side.
                    combat_timer: 0,
                    alert_timer: 0,
                    mission_win: view.mission_state == 1,
                    mission_lose: view.mission_state == 3,
                    player_kill: false,
                }
            } else {
                music_input::sample_music_input(&self.sim, self.player_initial_hp)
            };
            if adaptive.update(seq, &input) && self.mp_mission_view.is_none() {
                self.sim.consume_music_player_kill_latch();
            }
            if let Some(driver) = self.music_driver.as_mut() {
                driver.sync(seq);
            }
        }

        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_PRESENTATION_UPDATE,
            presentation_update_start.elapsed(),
        );

        // Camera mode dispatch: the oracle maintains a smoothed tracking
        // copy in the simulation-tick half, then each view handler produces
        // the single shared raw-world-unit camera snapshot consumed by both
        // terrain and object rendering. pitch remains visible through the
        // prototype horizon displacement; roll is the oracle shear-coefficient
        // compositor applied to the finished overscanned world frame.
        let mut view = camera::CameraPose::direct(&camera::ObjectSnapshot {
            x: self.cam.x,
            z: self.cam.z,
            alt: self.cam.alt,
            vx: 0,
            vz: 0,
            vy: 0,
            yaw: self.cam.angle,
            pitch: 0,
            roll: 0,
            vertical_offset: 0,
            radius: 0,
            table_index: u32::MAX,
        });
        let camera_prepare_start = std::time::Instant::now();
        let mission_view_active = self.mp_mission_view.is_some();
        let mission_view_player = self
            .mp_mission_view
            .as_ref()
            .and_then(|mission_view| mission_view.player_object())
            .map(|entry| (entry.id(), entry.object.clone()));
        let player_pair = mission_view_player.or_else(|| {
            self.sim
                .player
                .and_then(|id| self.sim.objects.get(id).map(|object| (id, object.clone())))
        });
        if let Some((player_id, player)) = player_pair {
            let mut player_snapshot = camera::ObjectSnapshot::from(&player);
            // The player spawns through PLAYER.AI rather than the mission
            // object table, so its type +0x94 eye offset and authored radius
            // come from the dedicated player model, not an object binding.
            // The table index still feeds the oracle `DAT_00449af4`
            // exclusion channel; it is inert while the player carries no
            // mission object-table binding.
            player_snapshot.table_index = player_id.index;
            player_snapshot.vertical_offset = self.player_vertical_center();
            player_snapshot.radius = self.player_radius_world();
            // State-sync prediction is already incorporated into the mission-view
            // snapshot by the ownship predictor. No additional presentation
            // smoothing is applied to camera objects.
            let target_id = if mission_view_active {
                self.mp_mission_view
                    .as_ref()
                    .and_then(|mission_view| mission_view.current_target)
            } else {
                self.sim.current_target
            };
            let target_snapshot = target_id.and_then(|id| self.camera_object_snapshot(id));
            // The independent object model does not yet carry the oracle's
            // launcher↔projectile reciprocal link array (0x49ed80). Until it
            // does, missile view follows the youngest live ordnance object.
            // camera::reciprocal_link_valid
            // implements the byte-exact validity test for when links exist.
            let missile = if let Some(mission_view) = self.mp_mission_view.as_ref() {
                let local_index = mission_view.player.map(|id| id.index);
                let mut best: Option<(i64, u32, camera::ObjectSnapshot)> = None;
                for entry in &mission_view.objects {
                    let object = &entry.object;
                    if !(object.alive && object.behavior.is_ordnance()) {
                        continue;
                    }
                    if local_index.is_none() || entry.ordnance_owner != local_index {
                        continue;
                    }
                    if best
                        .as_ref()
                        .map(|(age, _, _)| object.age < *age)
                        .unwrap_or(true)
                    {
                        best = Some((object.age, entry.index, camera::ObjectSnapshot::from(object)));
                    }
                }
                best.map(|(_, index, object)| camera::MissileSnapshot { index, object })
            } else {
                newest_ordnance_candidate(&self.sim)
            };
            let terrain = self.terrain.clone();
            // `DAT_00449aec` - the tracked object index every camera handler
            // reads. The F11/F12 team-mate modes track the cycled teammate
            // slot (oracle `DAT_0042e1cc` extended across the multiplayer
            // roster: wingman first, then remote player lanes); every other
            // mode tracks the player. The teammate snapshot is installed
            // every frame - not only while a team-mate mode is active - so
            // the handlers always see the oracle's nonnegative-slot state
            // when a target object exists.
            // Remaining render-lane item: `camera.rs` applies the
            // COMA_SEAT_ATTACHMENT correction to MODE_TEAM_MATE without the
            // oracle's tracked-type == player-type 0x42e204 gate, and its
            // enemy-view pullback keeps a `2 << 19` floor the oracle does
            // not have once the authored radius is populated.
            let teammate_snapshot = self.selected_teammate_snapshot();
            self.camera_system.set_teammate_snapshot(teammate_snapshot);
            // Ground chase follows the turret: feed the player's live
            // turret angles every frame, from the replica view in
            // multiplayer or the authoritative sim otherwise. The pitch
            // lane is the physical barrel elevation - joint servo plus
            // the mesh-authored rest angle - so the chase tilt and the
            // gunner view agree with the fire direction exactly.
            let ground_turret_rest = match self.mission_config.platform {
                cg_core::vehicle::PlayerPlatform::Ground(profile) => profile
                    .turret
                    .map(|turret| turret.gun_rest_elevation)
                    .unwrap_or(0),
                _ => 0,
            };
            let ground_turret_angles = if let Some(view) = self.mp_mission_view.as_ref() {
                view.ground_ai(player_id).map(|ground| {
                    (
                        ground.actual_turret_yaw,
                        ground.actual_turret_pitch.wrapping_add(ground_turret_rest) as u32,
                    )
                })
            } else {
                self.sim
                    .ground_ai_state(player_id)
                    .map(|ground| {
                        (
                            ground.actual_turret_yaw,
                            ground.actual_turret_pitch.wrapping_add(ground_turret_rest) as u32,
                        )
                    })
            };
            self.camera_system.set_ground_turret_angles(ground_turret_angles);
            // Gunner-sight eye placement: the mount-transform chain yields
            // the turret-ring pivot in world units. The attachment
            // registration is static data identical on every peer, but the
            // pose and turret yaw must come from the live source: the
            // stepped sim in singleplayer, the predicted ownship in
            // multiplayer - the startup sim there never steps and its
            // frozen spawn pose would pin the camera-1 eye at spawn. The
            // camera falls back to hull-centre placement when the pivot is
            // absent.
            let ground_turret_pivot = if let Some(view) = self.mp_mission_view.as_ref() {
                // The registration lookup keys on the LOCAL sim's spawn id:
                // the startup sim registered the attachments at session
                // start, and its key space is unrelated to the network
                // object ids the view is indexed by. Only the pose and
                // turret yaw come from the (predicted) view entry.
                let local_id = self.sim.player;
                match (local_id, view.object_by_id(player_id), view.ground_ai(player_id)) {
                    (Some(local_id), Some(entry), Some(ground)) => self
                        .sim
                        .ground_turret_pivot_position_at(
                            local_id,
                            &entry.object,
                            ground.actual_turret_yaw,
                        ),
                    _ => None,
                }
            } else {
                self.sim.ground_turret_pivot_position(player_id)
            };
            self.camera_system.set_ground_turret_pivot(ground_turret_pivot);
            let tracked_snapshot = if matches!(
                self.camera_system.mode(),
                camera::MODE_TEAM_MATE | camera::MODE_EXTERNAL_TEAM_MATE
            ) {
                teammate_snapshot.unwrap_or(player_snapshot)
            } else {
                player_snapshot
            };
            cg_shell::frame_diag::record_stage(
                cg_shell::frame_diag::STAGE_CAMERA_PREPARE,
                camera_prepare_start.elapsed(),
            );
            let camera_update_start = std::time::Instant::now();
            self.camera_system.update_tracking(&tracked_snapshot);
            // Oracle FUN_004b4538 death-sequencer override (DAT_004b3ba0):
            // FUN_004b3bd0 sets the latch solely when DAT_0040eb48 < 2 and
            // the hull is dead, so retail multiplayer keeps the live camera
            // on the wreck through the caseD respawn turn - which reads as
            // an unexplained HUD blackout while the wreck falls. For local
            // pilot clarity the cinematic now covers networked deaths too;
            // this is presentation only - the deterministic respawn policy
            // in `apply_step_and_policy` is unchanged, and the respawn
            // boundary below still re-seats the camera in the cockpit
            // exactly as it does for single-player. The cinematic byte is
            // still rewritten unconditionally once the end flow latches
            // (DAT_004b3ba0 == 2 forces Spin CAM for every mode).
            // `force_mode` mirrors the oracle's post-input DAT_00412641
            // store; passing `None` releases it.
            let player_dead = player.hull <= 0;
            let presentation_tick = self
                .mp_mission_view
                .as_ref()
                .map(|mission_view| mission_view.tick)
                .unwrap_or(self.sim.tick);
            let was_dead = self.player_dead_since >= 0;
            let dead_since = if player_dead {
                if self.player_dead_since < 0 {
                    self.player_dead_since = presentation_tick;
                    presentation_tick
                } else {
                    self.player_dead_since
                }
            } else {
                self.player_dead_since = -1;
                -1
            };
            let mission_ended = self.end_flow.in_debrief();
            let spectate_until_wipe = with_mp_session(
                &mut self.active_mp_session,
                |net_session| net_session.modifiers.death_policy == "spectate_until_wipe",
            )
            .unwrap_or(false);
            let spectator_camera = player_dead && spectate_until_wipe && !mission_ended;
            if spectator_camera && self.mp_spectator_camera_restore_mode.is_none() {
                self.mp_spectator_camera_restore_mode = Some(self.camera_system.mode());
            }
            if player_dead || mission_ended {
                let sequence_ticks = if dead_since >= 0 {
                    (presentation_tick - dead_since).max(0) as u64
                } else {
                    0
                };
                let cinematic_mode = camera::death_cinematic_mode(
                    i64::from(player.dynamics.agl),
                    sequence_ticks,
                    mission_ended,
                );
                if spectator_teammate_camera_active(
                    player_dead,
                    spectate_until_wipe,
                    mission_ended,
                    i64::from(player.dynamics.agl),
                    sequence_ticks,
                ) {
                    // Once the crash cinematic reaches its terminal spin, a
                    // dead spectator's own hull is no longer a useful view.
                    // Pin the camera to the wingman/remote-player roster for
                    // this death only; the saved pre-death mode is restored
                    // if the lane ever revives, and a rebuilt session starts
                    // without the override either way.
                    self.camera_system.force_mode(Some(camera::MODE_TEAM_MATE));
                } else {
                    self.camera_system.force_mode(Some(cinematic_mode));
                }
            } else {
                self.camera_system.force_mode(None);
                if was_dead {
                    // Respawn/restart boundary: the forced cinematic byte
                    // became the live mode inside `compute_pose`, so
                    // clearing the override alone would strand the camera
                    // on the last forced view. A spectator death restores
                    // the exact pre-death mode; the oracle's ordinary
                    // respawn re-seat returns other pilots to the cockpit.
                    if let Some(restore_mode) = self.mp_spectator_camera_restore_mode.take() {
                        self.camera_system.select_mode(restore_mode);
                    } else if matches!(
                        self.camera_system.mode(),
                        camera::MODE_SPIN | camera::MODE_DROP | camera::MODE_FLYBY
                    ) {
                        self.camera_system.select_mode(camera::MODE_FORWARD_COCKPIT);
                    }
                }
            }
            view = self.camera_system.compute_pose(
                &tracked_snapshot,
                target_snapshot.as_ref(),
                missile,
                move |x, z| terrain.direct_height_world(x, z),
            );
            self.cam.x = view.x;
            self.cam.z = view.z;
            self.cam.alt = view.alt;
            self.cam.angle = view.yaw;
            self.player_world = (view.x, view.alt, view.z);
            // Terrain keeps the zero-pitch level reference here. Pitch is
            // supplied separately to the voxel renderer, whose CA ray-height
            // quantum chain is intentionally independent of the polygon KY
            // focal and its DAT_00429936 pixel displacement.
            self.cam.horizon = self.base_horizon;
            cg_shell::frame_diag::record_stage(
                cg_shell::frame_diag::STAGE_CAMERA_UPDATE,
                camera_update_start.elapsed(),
            );
        }

        if let Some(previous) = self.diag_prev_camera_pose {
            let dx = (view.x - previous.x) as f64;
            let dz = (view.z - previous.z) as f64;
            let da = (view.alt - previous.alt) as f64;
            let pos_delta = (dx * dx + dz * dz + da * da).sqrt() as i64;
            let dyaw = view.yaw.wrapping_sub(previous.yaw) as i32;
            let dpitch = view.pitch.wrapping_sub(previous.pitch);
            let droll = view.roll.wrapping_sub(previous.roll);
            cg_shell::frame_diag::set_metric("camera_pos_delta", pos_delta);
            cg_shell::frame_diag::set_metric("camera_yaw_delta", i64::from(dyaw));
            cg_shell::frame_diag::set_metric("camera_pitch_delta", i64::from(dpitch));
            cg_shell::frame_diag::set_metric("camera_roll_delta", i64::from(droll));
        }
        self.diag_prev_camera_pose = Some(view);

        let audio_update_start = std::time::Instant::now();
        // Select and lazily start the ownship loop now that camera dispatch is
        // known. Oracle caseD compares the object index with DAT_00449af8, the
        // aux5-driven interior tracked-object override: equality selects sound
        // 2 (INSIDE.WAV), otherwise sound 0x25 (COMANCHE.WAV). A valid missile
        // camera resets the override to -1 and therefore keeps COMANCHE.WAV
        // even though the missile row itself carries aux5=1.
        let camera_aux5 = camera::MODE_TABLE
            .get(self.camera_system.mode() as usize)
            .map(|row| row.aux5)
            .unwrap_or(0);
        let ownship_sound_number =
            audio::ownship_loop_sound_number(camera_aux5, view.hidden_ordnance.is_some());
        if rotor > 0 {
            if self.rotor_loop.is_some() && self.rotor_loop_sound_number != ownship_sound_number {
                if let Some(sink) = self.rotor_loop.take() {
                    sink.stop();
                }
                self.rotor_loop_sound_number = 0;
            }
            if self.rotor_loop.is_none() {
                let asset_name = match ownship_sound_number {
                    audio::OWNSHIP_INTERIOR_SOUND_NUMBER => "INSIDE.WAV",
                    _ => "COMANCHE.WAV",
                };
                if let (Some(audio), Some(bytes)) = (
                    self.audio.as_ref(),
                    self.sound_assets.get(asset_name).cloned(),
                ) {
                    if let Some(decoded) = audio::decode_wav(&bytes) {
                        self.rotor_loop =
                            audio.play_looped_pcm(decoded.samples, decoded.channels, decoded.rate);
                        self.rotor_loop_sound_number = ownship_sound_number;
                    }
                }
            }
        }

        // Update the positional ownship loop after the current-tick camera
        // pose is known. The oracle attenuation fold consumes camera-relative
        // horizontal and vertical separation in raw position units; external
        // cameras therefore attenuate the loop instead of treating it as a
        // cockpit-local flat gain. Out-of-range rejection silences the loop.
        if let Some(sink) = self.rotor_loop.as_ref() {
            let volume_byte = self.ownship_loop_positional_volume_byte();
            let gain = volume_byte
                .map(|byte| {
                    // Category trims scale the packed-control volume before
                    // the oracle mixer amplitude chain, preserving integer
                    // truncation/rounding. G is the oracle's post-chain
                    // operating-system line volume, so it multiplies the
                    // finished coefficient instead of entering the byte chain.
                    let scaled = self
                        .sfx_mixer
                        .scale_category_volume_byte(byte, audio::SfxCategory::Rotor);
                    audio::rotor_loop_gain(rotor, scaled) * self.sfx_mixer.master_gain()
                })
                .unwrap_or(0.0);
            sink.set_volume(gain);
        }

        // Player ground vehicles have two propulsion layers. The positional
        // object loop below is the byte-evidence-derived speed/motion layer
        // and correctly drops out at zero speed. This separate host-local bed
        // is the constant running-engine layer the stock object loop cannot
        // represent: one object has only one oracle persistent-loop binding.
        // It reuses the same COMANCHE.WAV asset for every ground chassis,
        // plays it at a fixed half rate, and keeps a host quiet trim before
        // the oracle amplitude chain.
        let ground_engine_sound_number = self
            .mission_config
            .platform
            .ground()
            .map(|_| cg_core::PLAYER_GROUND_VEHICLE_SOUND_NUMBER);
        let ground_engine_running = ground_engine_sound_number.is_some()
            && self.presentation_player_object().is_some_and(|player| {
                player.behavior == cg_core::object::Behavior::Vehicle
                    && player.alive
                    && player.hull > 0
            });
        if !ground_engine_running {
            if let Some(sink) = self.ground_engine_loop.take() {
                sink.stop();
            }
            self.ground_engine_loop_sound_number = 0;
        } else if let Some(sound_number) = ground_engine_sound_number {
            if self.ground_engine_loop.is_some()
                && self.ground_engine_loop_sound_number != sound_number
            {
                if let Some(sink) = self.ground_engine_loop.take() {
                    sink.stop();
                }
                self.ground_engine_loop_sound_number = 0;
            }
            if self.ground_engine_loop.is_none() {
                let asset_name = "COMANCHE.WAV";
                if let (Some(audio), Some(bytes)) = (
                    self.audio.as_ref(),
                    self.sound_assets.get(asset_name).cloned(),
                ) {
                    if let Some(decoded) = audio::decode_wav(&bytes) {
                        if let Some(sink) =
                            audio.play_looped_pcm(decoded.samples, decoded.channels, decoded.rate)
                        {
                            sink.set_speed(
                                audio::GROUND_ENGINE_BED_RATE_Q16 as f32 / (1 << 16) as f32,
                            );
                            self.ground_engine_loop = Some(sink);
                            self.ground_engine_loop_sound_number = sound_number;
                        }
                    }
                }
            }
        }
        if let Some(sink) = self.ground_engine_loop.as_ref() {
            let gain = self
                .ownship_loop_positional_volume_byte()
                .map(|byte| {
                    let scaled = self
                        .sfx_mixer
                        .scale_category_volume_byte(byte, audio::SfxCategory::Rotor);
                    audio::ground_engine_bed_gain(scaled) * self.sfx_mixer.master_gain()
                })
                .unwrap_or(0.0);
            sink.set_volume(gain);
        }

        // Constructor-driven positional weapon audio consumes the same
        // current-tick camera pose as the rotor loop. Direct-fire reports are
        // positional one-shots; rocket/missile noise is object-loop lifetime.
        //
        // Typed presentation boundary (modern-multiplayer spec §1): the
        // consume-once event queues are drained at this host boundary into
        // plain typed data, and every audio consumer reads either that data
        // or the owned `MissionView` snapshot - never the sim. The effects
        // queue is deliberately not drained here: `handle_effects` owns it
        // earlier in this quantum because its trigger-voice writeback is a
        // simulation input, not presentation.
        let (positional_sound_events, direct_voice_events, audio_view) =
            if let Some(view) = self.mp_mission_view.clone() {
                (
                    view.events.positional_sounds.clone(),
                    view.events.direct_voices.clone(),
                    view,
                )
            } else {
                (
                    self.sim.drain_positional_sound_events(),
                    self.sim.drain_direct_voice_events(),
                    std::rc::Rc::new(MissionView::from_sim(&self.sim)),
                )
            };
        self.handle_positional_sound_events(&positional_sound_events);
        self.handle_direct_voice_events(&direct_voice_events);
        self.update_object_sound_loops(&audio_view);
        self.update_lock_warning_audio(&audio_view);
        self.update_torque_warning_audio(&audio_view);
        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_AUDIO_UPDATE,
            audio_update_start.elapsed(),
        );

        // The camera pose is simulation-half state: it is produced here so
        // the render half is a pure function of state, and so multiple
        // fixed-timestep quanta per presented frame keep the oracle's
        // per-tick smoothed tracking cadence.
        self.view = view;
        self.end_flow.command != MissionEndCommand::Exit
    }

    fn render(&mut self, out: &mut [u8]) {
        // Typed presentation boundary snapshot (modern-multiplayer spec
        // §1): every simulation read in this render pass - world object
        // collection, ordnance/effects, HUD/MFD lane state - consumes the
        // immutable view rather than `self.sim`, so the same consumers can be
        // fed by a network replica. Render never mutates the sim or the view,
        // so the replicated snapshot is shared rather than deep-cloned again for
        // every presented frame. Simulation writes (input, cheats, pause)
        // stay in the input half and never use the view.
        let mp_view = self.mp_mission_view.clone();
        if let Some(view) = mp_view.as_deref() {
            sync_dynamic_object_render_bindings_view(
                view,
                &mut self.object_models,
                &self.dead_object_templates,
            );
        } else {
            self.sync_dynamic_object_render_bindings();
        }
        let single_player_view;
        let mission_view = if let Some(view) = mp_view.as_deref() {
            view
        } else {
            single_player_view = MissionView::from_sim(&self.sim);
            &single_player_view
        };
        let total_start = std::time::Instant::now();
        let gpu_fast_world = self.renderer_mode == RendererMode::Gpu && !self.gpu_fallback_reported;
        if gpu_fast_world {
            // Interactive GPU presentation consumes the indexed frame only as
            // a cockpit/HUD overlay. Start from palette zero: zero bytes are
            // the overlay transparency key inside the world aperture. Skipping
            // the duplicated software world underneath is what makes GPU mode
            // a presentation offload rather than an additional render pass.
            self.frame.pixels.fill(0);
            self.gpu_overlay_coverage.clear();
            self.gpu_overlay_coverage.resize(self.frame.pixels.len(), 0);
            self.gpu_tads_viewport = None;
            self.gpu_tads_target = None;
            self.gpu_sensor_viewport = None;
        }
        let render_cpu_world = !gpu_fast_world;
        let view = self.view;
        let roll = view.roll as u32;
        // Forward-cockpit viewport/panel slide. Applying it to the canonical
        // horizon is the direct-frame equivalent of compositing the oracle's
        // world viewport at its negative y origin: world-anchored imagery
        // slides with the aperture while fixed cockpit/HUD text geometry does
        // not. Close-up entries explicitly reset the offset. Byte-exact
        // forward cockpit geometry (004b5441) keeps the viewport origin at
        // zero and adds the signed panel-slide displacement to the viewport
        // HEIGHT: the sliding panel artwork moves while the raycaster's
        // bottom-seeded aperture shrinks/grows from the fixed top edge.
        let panel_slide = if self.camera_system.mode() == camera::MODE_FORWARD_COCKPIT {
            mfd::forward_panel_slide(self.panel_pitch_smoothed, self.frame.height as i32)
        } else {
            0
        };
        let world_viewport = self.world_viewport_rect();
        let output_frame_width = self.frame.width;
        let output_frame_height = self.frame.height;
        let output_width_i64 = output_frame_width as i64;
        let output_height_i64 = output_frame_height as i64;
        // Direct output-sized camera. Roll enters the voxel seed chain. The
        // horizon is the zero-pitch level reference centered on the SLID
        // viewport height (004b5441 + camera_ray_setup); pitch is passed
        // separately so terrain can use CA in ray-height units instead of a
        // polygon-focal pixel displacement. Chin-window cockpit layouts clip
        // additional rows below the aperture, but the ray fan stays anchored
        // to the UNEXTENDED aperture center: the fan zero-point is a property
        // of the pilot eye, not of the clipped region, so extension rows
        // continue the scanline fan without re-sloping the overlap.
        let projection_center_h = self.optical_aperture_height(world_viewport.h);
        let live_center = projection_center_h / 2;
        // The byte-decoded horizontal fan and object projector both pivot at
        // half the physical framebuffer width, independently of any lateral
        // aperture displacement.
        let projection_pivot_x = output_width_i64 / 2;
        let projection_pivot_y = world_viewport.y as i64 + live_center as i64;
        let clamped_roll = (roll as i32).clamp(-570425344, 570425344);
        let cpu_enhanced_mode = render_cpu_world && self.renderer_mode == RendererMode::CpuEnhanced;
        let cpu_enhanced_roll = cpu_enhanced_mode && clamped_roll != 0;
        let roll_composite = if cpu_enhanced_roll {
            cg_render::poly::high_precision_roll_composite_transform(roll)
        } else {
            cg_render::poly::roll_composite_transform(
                output_width_i64,
                output_height_i64,
                roll,
            )
        };
        let roll_overscan = cpu_enhanced_roll.then(|| {
            cg_render::roll_overscan_viewport_geometry(
                output_frame_width,
                output_frame_height,
                world_viewport.x as i64,
                world_viewport.y as i64,
                world_viewport.w as i64,
                world_viewport.h as i64,
                projection_pivot_x,
                projection_pivot_y,
                &roll_composite,
            )
        });
        let mut source_origin_x = 0i64;
        let mut source_origin_y = 0i64;
        let mut render_world_viewport = world_viewport;
        let mut world_render_roll = roll;
        if let Some(Some((source_width, source_height, origin_x, origin_y))) = roll_overscan {
            self.enhanced_roll_frame.set_size(source_width, source_height);
            self.enhanced_roll_frame.blend_table = Some(self.blend_table.clone());
            self.enhanced_roll_frame.shade_table = self.shade_table.clone();
            std::mem::swap(&mut self.frame, &mut self.enhanced_roll_frame);
            source_origin_x = origin_x;
            source_origin_y = origin_y;
            render_world_viewport = mfd::Rect {
                x: 0,
                y: 0,
                w: source_width as i32,
                h: source_height as i32,
            };
            // CPU Enhanced removes roll from the quantized terrain/object
            // seed chains and applies the oracle shear-composite afterward.
            world_render_roll = 0;
        }
        let cpu_roll_frame_active = world_render_roll == 0 && roll != 0 && cpu_enhanced_roll;
        let render_cam = Camera {
            x: self.cam.x,
            z: self.cam.z,
            alt: self.cam.alt,
            angle: self.cam.angle,
            roll: world_render_roll,
            horizon: if cpu_roll_frame_active {
                (projection_pivot_y - source_origin_y).max(0) as i32
            } else {
                live_center.max(0)
            },
        };
        // DAT_00429882 optical-zoom scalar. Pass the exact angular scalar to
        // the shared renderer chain. Terrain and polygon projection both use
        // cotangent behavior but evaluate different byte-level integer quanta.
        let zoom_scalar = self.camera_system.zoom_scalar();
        let render_mip_quality = self.effective_mip_quality();
        let render_params = RenderParams {
            mip_quality: render_mip_quality,
            negative_mip_cap_quality: self.negative_mip_cap_quality(render_mip_quality),
            object_fog_distance_cells: self.params.object_fog_distance_cells,
            fov_num: zoom_scalar,
            fov_den: 0,
            camera_pitch: view.pitch as u32,
            viewport_x: render_world_viewport.x as i64,
            viewport_y: render_world_viewport.y as i64,
            viewport_width: render_world_viewport.w as i64,
            viewport_height: render_world_viewport.h as i64,
            optical_viewport_height: if cpu_roll_frame_active {
                render_world_viewport.h as i64
            } else {
                projection_center_h as i64
            },
            projection_width: output_width_i64,
            projection_height: output_height_i64,
            enhanced_projection_precision: cpu_enhanced_mode,
            cloud_scroll_x: (mission_view.tick as i32).wrapping_mul(131_072),
            ..Default::default()
        };
        // Celestial painting belongs after the sky clear and before terrain:
        // the oracle star/moon passes have no depth tests of their own and
        // rely on the later heightfield pass to occlude below-horizon pixels.
        // Projection constants are pure functions of the frame/view state, so
        // this camera is identical to the object camera constructed below.
        let celestial_out_w = output_width_i64;
        let celestial_out_h = output_height_i64;
        let (celestial_kx, celestial_ky, celestial_shear_a, celestial_shear_b) =
            if cpu_enhanced_mode {
                cg_render::poly::rolled_projection_coefficients_zoom_enhanced(
                    celestial_out_w,
                    celestial_out_h,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            } else {
                cg_render::poly::rolled_projection_coefficients_zoom(
                    celestial_out_w,
                    celestial_out_h,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            };
        let celestial_pitch8 = cg_render::camera::presentation_object_pitch_displacement8(
            celestial_out_w,
            celestial_out_h,
            zoom_scalar,
            0,
            world_render_roll,
            view.pitch as u32,
        );
        let celestial_cam = cg_render::poly::PolyCamera {
            x: self.player_world.0,
            y: self.player_world.1,
            z: self.player_world.2,
            yaw: self.cam.angle,
            object_lighting: None,
            kx: celestial_kx,
            ky: celestial_ky,
            center_x8: (projection_pivot_x - source_origin_x) * 256,
            center_y8: (world_viewport.y as i64 * 256
                + projection_center_h as i64 * 128
                + celestial_pitch8 as i64)
                - source_origin_y * 256,
            shear_pivot_y8: (world_viewport.y as i64 * 256
                + projection_center_h as i64 * 128)
                - source_origin_y * 256,
            depth_scale: 0,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: celestial_shear_a,
            roll_shear_b: celestial_shear_b,
        };
        let terrain_start = std::time::Instant::now();
        let cloud_layer = self.clouds.as_ref();
        let star_field = self.star_field.as_ref();
        let star_seed = &mut self.star_twinkle_seed;
        let celestial_object = self.celestial_object.as_ref();
        let celestial_sun_bearing = self.sun_bearing;
        let celestial_sun_pitch_angle = self.sun_pitch_angle;
        let voxel_timing = if render_cpu_world {
            cg_render::render_full_profiled_with_pre_terrain(
            &mut self.frame,
            &self.terrain,
            &render_cam,
            &render_params,
            self.sky.as_ref(),
            cloud_layer,
            &mut |frame| {
                if let Some(star_field) = star_field {
                    cg_render::render_starfield(
                        frame,
                        star_field,
                        star_seed,
                        &celestial_cam,
                        render_world_viewport.x as i64,
                        render_world_viewport.y as i64,
                        render_world_viewport.w as i64,
                        render_world_viewport.h as i64,
                    );
                }
                if let Some(model) = celestial_object {
                    cg_render::render_celestial_object(
                        frame,
                        model.as_ref(),
                        &celestial_cam,
                        world_render_roll,
                        celestial_sun_bearing,
                        celestial_sun_pitch_angle,
                        render_world_viewport.x as i64,
                        render_world_viewport.y as i64,
                        render_world_viewport.w as i64,
                        render_world_viewport.h as i64,
                    );
                }
            },
            )
        } else {
            cg_render::VoxelRenderTiming::default()
        };
        let terrain_elapsed = terrain_start.elapsed();
        // Polygon objects render into the same frame, depth-tested against
        // the terrain through the shared u16 depth space. The camera is the
        // square-pixel presentation projection chain driven from the same
        // raw-world-unit position snapshot as the terrain. Vertical projection
        // is still not a unified focal: polygons consume exact KY plus
        // DAT_00429936 while terrain consumes the independent width-floored
        // V/S and CA quanta, but both chains now share the same presentation
        // aspect policy.
        let frame_width_i64 = output_width_i64;
        let frame_height_i64 = output_height_i64;
        let (projection_kx, projection_ky, roll_shear_a, roll_shear_b) =
            if cpu_enhanced_mode {
                cg_render::poly::rolled_projection_coefficients_zoom_enhanced(
                    frame_width_i64,
                    frame_height_i64,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            } else {
                cg_render::poly::rolled_projection_coefficients_zoom(
                    frame_width_i64,
                    frame_height_i64,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            };
        let object_pitch8 = cg_render::camera::presentation_object_pitch_displacement8(
            frame_width_i64,
            frame_height_i64,
            zoom_scalar,
            0,
            world_render_roll,
            view.pitch as u32,
        );
        let poly_camera = cg_render::poly::PolyCamera {
            x: self.player_world.0,
            y: self.player_world.1,
            z: self.player_world.2,
            yaw: self.cam.angle,
            object_lighting: Some(cg_render::poly::ObjectLighting {
                sun_pitch_angle: self.sun_pitch_angle,
                sun_bearing: self.sun_bearing,
                terrain_scale_bits: self.terrain.scale_bits() as i32,
                terrain_occlusion: Some(self.terrain_occlusion.clone()),
                use_mmx: true,
            }),
            kx: projection_kx,
            ky: projection_ky,
            center_x8: (projection_pivot_x - source_origin_x) * 256,
            // Oracle center `[00424478]` is `(viewport_y<<8)+(viewport_h<<7)`
            // before pitch is added. Keep odd-height half rows in 8.8 rather
            // than truncating through the integer terrain horizon first.
            center_y8: (world_viewport.y as i64 * 256
                + projection_center_h as i64 * 128
                + object_pitch8 as i64)
                - source_origin_y * 256,
            // DAT_00424478: the unpitched aperture-center row. Under roll it
            // is the horizontal-shear pivot shared with the terrain seed
            // chain; the full framebuffer center is 40+ rows lower in the
            // forward cockpit and visibly tears objects sideways from their
            // terrain contact columns. Chin-window aperture extension clips
            // additional rows below without moving this center: the shear
            // pivot is a property of the pilot eye, not the clipped region.
            shear_pivot_y8: (world_viewport.y as i64 * 256
                + projection_center_h as i64 * 128)
                - source_origin_y * 256,
            depth_scale: if cpu_enhanced_mode {
                cg_render::object_depth_scale_normalized_enhanced(
                    frame_width_i64,
                    frame_height_i64,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            } else {
                cg_render::object_depth_scale_normalized(
                    frame_width_i64,
                    frame_height_i64,
                    zoom_scalar,
                    0,
                    world_render_roll,
                )
            },
            // DAT_00429936 already carries the byte-chain roll cosine; do
            // not multiply that factor a second time at the projection site.
            pitch_roll_cos: 1 << 30,
            // Roll is applied in-projection by the oracle chain: roll-scaled
            // focal coefficients first, then the byte-exact shear pair.
            roll_shear_a,
            roll_shear_b,
        };
        // Oracle object ordering: visible objects shell-sort far-to-near
        // before drawing (the cloud-plane high/low split is a compositor
        // follow-up). Key on camera-space forward depth of the origin.
        let objects_start = std::time::Instant::now();
        let poly_camera_yaw_cos = cg_render::voxel_cos(self.cam.angle);
        let poly_camera_yaw_sin = cg_render::voxel_sin(self.cam.angle);
        let mut draw_order: Vec<(i64, usize)> = Vec::new();
        for (slot_index, binding) in self.object_models.iter().enumerate() {
            let Some(entry) = mission_view.object_by_generation(binding.id) else {
                continue;
            };
            if !entry.object.alive
                || !mission_view.binding_matches_type(
                    binding.id.index,
                    binding.type_index,
                    binding.dead_type_index,
                )
            {
                continue;
            }
            let object = &entry.object;
            // Oracle `DAT_00449af4`: the camera-tracked object is dropped
            // from the object plot whenever the camera rides inside it
            // (team-mate cockpit especially - the wingman fuselage cone).
            if view.hidden_tracked == Some(binding.id.index) {
                continue;
            }
            let delta_x = cg_render::object_delta32(object.x - poly_camera.x);
            let delta_z = cg_render::object_delta32(object.z - poly_camera.z);
            // Oracle visibility depth is `-dz*cos(yaw) - dx*sin(yaw)`.
            let forward = (-(delta_x * poly_camera_yaw_sin + delta_z * poly_camera_yaw_cos)) >> 30;
            draw_order.push((forward, slot_index));
        }
        draw_order.sort_by_key(|&(forward, _)| std::cmp::Reverse(forward));
        let object_fog = self
            .clouds
            .as_ref()
            .map(|clouds| (clouds.shade_table.as_slice(), self.object_fog_max_dist()));
        let object_lod_scale = object_lod_depth_scale(
            zoom_scalar,
            output_width_i64,
            world_viewport.w as i64,
        );
        let object_view_plane_scale = object_view_plane_scale(zoom_scalar, world_render_roll);
        let object_range_scale = self.object_range_scale();
        // Painter-ordered object pass, strictly serial. The former "parallel"
        // branch dispatched a single full-frame band through
        // `parallel_independent_heavy`, which always runs its serial fallback:
        // one invocation, one stripe clip of `band_count = 1` that passes
        // every row - a no-op. That path therefore executed this exact loop
        // through reconstructed raw pointers. The safe borrowed form below is
        // bit-identical; restore an ownership-safe row-band partition before
        // any real banding returns.
        if render_cpu_world && !draw_order.is_empty() {
            for &(_, slot_index) in &draw_order {
                let binding = &self.object_models[slot_index];
                let Some(entry) = mission_view.object_by_generation(binding.id) else {
                    continue;
                };
                render_object_binding(
                    &mut self.frame,
                    binding,
                    &entry.object,
                    entry.structure_animation_frame,
                    &poly_camera,
                    mission_view.tick,
                    mission_view.wind.strength,
                    object_fog,
                    mission_view.ground_ai(binding.id),
                    mission_view.aircraft_ai(binding.id),
                    mission_view.player_lane_efams(binding.id),
                    object_lod_scale,
                    object_view_plane_scale,
                    object_range_scale,
                );
            }
        }
        // External handlers force the tracked ownship visible; cockpit
        // handlers exclude it. The high-detail COMA plot is articulated and
        // uses the same attitude stack as other polygon objects, so the
        // airframe pitches/rolls in world space while the chase camera's
        // smoothed orientation lags it - the oracle's relative-motion feel.
        if render_cpu_world {
            if let (Some(models), Some(player)) = (
                self.player_model.as_ref(),
                articulated_player_visual_object(mission_view, view.external),
            ) {
                let delta_x = cg_render::object_delta32(player.x - poly_camera.x);
                let delta_z = cg_render::object_delta32(player.z - poly_camera.z);
                let octant = delta_x.unsigned_abs().max(delta_z.unsigned_abs()) as i64
                    + 5 * (delta_x.unsigned_abs().min(delta_z.unsigned_abs()) as i64 >> 4);
                let fog_row = object_fog.map(|(table, max_dist)| {
                    (
                        table,
                        cg_render::voxel::distance_fog_level_world(octant, max_dist),
                    )
                });
                render_player_ownship(
                    &mut self.frame,
                    models,
                    player,
                    mission_view.stores_rail,
                    mission_view.efams,
                    &poly_camera,
                    fog_row,
                    mission_view.tick,
                    mission_view.wind.strength,
                    true,
                    mission_view.player.and_then(|id| mission_view.ground_ai(id)),
                );
            }
        }
        let objects_elapsed = objects_start.elapsed();
        let ordnance_start = std::time::Instant::now();
        // Ordnance visual pass - byte-verified oracle visuals (visual-exact
        // spec): projectile polygon bodies at full attitude, textured motor
        // flares, cannon tracer dots near/far plus the bullet.3do tetrahedron
        // close, stationary STRAIL smoke ribbons, and textured explosion
        // flipbook billboards. The projection is the same oracle object
        // chain the polygon path uses (shared raw-world-unit camera
        // snapshot, output-viewport focal scaling, pitch-displaced
        // horizon), with the terrain-torus position wrap.
        let ordnance_objects: Vec<(
            u32,
            cg_core::object::Behavior,
            u32,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            u32,
            u32,
            u32,
            i64,
            i64,
            i64,
            i32,
        )> = mission_view
            .objects
            .iter()
            .filter(|entry| {
                let o = &entry.object;
                render_cpu_world
                    && o.alive
                    && (o.behavior.is_ordnance()
                        || o.behavior == cg_core::object::Behavior::Effect
                        || o.behavior == cg_core::object::Behavior::Debris)
            })
            .map(|entry| {
                let o = &entry.object;
                (
                    entry.index,
                    o.behavior,
                    o.flags,
                    o.x,
                    o.alt,
                    o.z,
                    o.vx,
                    o.vy,
                    o.vz,
                    o.age,
                    o.yaw,
                    o.pitch,
                    o.roll,
                    o.damage,
                    o.blast_radius,
                    entry.effect_role,
                    entry.effect_frame,
                )
            })
            .collect();
        // Ordnance effects are polygon objects in the oracle. Copy the exact
        // polygon camera projection state - including rolled KX/KY, the
        // pitch-displaced center, the unpitched viewport shear pivot, and the
        // byte-exact shear pair - rather than reconstructing a parallel
        // integer-pixel camera. A parallel approximation is enough to make
        // smoke, explosions, tracers, and motor flares rotate around a
        // different screen pivot from terrain/ordinary objects in banked
        // flight.
        let ordnance_camera = cg_render::effects::OrdnanceProjection::from_poly_camera(&poly_camera);
        let ordnance_scale = (frame_width_i64 / 384).max(1) as i32;
        // DAT_0042988a for this cockpit aperture. TRACER plot slots compare
        // this scale against forward depth plus the BULL object radius;
        // resolution does not stretch or thicken the one-pixel dot primitives.
        let tracer_lod_scale = object_lod_scale;
        let ordnance_colors = self.ordnance_colors;
        // FLARE.3DO frame textures, extracted once per frame: faces 0..7
        // are LF00..LF07 (visual-exact spec §5).
        let flare_frames: [Option<(&[u8], usize, usize)>; 8] = if let Some(flare) =
            self.ordnance_assets.flare.as_ref()
        {
            let mut frames: [Option<(&[u8], usize, usize)>; 8] = [None; 8];
            for (slot, face) in frames.iter_mut().zip(flare.faces.iter()) {
                if let Some(pixels) = face.texture_pixels.as_ref() {
                    if face.texture_width != 0 && face.texture_height != 0 {
                        *slot = Some((pixels.as_slice(), face.texture_width, face.texture_height));
                    }
                }
            }
            frames
        } else {
            [None; 8]
        };
        let zero_regs = [0u8; 8];
        for (
            object_index,
            behavior,
            flags,
            x,
            y,
            z,
            vx,
            vy,
            vz,
            age,
            obj_yaw,
            obj_pitch,
            obj_roll,
            obj_damage,
            obj_blast_radius,
            effect_role,
            effect_frame,
        ) in ordnance_objects
        {
            if view.hidden_ordnance == Some(object_index) {
                continue;
            }
            match behavior {
                cg_core::object::Behavior::Projectile
                | cg_core::object::Behavior::Hellfire
                | cg_core::object::Behavior::Stinger => {
                    // FLR1 byte-verified sequence: full polygon body at the
                    // object attitude (pitch+yaw+roll - no velocity alignment
                    // exists in the oracle), then the screen-space motor
                    // flare registration. LOD: rock_h only at extreme close
                    // range, rock_l virtually everywhere (spec §1.1); the
                    // oracle scaled-depth space is an open decode item, so
                    // the high-detail cutoff is approximated in feet.
                    // Guided missiles share the rocket body visual pending
                    // binding of the Hellfire/Stinger type templates.
                    let distance_feet = ordnance_camera
                        .project(x, y, z)
                        .map(|(_, _, depth_z)| depth_z / cg_mission::fixed_math::POSITION_UNITS_PER_FOOT)
                        .unwrap_or(i64::MAX);
                    let model = if distance_feet < 30 * ordnance_scale as i64 {
                        self.ordnance_assets
                            .rocket_h
                            .as_ref()
                            .or(self.ordnance_assets.rocket_l.as_ref())
                    } else {
                        self.ordnance_assets
                            .rocket_l
                            .as_ref()
                            .or(self.ordnance_assets.rocket_h.as_ref())
                    };
                    if let Some(model) = model {
                        let instance = cg_render::poly::Instance {
                            model: model.as_ref(),
                            x,
                            y,
                            z,
                            yaw: obj_yaw,
                        };
                        cg_render::poly::render_instance_pose(
                            &mut self.frame,
                            &instance,
                            &poly_camera,
                            cg_render::voxel_sin,
                            cg_render::voxel_cos,
                            &zero_regs,
                            obj_pitch,
                            obj_roll,
                        );
                    }
                    // Motor flare: FLARE.3DO + LF00–07 frames, occlusion-
                    // driven frame selection (visual-exact spec §5). The
                    // oracle gates flares on a theater-name flag (GREN*);
                    // pending runtime confirmation the flare renders in all
                    // theaters here - documented open item.
                    if let Some((screen_x, screen_y, depth_z)) =
                        ordnance_camera.project(x, y, z)
                    {
                        cg_render::effects::draw_motor_flare_textured_scaled(
                            &mut self.frame,
                            screen_x,
                            screen_y,
                            depth_z,
                            ordnance_camera.focal_x(),
                            ordnance_camera.depth_scale(),
                            &flare_frames,
                        );
                    }
                }
                cg_core::object::Behavior::Bullet => {
                    // TRACER.AI plot hierarchy byte-exactly: visibility
                    // forward depth plus BULL radius 0xaaaa8, scaled by
                    // DAT_0042988a, selects 1PRT/NDOT/FDOT at 4/12. Dots are
                    // one-pixel oracle primitives, never resolution-thickened.
                    let delta_x = cg_render::object_delta32(x - poly_camera.x);
                    let delta_z = cg_render::object_delta32(z - poly_camera.z);
                    let delta_alt = cg_render::object_delta32(y - poly_camera.y) as i32;
                    let Some(visibility) = visibility_plot_slot_scaled(
                        delta_x,
                        delta_z,
                        delta_alt,
                        poly_camera.yaw,
                        cg_render::effects::TRACER_VISIBILITY_RADIUS as i64,
                        [
                            Some(cg_render::effects::TRACER_MODEL_CUTOFF as i32),
                            Some(cg_render::effects::TRACER_DOT_CUTOFF as i32),
                        ],
                        tracer_lod_scale,
                        object_view_plane_scale,
                        object_range_scale,
                    ) else {
                        continue;
                    };
                    let tracer_lod = match visibility.slot {
                        0 => cg_render::effects::TracerLod::Model,
                        1 => cg_render::effects::TracerLod::NearDot,
                        _ => cg_render::effects::TracerLod::FarDot,
                    };
                    if tracer_lod == cg_render::effects::TracerLod::Model {
                        if let Some(model) = self.ordnance_assets.bullet.as_ref() {
                            let instance = cg_render::poly::Instance {
                                model: model.as_ref(),
                                x,
                                y,
                                z,
                                yaw: obj_yaw,
                            };
                            cg_render::poly::render_instance_pose(
                                &mut self.frame,
                                &instance,
                                &poly_camera,
                                cg_render::voxel_sin,
                                cg_render::voxel_cos,
                                &zero_regs,
                                obj_pitch,
                                obj_roll,
                            );
                        }
                    } else if let Some((screen_x, screen_y, depth_z)) =
                        ordnance_camera.project(x, y, z)
                    {
                        cg_render::effects::draw_tracer_dot_oracle(
                            &mut self.frame,
                            screen_x,
                            screen_y,
                            tracer_lod,
                            ordnance_colors.tracer,
                            Some(ordnance_camera.depth_key(depth_z)),
                        );
                    }
                }
                cg_core::object::Behavior::Debris => {
                    // CHUNK uses the non-camera-facing 1PR2 polygon plot.
                    // Damage bit 0 selects the authored fragment variant;
                    // higher bits carry cg-core's packed constructor scale.
                    let model = if obj_damage & 1 == 0 {
                        self.ordnance_assets
                            .deb01
                            .as_ref()
                            .or(self.ordnance_assets.emb01.as_ref())
                    } else {
                        self.ordnance_assets
                            .emb01
                            .as_ref()
                            .or(self.ordnance_assets.deb01.as_ref())
                    };
                    if let Some(model) = model {
                        let packed_scale = (obj_damage >> 1).max(0);
                        let debris_scale = if packed_scale == 0 {
                            cg_mission::fixed_math::POSITION_UNITS_PER_FOOT
                        } else {
                            packed_scale
                        };
                        let instance = cg_render::poly::Instance {
                            model: model.as_ref(),
                            x,
                            y,
                            z,
                            yaw: obj_yaw,
                        };
                        cg_render::poly::render_instance_attitude_fogged_scaled(
                            &mut self.frame,
                            &instance,
                            &poly_camera,
                            cg_render::voxel_sin,
                            cg_render::voxel_cos,
                            &zero_regs,
                            &[cg_render::poly::AttitudeEntry {
                                pitch: obj_pitch,
                                roll: obj_roll,
                                yaw: obj_yaw,
                            }],
                            None,
                            debris_scale,
                        );
                    }
                }
                cg_core::object::Behavior::Effect => {
                    if effect_role == cg_core::sim::EFFECT_ROLE_FIRE {
                        if let Some(model) = self.ordnance_assets.flames.as_ref() {
                            cg_render::effects::draw_flipbook_effect_scaled(
                                &mut self.frame,
                                &ordnance_camera,
                                model,
                                x,
                                y,
                                z,
                                i64::from(effect_frame),
                                obj_blast_radius,
                            );
                        }
                        continue;
                    }
                    if effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_EMITTER {
                        continue;
                    }
                    if effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_CHILD {
                        if let Some(model) = self.ordnance_assets.smoke.as_ref() {
                            cg_render::effects::draw_flipbook_effect_scaled(
                                &mut self.frame,
                                &ordnance_camera,
                                model,
                                x,
                                y,
                                z,
                                i64::from(effect_frame),
                                obj_blast_radius,
                            );
                        }
                        continue;
                    }
                    let Some(kind) = cg_core::weapons::EffectKind::from_object_flags(flags) else {
                        continue;
                    };
                    let frame_index = kind.frame_at(age);
                    match kind {
                        cg_core::weapons::EffectKind::SmokeTrail => {
                            // GLUE velocity-stretched ribbon: head at the
                            // object position, tail at position − stored
                            // velocity, STRAIL flipbook textures (spec §4.1).
                            if let Some(model) = self.ordnance_assets.trail.as_ref() {
                                cg_render::effects::draw_glue_trail(
                                    &mut self.frame,
                                    &ordnance_camera,
                                    model,
                                    x,
                                    y,
                                    z,
                                    vx,
                                    vy,
                                    vz,
                                    frame_index,
                                );
                            }
                        }
                        cg_core::weapons::EffectKind::Smoke => {
                            // Post-impact smoke plume: smoke.3do FACE
                            // cylindrical billboard, X000001–032 frames.
                            if let Some(model) = self.ordnance_assets.smoke.as_ref() {
                                cg_render::effects::draw_flipbook_effect(
                                    &mut self.frame,
                                    &ordnance_camera,
                                    model,
                                    x,
                                    y,
                                    z,
                                    frame_index,
                                );
                            }
                        }
                        cg_core::weapons::EffectKind::DirtBoom
                        | cg_core::weapons::EffectKind::DustBoom
                        | cg_core::weapons::EffectKind::AirBoom
                        | cg_core::weapons::EffectKind::WetBoom
                        | cg_core::weapons::EffectKind::NukeBoom
                        | cg_core::weapons::EffectKind::DirtHit => {
                            // Explosion flipbooks: one camera-facing quad
                            // whose consecutive face records are the real
                            // texture frames (spec §3) - no procedural art.
                            let model = match kind {
                                cg_core::weapons::EffectKind::DirtBoom => {
                                    self.ordnance_assets.dirtboom.as_ref()
                                }
                                cg_core::weapons::EffectKind::DustBoom => self
                                    .ordnance_assets
                                    .dust
                                    .as_ref()
                                    .or(self.ordnance_assets.dirtboom.as_ref()),
                                cg_core::weapons::EffectKind::AirBoom => {
                                    self.ordnance_assets.airboom.as_ref()
                                }
                                cg_core::weapons::EffectKind::WetBoom => {
                                    self.ordnance_assets.wetu.as_ref()
                                }
                                cg_core::weapons::EffectKind::NukeBoom => {
                                    self.ordnance_assets.nuke2.as_ref()
                                }
                                cg_core::weapons::EffectKind::DirtHit => {
                                    self.ordnance_assets.sparks.as_ref()
                                }
                                _ => None,
                            };
                            if let Some(model) = model {
                                cg_render::effects::draw_flipbook_effect(
                                    &mut self.frame,
                                    &ordnance_camera,
                                    model,
                                    x,
                                    y,
                                    z,
                                    frame_index,
                                );
                            }
                        }
                    }
                }
                _ => continue,
            }
        }
        // Oracle compositor order: precipitation is the final world-space
        // pass (`00457e08` -> `00457895`), after terrain/object/cloud and
        // ordnance imagery but before the sun-flare/whiteout screen effects.
        // In CPU Enhanced these passes render into the unrolled source frame
        // using the same unrolled projection and depth ordering as the world
        // beneath them; the compositor then rotates precipitation and ghosts
        // coherently with that world. CPU Original uses the direct output
        // frame, so `render_world_viewport` is then the ordinary aperture.
        self.weather
            .advance_visibility(&poly_camera, &mut self.weather_visual_rng);
        if render_cpu_world {
            self.weather.paint(
                &mut self.frame,
                &poly_camera,
                cg_render::WeatherViewport {
                    x: render_world_viewport.x,
                    y: render_world_viewport.y,
                    width: render_world_viewport.w,
                    height: render_world_viewport.h,
                },
            );
        }
        // Oracle scene_render_effects order is byte-explicit at 00457e2c:
        // call the projectile/particle effects routine first, then call
        // sun_flare_render, then composite cloud+sun whiteout. Placing the
        // flare here also means its hi-color filter affects ordnance pixels
        // already present underneath the ghost cards.
        let flare_camera_gate = camera::MODE_TABLE[self.camera_system.mode() as usize].aux4 != 0;
        let sun_glare_level = if render_cpu_world {
            self.ordnance_assets
                .flare
                .as_ref()
                .and_then(|flare| {
                    render_sun_lens_flare(
                        &mut self.frame,
                        flare,
                        &poly_camera,
                        world_render_roll,
                        self.sun_bearing,
                        self.sun_pitch_angle,
                        render_world_viewport.x as i64,
                        render_world_viewport.y as i64,
                        render_world_viewport.w as i64,
                        render_world_viewport.h as i64,
                        self.celestial_is_sun && flare_camera_gate,
                    )
                })
                .map(|flare| flare.glare_level)
                .unwrap_or(0)
        } else {
            0
        };
        let ordnance_elapsed = ordnance_start.elapsed();
        let rotate_start = std::time::Instant::now();
        // CPU Enhanced renders terrain, objects, clouds, celestial imagery,
        // ordnance, precipitation, and flare imagery into an unrolled
        // overscan frame, then applies the continuous oracle shear-composite
        // once to the completed indexed world. That keeps the oracle's
        // screen-space compositor while removing roll quantization from the
        // terrain/object ray-seed chains. CPU Original keeps the direct
        // rolled seeds and skips this pass entirely.
        if cpu_roll_frame_active {
            std::mem::swap(&mut self.frame, &mut self.enhanced_roll_frame);
            // The output frame was not cleared while ownership was swapped
            // into the overscan renderer. Regions outside the clipped world
            // aperture must not retain last frame's pixels/depth.
            self.frame.pixels.fill(0);
            self.frame.depth.fill(u32::MAX);
            cg_render::shear_roll_viewport_into(
                &self.enhanced_roll_frame,
                &mut self.frame,
                &roll_composite,
                world_viewport.x as i64,
                world_viewport.y as i64,
                world_viewport.w as i64,
                world_viewport.h as i64,
                source_origin_x,
                source_origin_y,
                projection_pivot_x,
                projection_pivot_y,
            );
        }
        let rotate_elapsed = rotate_start.elapsed();
        let whiteout_start = std::time::Instant::now();
        // In-cloud whiteout is a whole-scene framebuffer remap in the oracle:
        // after world/object composition but before cockpit art and HUD.
        if render_cpu_world {
            if let Some(clouds) = self.clouds.as_ref() {
                clouds.apply_whiteout_with_glare_viewport(
                    &mut self.frame.pixels,
                    self.frame.width,
                    self.player_world.1,
                    false,
                    sun_glare_level,
                    world_viewport.x as i64,
                    world_viewport.y as i64,
                    world_viewport.w as i64,
                    world_viewport.h as i64,
                );
            }
        }
        let whiteout_elapsed = whiteout_start.elapsed();
        if self.renderer_mode == RendererMode::Gpu && !self.gpu_fallback_reported {
            self.gpu_overlay_viewport = (
                world_viewport.x,
                world_viewport.y,
                world_viewport.w,
                world_viewport.h,
            );
        }
        let cockpit_hud_start = std::time::Instant::now();
        let closeup_view = matches!(
            view.viewport,
            camera::ViewportShape::LeftMfdCloseup | camera::ViewportShape::RightMfdCloseup
        );
        let player_for_mfd = mission_view
            .player_object()
            .map(|entry| entry.object.clone());
        let target_lock = mission_view
            .current_target
            .and_then(|id| mission_view.object_by_generation(id).map(|entry| (id, entry.object.clone())));
        let sensor_page_visible = player_for_mfd.is_some()
            && ((view.panel_displays
                && (self.mfd_pages.left == mfd::Page::SensorTads
                    || self.mfd_pages.right == mfd::Page::SensorTads))
                || (closeup_view
                    && (if view.viewport == camera::ViewportShape::LeftMfdCloseup {
                        self.mfd_pages.closeup_left()
                    } else {
                        self.mfd_pages.closeup_right()
                    }) == mfd::Page::SensorTads));
        let sensor_selection = if sensor_page_visible {
            player_for_mfd
                .as_ref()
                .map(|player| self.sensor_tads_selection(player, target_lock.as_ref()))
                .unwrap_or(mfd::SensorTadsSelection::Sensor)
        } else {
            mfd::SensorTadsSelection::Sensor
        };
        let pre_panel_required =
            sensor_page_visible && sensor_selection == mfd::SensorTadsSelection::Sensor;
        let object_binding_lookup = first_object_binding_indices_by_slot(&self.object_models);
        let presentation_frame_state = PresentationFrameState {
            object_binding_lookup: &object_binding_lookup,
            sensor_selection,
        };
        // Page-1 sensor feed 004b6e5f copies the already-rendered pilot
        // framebuffer. Capture it before cockpit-panel compositing so the
        // copy contains world imagery rather than panel artwork. The copy is
        // needed only when a visible page-1 variant actually selects the
        // sensor feed; TADS, rotor-instrument, damage, moving-map-only, and
        // panel-hidden presentations leave the scratch empty.
        // Chin-window coverage: the world passes are complete here, so any
        // zero bytes left inside the extension rows are fan holes. Fill them
        // before the sensor-feed copy and panel compositing so transparent
        // lower-panel openings never show raw void.
        self.fill_aperture_extension_holes();
        let sensor_copy_start = std::time::Instant::now();
        let mut pre_panel_pixels = std::mem::take(&mut self.pre_panel_scratch);
        pre_panel_pixels.clear();
        if pre_panel_required {
            pre_panel_pixels.extend_from_slice(&self.frame.pixels);
        }
        let sensor_copy_elapsed = sensor_copy_start.elapsed();
        // Oracle order: after the direct camera and scene/effects passes,
        // refresh the lighting rows in the view-specific cockpit frame before
        // drawing live MFD pages and compositing the lit surround.
        let cockpit_lighting =
            cockpit_light::refresh_cockpit_lighting(cockpit_light::CockpitLightingInput {
                sun_pitch_angle: self.sun_pitch_angle,
                sun_bearing: self.sun_bearing,
                camera_yaw: view.yaw,
                camera_pitch: view.pitch,
                camera_roll: view.roll,
                camera_x: view.x,
                camera_y: view.alt,
                camera_z: view.z,
                terrain_scale_bits: self.terrain.scale_bits() as i32,
                occlusion_grid: Some(self.terrain_occlusion.as_ref()),
                use_mmx: true,
            });
        let mfd_pages_start = std::time::Instant::now();
        let hud_scale = (self.frame.width / 320).max(1) as i32;
        let frame_width = self.frame.width as i32;
        let frame_height = self.frame.height as i32;
        // The cockpit art's display openings are palette-placeholder colors;
        // the live displays are composited over them. Geometry comes from the
        // oracle cockpit-art marker scan and resolution scaler, not from a
        // uniform 320×200 proportional coordinate system. In the forward
        // cockpit both the panel art and live aperture y origins receive the
        // pitch-smoothed panel-slide offset.
        let viewport_rects = crate::cockpit_custom::viewport_rects_for_style(
            self.cockpit_style,
            frame_width,
            frame_height,
            self.seat_lateral_offset,
        );
        let mut left_rect = viewport_rects.left_panel;
        let mut right_rect = viewport_rects.right_panel;
        left_rect.y += panel_slide;
        right_rect.y += panel_slide;
        let target_info = target_lock.as_ref().map(|(target_id, target)| {
            let name = self
                .object_models
                .iter()
                .find(|binding| binding.id == *target_id)
                .map(|binding| binding.display_name.clone())
                .unwrap_or_else(|| format!("{:?}", target.behavior).to_uppercase());
            let cached = mission_view
                .target_tracking_position()
                .unwrap_or((target.x, target.alt, target.z));
            let (x, alt, z) = hud_target_position_for_renderer(
                self.renderer_mode,
                mission_view.tm_memory_mode,
                cached,
                (target.x, target.alt, target.z),
            );
            // TD-box projection adds live type-record +0x94 to the selected
            // tracking triple's vertical component. The memory-mode base
            // position remains intentionally stale; only this type-center
            // offset is read from the current object type at projection time.
            (x, z, alt + self.target_vertical_center(*target_id), name)
        });
        if view.panel_displays {
            if let Some(player) = player_for_mfd.as_ref() {
                self.draw_mfd_page(
                    self.mfd_pages.left,
                    left_rect,
                    &pre_panel_pixels,
                    self.frame.width,
                    self.frame.height,
                    player,
                    target_lock.clone(),
                    hud_scale,
                    &presentation_frame_state,
                    mission_view,
                );
                self.draw_mfd_page(
                    self.mfd_pages.right,
                    right_rect,
                    &pre_panel_pixels,
                    self.frame.width,
                    self.frame.height,
                    player,
                    target_lock.clone(),
                    hud_scale,
                    &presentation_frame_state,
                    mission_view,
                );
            }
            // The byte-decoded MFD pages contain no local NAV/TGT chrome.
            // The left display is the sensor/TADS/damage selector and the
            // right display is the moving map. Weapon-in-priority ammunition
            // text is lower-left HMD symbology and is not composited into
            // either display; adding those captions invented oracle-absent
            // pixels and mislabeled the fixed pages.
        }
        // Close-up modes draw their single live MFD page before the lit
        // CC_WIN surround. Transparent token holes preserve that live page;
        // opaque surround pixels are the only ones replaced by panel art.
        if closeup_view {
            let closeup_rect = viewport_rects.closeup;
            if let Some(player) = player_for_mfd.as_ref() {
                let page = if view.viewport == camera::ViewportShape::LeftMfdCloseup {
                    self.mfd_pages.closeup_left()
                } else {
                    self.mfd_pages.closeup_right()
                };
                self.draw_mfd_page(
                    page,
                    closeup_rect,
                    &pre_panel_pixels,
                    self.frame.width,
                    self.frame.height,
                    player,
                    target_lock.clone(),
                    hud_scale,
                    &presentation_frame_state,
                    mission_view,
                );
            } else {
                fill_rect(
                    &mut self.frame.pixels,
                    frame_width,
                    frame_height,
                    closeup_rect.x,
                    closeup_rect.y,
                    closeup_rect.w,
                    closeup_rect.h,
                    self.mfd_color,
                );
            }
        }
        let mfd_pages_elapsed = mfd_pages_start.elapsed();
        self.pre_panel_scratch = pre_panel_pixels;

        let cockpit_art_start = std::time::Instant::now();
        if view.cockpit_panel || closeup_view {
            let cockpit_art = if closeup_view {
                self.cockpit_close.as_ref()
            } else {
                match self.camera_system.mode() {
                    camera::MODE_LEFT_COCKPIT => {
                        self.cockpit_left.as_ref().or(self.cockpit.as_ref())
                    }
                    camera::MODE_RIGHT_COCKPIT => {
                        self.cockpit_right.as_ref().or(self.cockpit.as_ref())
                    }
                    _ => self.cockpit.as_ref(),
                }
            };
            if let Some(cockpit) = cockpit_art {
                let coverage = if gpu_fast_world {
                    Some(self.gpu_overlay_coverage.as_mut_slice())
                } else {
                    None
                };
                let mut lighting_rows = cockpit_lighting.rows;
                if view.panel_displays
                    && self.cockpit_style != crate::cli_config::CockpitStyle::Comanche
                {
                    // Procedural paints are flat fills, so a full oracle
                    // shade swing reads as a color jump on the larger faces.
                    for row in &mut lighting_rows[1..] {
                        *row = (49 + *row) / 3;
                    }
                }
                composite_cockpit(
                    &mut self.frame,
                    cockpit,
                    &lighting_rows,
                    panel_slide,
                    coverage,
                );
            }
        }
        let cockpit_art_elapsed = cockpit_art_start.elapsed();

        // Oracle HUD subject selector `DAT_004a7d8c`: every HUD primitive
        // indexes the per-object lane tables through this slot rather than
        // a hardcoded player index. The team-mate mode-entry bodies
        // (004b6c81..004b6c99 / 004b6cc9..004b6cd7) copy the tracked-object
        // slot `DAT_0042e1cc` into it, so in F11/F12 the cannon reticle
        // reads the wingman's gun-servo lanes, the weapon byte
        // `[edi*8+0x46ed87]` is the wingman's own fire-control mode, and
        // the radar scope centers on the tracked airframe. In cockpit modes
        // the tracked slot is the player itself, so the selector collapses
        // to the player lane.
        let hud_subject_id =
            if matches!(
                self.camera_system.mode(),
                camera::MODE_TEAM_MATE | camera::MODE_EXTERNAL_TEAM_MATE
            ) {
                self.selected_teammate_id().or(mission_view.player)
            } else {
                mission_view.player
            };
        let hud_subject_id = hud_subject_id.filter(|id| {
            mission_view
                .object_by_generation(*id)
                .map(|entry| entry.object.alive)
                .unwrap_or(false)
        });
        let hud_player_lane = hud_subject_id
            .and_then(|subject_id| mission_view.player_slot_for_object(subject_id));
        // Network player aircraft carry a small reconstructed AircraftAiState
        // for stores-rail articulation. That presentation shim must not make a
        // remote pilot look like an NPC fire-control lane: whenever a player
        // lane owns the subject, its replicated selection/targeting state wins.
        let hud_subject_ai = hud_subject_id
            .filter(|id| Some(*id) != mission_view.player)
            .filter(|_| hud_player_lane.is_none())
            .and_then(|id| mission_view.aircraft_ai(id));
        // Weapon byte `[edi*8+0x46ed87] & 7`: for the player lane the host
        // selection state; for an AI airframe the fire-control mode byte
        // (modes 0..=3 map cannon/rockets/Stingers/Hellfires in the same
        // order as the weapon slots, ai-aircraft-spec §7). A remote player
        // lane carries its authoritative selection in the replicated lane
        // entry, so team-mate/spectator HUDs follow what that pilot actually
        // has selected instead of falling back to cannon.
        let hud_weapon = if let Some(ai) = hud_subject_ai {
            cg_core::WeaponSlot::from_index(ai.controls.weapon_class())
                .unwrap_or(cg_core::WeaponSlot::Cannon)
        } else if hud_subject_id.is_some() && hud_subject_id != mission_view.player {
            hud_player_lane
                .map(|lane| lane.selected_weapon)
                .unwrap_or(cg_core::WeaponSlot::Cannon)
        } else if self.mp_mission_view.is_some() {
            // Multiplayer: the authoritative lane projection lags a
            // local selection keypress by a network round trip plus the 10 Hz
            // world cadence. The last packed choice is the player's own
            // initiated selection - present it immediately while the server
            // remains authority for stores and actual firing; the lane
            // converges onto the same slot as the acknowledgement arrives.
            self.mp_weapon_slot.unwrap_or(mission_view.selected_weapon)
        } else {
            mission_view.selected_weapon
        };
        if let Some(player) = hud_subject_id.and_then(|id| mission_view.object_by_generation(id).map(|entry| &entry.object)) {
            // Target name/range text is owned by the byte-decoded TADS page
            // itself. The sensor-copy and damage variants do not draw a
            // separate target text block in the oracle.
            // Oracle HUD routine 004b1205 uses the active route cursor
            // verbatim. That cursor starts on ordinal zero (A1) and is
            // advanced by the waypoint proximity scan; it is not derived by
            // adding one to the highest sticky waypoint latch.
            let next_waypoint = mission_view.active_waypoint;
            let mut waypoint_symbol = None;
            let mut next_next_waypoint_symbol = None;
            if next_waypoint < mission_view.player_waypoints.len() {
                let (wx, wz) = mission_view.player_waypoints[next_waypoint];
                waypoint_symbol = Some(hud::WaypointSymbol {
                    index: next_waypoint,
                    x: wx,
                    z: wz,
                    alt: self.terrain.direct_height_world(wx as i32, wz as i32) as i64,
                });
                // Oracle waypoint symbology also shows the following waypoint,
                // wrapping its ordinal at the end of the route.
                if mission_view.player_waypoints.len() > 1 {
                    let following = (next_waypoint + 1) % mission_view.player_waypoints.len();
                    let (fx, fz) = mission_view.player_waypoints[following];
                    next_next_waypoint_symbol = Some(hud::WaypointSymbol {
                        index: following,
                        x: fx,
                        z: fz,
                        alt: self.terrain.direct_height_world(fx as i32, fz as i32) as i64,
                    });
                }
            }

            // World-anchored HUD symbols use the byte-decoded HUD projection
            // (`0042ca84` + `00425aa0`): exact object KX/KY in 8.8, additive
            // DAT_00429936 pitch displacement, and the ordered roll shear
            // pair. Reusing the ordnance integer-pixel pinhole helper drops
            // the pitch term and visibly floats the TD box above its target.
            let hud_projection = hud::OracleHudProjection {
                camera_x: poly_camera.x,
                camera_y: poly_camera.y,
                camera_z: poly_camera.z,
                yaw: self.cam.angle,
                frame_width: self.frame.width as i32,
                level_center_y8: world_viewport
                    .y
                    .wrapping_mul(256)
                    .wrapping_add(projection_center_h.wrapping_mul(128)),
                kx: projection_kx,
                ky: projection_ky,
                pitch_displacement8: object_pitch8,
                roll_shear_a,
                roll_shear_b,
            };
            let composite_hud_point = |(screen_x, screen_y): (i32, i32)| {
                if cpu_roll_frame_active {
                    cg_render::shear_roll_forward_point(
                        screen_x as i64,
                        screen_y as i64,
                        projection_pivot_x,
                        projection_pivot_y,
                        projection_pivot_x,
                        projection_pivot_y,
                        &roll_composite,
                    )
                } else {
                    (screen_x, screen_y)
                }
            };
            let project_hud = |world_x: i64, world_y: i64, world_z: i64| {
                hud_projection
                    .project(world_x, world_y, world_z)
                    .map(|(screen_x, screen_y, _)| composite_hud_point((screen_x, screen_y)))
            };
            // `00425aa0` rotated-record form for the pitch ladder
            // (`004afb10`), which sweeps a lateral parameter at fixed depth
            // rather than projecting world points.
            let project_hud_rotated = |lateral: i32, depth: i32, vertical: i32| {
                hud_projection
                    .project_rotated(lateral, depth, vertical)
                    .map(composite_hud_point)
            };
            // GPU object rendering rotates points with the full floating-point
            // camera basis and lets the hardware viewport/output scaler place
            // them. Target symbology is indexed-overlay vector art drawn before
            // that scaler, so project it into the same source-space aperture;
            // the shell's shared aspect-fit scale then keeps it registered with
            // the GPU model. Other world-anchored HUD primitives intentionally
            // keep the byte-decoded software projection above.
            let gpu_target_projection = gpu_fast_world.then(|| {
                crate::mission_gpu::projection::GpuObjectProjection {
                    camera_x: view.x,
                    camera_z: view.z,
                    camera_alt: view.alt,
                    yaw: view.yaw,
                    pitch: view.pitch as u32,
                    roll: view.roll as u32,
                    zoom_focal_scale: self.camera_system.zoom_focal_scale_q16() as f32 / 65536.0,
                    viewport_x: world_viewport.x,
                    viewport_y: world_viewport.y,
                    viewport_width: world_viewport.w,
                    viewport_height: world_viewport.h,
                    optical_viewport_height: projection_center_h,
                }
            });
            let project_gpu_target = |world_x: i64, world_y: i64, world_z: i64| {
                gpu_target_projection.and_then(|projection| projection.project(world_x, world_y, world_z))
            };
            let hover_hold_active = mission_view.hover_hold_assist;

            // Hellfire range-to-go bar, oracle 004b0b13..004b0c4a: use the
            // launcher-owned missile back-link rather than scanning for the
            // youngest missile. The numerator is the guidance-maintained
            // octagonal slant range minus one; the denominator is twice the
            // half initial launch solution, intentionally discarding the low
            // bit exactly like the oracle. The live object and active-instance
            // bit gates mirror the oracle object-table tests.
            let hellfire_range_bar = hud_subject_id
                .and_then(|subject_id| mission_view.launcher_linked_missile(subject_id.index))
                .and_then(|(missile_index, missile_state)| {
                    let missile = &mission_view.object(missile_index)?.object;
                    let subject_has_target = if let Some(ai) = hud_subject_ai {
                        ai.target.is_some()
                    } else if let Some(lane) = hud_player_lane {
                        lane.current_target.is_some()
                    } else {
                        mission_view.current_target.is_some()
                    };
                    if subject_has_target
                        && missile.alive
                        && missile.flags & 1 != 0
                        && missile.behavior == cg_core::object::Behavior::Hellfire
                        && !missile_state.beam_rider
                    {
                        Some((
                            missile_state.guidance_range.wrapping_sub(1),
                            missile_state.half_range.wrapping_mul(2),
                        ))
                    } else {
                        None
                    }
                });

            // Memory markers are emitted only in target-memory mode. Oracle
            // color selection between fresh and stale memories remains open;
            // positions are the slots' memorized triples and the active target
            // is excluded from the small-marker pass.
            let mut memory_targets: [Option<hud::MemoryTargetSymbol<'_>>; 6] = [None; 6];
            let subject_target_memory = hud_player_lane
                .map(|lane| &lane.target_memory)
                .unwrap_or(&mission_view.target_memory);
            let subject_tm_memory_mode = hud_player_lane
                .map(|lane| lane.tm_memory_mode)
                .unwrap_or(mission_view.tm_memory_mode);
            let subject_current_target = hud_player_lane
                .map(|lane| lane.current_target)
                .unwrap_or(mission_view.current_target);
            if subject_tm_memory_mode {
                for (slot_index, (out, slot)) in memory_targets
                    .iter_mut()
                    .zip(subject_target_memory.slots.iter())
                    .enumerate()
                {
                    if slot.id.is_some() && slot.id != subject_current_target {
                        let label = slot.id.and_then(|id| {
                            self.object_models
                                .iter()
                                .find(|binding| binding.id == id)
                                .map(|binding| binding.display_name.as_str())
                        });
                        *out = Some(hud::MemoryTargetSymbol {
                            symbol: hud::TargetSymbol {
                                x: slot.position.0,
                                z: slot.position.2,
                                alt: slot.position.1,
                            },
                            revealed: subject_target_memory.presentation_countdown
                                < slot_index as i32 + 1,
                            label,
                        });
                    }
                }
            }
            let target_visible = hud_player_lane
                .map(|lane| lane.owner_target_tracking.valid != 0)
                .unwrap_or(mission_view.owner_target_tracking.valid != 0);
            let dynamics = &player.dynamics;
            let target_in_envelope = match hud_weapon {
                cg_core::WeaponSlot::Cannon => {
                    let use_secondary = self.mission_config.vehicle.cannon_battery_mode
                        == cg_core::vehicle::CannonBatteryMode::SideExclusive
                        && dynamics.active_cannon_mount == 1;
                    let servos = dynamics.cannon_servos(usize::from(use_secondary));
                    hud::cannon_in_envelope(
                        servos.desired_elevation,
                        servos.desired_azimuth,
                        servos.elevation,
                        servos.azimuth,
                    )
                }
                cg_core::WeaponSlot::Rockets => {
                    // Stock rockets have no horizontal fire-control lane, so
                    // the oracle envelope borrows the cannon azimuth solution.
                    // Enhanced rockets do have one; evaluate the envelope
                    // against the same launch direction the I-beam projects.
                    let horizontal_solution = if self.mission_config.enhanced_rockets {
                        dynamics.desired_rocket_yaw_offset
                    } else {
                        dynamics.desired_gun_azimuth
                    };
                    hud::rockets_in_envelope(
                        i32::from(self.hud_colors.primary),
                        dynamics.rocket_pitch_offset,
                        dynamics.desired_rocket_pitch_offset,
                        horizontal_solution,
                    )
                }
                cg_core::WeaponSlot::Stingers => hud::stingers_in_envelope(
                    dynamics.desired_gun_elevation,
                    dynamics.desired_gun_azimuth,
                ),
                cg_core::WeaponSlot::Hellfires => {
                    if dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_CAPABLE != 0 {
                        dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_SNAP != 0
                    } else {
                        hud::hellfires_in_envelope(
                            dynamics.desired_gun_elevation,
                            dynamics.desired_gun_azimuth,
                        )
                    }
                }
                _ => false,
            };
            // Oracle 004b16cc §4.3/§4.4 emphasis gates key on the HUD
            // subject's locked target: the player lane's circular-scan lock
            // or the AI subject's owner-target lane.
            let subject_target_id = if hud_subject_ai.is_some() {
                hud_subject_ai.and_then(|ai| ai.target)
            } else if let Some(lane) = hud_player_lane {
                lane.current_target
            } else {
                mission_view.current_target
            };
            let subject_target = subject_target_id
                .and_then(|id| mission_view.object_by_generation(id))
                .map(|entry| &entry.object);
            let target_high_priority_enemy = subject_target
                .map(|object| {
                    object.flags & cg_core::object_flags::GOOD_TEAM_BAD_TARGET != 0
                        && object.flags & cg_core::object_flags::BAD_TEAM_GOOD_TARGET == 0
                        && object.is_high_priority_target()
                })
                .unwrap_or(false);
            let target_mission_tracked = subject_target
                .and_then(|object| object.unit)
                .is_some_and(|unit| mission_view.objective_lane(unit) != 0);

            // The owner-target link lane test keys on the true player slot
            // (`sim.current_target` is player-interface state); the radar
            // observer/center/paint lanes key on the HUD subject slot, which
            // the oracle sources through `DAT_004a7d8c` - in team-mate views
            // the scope centers on the wingman and the threat-warning
            // ellipse reflects missiles painting the wingman.
            let player_index = mission_view.player.map(|id| id.index);
            let subject_index = hud_subject_id.map(|id| id.index);
            // DAT_0043621e is the mission header's Line-Of-Sight byte,
            // loaded into the session at spawn. The exact cg-core LOS helper
            // is used per object so the radar probe also has the oracle
            // paint-timer side effect.
            let radar_terrain_mask = self.radar_terrain_mask;
            // The LOS probe is a radar-plot side effect, not a scan-invariant
            // object property. Reproduce the oracle's eligibility → coarse
            // cull → projection/clip ordering here so the probe (and its paint
            // timer write) runs only for objects that reach the terrain test.
            let radar_transform =
                hud::radar_transform(self.frame.width, self.frame.height, self.cam.angle);
            let player_x32 = player.x as i32;
            let player_z32 = player.z as i32;
            let wingman_slot = self
                .object_models
                .iter()
                .filter(|binding| binding.move_verb.eq_ignore_ascii_case("WING"))
                .map(|binding| binding.id.index)
                .last();
            let observer_endpoint = if self.mp_mission_view.is_some() {
                subject_index.and_then(|observer| {
                    mission_view.object(observer).map(|entry| {
                        (
                            entry.object.x,
                            entry.object.alt + entry.collision.upper_extent,
                            entry.object.z,
                        )
                    })
                })
            } else {
                None
            };
            let radar_objects: Vec<hud::RadarObject> = mission_view
                .objects
                .iter()
                .map(|entry| {
                    let index = entry.index;
                    let object = &entry.object;
                    let binding = first_object_binding_for_slot(
                        &self.object_models,
                        presentation_frame_state.object_binding_lookup,
                        index,
                    );
                    let target_link = if player_index == Some(index) {
                        mission_view
                            .current_target
                            .map(|id| id.index as i32)
                            .unwrap_or(-1)
                    } else {
                        // Oracle DAT_0048ad80 owner-target links cover the
                        // player, ground-AI, and helicopter-AI lanes alike
                        // (cg-core `collect_owner_target_links`); the view's
                        // per-object channels are the snapshot equivalent.
                        // A slot keys into exactly one AI table, so the
                        // ground lookup misses cleanly for aircraft. The
                        // channels resolve against the occupying object's
                        // own generation - the same key the direct lookup
                        // built from `object.generation` used.
                        entry
                            .ground_ai
                            .and_then(|ai| ai.target)
                            .or_else(|| {
                                entry
                                    .aircraft_ai
                                    .and_then(|ai| ai.target)
                            })
                            .map(|target| target.index as i32)
                            .unwrap_or(-1)
                    };
                    let type_class = binding
                        .map(|binding| Some(binding.object_class.max(0) as u8))
                        .unwrap_or(Some(0));
                    let mission_remaining_count = object
                        .unit
                        .map(|unit| mission_view.objective_lane(unit))
                        .unwrap_or(0);
                    let reaches_terrain_test = radar_terrain_mask
                        && hud::radar_object_eligible(
                            object.flags,
                            type_class,
                            mission_remaining_count,
                        )
                        && radar_transform
                            .as_ref()
                            .map(|transform| {
                                let delta_x = (object.x as i32).wrapping_sub(player_x32);
                                let delta_z = (object.z as i32).wrapping_sub(player_z32);
                                hud::radar_coarse_in_range(delta_x, delta_z)
                                    && hud::radar_project_delta(transform, delta_x, delta_z)
                                        .is_some()
                            })
                            .unwrap_or(false);
                    let terrain_visible = reaches_terrain_test
                        && if self.mp_mission_view.is_some() {
                            // Thin-client mode must not probe through
                            // `terrain_object_line_of_sight_clear`: that helper
                            // reads object positions from the startup sim,
                            // which never ticks in thin-client mode, so every
                            // ray marched between stale spawn poses and the
                            // scope stayed empty no matter what the replica
                            // held. The terrain itself is static, so the same
                            // oracle ray march is correct when its endpoints
                            // come from the replicated view.
                            observer_endpoint
                                .map(|(ox, oy, oz)| {
                                    self.sim.line_of_sight_clear(
                                        ox,
                                        oy,
                                        oz,
                                        object.x,
                                        object.alt + entry.collision.upper_extent,
                                        object.z,
                                    )
                                })
                                .unwrap_or(false)
                        } else {
                            subject_index
                                .map(|observer| {
                                    self.sim.terrain_object_line_of_sight_clear(observer, index)
                                })
                                .unwrap_or(false)
                        };
                    hud::RadarObject {
                        slot: index as usize,
                        x: object.x as i32,
                        z: object.z as i32,
                        flags: object.flags,
                        type_class,
                        mission_remaining_count,
                        target_link,
                        terrain_visible,
                        is_wingman: Some(index) == wingman_slot,
                    }
                })
                .collect();
            // Oracle standard-table bytes are runtime indices produced by the
            // weighted halved-channel palette resolver 00417740. Plain
            // Euclidean RGB matching is a different tie/error metric and can
            // select the wrong hue in mission palettes.
            let radar_pen = |rgb: [u8; 3]| mfd::oracle_nearest_palette_index(rgb, &self.palette);
            let radar_pens = hud::RadarPens {
                white: radar_pen(crate::hud::STANDARD_COLOR_RGB[0]),
                salmon: radar_pen(crate::hud::STANDARD_COLOR_RGB[2]),
                green: radar_pen(crate::hud::STANDARD_COLOR_RGB[4]),
                cyan: radar_pen(crate::hud::STANDARD_COLOR_RGB[6]),
                yellow: radar_pen(crate::hud::STANDARD_COLOR_RGB[8]),
                orange: radar_pen(crate::hud::STANDARD_COLOR_RGB[10]),
                black: radar_pen(crate::hud::STANDARD_COLOR_RGB[17]),
            };
            let radar_input = subject_index.map(|slot| hud::RadarScopeInput {
                objects: &radar_objects,
                player_slot: slot as usize,
                player_x: player.x as i32,
                player_z: player.z as i32,
                camera_yaw: self.cam.angle,
                terrain_mask: radar_terrain_mask,
                // A destroyed airframe's wreck still collects paint bytes
                // (enemies keep their target link on it), but the painted
                // warning ellipse belongs to a live cockpit - same gate as
                // WARNLOCK.WAV.
                paint_timer: if player.hull > 0 {
                    mission_view.object(slot).map(|entry| entry.paint).unwrap_or(0)
                } else {
                    0
                },
                pens: radar_pens,
            });

            // TD-box target sourcing follows the HUD subject: the player
            // lane uses the circular-scan target lock with its memory-mode
            // persistence machinery (player-interface state with no NPC
            // analogue); an AI subject uses its DAT_0048ad80 owner-target
            // lane directly - the wingman's TD box tracks whatever the
            // wingman is engaging.
            let subject_target_info = if hud_subject_ai.is_some() {
                hud_subject_ai
                    .and_then(|ai| ai.target)
                    .and_then(|target_id| {
                        let object = &mission_view.object_by_generation(target_id)?.object;
                        let name = self
                            .object_models
                            .iter()
                            .find(|binding| binding.id == target_id)
                            .map(|binding| binding.display_name.clone())
                            .unwrap_or_else(|| format!("{:?}", object.behavior).to_uppercase());
                        Some((
                            object.x,
                            object.z,
                            object.alt + self.target_vertical_center(target_id),
                            name,
                        ))
                    })
            } else if let Some(lane) = hud_player_lane {
                lane.current_target.and_then(|target_id| {
                    let object = &mission_view.object_by_generation(target_id)?.object;
                    let name = self
                        .object_models
                        .iter()
                        .find(|binding| binding.id == target_id)
                        .map(|binding| binding.display_name.clone())
                        .unwrap_or_else(|| format!("{:?}", object.behavior).to_uppercase());
                    let tracking = lane.owner_target_tracking;
                    let (x, alt, z) = hud_target_position_for_renderer(
                        self.renderer_mode,
                        lane.tm_memory_mode,
                        (tracking.x, tracking.y, tracking.z),
                        (object.x, object.alt, object.z),
                    );
                    Some((x, z, alt + self.target_vertical_center(target_id), name))
                })
            } else {
                target_info.clone()
            };
            let subject_target_visible = if hud_subject_ai.is_some() {
                hud_subject_ai.and_then(|ai| ai.target).is_some()
            } else {
                target_visible
            };
            let subject_memory_targets = if hud_subject_ai.is_some() {
                // Target memory is player-interface state; the oracle NPC
                // lanes carry no memorized slots.
                [None, None, None, None, None, None]
            } else {
                memory_targets
            };
            let vehicle = self.mission_config.vehicle;
            let cannon_reticle_mounts = if vehicle.cannon_mount_count() == 1 {
                [true, false]
            } else if vehicle.cannon_battery_mode
                == cg_core::vehicle::CannonBatteryMode::SideExclusive
            {
                [
                    dynamics.active_cannon_mount == 0,
                    dynamics.active_cannon_mount == 1,
                ]
            } else if vehicle.secondary_cannon_mount.is_some_and(|mount| {
                mount.aim == cg_core::vehicle::CannonMountAim::SlaveToPrimary
            }) {
                [true, false]
            } else {
                [true, true]
            };
            let enhanced_rocket_solution_point = if hud_subject_id == mission_view.player {
                mission_view.enhanced_rocket_solution_point
            } else {
                None
            };
            let ground_gun_sight = match self.sim.player_platform {
                cg_core::vehicle::PlayerPlatform::Ground(profile) => profile
                    .weapons
                    .iter()
                    .find(|entry| entry.slot == hud_weapon)
                    .and_then(|entry| {
                        entry.gun_class.map(|class| hud::GroundGunSightInput {
                            class,
                            muzzle_velocity: entry.muzzle_velocity,
                        })
                    }),
                _ => None,
            };
            let hud_input = hud::HudInput {
                player,
                tick: mission_view.tick,
                enhanced_rocket_solution_point,
                // Name text for the active waypoint field, indexed by the
                // same mission waypoint order as `player_waypoints`.
                waypoint_name: self.waypoint_names.get(next_waypoint).map(String::as_str),
                next_waypoint: waypoint_symbol,
                next_next_waypoint: next_next_waypoint_symbol,
                target: subject_target_info
                    .as_ref()
                    .map(|(x, z, alt, _)| hud::TargetSymbol {
                        x: *x,
                        z: *z,
                        alt: *alt,
                    }),
                target_label: subject_target_info
                    .as_ref()
                    .map(|(_, _, _, name)| name.as_str()),
                memory_targets: subject_memory_targets,
                target_persistence_elapsed: self.target_persistence_timer == 0,
                target_visible: subject_target_visible,
                target_in_envelope,
                target_high_priority_enemy,
                target_mission_tracked,
                detail: self.hud_detail,
                hellfire_range_bar,
                hover_hold_active,
                landing_cue: mission_view.landing_cue,
                selected_weapon: hud_weapon,
                cannon_reticle_mounts,
                // Ground platforms aim the cannon with the turret servos;
                // the sight projector consumes those instead of the
                // helicopter gun-servo lane. The pitch lane is the physical
                // barrel angle - joint servo plus the mesh-authored rest
                // elevation - so the reticle sits where the bolts actually
                // fly, matching the fire direction exactly.
                ground_turret_servos: hud_subject_id
                    .and_then(|id| mission_view.ground_ai(id))
                    .map(|ground| {
                        let rest = match self.sim.player_platform {
                            cg_core::vehicle::PlayerPlatform::Ground(profile) => profile
                                .turret
                                .map(|turret| turret.gun_rest_elevation)
                                .unwrap_or(0),
                            _ => 0,
                        };
                        (
                            ground.actual_turret_yaw,
                            (ground.actual_turret_pitch).wrapping_add(rest) as u32,
                        )
                    }),
                ground_gun_sight,
                ground_platform: matches!(
                    self.sim.player_platform,
                    cg_core::vehicle::PlayerPlatform::Ground(_)
                ),
                optical_zoom_scalar: self.camera_system.zoom_scalar(),
                camera_position: (self.cam.x, self.cam.z, self.cam.alt),
                project_world: &project_hud,
                target_project_world: if gpu_fast_world {
                    Some(&project_gpu_target)
                } else {
                    None
                },
                project_rotated: Some(&project_hud_rotated),
                alt_rate_marker: self.hud_agl_marker,
                radar: radar_input,
                overspeed_threshold: self.mission_config.vehicle.overspeed_display_threshold(),
            };
            if view.hud && self.hud_detail != 0 && player.hull > 0 {
                hud::render_oracle_hud(
                    &mut self.frame,
                    &self.hud_fonts,
                    self.hud_colors,
                    &hud_input,
                );
                // Weapon-in-priority status block, hud-geometry-spec §5.
                // The control-state numbering matches the weapon slot index;
                // ammunition, rail, and target mode bits come from sim state.
                // The Hellfire no-dim byte does not yet have a cg-core
                // interface. Team-link state is the oracle three-way branch:
                // unavailable/down team mate is Not Responding; an active
                // mate with no armed handoff is Link Ready, and a nonnegative
                // DAT_004a7d80 handoff slot is Link Active.
                if let Some(font) = self.hud_fonts.for_width(self.frame.width) {
                    let link_state = team_link_state(
                        mission_view.wingman_team_state,
                        mission_view.wingman_handoff_target,
                    );
                    // Ammunition count: the player lane reads the loadout
                    // stores; an AI subject reads its positional ammunition
                    // lanes (modes 1/2/3). NPC cannon fire consumes no lane
                    // in the oracle scheme, so the mode-0 count is byte-open
                    // - the common object-init family value is shown as a
                    // stable placeholder.
                    let status_count = if let Some(ai) = hud_subject_ai {
                        match hud_weapon {
                            cg_core::WeaponSlot::Rockets => i64::from(ai.ammo[0]),
                            cg_core::WeaponSlot::Stingers => i64::from(ai.ammo[1]),
                            cg_core::WeaponSlot::Hellfires => i64::from(ai.ammo[2]),
                            _ => 500,
                        }
                    } else if let Some(lane) = hud_player_lane {
                        lane.weapons.ammunition(hud_weapon)
                    } else {
                        mission_view.weapons.ammunition(hud_weapon)
                    };
                    let status_input = hud::WeaponStatusInput {
                        state: hud_weapon.index() as u8,
                        count: status_count,
                        stores_rail: hud_player_lane
                            .map(|lane| lane.stores_rail)
                            .unwrap_or(mission_view.stores_rail),
                        // Bayless airframes carry stores externally - the
                        // count renders primary at any rail position. NPC
                        // subjects never have the Comanche's internal bay.
                        // Ground platforms have no bay at all: every weapon
                        // is externally mounted and in firing position.
                        internal_bay: hud_subject_ai.is_none()
                            && self.mission_config.platform.ground().is_none()
                            && self.mission_config.vehicle.internal_bay,
                        // Oracle `004af4ba`: the count stays in the primary
                        // pen when the EFAMS config byte `DAT_0043621f` is
                        // set - externally-mounted Hellfires fire regardless
                        // of the bay rail. The byte is global in the oracle,
                        // not per-subject.
                        hellfire_count_no_dim: hud_player_lane
                            .map(|lane| lane.efams)
                            .unwrap_or(mission_view.efams),
                        beam_riding_atgm: dynamics.beam_flags
                            & cg_core::helicopter_dynamics::BEAM_FLAG_CAPABLE
                            != 0,
                        target_priority: hud_player_lane
                            .map(|lane| lane.tm_priority_mode)
                            .unwrap_or(mission_view.tm_priority_mode),
                        target_hold: hud_player_lane
                            .map(|lane| lane.tm_memory_mode)
                            .unwrap_or(mission_view.tm_memory_mode),
                        target_hold_count: hud_player_lane
                            .map(|lane| lane.target_memory.valid_count)
                            .unwrap_or(mission_view.target_memory.valid_count),
                        link_state,
                    };
                    hud::draw_weapon_status_block(
                        &mut self.frame,
                        font,
                        self.hud_colors,
                        &status_input,
                    );
                    // Oracle `004af141` melee branch: the local player
                    // slot's kill/death counters replace the TARGETS line.
                    // Co-op multiplayer still shows TARGETS because the
                    // oracle tests the melee byte exactly.
                    let melee_score = if self.mission_type_byte == 1
                        && !mission_view.player_slots.is_empty()
                    {
                        mission_view.player.map(|id| {
                            let stats = mission_view.kill_stats(id.index);
                            (stats.player_kills, stats.deaths)
                        })
                    } else {
                        None
                    };
                    hud::draw_targets_remaining_status(
                        &mut self.frame,
                        font,
                        self.hud_colors,
                        mission_view.objectives_remaining,
                        hud::StatusLineInput {
                            bay_rail: mission_view.stores_rail,
                            gear_rail: player.dynamics.gear_channel as u32,
                            gear_damage: player.hull,
                            horizontal_speed: hud::octant_speed_magnitude(player.vx, player.vz),
                        },
                        melee_score,
                    );
                    // Non-oracle host overlay: the rocket burst input preset
                    // joins the status cluster whenever it diverges from the
                    // stock 1x passthrough. The mode is local input mapping,
                    // so the readout reflects this client's own preset in
                    // every session type, multiplayer included.
                    if self.rocket_burst_mode != crate::config_store::RocketBurstMode::Single {
                        hud::draw_rocket_burst_status(
                            &mut self.frame,
                            font,
                            self.hud_colors,
                            &format!("ROCKETS: {}", self.rocket_burst_mode.label()),
                        );
                    }
                }
            }
        }
        match view.viewport {
            camera::ViewportShape::Letterbox => {
                // Oracle bar coverage: y in [0,h/4+1) and [3h/4,h-1).
                fill_rect(&mut self.frame.pixels, frame_width, frame_height, 0, 0, frame_width, frame_height / 4 + 1, 0);
                fill_rect(
                    &mut self.frame.pixels,
                    frame_width,
                    frame_height,
                    0,
                    frame_height * 3 / 4,
                    frame_width,
                    frame_height - frame_height * 3 / 4 - 1,
                    0,
                );
            }
            camera::ViewportShape::LeftMfdCloseup | camera::ViewportShape::RightMfdCloseup => {
                // The close-up MFD page and CC_WIN surround were drawn before
                // the HUD, matching the oracle close-up composition order.
            }
            camera::ViewportShape::Full => {}
        }
        // The chat/cheat line is modal presentation state, not a timed trigger
        // message. It remains visible while open and takes the bottom oracle
        // text line; the accepted cheat's feedback string appears after Enter
        // closes the modal.
        // When the WC3.MNU debrief records and a resolution-tier HUD font are
        // present, the oracle boxed page is composited into the output copy
        // after the scene copy instead (see `draw_debrief_overlay`); the
        // legacy plain-text rendering below is the no-assets fallback.
        let oracle_debrief = self.debrief_pages.is_some()
            && self.hud_fonts.for_width(frame_width as usize).is_some();
        let cheat_line = self
            .cheat_entry
            .as_ref()
            .map(|buffer| format!("> {buffer}"));
        let bottom_text = cheat_line
            .as_deref()
            .or(self.message.as_ref().map(|(text, _)| text.as_str()));
        if let Some(text) = bottom_text {
            // The oracle debrief banner owns the bottom text row; concurrent
            // trigger/status messages stack one line above it exactly like
            // the shared pen state in the oracle render pass.
            let lines_up = if oracle_debrief
                && self.end_flow.banner_text(mission_view.tick).is_some()
            {
                1
            } else {
                0
            };
            if let Some(font) = self.hud_fonts.for_width(self.frame.width) {
                hud::draw_mission_message(&mut self.frame, font, text, self.hud_color, lines_up);
            } else {
                let frame_width = self.frame.width as i32;
                let frame_height = self.frame.height as i32;
                let width = text.chars().count() as i32 * 4 * hud_scale;
                draw_text(
                    &mut self.frame.pixels,
                    frame_width,
                    frame_height,
                    text,
                    (frame_width >> 1) - (width >> 1),
                    frame_height - 5 * hud_scale - 2 - lines_up * 8 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
            }
        }
        // In-flight team-mate orders (`>MATE`). This is a modal text record,
        // not a pause: the live world remains visible behind it. Rows exist
        // only while KA=2 (team mate active); unavailable/down states replace
        // the order list. The current K order is the green row.
        if self.wingman_orders_modal {
            let line_height = self
                .hud_fonts
                .for_width(self.frame.width)
                .map(|font| i32::from(font.cell_height) + 2)
                .unwrap_or(8 * hud_scale);
            let top = frame_height / 2 - 5 * line_height;
            draw_hud_centered(
                &mut self.frame,
                &self.hud_fonts,
                "TEAM-MATE ORDERS",
                top,
                hud_scale,
                self.hud_colors.primary,
            );
            match mission_view.wingman_team_state {
                cg_core::sim::WingmanTeamState::Unavailable => {
                    draw_hud_centered(
                        &mut self.frame,
                        &self.hud_fonts,
                        "TEAM MATE UNAVAILABLE",
                        top + 2 * line_height,
                        hud_scale,
                        self.hud_colors.primary,
                    );
                }
                cg_core::sim::WingmanTeamState::Down => {
                    draw_hud_centered(
                        &mut self.frame,
                        &self.hud_fonts,
                        "TEAM MATE DOWN",
                        top + 2 * line_height,
                        hud_scale,
                        self.hud_colors.primary,
                    );
                }
                cg_core::sim::WingmanTeamState::Active => {
                    let current = mission_view.last_wingman_order;
                    for (row, label) in input::WINGMAN_ORDER_LABELS.iter().enumerate() {
                        let order = row as u32 + 1;
                        let text = format!("{} {}", order, label);
                        let color = if order == current {
                            self.mfd_bright_green
                        } else {
                            self.hud_colors.primary
                        };
                        draw_hud_centered(
                            &mut self.frame,
                            &self.hud_fonts,
                            &text,
                            top + (row as i32 + 2) * line_height,
                            hud_scale,
                            color,
                        );
                    }
                }
            }
        }
        // Numeric Alt+K/L altitude entry. The oracle prompt contains a `-`
        // insertion point; digits are the modal-owned ASCII input, with Escape
        // cancel and Enter commit handled by the input half.
        if let Some(modal) = self.altitude_modal.as_ref() {
            let prompt = format!("ALTITUDE -{}", modal.digits());
            if let Some(font) = self.hud_fonts.for_width(self.frame.width) {
                draw_fnt_centered(
                    &mut self.frame,
                    font,
                    &prompt,
                    96 * hud_scale,
                    self.hud_colors.primary,
                );
            } else {
                draw_centered(
                    &mut self.frame.pixels,
                    frame_width,
                    frame_height,
                    &prompt,
                    96 * hud_scale,
                    hud_scale,
                    self.hud_colors.primary,
                );
            }
        }
        // Oracle mission-end overlay. WIN/LOSE first use the interactive MWIN/
        // LOSE banners; command 0x0f (unmodified E) then moves to the debrief
        // input context, whose `>STAT` resource ends with the exact digit-key
        // prompt below. Player death uses MDOA after its 0xb3-tick delay and
        // reaches the same debrief context through the death sequencer.
        if self.end_flow.in_debrief() && !oracle_debrief {
            if mission_view.player_slots.is_empty() {
                draw_hud_centered(
                    &mut self.frame,
                    &self.hud_fonts,
                    "DeBriefing for PILOT ONE",
                    40 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
                if let Some(text) = self.end_flow.banner_text(mission_view.tick) {
                    draw_hud_centered(
                        &mut self.frame,
                        &self.hud_fonts,
                        text,
                        58 * hud_scale,
                        hud_scale,
                        self.hud_color,
                    );
                }
                let restart_key = prompt_key_label(&self.keybinds, DEBRIEF_RESTART, "1");
                let exit_key = prompt_key_label(&self.keybinds, DEBRIEF_EXIT, "2");
                let playback_key = prompt_key_label(&self.keybinds, DEBRIEF_PLAYBACK, "3");
                let restart_pad =
                    prompt_pad_hint(&self.keybinds, DEBRIEF_RESTART);
                let exit_pad =
                    prompt_pad_hint(&self.keybinds, DEBRIEF_EXIT);
                let prompt = format!(
                    "Press {restart_key}{restart_pad} to Restart, {exit_key}{exit_pad} to Exit Mission, {playback_key} to Playback"
                );
                draw_hud_centered(
                    &mut self.frame,
                    &self.hud_fonts,
                    &prompt,
                    104 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
            } else {
                // Networked debrief: the oracle swaps the single-player
                // >STAT page for >MPS1/>MPS2 ("Melee Ranking", per-player
                // Kills/Deaths rows) or >COP1/>COP2 ("Comanche Team
                // DeBriefing", Targets/Other/Deaths rows), one row per
                // player lane in kills*2−deaths rank order
                // (menu-flow-spec §5.2, DAT_004b7bbc ranking table).
                let local_lane = mission_view.local_player_slot as usize;
                draw_hud_centered(
                    &mut self.frame,
                    &self.hud_fonts,
                    &format!("DeBriefing for PILOT {}", local_lane + 1),
                    34 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
                if let Some(text) = self.end_flow.banner_text(mission_view.tick) {
                    draw_hud_centered(
                        &mut self.frame,
                        &self.hud_fonts,
                        text,
                        50 * hud_scale,
                        hud_scale,
                        self.hud_color,
                    );
                }
                let melee = self.mission_type_byte == 1;
                draw_hud_centered(
                    &mut self.frame,
                    &self.hud_fonts,
                    if melee {
                        "Melee Ranking"
                    } else {
                        "Comanche Team DeBriefing"
                    },
                    66 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
                // Rank rows: kills*2 − deaths descending, stable by lane.
                let mut rows: Vec<(i64, usize)> = (0..mission_view.player_slots.len())
                    .map(|lane| {
                        let stats = mission_view
                            .player_slot_object(lane)
                            .map(|id| mission_view.kill_stats(id.index))
                            .unwrap_or_default();
                        // Oracle DAT_004b7bbc rank key: player-on-player kills
                        // (DAT_0043a750) times two minus deaths.
                        let kills = i64::from(stats.player_kills);
                        let deaths = i64::from(stats.deaths);
                        (kills * 2 - deaths, lane)
                    })
                    .collect();
                rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                let names = self.mp_roster_names.clone();
                for (row_index, &(_, lane)) in rows.iter().take(6).enumerate() {
                    let stats = mission_view
                        .player_slot_object(lane)
                        .map(|id| mission_view.kill_stats(id.index))
                        .unwrap_or_default();
                    let name = names
                        .get(lane)
                        .cloned()
                        .unwrap_or_else(|| format!("PILOT {}", lane + 1));
                    let line = if melee {
                        // Melee `>MPS2` Kills are player-on-player kills only
                        // (DAT_0043a750), not the enemy-kill total.
                        format!(
                            "{}  Kills {}  Deaths {}",
                            name, stats.player_kills, stats.deaths
                        )
                    } else {
                        // Co-op `>COP2` columns byte-verified in the oracle
                        // debrief slot fill: per-player mission-objective
                        // kills read as "Targets", high-priority plus
                        // ordinary kills as "Other".
                        format!(
                            "{}  Targets {}  Other {}  Deaths {}",
                            name,
                            stats.mission_objectives,
                            stats.targets + stats.others,
                            stats.deaths
                        )
                    };
                    draw_hud_centered(
                        &mut self.frame,
                        &self.hud_fonts,
                        &line,
                        (80 + row_index as i32 * 10) * hud_scale,
                        hud_scale,
                        self.hud_color,
                    );
                }
                // Oracle debrief keys (FUN_004be4e8): restart and playback
                // are gated on DAT_0040eb48 < 2 - only the exit command
                // (0x0e) is live in a networked session, returning the
                // pilot to the lobby/session flow.
                let exit_key = prompt_key_label(&self.keybinds, DEBRIEF_EXIT, "2");
                let exit_pad =
                    prompt_pad_hint(&self.keybinds, DEBRIEF_EXIT);
                let prompt = format!("Press {exit_key}{exit_pad} to Exit Mission");
                draw_hud_centered(
                    &mut self.frame,
                    &self.hud_fonts,
                    &prompt,
                    150 * hud_scale,
                    hud_scale,
                    self.hud_color,
                );
            }
        } else if !oracle_debrief {
            if let Some(text) = self.end_flow.banner_text(mission_view.tick) {
            let banner = if self.end_flow.phase == MissionEndPhase::ObjectiveBanner {
                let end_key = prompt_key_label(&self.keybinds, MISSION_END, "E");
                let end_pad = prompt_pad_hint(&self.keybinds, MISSION_END);
                text.replacen(
                    "Press \"E\"",
                    &format!("Press \"{end_key}\"{end_pad}"),
                    1,
                )
            } else {
                text.to_string()
            };
            draw_hud_centered(
                &mut self.frame,
                &self.hud_fonts,
                &banner,
                88 * hud_scale,
                hud_scale,
                self.hud_color,
            );
            }
        }
        if self.show_fps {
            // Rolling one-second presented-frame rate. Measurement lives in
            // the render half because the fixed-timestep shell may consume
            // several simulation quanta - or none - per presented frame.
            self.fps_frames += 1;
            let elapsed = self.fps_window_start.elapsed();
            if elapsed >= std::time::Duration::from_secs(1) {
                self.fps_value =
                    (self.fps_frames as u128 * 1_000_000_000 / elapsed.as_nanos().max(1)) as u32;
                self.fps_frames = 0;
                self.fps_window_start = std::time::Instant::now();
            }
            let text = format!("{} FPS", self.fps_value);
            // Per-stage CPU frame-time breakdown beneath the FPS readout,
            // averaged over the same style of one-second window. `GPU` is the
            // hardware world encode hook and is a CPU-side subset of `PRE`;
            // `TOT` is the whole presented frame. The lines only appear once
            // the first measurement window completes.
            let timing_lines: Vec<String> = self
                .frame_timing
                .averaged_us
                .map(|average| {
                    let ms = |micros: u64| micros as f64 / 1000.0;
                    vec![
                        format!("ADV {:.1} REN {:.1}", ms(average[0]), ms(average[1])),
                        format!("GPU {:.1} UPL {:.1}", ms(average[2]), ms(average[3])),
                        format!("PRE {:.1} TOT {:.1}", ms(average[4]), ms(average[5])),
                    ]
                })
                .unwrap_or_default();
            if let Some(font) = self.hud_fonts.for_width(self.frame.width) {
                let measured = measure_text(font, 0, 0, &text).max_x;
                let layout_width = if measured == 0 {
                    0
                } else {
                    measured - i32::from(font.horizontal_spacing)
                };
                let text_x = frame_width - hud_scale - layout_width;
                let text_y = hud_scale / 2;
                let _ = draw_fnt_text(
                    &mut self.frame,
                    font,
                    text_x,
                    text_y,
                    &text,
                    self.hud_color,
                );
                for (line_index, line) in timing_lines.iter().enumerate() {
                    let measured = measure_text(font, 0, 0, line).max_x;
                    let layout_width = if measured == 0 {
                        0
                    } else {
                        measured - i32::from(font.horizontal_spacing)
                    };
                    let _ = draw_fnt_text(
                        &mut self.frame,
                        font,
                        frame_width - hud_scale - layout_width,
                        text_y + font.line_advance() * (line_index as i32 + 1),
                        line,
                        self.hud_color,
                    );
                }
            } else {
                let fallback_scale = (hud_scale / 2).max(1);
                let text_width = text.chars().count() as i32 * 4 * fallback_scale;
                draw_text(
                    &mut self.frame.pixels,
                    frame_width,
                    frame_height,
                    &text,
                    frame_width - text_width - hud_scale,
                    hud_scale,
                    fallback_scale,
                    self.hud_color,
                );
            }
        }
        let cockpit_hud_elapsed = cockpit_hud_start.elapsed();
        let output_copy_start = std::time::Instant::now();
        if gpu_fast_world && self.gpu_black_index != 0 {
            for (position, covered) in self.gpu_overlay_coverage.iter().enumerate() {
                if *covered != 0 && self.frame.pixels[position] == 0 {
                    self.frame.pixels[position] = self.gpu_black_index;
                }
            }
        }
        out.copy_from_slice(&self.frame.pixels);
        let output_copy_elapsed = output_copy_start.elapsed();
        // The oracle boxed debrief page and bottom banner composite here for
        // the same reason BAR0 does: the raised frame darkens the live scene
        // in place, which is only correct over the final composited output
        // (the canonical frame in GPU fast-world mode is a sparse overlay).
        if oracle_debrief {
            self.draw_debrief_overlay(out, mission_view);
        }
        // BAR0 is presented over the live mission frame. It remains output
        // chrome rather than canonical scene state, matching the former
        // menu-shell composition boundary and keeping framebuffer digests of
        // missions without the overlay unchanged.
        self.draw_pause_overlay(out);
        self.last_render_timing = RenderTiming {
            terrain: terrain_elapsed,
            terrain_setup_sky: voxel_timing.setup_sky,
            terrain_march: voxel_timing.terrain_march,
            cloud_plane: voxel_timing.cloud_plane,
            objects: objects_elapsed,
            ordnance_effects: ordnance_elapsed,
            rotate_crop: rotate_elapsed,
            whiteout: whiteout_elapsed,
            cockpit_hud: cockpit_hud_elapsed,
            sensor_copy: sensor_copy_elapsed,
            cockpit_art: cockpit_art_elapsed,
            mfd_pages: mfd_pages_elapsed,
            output_copy: output_copy_elapsed,
            total: total_start.elapsed(),
        };
        // Feeds the networked-mode DIAG line: mean presented-frame render
        // cost, publication-to-rendered-frame latency, and inter-frame time
        // over the same window as the advance-side counters.
        self.record_presented_frame_complete();
    }

    fn take_presentation_time_pause(&mut self) -> bool {
        std::mem::take(&mut self.presentation_time_pause_pending)
    }

    fn note_frame_timing(&mut self, timing: cg_shell::PresentedFrameTiming) {
        self.frame_timing.record(timing);
    }

    fn set_gpu_display_capabilities(&mut self, capabilities: cg_shell::GpuDisplayCapabilities) {
        self.gpu_capabilities = capabilities;
    }

    fn gpu_world_requested(&self) -> bool {
        self.renderer_mode == RendererMode::Gpu && !self.gpu_fallback_reported
    }

    fn gpu_world_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        if self.gpu_world_requested() {
            Some(self.gpu_overlay_viewport)
        } else {
            None
        }
    }

    fn gpu_inset_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        if self.gpu_world_requested() {
            self.gpu_tads_viewport.or(self.gpu_sensor_viewport)
        } else {
            None
        }
    }

    fn gpu_overlay_transparent(&self, x: usize, y: usize, index: u8) -> bool {
        if !self.gpu_world_requested() {
            return false;
        }
        let (vx, vy, vw, vh) = self.gpu_overlay_viewport;
        let in_world = x as i32 >= vx
            && y as i32 >= vy
            && x as i32 - vx < vw
            && y as i32 - vy < vh;
        // The interactive GPU path no longer renders a hidden software world
        // underneath the overlay. Palette zero is both the untouched aperture
        // key and a legitimate output of the oracle cockpit shade table, so
        // cockpit-panel compositing records explicit write coverage. Zeroes
        // without coverage are holes; zeroes with coverage are opaque black
        // cockpit paint. Non-panel HUD ink still uses nonzero palette entries.
        if in_world && index == 0 {
            let covered = self
                .gpu_overlay_coverage
                .get(y * self.frame.width + x)
                .copied()
                .unwrap_or(0)
                != 0;
            return !covered;
        }
        // TADS and the pilot-view sensor feed are hardware-rendered world
        // insets in the cockpit panel. Their indexed backing is deliberately
        // zero; captions and other symbology paint nonzero bytes above it.
        self.gpu_tads_viewport
            .or(self.gpu_sensor_viewport)
            .is_some_and(|(tx, ty, tw, th)| {
                index == 0
                    && x as i32 >= tx
                    && y as i32 >= ty
                    && x as i32 - tx < tw
                    && y as i32 - ty < th
            })
    }

    fn render_gpu_world(
        &mut self,
        device: &cg_shell::wgpu::Device,
        queue: &cg_shell::wgpu::Queue,
        encoder: &mut cg_shell::wgpu::CommandEncoder,
        target: &cg_shell::wgpu::TextureView,
        format: cg_shell::wgpu::TextureFormat,
        viewport: cg_shell::GpuWorldViewport,
        inset_viewport: Option<cg_shell::GpuWorldViewport>,
        palette: &[[u8; 3]; 256],
    ) -> bool {
        if !self.gpu_world_requested() {
            return false;
        }
        let desired_msaa = self.gpu_msaa.supported_fallback(
            self.gpu_capabilities.msaa_2x,
            self.gpu_capabilities.msaa_4x,
        );
        let desired_sample_count = desired_msaa.sample_count();
        if self.gpu_renderer.as_ref().is_some_and(|renderer| {
            renderer.sample_count() != desired_sample_count || renderer.fxaa_enabled() != self.gpu_fxaa
        }) {
            self.gpu_renderer = None;
        }
        if self.gpu_renderer.is_none() {
            self.gpu_renderer = Some(crate::mission_gpu::GpuWorldRenderer::new_with_config(
                device,
                format,
                desired_sample_count,
                self.gpu_fxaa,
            ));
        }
        let world_viewport = self.world_viewport_rect();
        let optical_viewport_height = self.optical_aperture_height(world_viewport.h);
        let center_offset_ndc = crate::mission_gpu::projection::aperture_center_offset_ndc(
            world_viewport.h,
            optical_viewport_height,
        );
        let scene = self.extract_gpu_scene();
        let mut result = self
            .gpu_renderer
            .as_mut()
            .expect("GPU renderer initialized above")
            .render(
                device,
                queue,
                encoder,
                target,
                viewport,
                center_offset_ndc,
                &self.terrain,
                &scene,
                self.clouds.as_ref(),
                palette,
            );
        if result.is_ok() {
            if let Some(inset_viewport) = inset_viewport {
                let tads_scene = if self.gpu_sensor_viewport.is_none() {
                    self.gpu_tads_target
                        .and_then(|target_id| self.extract_gpu_tads_scene(target_id))
                } else {
                    None
                };
                let inset_scene = if self.gpu_sensor_viewport.is_some() {
                    Some(&scene)
                } else {
                    tads_scene.as_ref()
                };
                if let Some(inset_scene) = inset_scene {
                    result = self
                        .gpu_renderer
                        .as_mut()
                        .expect("GPU renderer initialized above")
                        .render_tads(
                            device,
                            queue,
                            encoder,
                            target,
                            inset_viewport,
                            &self.terrain,
                            inset_scene,
                            self.clouds.as_ref(),
                            palette,
                        );
                }
            }
        }
        if result.is_ok() {
            result = self
                .gpu_renderer
                .as_mut()
                .expect("GPU renderer initialized above")
                .present_world(encoder, target);
        }
        match result {
            Ok(()) => true,
            Err(error) => {
                self.gpu_fallback_reported = true;
                self.gpu_renderer = None;
                eprintln!("GPU renderer unavailable; falling back to CPU rendering: {error}");
                false
            }
        }
    }
}

/// Direct-mission host. `MissionSession` owns BAR0 input/rendering, but only
/// a host that still owns the asset source can act on reconstruction-level
/// menu commands. This wrapper is the direct-path analogue of the menu
/// shell's campaign transition handler.
struct DirectMissionHost<'a> {
    assets: &'a mut dyn AssetSource,
    stem: String,
    width: usize,
    height: usize,
    session: MissionSession,
    /// Attached multiplayer client when this mission is a networked lobby.
    /// The host owns the socket boundary: mission code never reads sockets.
    net: Option<net_client::NetSession>,
    palette: Box<[[u8; 3]; 256]>,
    /// Palette as presented: `palette` with BAR6's `|L+6` gamma row applied.
    /// Rebuilt lazily when the runtime video-variable bank's gamma index
    /// changes - a presentation transform only, never fed back into the sim.
    display_palette: Box<[[u8; 3]; 256]>,
    applied_gamma: u8,
    /// Shell-side joystick/HOTAS device selection and SDL mapping lines.
    gamepad_host_config: cg_shell::GamepadHostConfig,
}

impl<'a> DirectMissionHost<'a> {
    fn host_gamepad_config() -> cg_shell::GamepadHostConfig {
        let config = crate::config_store::load_config();
        input::gamepad_host_config(config.as_ref())
    }

    fn new(assets: &'a mut dyn AssetSource, stem: &str, width: usize, height: usize) -> Self {
        let (mut session, palette) = build_mission_session_sized(&mut *assets, stem, width, height);
        session.renderer_mode = crate::cli_config::configured_renderer();
        install_mission_audio(&mut session, &mut *assets);
        let applied_gamma = bar0::gamma_index();
        Self {
            assets,
            stem: stem.to_string(),
            width,
            height,
            session,
            net: None,
            display_palette: gamma_scaled_palette(&palette, applied_gamma),
            palette,
            applied_gamma,
            gamepad_host_config: Self::host_gamepad_config(),
        }
    }

    /// Multiplayer variant: the session is built with every lobby slot's
    /// player helicopter and the local lane selected by `net_session.local_lane`.
    fn new_multiplayer(
        assets: &'a mut dyn AssetSource,
        stem: &str,
        width: usize,
        height: usize,
        net_session: net_client::NetSession,
    ) -> Self {
        let (mut session, palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut *assets,
            stem,
            width,
            height,
            None,
            net_session.player_count() as u32,
            net_session.local_lane,
            &net_session.modifiers,
        );
        session.renderer_mode = crate::cli_config::configured_renderer();
        install_mission_audio(&mut session, &mut *assets);
        let applied_gamma = bar0::gamma_index();
        Self {
            assets,
            stem: stem.to_string(),
            width,
            height,
            session,
            net: Some(net_session),
            display_palette: gamma_scaled_palette(&palette, applied_gamma),
            palette,
            applied_gamma,
            gamepad_host_config: Self::host_gamepad_config(),
        }
    }

    fn rebuild_mission(&mut self) {
        let (mut session, palette) =
            build_mission_session_sized(&mut *self.assets, &self.stem, self.width, self.height);
        session.renderer_mode = crate::cli_config::configured_renderer();
        install_mission_audio(&mut session, &mut *self.assets);
        self.session = session;
        self.display_palette = gamma_scaled_palette(&palette, self.applied_gamma);
        self.palette = palette;
    }

    /// Oracle REVP/debrief-playback restart: preserve the outgoing session's
    /// in-memory recording across the mission rebuild, then enter state-6
    /// playback in the fresh mission before its first presented frame.
    fn rebuild_mission_for_playback(&mut self) {
        let recording = self.session.recording_snapshot();
        self.rebuild_mission();
        if let Some(recording) = recording {
            if let Err(error) = self.session.begin_revp_playback(recording) {
                eprintln!("warning: could not start mission playback: {error:?}");
            }
        }
    }
}

impl FrameSource for DirectMissionHost<'_> {
    fn frame_size(&self) -> (usize, usize) {
        self.session.frame_size()
    }

    fn advance(&mut self, input: &InputState) -> bool {
        self.advance_pointer(input, &cg_shell::MouseState::default())
    }

    fn advance_pointer(&mut self, input: &InputState, mouse: &cg_shell::MouseState) -> bool {
        // The multiplayer session is staged on the session's
        // `active_mp_session` slot for the duration of the quantum:
        // FrameSource's signature carries no transport, and the oracle's
        // input mapper reads the same kind of global linkage object.
        let session_running = if self.net.is_some() {
            let net_session = self.net.take().unwrap();
            let (net_session, running) =
                advance_pointer_net(&mut self.session, net_session, input, mouse);
            self.net = Some(net_session);
            running
        } else {
            self.session.advance_pointer(input, mouse)
        };
        let (control_dirty, camera_dirty, video_dirty, gpu_renderer_dirty, anti_aliasing_dirty, render_distance_dirty) =
            self.session.take_config_persistence_flags();
        if control_dirty {
            let tuning = self.session.flight_tuning_snapshot();
            if let Err(error) =
                crate::config_store::persist_control_configuration(&self.session.keybinds, &tuning)
            {
                eprintln!("warning: could not write comanche.cfg controls: {error}");
            }
        }
        if camera_dirty {
            if let Err(error) = crate::config_store::persist_see_blades_from_inside(
                self.session.camera_system.see_blades_from_inside,
            ) {
                eprintln!("warning: could not write comanche.cfg camera detail: {error}");
            }
        }
        if video_dirty {
            let (width, height) = self.session.configured_resolution;
            self.width = width;
            self.height = height;
            // BAR6's resolution commit is live for every mission host. The
            // rebuild is presentation-only; the authoritative network epoch
            // and local network state are untouched.
            self.session.resize_video(&mut *self.assets);
            if let Err(error) = crate::config_store::persist_resolution(width, height) {
                eprintln!("warning: could not write comanche.cfg resolution: {error}");
            }
        }
        if gpu_renderer_dirty {
            if let Err(error) = crate::config_store::persist_renderer_mode(self.session.renderer_mode) {
                eprintln!("warning: could not write comanche.cfg renderer: {error}");
            }
        }
        if anti_aliasing_dirty {
            if let Err(error) = crate::config_store::persist_gpu_antialiasing_settings(
                self.session.gpu_msaa,
                self.session.gpu_fxaa,
            ) {
                eprintln!("warning: could not write comanche.cfg anti-aliasing: {error}");
            }
        }
        if render_distance_dirty {
            if let Err(error) = crate::config_store::persist_render_distance_levels(
                self.session.terrain_distance_level,
                self.session.object_distance_level,
            ) {
                eprintln!("warning: could not write comanche.cfg render distances: {error}");
            }
        }
        match self.session.take_host_request() {
            Some(MissionHostRequest::RestartMission) => {
                if self.net.is_some() {
                    // A rebuild would detach local presentation from the
                    // authoritative epoch; in lobbies the restart token is a no-op.
                    return true;
                }
                self.width = self.session.configured_resolution.0;
                self.height = self.session.configured_resolution.1;
                self.rebuild_mission();
                return true;
            }
            Some(MissionHostRequest::PlaybackMission) => {
                if self.net.is_some() {
                    return true;
                }
                self.width = self.session.configured_resolution.0;
                self.height = self.session.configured_resolution.1;
                self.rebuild_mission_for_playback();
                return true;
            }
            Some(MissionHostRequest::SaveMissionObjects(bytes)) => {
                // The direct-mission host receives only an object-safe asset
                // reader, not the install directory owned by the menu shell.
                // Preserve the token filename contract and write relative to
                // the process launch directory for this standalone path.
                let filename = format!("{}.POS", self.stem.to_ascii_uppercase());
                if let Err(error) = std::fs::write(&filename, bytes) {
                    eprintln!("warning: could not write {filename}: {error}");
                }
            }
            Some(MissionHostRequest::MarkMissionBeaten) => {
                // Direct-mission mode has no campaign career image. The
                // mission-local win latch above is still the token's full
                // simulation effect for this host.
            }
            Some(MissionHostRequest::ExitGame) | Some(MissionHostRequest::Disconnect) => {
                if let Some(net_session) = self.net.as_mut() {
                    net_session.disconnect();
                }
                return false;
            }
            Some(MissionHostRequest::LobbyReset) => {
                // The standalone `--connect` host has no lobby screen to
                // return to - the rematch-ready unwind exists on the menu
                // shell. Here the reset ends the session outright.
                eprintln!("netplay: lobby reset during mission");
                netplay_log("LOBBY_RESET");
                if let Some(net_session) = self.net.as_mut() {
                    net_session.disconnect();
                }
                return false;
            }
            None => {}
        }
        // The G/M/GA rows queue their writes for the host-owned persistent
        // save image (C3.SAV in the menu shell). Direct-mission mode has no
        // save-image owner - the session already applied the values live, so
        // the queue is drained here to keep its contract rather than left to
        // grow across the whole session.
        let _dropped_preference_rows = self.session.take_preference_audio_commands();
        // BAR6 `|L+6`: refresh the presented palette copy when the runtime
        // video-variable bank's gamma index moved this quantum.
        let gamma = bar0::gamma_index();
        if gamma != self.applied_gamma {
            self.display_palette = gamma_scaled_palette(&self.palette, gamma);
            self.applied_gamma = gamma;
        }
        match self.session.end_flow.take_command() {
            MissionEndCommand::Restart => {
                if self.net.is_some() {
                    // Oracle debrief keys are gated on DAT_0040eb48 < 2:
                    // restart does not exist in a networked session, so
                    // the digit is consumed and the mission continues.
                    session_running
                } else {
                    self.width = self.session.configured_resolution.0;
                    self.height = self.session.configured_resolution.1;
                    self.rebuild_mission();
                    true
                }
            }
            MissionEndCommand::Playback => {
                if self.net.is_some() {
                    // Playback/restart keys do not exist against a server-owned
                    // multiplayer epoch; consume the digit and keep flying.
                    session_running
                } else {
                    self.width = self.session.configured_resolution.0;
                    self.height = self.session.configured_resolution.1;
                    self.rebuild_mission_for_playback();
                    true
                }
            }
            MissionEndCommand::Exit => false,
            MissionEndCommand::None => session_running,
        }
    }

    fn render(&mut self, out: &mut [u8]) {
        self.session.render(out);
    }

    fn take_presentation_time_pause(&mut self) -> bool {
        self.session.take_presentation_time_pause()
    }

    fn note_frame_timing(&mut self, timing: cg_shell::PresentedFrameTiming) {
        self.session.note_frame_timing(timing);
    }

    fn palette(&self) -> Option<&[[u8; 3]; 256]> {
        Some(self.display_palette.as_ref())
    }

    fn gamepad_host_config(&self) -> cg_shell::GamepadHostConfig {
        self.gamepad_host_config.clone()
    }

    /// BAR6 `|Y.0` Full Screen: the runtime video-variable bank is the owned
    /// state; the shell applies the window transition on the next presented
    /// frame.
    fn fullscreen(&self) -> bool {
        bar0::fullscreen_requested()
    }

    fn set_gpu_display_capabilities(&mut self, capabilities: cg_shell::GpuDisplayCapabilities) {
        self.session.gpu_capabilities = capabilities;
    }

    fn gpu_world_requested(&self) -> bool {
        self.session.gpu_world_requested()
    }

    fn gpu_world_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        self.session.gpu_world_source_viewport()
    }

    fn gpu_inset_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        self.session.gpu_inset_source_viewport()
    }

    fn gpu_overlay_transparent(&self, x: usize, y: usize, index: u8) -> bool {
        self.session.gpu_overlay_transparent(x, y, index)
    }

    fn render_gpu_world(
        &mut self,
        device: &cg_shell::wgpu::Device,
        queue: &cg_shell::wgpu::Queue,
        encoder: &mut cg_shell::wgpu::CommandEncoder,
        target: &cg_shell::wgpu::TextureView,
        format: cg_shell::wgpu::TextureFormat,
        viewport: cg_shell::GpuWorldViewport,
        tads_viewport: Option<cg_shell::GpuWorldViewport>,
        palette: &[[u8; 3]; 256],
    ) -> bool {
        self.session.render_gpu_world(
            device,
            queue,
            encoder,
            target,
            format,
            viewport,
            tads_viewport,
            palette,
        )
    }
}

/// BAR6 `|L+6` gamma applied to the presented palette copy. The oracle's LUT
/// formula is not byte-decoded; this is the host's linear DAC-scale
/// reconstruction, neutral at the oracle startup default `L=2` and ranging
/// to 3x at `L=6` / black at `L=0`.
pub(crate) fn gamma_scaled_palette(
    palette: &[[u8; 3]; 256],
    gamma_index: u8,
) -> Box<[[u8; 3]; 256]> {
    Box::new(std::array::from_fn(|color_index| {
        palette[color_index].map(|channel| {
            ((u16::from(channel) * u16::from(gamma_index) + 1) / 2).min(255) as u8
        })
    }))
}

pub(crate) fn run_mission_session(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
) {
    let host = DirectMissionHost::new(assets, stem, width, height);
    let startup_palette = host.palette.clone();
    // Use low-resolution legacy dimensions to choose a visible initial window
    // size. Presentation is not limited to that integer scale: the shell
    // continuously aspect-fits the internal framebuffer to the actual window.
    let scale = if width < 960 {
        960_usize.div_ceil(width)
    } else {
        1
    };
    cg_shell::run_windowed("Comanche Gold", width, height, scale, startup_palette, host);
}

// ---- network multiplayer --------------------------------------------------

/// Resolve the mission stem a joined lobby plays. `retail:<stem>` names the
/// stem directly; `custom:<id>` resolves through the downloaded bundle's
/// `<STEM>.MIS` filename.
pub(crate) fn lobby_mission_stem(mission_ref: &str, bundle_names: &[String]) -> Option<String> {
    if let Some(stem) = mission_ref.strip_prefix("retail:") {
        return Some(stem.to_string());
    }
    net_client::bundle_mission_stem(bundle_names)
}

/// Landing directory for a downloaded mission bundle: per-process and
/// per-slot so parallel headless clients never collide.
fn mission_download_dir(slot: u8) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("comanche-mp-{}-{slot}", std::process::id()))
}

/// Extract a downloaded bundle and mount its directory into the VFS. The
/// verified loose layer overrides archive copies of files it contains -
/// hash agreement must mean the peers really simulate the same mission
/// bytes - while shared assets omitted from the bundle still resolve from
/// the installed retail archives.
pub(crate) fn install_mission_bundle(
    assets: &mut cg_asset::Vfs,
    client: &net_client::NetClient,
) -> Result<Vec<String>, String> {
    let Some(bundle) = client.mission_bundle.as_ref() else {
        return Ok(Vec::new());
    };
    let download_dir = mission_download_dir(client.accept.slot);
    // The directory is this process's private download cache. A mission
    // swap can change which files exist, not just their contents, so the
    // cache must be rebuilt wholesale: extracting over old files would
    // let stale assets satisfy names the new verified bundle omits.
    if download_dir.exists() {
        std::fs::remove_dir_all(&download_dir)
            .map_err(|e| format!("clear mission download cache {}: {e}", download_dir.display()))?;
    }
    let names = net_client::extract_stored_zip(bundle, &download_dir)?;
    assets.replace_loose(download_dir);
    Ok(names)
}

/// Poll for `START` while re-sending `START_REQUEST`: the server's
/// READY gate is unanimous, so a request that arrives before a peer's
/// READY lands is a silent no-op - scripted/headless clients poll and
/// retry instead of depending on cross-connection task ordering.
fn wait_start_retrying(
    client: &mut net_client::NetClient,
) -> Result<net_client::StartInfo, String> {
    // `--connect` has no waiting-room UI in which the pilot can click READY
    // again after an administrative mission swap clears it. The initial
    // READY therefore represents the noninteractive client's launch intent:
    // once server truth shows this slot synchronized but unready, reconfirm
    // that verified state. A failed or incomplete sync never satisfies the
    // server-side `mission_synced` predicate, so it cannot launch.
    for _ in 0..100 {
        let slot = client.slot();
        let server_ready_state = client.events.iter().rev().find_map(|event| match event {
            net_client::NetEvent::LobbyState(snapshot) if snapshot["state"] == "waiting" => {
                snapshot["roster"]
                    .as_array()
                    .and_then(|roster| {
                        roster
                            .iter()
                            .find(|entry| entry["slot"].as_u64() == Some(u64::from(slot)))
                    })
                    .map(|entry| {
                        (
                            entry["ready"].as_bool().unwrap_or(false),
                            entry["mission_synced"].as_bool().unwrap_or(false),
                        )
                    })
            }
            _ => None,
        });
        if matches!(server_ready_state, Some((false, true))) {
            client.set_ready(true)?;
        }
        client.request_start()?;
        if let Some(start) = client.poll_start(std::time::Duration::from_millis(100))? {
            return Ok(start);
        }
    }
    Err("server never sent START".to_string())
}

/// Interactive `--connect` path: join, ready up, wait for the lobby START,
/// then run the windowed mission host with the multiplayer client attached.
pub(crate) fn run_mission_session_multiplayer(
    assets: &mut cg_asset::Vfs,
    options: &crate::cli_config::ConnectOptions,
    width: usize,
    height: usize,
) -> Result<(), String> {
    let mut client = net_client::NetClient::connect_with_impairment(
        &options.addr,
        options.lobby_id,
        &options.name,
        &options.password,
        crate::cli_config::cli_net_impairment(),
    )?;
    client.set_ready(true)?;
    // READY is status-only server-side; headless/CLI sessions have no
    // lobby screen, so they request the start explicitly. The gate is
    // unanimous - every joined peer's READY must land before START - so
    // the request is re-sent while polling rather than depending on
    // cross-connection ordering.
    let start = wait_start_retrying(&mut client)?;
    // Resolve and mount only after the final waiting-lobby state: an admin
    // mission swap during the wait updates both the live mission reference
    // and the verified bundle, and a stem captured at JOIN would be stale.
    let bundle_names = install_mission_bundle(assets, &client)?;
    let stem = lobby_mission_stem(&client.accept.mission_ref, &bundle_names).ok_or_else(|| {
        format!(
            "cannot resolve mission stem for {}",
            client.accept.mission_ref
        )
    })?;
    let net_session = net_client::NetSession::new(client, &start);
    let host = DirectMissionHost::new_multiplayer(assets, &stem, width, height, net_session);
    let startup_palette = host.palette.clone();
    let scale = if width < 960 {
        960_usize.div_ceil(width)
    } else {
        1
    };
    cg_shell::run_windowed("Comanche Gold", width, height, scale, startup_palette, host);
    Ok(())
}

/// Headless scripted input for automated multiplayer validation. Scripts are
/// pure functions of the input tick - every client runs the identical
/// generator, and each produces only its own lane's records.
pub(crate) fn scripted_generation(script: &str, tick: u32) -> cg_core::OracleGenerationInput {
    let mut input = cg_core::OracleGenerationInput::default();
    match script {
        "hover" => {
            // Spool to a hover and hold: collective ramps over ~90 ticks to
            // near-full so liftoff lands inside the rotor-spool window.
            input.flight.collective = (tick as i32 * 8).min(960);
        }
        "sortie" => {
            // Take off, fly forward, weave, and exercise the weapons path:
            // cannon bursts and rocket volleys on a fixed cadence plus the
            // occasional target scan.
            input.flight.collective = (tick as i32 * 8).min(960);
            if tick >= 90 {
                input.flight.pitch = -240;
            }
            if tick >= 150 {
                let phase = (tick / 60) % 2;
                input.flight.yaw = if phase == 0 { 120 } else { -120 };
            }
            if (540..560).contains(&tick) || (600..620).contains(&tick) {
                input.weapon_class = 0; // cannon
                input.trigger_held = true;
                input.fire_events = 1;
            }
            if (660..666).contains(&tick) {
                input.weapon_class = 1; // rockets
                input.fire_events = 1;
            }
            if tick % 120 == 0 {
                input.target_scan_events = 1;
            }
        }
        "endmission" => {
            // Exercise the authoritative terminal path through the same
            // sequenced command edge as interactive debrief input. One exact
            // edge is sufficient even on lossy links because publication
            // retransmits it until the server acknowledgement frontier passes
            // that dense sequence.
            input.flight.collective = (tick as i32 * 8).min(960);
            if tick == 60 {
                input.special_command = Some(cg_core::OracleSpecialCommand {
                    tag: cg_core::OracleControlFrame::COMMAND_END_MISSION,
                    parameter: 0,
                });
            }
        }
        "crash" => {
            // Climb long enough both to store gravitational energy and to let
            // the rotor rail reach full speed. Only then does the rotor pulse
            // reverse the rail; pulsing during the initial spool-up is a no-op
            // because the rotor is already moving toward full speed. Collective
            // is cut with the pulse so the airframe cannot re-enter a powered
            // hover before impact.
            if tick < 600 {
                input.flight.collective = (tick as i32 * 8).min(960);
            } else {
                input.flight.collective = 0;
                input.rotor_pulse = tick == 600;
            }
        }
        _ => {}
    }
    input
}

/// Thin-client headless driver. `frames` counts fixed 60 Hz client
/// input quanta. Each presented frame first publishes and locally predicts
/// one input for every elapsed fixed quantum in its batch, then services
/// server state once under the interactive budget and records the
/// replica/reconciliation evidence needed by the acceptance tests.
fn run_thin_client_headless(
    mut session: MissionSession,
    mut net_session: net_client::NetSession,
    stem: &str,
    script: &str,
    max_frames: u32,
    report_path: Option<&str>,
    render_headless: bool,
) -> Result<(), String> {
    let mut frames = 0u32;
    let mut ordnance_seen = 0usize;
    let mut fired_ticks = 0u32;
    let mut first_fire_frame: Option<u32> = None;
    let mut first_fire_edge_seq: Option<u32> = None;
    let mut first_fire_ack_frame: Option<u32> = None;
    let mut first_fire_ack_server_tick: Option<u64> = None;
    let mut first_ordnance_frame: Option<u32> = None;
    let mut first_local_ordnance_frame: Option<u32> = None;
    let mut first_local_ordnance_server_tick: Option<u64> = None;
    let mut first_local_ordnance_owner_slot: Option<u32> = None;
    let mut last_fire_control_signature = None;
    let mut fire_control_update_transport_lag_ticks = Vec::new();
    let mut edge_records_published = 0u32;
    let mut baseline_ready_frames = 0u32;
    let mut prediction_response_frames = 0u32;
    let mut prediction_pending_max = 0usize;
    let mut correction_distance_max = 0i64;
    let mut remote_update_gap_max = 0u64;
    let mut death_since_frame: Option<u32> = None;
    let mut deaths_observed = 0u32;
    let mut dead_frames_max = 0u32;
    let mut respawn_frame: Option<u32> = None;
    let mut step_error: Option<String> = None;
    let mut input_to_presented_view_us = Vec::new();
    let mut presented_frame_interval_us = Vec::new();
    let mut network_service_us = Vec::new();
    let mut network_udp_receive_us = Vec::new();
    let mut network_tcp_poll_us = Vec::new();
    let mut network_udp_packets_total = 0u64;
    let mut network_udp_bytes_total = 0u64;
    let mut network_udp_read_budget_frames = 0u64;
    let mut network_budget_exhausted_frames = 0u64;
    let mut network_backlog_max = 0usize;
    let mut network_oldest_backlog_us_max = 0u64;
    let mut network_residual_backlog_max = 0usize;
    let mut network_residual_oldest_backlog_us_max = 0u64;
    let mut remote_interp_total = 0u64;
    let mut remote_extrap_total = 0u64;
    let mut remote_hold_total = 0u64;
    let mut previous_quantum_start: Option<std::time::Instant> = None;
    let mut presented_time_accumulator = std::time::Duration::ZERO;
    let mut presented_quanta_total = 0u64;
    let mut presented_catchup_quanta_total = 0u64;
    let mut presented_quanta_max = 0u32;
    let quantum = std::time::Duration::from_nanos(1_000_000_000 / 60);
    let mut framebuffer = render_headless.then(|| vec![0u8; session.frame.pixels.len()]);
    let render_extra_delay = std::time::Duration::from_millis(crate::cli_config::cli_render_extra_delay_ms());

    while frames < max_frames {
        let quantum_start = std::time::Instant::now();
        let elapsed_since_presented = previous_quantum_start
            .replace(quantum_start)
            .map(|previous_start| quantum_start.duration_since(previous_start))
            .unwrap_or(quantum);
        if previous_quantum_start.is_some() && frames != 0 {
            presented_frame_interval_us.push(elapsed_since_presented.as_micros() as u64);
        }
        // Mirror the windowed shell's fixed-time accumulator: a slow render
        // consumes several input quanta before the next single presentation,
        // capped at six so extreme cost degrades to slow motion rather than
        // a catch-up spiral. The headless loop's sleep can undershoot a
        // quantum by timer granularity, so zero is clamped to one here.
        presented_time_accumulator += elapsed_since_presented.min(std::time::Duration::from_millis(250));
        let mut clock_quanta = (presented_time_accumulator.as_nanos() / quantum.as_nanos()) as u32;
        if clock_quanta == 0 {
            clock_quanta = 1;
            presented_time_accumulator = std::time::Duration::ZERO;
        } else if clock_quanta >= 6 {
            clock_quanta = 6;
            presented_time_accumulator = std::time::Duration::ZERO;
        } else {
            presented_time_accumulator -= quantum * clock_quanta;
        }
        let batch = clock_quanta.min(max_frames - frames);
        presented_quanta_total += u64::from(batch);
        presented_catchup_quanta_total += u64::from(batch.saturating_sub(1));
        presented_quanta_max = presented_quanta_max.max(batch);
        let mut input_publish_started = Vec::new();

        let direct_terrain = session.terrain.clone();
        let contact_terrain = session.terrain.clone();
        let direct_height = move |x: i32, z: i32| direct_terrain.direct_height_world(x, z);
        let contact_height = move |x: i32, z: i32| contact_terrain.height_world(x, z);
        let (wind_x, wind_z) = if net_session.replica.baseline_ready() {
            (
                net_session.replica.wind.vector_x,
                net_session.replica.wind.vector_z,
            )
        } else {
            (
                session.mission_config.wind.vector_x,
                session.mission_config.wind.vector_z,
            )
        };
        let environment = crate::prediction::PredictionEnvironment {
            direct_height: &direct_height,
            contact_height: &contact_height,
            wind_x,
            wind_z,
            enhanced_rockets: session.mission_config.enhanced_rockets,
            vehicle: session.mission_config.vehicle,
            platform: session.mission_config.platform,
            ground_lock_active: session
                .mp_mission_view
                .as_ref()
                .map(|view| view.current_target.is_some())
                .unwrap_or(false),
        };
        // Produce one input generation for every elapsed fixed quantum in
        // this presented batch before any network service. The first
        // publication normally waits only until the initial baseline has
        // seeded prediction; without a baseline there is no useful local
        // state to present or predict from.
        for batch_index in 0..batch {
            let input_frame = frames + batch_index;
            if !(net_session.active()
                && net_session.replica.baseline_ready()
                && net_session.predictor.predicted_object().is_some())
            {
                continue;
            }
            let mut generation = scripted_generation(script, input_frame);
            if script == "crash"
                && net_session.modifiers.death_policy == "manual_respawn"
                && death_since_frame.is_some_and(|since| {
                    input_frame.saturating_sub(since) >= 12 && (input_frame - since) % 10 == 0
                })
            {
                generation.special_command = Some(cg_core::OracleSpecialCommand {
                    tag: cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST,
                    parameter: 0,
                });
            }
            let tuning = session
                .mission_config
                .flight_tuning
                .unwrap_or_else(cg_core::FlightTuning::oracle);
            let stress = net_session
                .predictor
                .predicted_object()
                .map(|player| player.dynamics.stress)
                .or_else(|| {
                    session
                        .mp_mission_view
                        .as_ref()
                        .and_then(|view| view.player_object())
                        .map(|entry| entry.object.dynamics.stress)
                })
                .unwrap_or(0);
            let record = cg_core::pack_oracle_generation_control(
                &generation,
                tuning.flight_model,
                &tuning.assists,
                stress,
            );
            let fire_edge_record = record.bytes[4] & 15 != 0;
            if fire_edge_record {
                fired_ticks += 1;
                first_fire_frame.get_or_insert(input_frame);
            }
            let before = net_session.predictor.predicted_object().cloned();
            let publish_started = std::time::Instant::now();
            match net_session.publish_input(record.bytes) {
                Ok(Some((seq, continuous, edge))) => {
                    input_publish_started.push(publish_started);
                    edge_records_published += u32::from(edge.is_some());
                    if fire_edge_record && first_fire_edge_seq.is_none() {
                        first_fire_edge_seq = edge.map(|(seq, _)| seq);
                    }
                    net_session.predictor.push_input_with_edge(
                        seq,
                        continuous,
                        edge,
                        &environment,
                    );
                    if let (Some(before), Some(after)) = (
                        before.as_ref(),
                        net_session.predictor.predicted_object(),
                    ) {
                        if before.dynamics.collective_eff != after.dynamics.collective_eff
                            || before.pitch != after.pitch
                            || before.roll != after.roll
                            || before.yaw != after.yaw
                            || before.x != after.x
                            || before.z != after.z
                            || before.alt != after.alt
                        {
                            prediction_response_frames += 1;
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    step_error = Some(error);
                    break;
                }
            }
        }
        if step_error.is_some() {
            break;
        }

        // Match the interactive scheduling contract in the headless harness:
        // input publication/prediction is already complete for every quantum
        // in this presented batch, only then does nonblocking ingress run,
        // and queued inbound state is decoded/applied under the same bounded
        // display-thread budget. Deferred leftovers must still converge in
        // later quanta; the e2e assertions below monitor exactly that.
        match net_session.poll_network_report() {
            Ok(poll_report) => {
                network_udp_receive_us.push(poll_report.udp_micros);
                network_tcp_poll_us.push(poll_report.tcp_micros);
                network_udp_packets_total += u64::from(poll_report.udp_packets);
                network_udp_bytes_total += u64::from(poll_report.udp_bytes);
                network_udp_read_budget_frames += u64::from(poll_report.udp_read_budget_exhausted);
            }
            Err(error) => {
                step_error = Some(error);
                break;
            }
        }
        let pre_service_queues = net_session.client.queue_metrics();
        network_backlog_max = network_backlog_max.max(
            pre_service_queues.raw_len + pre_service_queues.decoded_len,
        );
        network_oldest_backlog_us_max = network_oldest_backlog_us_max.max(
            pre_service_queues
                .raw_oldest_age_us
                .max(pre_service_queues.decoded_oldest_age_us),
        );
        let service_report = match net_session.service_budgeted_for_quanta(&environment, batch) {
            Ok(report) => report,
            Err(error) => {
                step_error = Some(error);
                break;
            }
        };
        network_service_us.push(
            service_report.baseline_decode.micros
                + service_report.delta_decode.micros
                + service_report.baseline_apply_micros
                + service_report.delta_apply_micros
                + service_report.rebase_micros,
        );
        network_budget_exhausted_frames += u64::from(service_report.budget_exhausted);
        network_residual_backlog_max = network_residual_backlog_max.max(
            service_report.queues.raw_len + service_report.queues.decoded_len,
        );
        network_residual_oldest_backlog_us_max = network_residual_oldest_backlog_us_max.max(
            service_report
                .queues
                .raw_oldest_age_us
                .max(service_report.queues.decoded_oldest_age_us),
        );
        remote_interp_total += service_report.remote_interp_quanta;
        remote_extrap_total += service_report.remote_extrap_quanta;
        remote_hold_total += service_report.remote_hold_quanta;
        remote_update_gap_max = remote_update_gap_max.max(net_session.replica.quanta_since_fresh_tick());
        if net_session.replica.baseline_ready() {
            baseline_ready_frames += batch;
        }
        prediction_pending_max = prediction_pending_max.max(net_session.predictor.pending_input_count());
        if let Some(report) = net_session.last_reconcile {
            correction_distance_max = correction_distance_max.max(report.correction_distance);
        }
        // Surface the significant-correction attribution trace in headless
        // validation output as well; the interactive path drains the same
        // queue into the netplay log.
        for line in std::mem::take(&mut net_session.correction_trace) {
            eprintln!("{line}");
        }
        if first_fire_ack_frame.is_none() {
            if let (Some(edge_seq), Some(ack)) = (
                first_fire_edge_seq,
                net_session.client.input_ack(),
            ) {
                if ack.newest_edge_seq_applied >= edge_seq {
                    first_fire_ack_frame = Some(frames + batch - 1);
                    first_fire_ack_server_tick = Some(ack.server_tick);
                }
            }
        }
        if let Some(lane_state) = net_session.replica.lane(net_session.local_lane as u8) {
            let signature = (
                lane_state.selected_weapon,
                lane_state.current_target,
                lane_state.tracking_x,
                lane_state.tracking_z,
                lane_state.tracking_alt,
                lane_state.tracking_valid,
                lane_state.dynamics.desired_gun_azimuth,
                lane_state.dynamics.desired_gun_elevation,
                lane_state.dynamics.desired_rocket_pitch_offset,
                lane_state.dynamics.desired_rocket_yaw_offset,
            );
            if last_fire_control_signature.as_ref() != Some(&signature) {
                if last_fire_control_signature.is_some() {
                    if let Some(ack) = net_session.client.input_ack() {
                        fire_control_update_transport_lag_ticks.push(
                            ack.server_tick.saturating_sub(lane_state.server_tick),
                        );
                    }
                }
                last_fire_control_signature = Some(signature);
            }
        }

        // Rebuild after prediction and bounded state service so the sampled
        // world matches what this presented quantum would render.
        let presentation_events = crate::world_view::presentation_events_from_wire(
            &service_report.events,
        );
        session.mp_mission_view = Some(std::rc::Rc::new(crate::world_view::mission_view_from_replica(
            &net_session.replica,
            &net_session.predictor,
            net_session.local_lane as u8,
            session.mission_config.player_waypoints.clone(),
            session.mission_config.waypoint_capture_radius,
            session.mission_config.hover_hold_assist,
            session.mission_config.enhanced_rockets,
            session.mission_config.vehicle,
            session.mission_config.player_theater,
            presentation_events,
        )));
        if let Some(out) = framebuffer.as_mut() {
            // Validation-only presentation pass: advance the ordinary camera
            // tracker from the just-predicted ownship and render through the
            // same MissionView boundary as the windowed host. This keeps the
            // automated latency metric honest - it ends at framebuffer
            // completion rather than at a cheap presentation-struct rebuild.
            if let Some((player_id, player)) = session
                .mp_mission_view
                .as_ref()
                .and_then(|view| view.player_object())
                .map(|entry| (entry.id(), entry.object.clone()))
            {
                let mut player_snapshot = camera::ObjectSnapshot::from(&player);
                player_snapshot.table_index = player_id.index;
                player_snapshot.vertical_offset = session.player_vertical_center();
                player_snapshot.radius = session.player_radius_world();
                session.camera_system.update_tracking(&player_snapshot);
                let terrain = session.terrain.clone();
                let pose = session.camera_system.compute_pose(
                    &player_snapshot,
                    None,
                    None,
                    move |x, z| terrain.direct_height_world(x, z),
                );
                session.cam.x = pose.x;
                session.cam.z = pose.z;
                session.cam.alt = pose.alt;
                session.cam.angle = pose.yaw;
                session.cam.horizon = session.base_horizon;
                session.view = pose;
            }
            session.render(out);
            if !render_extra_delay.is_zero() {
                std::thread::sleep(render_extra_delay);
            }
        }
        for started in input_publish_started.drain(..) {
            input_to_presented_view_us.push(started.elapsed().as_micros() as u64);
        }
        if let Some(view) = session.mp_mission_view.as_ref() {
            let local_lane = net_session.local_lane as u32;
            let live_ordnance = view
                .objects
                .iter()
                .filter(|entry| entry.object.alive && entry.object.behavior.is_ordnance())
                .count();
            ordnance_seen = ordnance_seen.max(live_ordnance);
            if live_ordnance != 0 {
                first_ordnance_frame.get_or_insert(frames + batch - 1);
            }
            let first_live_local_ordnance = view
                .objects
                .iter()
                .find(|entry| {
                    entry.object.alive
                        && entry.object.behavior.is_ordnance()
                        && entry.ordnance_owner == Some(local_lane)
                });
            if let Some(entry) = first_live_local_ordnance {
                first_local_ordnance_frame.get_or_insert(frames + batch - 1);
                if first_local_ordnance_server_tick.is_none() {
                    first_local_ordnance_server_tick = net_session
                        .replica
                        .object_state(entry.index as u16)
                        .filter(|state| state.generation == entry.generation)
                        .map(|state| state.server_tick);
                }
                if first_local_ordnance_owner_slot.is_none() {
                    first_local_ordnance_owner_slot = Some(local_lane);
                }
            }
            if let Some(player) = view.player_object().map(|entry| &entry.object) {
                let dead = !player.alive || player.hull <= 0;
                if dead {
                    let since = *death_since_frame.get_or_insert_with(|| {
                        deaths_observed += 1;
                        frames
                    });
                    dead_frames_max = dead_frames_max.max(frames - since);
                } else if let Some(since) = death_since_frame.take() {
                    dead_frames_max = dead_frames_max.max(frames.saturating_sub(since));
                    if respawn_frame.is_none() {
                        respawn_frame = Some(frames);
                    }
                }
            }
        }
        frames += batch;
        if !net_session.active() {
            break;
        }
        let elapsed = quantum_start.elapsed();
        if elapsed < quantum {
            std::thread::sleep(quantum - elapsed);
        }
    }
    let final_network_queues = net_session.client.queue_metrics();
    net_session.disconnect();

    let final_view = session.mp_mission_view.clone();
    let local = final_view
        .as_ref()
        .and_then(|view| view.player_object())
        .map(|entry| entry.object.clone());
    let authoritative_lane = net_session.replica.lane(net_session.local_lane as u8).cloned();
    let authoritative_local_object = authoritative_lane
        .as_ref()
        .and_then(|lane| lane.object.to_object_id())
        .and_then(|id| net_session.replica.object_state(id.index as u16))
        .and_then(crate::replica::object_from_wire);
    let mut peers = Vec::new();
    for (lane, slot) in net_session.slot_lanes.iter().enumerate() {
        if *slot == net_session.client.accept.slot {
            continue;
        }
        let lane_state = net_session.replica.lane(lane as u8);
        let object = lane_state
            .and_then(|lane_state| lane_state.object.to_object_id())
            .and_then(|id| net_session.replica.object_state(id.index as u16))
            .and_then(crate::replica::object_from_wire);
        peers.push(serde_json::json!({
            "slot": slot,
            "lane": lane,
            "alive": object.as_ref().map(|player_object| player_object.alive).unwrap_or(false),
            "x": object.as_ref().map(|player_object| player_object.x).unwrap_or(0),
            "z": object.as_ref().map(|player_object| player_object.z).unwrap_or(0),
            "alt": object.as_ref().map(|player_object| player_object.alt).unwrap_or(0),
            "airborne": object.as_ref().map(|player_object| player_object.airborne()).unwrap_or(false),
            "rotor": lane_state
                .map(|lane_state| lane_state.dynamics.rotor_out)
                .unwrap_or(0),
            "fire_quanta": lane_state.map(|lane_state| lane_state.fire_quanta).unwrap_or(0),
        }));
    }
    let mut corrections = net_session.predictor.correction_samples().to_vec();
    corrections.sort_unstable();
    fire_control_update_transport_lag_ticks.sort_unstable();
    let fire_control_lag_percentile = |p: usize| -> u64 {
        if fire_control_update_transport_lag_ticks.is_empty() {
            0
        } else {
            fire_control_update_transport_lag_ticks
                [(fire_control_update_transport_lag_ticks.len() - 1) * p / 100]
        }
    };
    let percentile = |p: usize| -> i64 {
        if corrections.is_empty() {
            0
        } else {
            corrections[(corrections.len() - 1) * p / 100]
        }
    };
    let percentile_us = |values: &[u64], p: usize| -> u64 {
        if values.is_empty() {
            0
        } else {
            values[(values.len() - 1) * p / 100]
        }
    };
    input_to_presented_view_us.sort_unstable();
    presented_frame_interval_us.sort_unstable();
    network_service_us.sort_unstable();
    network_udp_receive_us.sort_unstable();
    network_tcp_poll_us.sort_unstable();
    let frames_over_25ms = presented_frame_interval_us
        .iter()
        .filter(|interval| **interval > 25_000)
        .count() as u64;
    let transport = net_session.client.transport_diagnostics;
    let replica_stats = &net_session.replica.stats;
    let ack = net_session.client.input_ack();
    let authoritative_local_json = serde_json::json!({
        "alive": authoritative_local_object.as_ref().map(|player_object| player_object.alive).unwrap_or(false),
        "x": authoritative_local_object.as_ref().map(|player_object| player_object.x).unwrap_or(0),
        "z": authoritative_local_object.as_ref().map(|player_object| player_object.z).unwrap_or(0),
        "alt": authoritative_local_object.as_ref().map(|player_object| player_object.alt).unwrap_or(0),
        "airborne": authoritative_local_object.as_ref().map(|player_object| player_object.airborne()).unwrap_or(false),
        "hull": authoritative_local_object.as_ref().map(|player_object| player_object.hull).unwrap_or(0),
        "rotor": authoritative_lane.as_ref().map(|lane| lane.dynamics.rotor_out).unwrap_or(0),
        "rotor_moving": authoritative_lane.as_ref().map(|lane| lane.dynamics.rotor_moving != 0).unwrap_or(false),
        "rotor_reversing": authoritative_lane.as_ref().map(|lane| lane.dynamics.rotor_reversing != 0).unwrap_or(false),
        "rotor_rail": authoritative_lane.as_ref().map(|lane| lane.dynamics.rotor_rail).unwrap_or(0),
    });
    let input_presented_metrics = serde_json::json!({
        "samples": input_to_presented_view_us.len(),
        "p50": percentile_us(&input_to_presented_view_us, 50),
        "p95": percentile_us(&input_to_presented_view_us, 95),
        "p99": percentile_us(&input_to_presented_view_us, 99),
        "max": input_to_presented_view_us.last().copied().unwrap_or(0),
    });
    let frame_interval_metrics = serde_json::json!({
        "samples": presented_frame_interval_us.len(),
        "p50": percentile_us(&presented_frame_interval_us, 50),
        "p95": percentile_us(&presented_frame_interval_us, 95),
        "p99": percentile_us(&presented_frame_interval_us, 99),
        "max": presented_frame_interval_us.last().copied().unwrap_or(0),
        "over_25ms": frames_over_25ms,
    });
    let network_service_metrics = serde_json::json!({
        "samples": network_service_us.len(),
        "p50": percentile_us(&network_service_us, 50),
        "p95": percentile_us(&network_service_us, 95),
        "p99": percentile_us(&network_service_us, 99),
        "max": network_service_us.last().copied().unwrap_or(0),
        "budget_exhausted_frames": network_budget_exhausted_frames,
        "ingress_backlog_max_packets": network_backlog_max,
        "ingress_oldest_backlog_us_max": network_oldest_backlog_us_max,
        "residual_backlog_max_packets": network_residual_backlog_max,
        "residual_oldest_backlog_us_max": network_residual_oldest_backlog_us_max,
        "remote_interp_quanta": remote_interp_total,
        "remote_extrap_quanta": remote_extrap_total,
        "remote_hold_quanta": remote_hold_total,
        "final_raw_backlog": final_network_queues.raw_len,
        "final_decoded_backlog": final_network_queues.decoded_len,
        "final_baseline_payload_backlog": final_network_queues.baseline_payload_len,
        "final_baseline_decoded_backlog": final_network_queues.decoded_baseline_len,
    });
    let network_ingress_metrics = serde_json::json!({
        "samples": network_udp_receive_us.len(),
        "udp_receive_us": {
            "p50": percentile_us(&network_udp_receive_us, 50),
            "p95": percentile_us(&network_udp_receive_us, 95),
            "p99": percentile_us(&network_udp_receive_us, 99),
            "max": network_udp_receive_us.last().copied().unwrap_or(0),
        },
        "tcp_poll_us": {
            "p50": percentile_us(&network_tcp_poll_us, 50),
            "p95": percentile_us(&network_tcp_poll_us, 95),
            "p99": percentile_us(&network_tcp_poll_us, 99),
            "max": network_tcp_poll_us.last().copied().unwrap_or(0),
        },
        "udp_packets_total": network_udp_packets_total,
        "udp_bytes_total": network_udp_bytes_total,
        "udp_read_budget_frames": network_udp_read_budget_frames,
    });
    let transport_metrics = serde_json::json!({
        "delta_queue_max": transport.delta_queue_max,
        "delta_queue_drops": transport.delta_queue_drops,
        "udp_raw_queue_max": transport.udp_raw_queue_max,
        "udp_raw_queue_drops": transport.udp_raw_queue_drops,
        "world_event_packet_drops": transport.world_event_packet_drops,
        "udp_read_budget_exhaustions": transport.udp_read_budget_exhaustions,
        "decode_budget_exhaustions": transport.decode_budget_exhaustions,
        "apply_budget_exhaustions": transport.apply_budget_exhaustions,
        "baseline_queue_max": transport.baseline_queue_max,
        "baseline_queue_drops": transport.baseline_queue_drops,
        "udp_tx_delay_max": transport.udp_tx_delay_max,
        "udp_rx_delay_max": transport.udp_rx_delay_max,
    });
    let replica_metrics = serde_json::json!({
        "baselines_applied": replica_stats.baselines_applied,
        "deltas_applied": replica_stats.deltas_applied,
        "duplicate_deltas": replica_stats.duplicate_deltas,
        "stale_deltas": replica_stats.stale_deltas,
        "update_sequence_gaps": replica_stats.update_sequence_gaps,
        "resync_requests": replica_stats.resync_requests,
        "events_applied": replica_stats.events_applied,
        "duplicate_events": replica_stats.duplicate_events,
        "object_entries": replica_stats.object_entries,
        "state_bytes": replica_stats.state_bytes,
        "delta_packets": replica_stats.delta_packets,
        "coherent_delta_packets": replica_stats.coherent_delta_packets,
        "coherent_delta_bytes": replica_stats.coherent_delta_bytes,
        "ordnance_priority_deltas": replica_stats.ordnance_priority_deltas,
        "ordnance_priority_delta_bytes": replica_stats.ordnance_priority_delta_bytes,
        "lane_priority_deltas": replica_stats.lane_priority_deltas,
        "lane_priority_delta_bytes": replica_stats.lane_priority_delta_bytes,
        "continuation_delta_packets": replica_stats.continuation_delta_packets,
        "continuation_delta_bytes": replica_stats.continuation_delta_bytes,
        "largest_delta_payload": replica_stats.largest_delta_payload,
        "remote_interp_quanta": replica_stats.remote_interp_quanta,
        "remote_extrap_quanta": replica_stats.remote_extrap_quanta,
        "remote_hold_quanta": replica_stats.remote_hold_quanta,
    });
    let input_ack_json = ack.map(|ack| serde_json::json!({
        "server_tick": ack.server_tick,
        "newest_input_seq_seen": ack.newest_input_seq_seen,
        "newest_edge_seq_applied": ack.newest_edge_seq_applied,
        "continuous_input_seq_applied": ack.continuous_input_seq_applied,
        "dropped_invalid_inputs": ack.dropped_invalid_inputs,
    }));
    let local_json = serde_json::json!({
        "alive": local.as_ref().map(|player_object| player_object.alive).unwrap_or(false),
        "x": local.as_ref().map(|player_object| player_object.x).unwrap_or(0),
        "z": local.as_ref().map(|player_object| player_object.z).unwrap_or(0),
        "alt": local.as_ref().map(|player_object| player_object.alt).unwrap_or(0),
        "airborne": local.as_ref().map(|player_object| player_object.airborne()).unwrap_or(false),
        "rotor": local.as_ref()
            .map(|player_object| player_object.dynamics.rotor_out)
            .unwrap_or(0),
        "hull": local.as_ref().map(|player_object| player_object.hull).unwrap_or(0),
        "fired_ticks": fired_ticks,
    });
    let mut report = serde_json::json!({
        "mission": stem,
        "lobby_id": net_session.client.accept.lobby_id,
        "slot": net_session.client.accept.slot,
        "local_lane": net_session.local_lane,
        "player_count": net_session.player_count(),
        "script": script,
        "frames": frames,
        "sim_tick": final_view.as_ref().map(|view| view.tick).unwrap_or(0),
        "server_tick": net_session.replica.newest_server_tick(),
        "rendered_headless": render_headless,
        "baseline_ready": net_session.replica.baseline_ready(),
        "baseline_ready_frames": baseline_ready_frames,
        "close_reason": net_session.close_reason,
        "mission_result": net_session.mission_result
            .map(|(tick, state)| serde_json::json!({"tick": tick, "state": state})),
        "lobby_reset": net_session.lobby_reset,
        "step_error": step_error,
        "prediction_response_frames": prediction_response_frames,
        "prediction_response_ratio": if frames == 0 { 0.0 } else { prediction_response_frames as f64 / f64::from(frames) },
        "deaths_observed": deaths_observed,
        "dead_frames_max": dead_frames_max,
        "respawn_frame": respawn_frame,
        "edge_records_published": edge_records_published,
        "prediction_pending_max": prediction_pending_max,
        "reconcile_count": corrections.len(),
        "correction_distance_p50": percentile(50),
        "correction_distance_p95": percentile(95),
        "correction_distance_p99": percentile(99),
        "correction_distance_max": correction_distance_max,
        "input_to_presented_view_us": input_presented_metrics,
        "presented_frame_interval_us": frame_interval_metrics,
        "transport": transport_metrics,
        "prediction_snaps": net_session.predictor.snap_count(),
        "remote_update_gap_max_ticks": remote_update_gap_max,
        "replica": replica_metrics,
        "input_ack": input_ack_json,
        "local": local_json,
        "authoritative_local": authoritative_local_json,
        "peers": peers,
        "ordnance_objects_seen": ordnance_seen,
        "mission_download_bytes": client_mission_bundle_len(&net_session),
    });
    report["first_fire_frame"] = serde_json::json!(first_fire_frame);
    report["first_fire_ack_frame"] = serde_json::json!(first_fire_ack_frame);
    report["first_fire_ack_server_tick"] = serde_json::json!(first_fire_ack_server_tick);
    report["first_ordnance_frame"] = serde_json::json!(first_ordnance_frame);
    report["first_local_ordnance_frame"] = serde_json::json!(first_local_ordnance_frame);
    report["first_local_ordnance_server_tick"] = serde_json::json!(first_local_ordnance_server_tick);
    report["first_local_ordnance_owner_slot"] = serde_json::json!(first_local_ordnance_owner_slot);
    report["ordnance_first_seen_lag_quanta"] = serde_json::json!(first_fire_frame
        .zip(first_local_ordnance_frame)
        .map(|(fire, ordnance)| ordnance.saturating_sub(fire)));
    report["any_ordnance_first_seen_lag_quanta"] = serde_json::json!(first_fire_frame
        .zip(first_ordnance_frame)
        .map(|(fire, ordnance)| ordnance.saturating_sub(fire)));
    report["fire_to_first_ack_lag_quanta"] = serde_json::json!(first_fire_frame
        .zip(first_fire_ack_frame)
        .map(|(fire, ack)| ack.saturating_sub(fire)));
    report["first_ack_to_ordnance_lag_quanta"] = serde_json::json!(first_fire_ack_frame
        .zip(first_local_ordnance_frame)
        .map(|(ack, ordnance)| ordnance.saturating_sub(ack)));
    report["ack_server_tick_to_ordnance_server_tick_lag"] = serde_json::json!(first_fire_ack_server_tick
        .zip(first_local_ordnance_server_tick)
        .map(|(ack, ordnance)| ordnance.saturating_sub(ack)));
    report["fire_control_update_transport_lag_ticks"] = serde_json::json!({
        "samples": fire_control_update_transport_lag_ticks.len(),
        "p50": fire_control_lag_percentile(50),
        "p95": fire_control_lag_percentile(95),
        "max": fire_control_update_transport_lag_ticks.last().copied().unwrap_or(0),
    });
    report["network_service"] = network_service_metrics;
    report["network_ingress"] = network_ingress_metrics;
    report["presented_quanta"] = serde_json::json!({
        "total": presented_quanta_total,
        "catchup_total": presented_catchup_quanta_total,
        "max_per_frame": presented_quanta_max,
    });
    report["render_extra_delay_ms"] = serde_json::json!(render_extra_delay.as_millis() as u64);
    report["prediction_pending_final"] = serde_json::json!(net_session.predictor.pending_input_count());
    report["rebase_skips"] = serde_json::json!(net_session.rebase_skips);
    report["correction_trace"] = serde_json::json!(net_session.correction_trace);
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    if let Some(path) = report_path {
        std::fs::write(path, &text).map_err(|e| format!("write report {path}: {e}"))?;
    }
    println!("{text}");
    match step_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// `--headless` multiplayer driver for automated validation. Runs the
/// scripted flight for `--max-frames` client input quanta and emits a JSON
/// report covering replication, prediction, transport, and peer-visibility
/// observations the tests assert on.
pub(crate) fn run_multiplayer_headless(
    assets: &mut cg_asset::Vfs,
    options: &crate::cli_config::ConnectOptions,
    script: &str,
    max_frames: u32,
    report_path: Option<&str>,
    render_headless: bool,
) -> Result<(), String> {
    let mut client = net_client::NetClient::connect_with_impairment(
        &options.addr,
        options.lobby_id,
        &options.name,
        &options.password,
        crate::cli_config::cli_net_impairment(),
    )?;
    client.set_ready(true)?;
    let start = wait_start_retrying(&mut client)?;
    // Resolve after START for the same reason as the windowed path: the
    // lobby's mission reference is live while waiting and may have been
    // swapped since JOIN.
    let bundle_names = install_mission_bundle(assets, &client)?;
    let stem = lobby_mission_stem(&client.accept.mission_ref, &bundle_names).ok_or_else(|| {
        format!(
            "cannot resolve mission stem for {}",
            client.accept.mission_ref
        )
    })?;
    let net_session = net_client::NetSession::new(client, &start);
    let (session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
        assets,
        &stem,
        320,
        200,
        None,
        net_session.player_count() as u32,
        net_session.local_lane,
        &net_session.modifiers,
    );
    run_thin_client_headless(
        session,
        net_session,
        &stem,
        script,
        max_frames,
        report_path,
        render_headless,
    )
}

fn client_mission_bundle_len(net_session: &net_client::NetSession) -> usize {
    net_session.client
        .mission_bundle
        .as_ref()
        .map(|bundle| bundle.len())
        .unwrap_or(0)
}

static NETPLAY_LOG_PATH: std::sync::OnceLock<Option<std::path::PathBuf>> =
    std::sync::OnceLock::new();

/// Configure the process-wide opt-in multiplayer diagnostic log. Passing
/// `None` leaves networked play silent, which is also the default when the
/// embedding executable never calls this hook.
pub(crate) fn configure_netplay_log(path: Option<std::path::PathBuf>) {
    let _ = NETPLAY_LOG_PATH.set(path);
}

/// Append one line to the explicitly selected netplay diagnostic log.
/// Multiplayer transport and replication forensics need to survive a windowed
/// session where stderr is not visible; failures to write are ignored because
/// diagnostics must never break the game.
fn netplay_log(line: &str) {
    use std::io::Write;
    let Some(Some(path)) = NETPLAY_LOG_PATH.get() else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_timing_accum_averages_and_resets_one_second_windows() {
        let mut accum = FrameTimingAccum::default();
        let start = std::time::Instant::now();
        let timing = |micros: u64| cg_shell::PresentedFrameTiming {
            advance: std::time::Duration::from_micros(micros),
            render: std::time::Duration::from_micros(micros * 2),
            gpu_world: std::time::Duration::from_micros(micros * 3),
            convert_upload: std::time::Duration::from_micros(micros * 4),
            present: std::time::Duration::from_micros(micros * 5),
            total: std::time::Duration::from_micros(micros * 6),
        };
        // Frames inside the first second only accumulate; no snapshot exists yet.
        accum.record_at(timing(100), start);
        accum.record_at(timing(300), start + std::time::Duration::from_millis(500));
        assert_eq!(accum.averaged_us, None);
        // Crossing the one-second boundary completes the window with the mean
        // of every accumulated frame, including the boundary frame itself.
        accum.record_at(timing(200), start + std::time::Duration::from_millis(1100));
        assert_eq!(
            accum.averaged_us,
            Some([200, 400, 600, 800, 1000, 1200]),
            "stage means over three frames of 100/300/200 micros"
        );
        // The next window starts empty and does not inherit the previous frames.
        accum.record_at(timing(50), start + std::time::Duration::from_millis(1200));
        assert_eq!(
            accum.averaged_us,
            Some([200, 400, 600, 800, 1000, 1200]),
            "the completed snapshot stays on screen until the next window completes"
        );
        accum.record_at(timing(150), start + std::time::Duration::from_millis(2300));
        assert_eq!(accum.averaged_us, Some([100, 200, 300, 400, 500, 600]));
    }

    #[test]
    fn spectator_teammate_camera_waits_for_terminal_crash_spin() {
        let low_wreck = camera::DEATH_CINEMATIC_SPIN_AGL - 1;
        assert!(!spectator_teammate_camera_active(
            true, true, false, low_wreck, camera::DEATH_CINEMATIC_SPIN_MIN_TICKS,
        ));
        assert!(spectator_teammate_camera_active(
            true, true, false, low_wreck, camera::DEATH_CINEMATIC_SPIN_MIN_TICKS + 1,
        ));
        assert!(!spectator_teammate_camera_active(
            true,
            true,
            false,
            camera::DEATH_CINEMATIC_SPIN_AGL,
            camera::DEATH_CINEMATIC_SPIN_MIN_TICKS + 1,
        ));
        assert!(!spectator_teammate_camera_active(
            true, false, false, low_wreck, camera::DEATH_CINEMATIC_SPIN_MIN_TICKS + 1,
        ));
        assert!(!spectator_teammate_camera_active(
            true, true, true, low_wreck, camera::DEATH_CINEMATIC_SPIN_MIN_TICKS + 1,
        ));
        assert!(!spectator_teammate_camera_active(
            false, true, false, low_wreck, camera::DEATH_CINEMATIC_SPIN_MIN_TICKS + 1,
        ));
    }

    #[test]
    fn cheat_phrase_table_is_fixed_exact_match_set() {
        assert_eq!(
            oracle_cheat_phrase("fixme"),
            Some((1, "Cheat - Fix Damage!"))
        );
        assert_eq!(oracle_cheat_phrase("loadme"), Some((2, "Cheat - Reload!")));
        assert_eq!(
            oracle_cheat_phrase("pigsoink"),
            Some((3, "Cheat - Maximum Overkill!"))
        );
        assert_eq!(
            oracle_cheat_phrase("ubbercow"),
            Some((4, "Cheat - Freeze Time!"))
        );
        assert_eq!(
            oracle_cheat_phrase("imarat"),
            Some((5, "Cheat - Invisible!"))
        );
        assert_eq!(
            oracle_cheat_phrase("harmony"),
            Some((6, "Cheat - GPS Hellfires!"))
        );
        assert_eq!(oracle_cheat_phrase("6969"), Some((7, "Cheat - Mercenary!")));
        assert_eq!(
            oracle_cheat_phrase("cheat=mercenary"),
            Some((7, "Cheat - Mercenary!"))
        );
        assert_eq!(oracle_cheat_phrase("fixme "), None);
        assert_eq!(oracle_cheat_phrase("god"), None);
    }

    #[test]
    fn cheat_keys_use_scan_ascii_shifted_rows() {
        assert_eq!(cheat_key_ascii(cg_shell::Key::KeyF, false), Some(b'f'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::KeyF, true), Some(b'F'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::Digit6, false), Some(b'6'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::Digit6, true), Some(b'^'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::Digit1, true), Some(b'!'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::Equal, false), Some(b'='));
        assert_eq!(cheat_key_ascii(cg_shell::Key::Equal, true), Some(b'+'));
        assert_eq!(cheat_key_ascii(cg_shell::Key::ArrowLeft, false), None);
    }

    /// Camera-snapshot tests build sessions out of the retail archive; the
    /// object bindings under test do not exist without `Cgold.pff`.
    #[cfg(feature = "asset-tests")]
    fn asset_vfs() -> Option<cg_asset::Vfs> {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return None;
        }
        Some(crate::asset_stack::build_vfs(archive.to_str().unwrap()))
    }

    #[cfg(feature = "asset-tests")]
    fn empty_input() -> InputState {
        InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    #[cfg(feature = "asset-tests")]
    fn pad_input(buttons: u64) -> InputState {
        InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons,
                button_events: buttons,
                ..Default::default()
            },
            ..empty_input()
        }
    }

    #[cfg(feature = "asset-tests")]
    fn key_input(pressed: &[cg_shell::Key]) -> InputState {
        InputState {
            pressed: pressed.to_vec(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    /// End-to-end player ground vehicle proof (player-ground-vehicles spec
    /// §6 stages 1-3 through the host): a BRDM selection constructs a live
    /// session through the platform-aware builder, the vehicle spawns as a
    /// ground object on the terrain, the arrow-key driving channel moves
    /// it, and the camera opens on the external chase view with no cockpit.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn ground_brdm_session_spawns_and_drives_forward() {
        let Some(mut vfs) = asset_vfs() else { return };
        let platform = cg_core::PlayerPlatform::Ground(
            cg_vehicles::resolve_profile("brdm").expect("brdm roster profile"),
        );
        let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
            &mut vfs, "C1M1", 32, 20, None, platform,
        );
        let player_id = session.sim.player.expect("ground session has a player object");
        let start = session
            .sim
            .objects
            .get(player_id)
            .map(|object| (object.x, object.z, object.alt, object.behavior))
            .expect("player object in arena");
        assert_eq!(
            start.3,
            cg_core::object::Behavior::Vehicle,
            "ground player spawns with vehicle behavior, not helicopter"
        );
        assert_eq!(session.camera_system.mode(), camera::MODE_CHASE);
        // Ten seconds of held forward throttle: the wheeled chassis must
        // cover meaningful ground along the terrain.
        let drive = key_input(&[cg_shell::Key::ArrowUp]);
        for _ in 0..600 {
            session.advance(&drive);
        }
        let end = session
            .sim
            .objects
            .get(player_id)
            .map(|object| (object.x, object.z, object.alt))
            .expect("player object survives the drive");
        let travelled = ((end.0 - start.0).pow(2) + (end.1 - start.1).pow(2)) as f64;
        assert!(
            travelled.sqrt() > 1_000.0,
            "brdm must drive forward under held throttle: start=({},{}), end=({},{}), dist^2={travelled}",
            start.0, start.1, end.0, end.1,
        );
    }

    /// Roster-wide spawn validation: every driveable ground vehicle must
    /// construct a live C1M1 session - model assembly loads, the object
    /// spawns with vehicle behavior, and the sim ticks without incident.
    /// This is the proof that each roster row's move verb, `.AI` record,
    /// and dead template line up with the real asset data.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn ground_roster_vehicles_all_spawn_in_live_sessions() {
        let Some(mut vfs) = asset_vfs() else { return };
        for spec in cg_vehicles::ROSTER {
            let platform = cg_core::PlayerPlatform::Ground((spec.profile)());
            let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
                &mut vfs, "C1M1", 32, 20, None, platform,
            );
            let player_id = session
                .sim
                .player
                .unwrap_or_else(|| panic!("{} session has a player object", spec.id));
            let behavior = session
                .sim
                .objects
                .get(player_id)
                .map(|object| object.behavior)
                .unwrap_or_else(|| panic!("{} player object in arena", spec.id));
            assert_eq!(
                behavior,
                cg_core::object::Behavior::Vehicle,
                "{} spawns as a ground vehicle",
                spec.id
            );
            for _ in 0..120 {
                session.advance(&empty_input());
            }
            assert!(
                session.sim.objects.get(player_id).is_some_and(|object| object.alive),
                "{} survives two seconds of live simulation",
                spec.id
            );
        }
    }

    /// Turret lock-follow through the real host chain: a BMP-2 session in
    /// C1M1 with a targetable vehicle ahead must servo the actual turret
    /// lanes toward the hull-relative bearing once the lock is installed,
    /// and the articulation state the renderer consumes must carry it.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn ground_bmp_turret_follows_locked_target_in_live_session() {
        let Some(mut vfs) = asset_vfs() else { return };
        let platform = cg_core::PlayerPlatform::Ground(
            cg_vehicles::resolve_profile("bmp2").expect("bmp2 roster profile"),
        );
        let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
            &mut vfs, "C1M1", 32, 20, None, platform,
        );
        let player_id = session.sim.player.expect("ground session has a player object");
        // Targetable enemy vehicle straight ahead of the player spawn.
        let (px, pz, palt) = {
            let player = session.sim.objects.get(player_id).unwrap();
            (player.x, player.z, player.alt)
        };
        let mut victim = cg_core::Object {
            generation: 0,
            alive: true,
            behavior: cg_core::object::Behavior::Vehicle,
            unit: None,
            x: px,
            z: pz.wrapping_sub(2_000_000),
            alt: palt,
            flags: 0x43,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: Default::default(),
        };
        victim.unit = None;
        let victim_id = session.sim.objects.spawn(victim);
        session.sim.current_target = Some(victim_id);
        let idle = empty_input();
        for _ in 0..30 {
            session.advance(&idle);
        }
        let ai_state = session
            .sim
            .ground_ai_state(player_id)
            .expect("player ground ai lane");
        // The lock survives only if the scan/targeting chain keeps it. The
        // follow invariant is geometry-independent: desired turret yaw is
        // the target bearing minus hull yaw.
        assert!(
            session.sim.current_target == Some(victim_id),
            "the lock must survive the live targeting chain"
        );
        // Geometry-independent invariant: yawing the hull by a quarter
        // turn must swing the hull-relative desired turret yaw back by the
        // same angle so the turret keeps pointing at the locked victim.
        let before = ai_state.desired_turret_yaw;
        let rotation = cg_mission::oracle_angle_degrees(90);
        session.sim.objects.get_mut(player_id).unwrap().yaw =
            session.sim.objects.get(player_id).unwrap().yaw.wrapping_add(rotation);
        session.advance(&idle);
        let after = session
            .sim
            .ground_ai_state(player_id)
            .expect("player ground ai lane")
            .desired_turret_yaw;
        let swing = (after as i32).wrapping_sub(before as i32);
        let expected_swing = (rotation as i32).wrapping_neg();
        let error = swing.wrapping_sub(expected_swing);
        assert!(
            error.unsigned_abs() < cg_mission::oracle_angle_degrees(5),
            "hull rotation counter-rotates the follow solution: before={before:#x} after={after:#x} swing={swing:#x} expected {expected_swing:#x}"
        );
        // The servoed actual lanes chase the desired lanes: after settling,
        // actual turret yaw sits near desired - this is the lane the
        // renderer articulates from.
        for _ in 0..120 {
            session.advance(&idle);
        }
        let settled = session.sim.ground_ai_state(player_id).unwrap();
        let chase_error = (settled.actual_turret_yaw as i32).wrapping_sub(settled.desired_turret_yaw as i32);
        assert!(
            chase_error.unsigned_abs() < cg_mission::oracle_angle_degrees(3),
            "actual turret yaw tracks desired: actual={:#x} desired={:#x}",
            settled.actual_turret_yaw,
            settled.desired_turret_yaw,
        );
        assert!(
            settled.actual_turret_yaw != 0 || settled.desired_turret_yaw == 0,
            "the follow leaves a nonzero articulation lane for a non-centered lock"
        );
    }

    /// Rocket lock-on regression through the real asset chain: the 2S6M's
    /// 3DO gun part ships a corrupt attachment table (the oracle never
    /// consumed it), which the barrel-tip fallback once chained into the
    /// fire-control muzzle reference - throwing the height reference tens
    /// of feet low and cranking the locked rocket aim sky-high. With a
    /// victim at cannon range on level ground the rocket solution must
    /// settle within a few degrees of flat: rockets fly flat and carry no
    /// ballistic lob.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn ground_2s6m_locked_rockets_aim_flat_in_live_session() {
        let Some(mut vfs) = asset_vfs() else { return };
        let platform = cg_core::PlayerPlatform::Ground(
            cg_vehicles::resolve_profile("2s6m").expect("2s6m roster profile"),
        );
        let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
            &mut vfs, "C1M1", 32, 20, None, platform,
        );
        let player_id = session.sim.player.expect("ground session has a player object");
        let (px, pz, palt) = {
            let player = session.sim.objects.get(player_id).unwrap();
            (player.x, player.z, player.alt)
        };
        let mut victim = cg_core::Object {
            generation: 0,
            alive: true,
            behavior: cg_core::object::Behavior::Vehicle,
            unit: None,
            x: px,
            z: pz.wrapping_sub(i64::from(cg_mission::position_units_for_feet(600))),
            alt: palt,
            flags: 0x42,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: Default::default(),
        };
        victim.unit = None;
        let victim_id = session.sim.objects.spawn(victim);
        session.sim.current_target = Some(victim_id);
        session.sim.selected_weapon = cg_core::WeaponSlot::Rockets;
        session.sim.weapons.rockets = 40;
        let idle = empty_input();
        for _ in 0..400 {
            session.advance(&idle);
        }
        assert!(
            session.sim.current_target == Some(victim_id),
            "the lock must survive the live targeting chain"
        );
        let settled = session.sim.ground_ai_state(player_id).unwrap();
        let limit = cg_mission::oracle_angle_degrees(3) as i32;
        assert!(
            (settled.actual_turret_pitch as i32).unsigned_abs() < limit as u32,
            "rocket lock-on settles within 3 degrees of flat, got {:#x} ({:.2} deg)",
            settled.actual_turret_pitch,
            settled.actual_turret_pitch as f64 * 360.0 / 4_294_967_296.0,
        );
    }

    /// Steering articulation lane: the player wheeled servo writes the
    /// actual-turn lane the TIRE/WTNK plots consume, so steering input in
    /// a live session must produce a nonzero lane for the renderer.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn ground_brdm_steering_lane_populates_in_live_session() {
        let Some(mut vfs) = asset_vfs() else { return };
        let platform = cg_core::PlayerPlatform::Ground(
            cg_vehicles::resolve_profile("brdm").expect("brdm roster profile"),
        );
        let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
            &mut vfs, "C1M1", 32, 20, None, platform,
        );
        let player_id = session.sim.player.expect("ground session has a player object");
        let steer = key_input(&[cg_shell::Key::ArrowUp, cg_shell::Key::ArrowLeft]);
        for _ in 0..120 {
            session.advance(&steer);
        }
        let ai_state = session.sim.ground_ai_state(player_id).expect("player ground ai lane");
        assert!(
            ai_state.steering_angle() != 0,
            "held steering populates the articulation lane: steering_angle={:#x}",
            ai_state.steering_angle(),
        );
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn gamepad_start_opens_bar0_and_menu_accept_back_close_it() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        assert!(!session.pause_open());

        session.advance(&pad_input(gpb::START));
        assert!(session.pause_open(), "Start opens BAR0 like Escape");

        // The first A enters BAR0's remembered Game row; the second
        // activates its Exit Menu token.
        session.advance(&pad_input(gpb::SOUTH));
        assert!(session.pause_open(), "A enters the dropped submenu");
        session.advance(&pad_input(gpb::SOUTH));
        assert!(
            !session.pause_open(),
            "A activates BAR0's initially highlighted Exit Menu row"
        );

        session.advance(&pad_input(gpb::START));
        assert!(session.pause_open());
        session.advance(&pad_input(gpb::EAST));
        assert!(!session.pause_open(), "B backs out of BAR0 like Escape");
    }

    #[test]
    fn mission_prompt_labels_follow_configured_keyboard_and_pad_bindings() {
        let mut keybinds = Keybinds::defaults();
        keybinds.set_keys(DEBRIEF_EXIT, &["X"]);
        assert_eq!(prompt_key_label(&keybinds, DEBRIEF_EXIT, "2"), "X");

        keybinds.set_keys(DEBRIEF_EXIT, &["2", "gamepad:west"]);
        assert_eq!(prompt_pad_hint(&keybinds, DEBRIEF_EXIT), " (X)");
        keybinds.set_keys(DEBRIEF_EXIT, &["2"]);
        assert_eq!(prompt_pad_hint(&keybinds, DEBRIEF_EXIT), "");
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn gamepad_select_toggles_sim_freeze() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        assert!(!session.sim_frozen);

        session.advance(&pad_input(gpb::BACK));
        assert!(session.sim_frozen, "Select pauses like Pause/Break");
        assert!(!session.pause_open(), "pause opens no menu chrome");

        session.advance(&pad_input(gpb::BACK));
        assert!(!session.sim_frozen, "the next Select edge resumes");
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn gamepad_end_and_debrief_buttons_drive_mission_end_flow() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        session
            .end_flow
            .observe_terminal(MissionEndKind::Win, session.sim.tick);

        session.advance(&pad_input(gpb::SOUTH));
        assert!(
            session.end_flow.in_debrief(),
            "A advances the objective banner like the mission-end key"
        );
        session.advance(&pad_input(gpb::SOUTH));
        assert_eq!(session.end_flow.take_command(), MissionEndCommand::Restart);
        session.advance(&pad_input(gpb::EAST));
        assert_eq!(session.end_flow.take_command(), MissionEndCommand::Exit);
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn gamepad_dpad_left_toggles_target_priority_mode() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        // Retail live play starts in TM priority mode; the pad edge runs the
        // same Q-key toggle transition the keyboard `target_mode_toggle`
        // action feeds.
        assert!(session.sim.tm_priority_mode);

        session.advance(&pad_input(gpb::DPAD_LEFT));
        assert!(
            !session.sim.tm_priority_mode,
            "D-pad left drops TRGT PRIORITY like the Q key"
        );
        session.advance(&pad_input(gpb::DPAD_LEFT));
        assert!(
            session.sim.tm_priority_mode,
            "the next D-pad left edge restores TRGT PRIORITY"
        );
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn gamepad_bumpers_step_the_view_cycle() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        // The compiled default cycle is 0,1,5,17,4: forward cockpit, full
        // screen, chase, external front, fly-by.
        assert_eq!(session.camera_system.mode(), camera::MODE_FORWARD_COCKPIT);

        session.advance(&pad_input(gpb::RIGHT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_FULL_SCREEN);
        session.advance(&pad_input(gpb::RIGHT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_CHASE);
        session.advance(&pad_input(gpb::LEFT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_FULL_SCREEN);

        // Stepping backward out of the head wraps to the tail entry.
        session.camera_system.select_mode(camera::MODE_FORWARD_COCKPIT);
        session.advance(&pad_input(gpb::LEFT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_FLYBY);

        // A mode outside the list re-enters at the head stepping forward.
        session.camera_system.select_mode(camera::MODE_LETTERBOX);
        session.advance(&pad_input(gpb::RIGHT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_FORWARD_COCKPIT);
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn view_cycle_expands_team_mate_modes_into_roster_stops() {
        use cg_shell::gamepad_button as gpb;
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        let Some(wingman_id) = session.operative_wingman_id() else {
            eprintln!("skipping: C1M1 registered no wingman object");
            return;
        };
        // List the team-mate view between two ordinary modes. With a single
        // team-mate candidate the mode is exactly one stop in each direction.
        session.view_cycle = vec![
            camera::MODE_FORWARD_COCKPIT,
            camera::MODE_TEAM_MATE,
            camera::MODE_CHASE,
        ];

        session.advance(&pad_input(gpb::RIGHT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_TEAM_MATE);
        assert_eq!(session.selected_teammate_id(), Some(wingman_id));

        // The roster holds one candidate, so the next forward step leaves
        // the team-mate mode rather than re-selecting it.
        session.advance(&pad_input(gpb::RIGHT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_CHASE);

        // Stepping backward re-enters the team-mate mode at the roster tail
        // - here the same single wingman candidate.
        session.advance(&pad_input(gpb::LEFT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_TEAM_MATE);
        assert_eq!(session.selected_teammate_id(), Some(wingman_id));
        session.advance(&pad_input(gpb::LEFT_BUMPER));
        assert_eq!(session.camera_system.mode(), camera::MODE_FORWARD_COCKPIT);
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn camera_snapshots_carry_the_type_radius_and_eye_offset() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        // The enemy-view pullback reads the authored per-object radius
        // (`edi*4+0x445ae0`); the snapshot must not hand it a zero floor.
        let binding = session.object_models.first().expect("mission objects");
        let snapshot = session
            .camera_object_snapshot(binding.id)
            .expect("binding object exists");
        assert!(
            snapshot.radius > 0,
            "snapshot radius mirrors the object array"
        );
        // PLAYER.AI supplies the player's own +0x94 offset and radius, which
        // feed the smoothed tracking altitude and external pullbacks.
        assert!(session.player_radius_world() > 0);
        assert!(session.player_vertical_center() != 0);
    }

    #[cfg(feature = "asset-tests")]
    #[test]
    fn team_mate_modes_track_the_operative_wingman_slot() {
        let Some(mut vfs) = asset_vfs() else { return };
        // Training missions may spawn no WING object; scan the campaign
        // roster until one registers.
        for stem in ["C1M1", "C1M2", "C1M3", "C1M4", "C1M5", "C1M6"] {
            let (mut session, _palette) = build_mission_session_sized(&mut vfs, stem, 32, 20);
            let Some(wingman_id) = session.operative_wingman_id() else {
                continue;
            };
            assert!(
                session.sim.objects.get(wingman_id).is_some(),
                "the operative wingman slot is a live object"
            );
            let wingman_pose = session
                .camera_object_snapshot(wingman_id)
                .expect("wingman snapshot");
            assert!(wingman_pose.radius > 0);
            let player = session
                .sim
                .objects
                .get(session.sim.player.expect("player"))
                .expect("player object");
            let player_pose = (player.x, player.z);
            let wingman_world = (wingman_pose.x, wingman_pose.z);
            // In F11 the camera rides the wingman's pose, not the player's.
            session.camera_system.select_mode(camera::MODE_TEAM_MATE);
            session.advance(&empty_input());
            let wingman_distance =
                (session.cam.x - wingman_world.0).abs() + (session.cam.z - wingman_world.1).abs();
            let player_distance =
                (session.cam.x - player_pose.0).abs() + (session.cam.z - player_pose.1).abs();
            assert!(
                wingman_distance <= player_distance || session.cam.angle == wingman_pose.yaw,
                "team-mate view follows the wingman slot, not the player"
            );
            return;
        }
        eprintln!("skipping: no campaign mission registered a wingman object");
    }

    /// Edge-input backlog contract: fire/scan/actuator edges accumulated
    /// across a publication stall are emitted exactly once by the first
    /// published record, and queued one-shot commands come out in FIFO
    /// order with end-of-mission jumping to the front.
    #[test]
    fn mp_input_backlog_accumulates_edges_exactly_once() {
        let mut backlog = InputBacklog::default();
        let edge = |fire: u8, gear: bool| {
            let mut generation = cg_core::OracleGenerationInput::default();
            generation.fire_events = fire;
            generation.gear_pulse = gear;
            generation
        };
        // Three stalled quanta: two fire presses in the first, one in the
        // third, and a gear pulse in the second.
        backlog.edges.absorb(&edge(2, false));
        backlog.edges.absorb(&edge(0, true));
        backlog.edges.absorb(&edge(1, false));
        assert_eq!(backlog.edges.fire_events, 3);
        assert!(backlog.edges.gear_pulse);
        // Publication consumes the accumulated state exactly once.
        backlog.edges.clear();
        assert_eq!(backlog.edges.fire_events, 0);
        assert!(!backlog.edges.gear_pulse);
        // Saturation honors the packed nibble width without wrapping.
        for _ in 0..20 {
            backlog.edges.absorb(&edge(1, false));
        }
        assert_eq!(backlog.edges.fire_events, 0x0f);
        // Command ordering: FIFO, with end-of-mission front-inserted.
        let wingman = cg_core::OracleSpecialCommand {
            tag: cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER,
            parameter: 2,
        };
        let altitude = cg_core::OracleSpecialCommand {
            tag: cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET,
            parameter: 100,
        };
        let end = cg_core::OracleSpecialCommand {
            tag: cg_core::OracleControlFrame::COMMAND_END_MISSION,
            parameter: 0,
        };
        let mut backlog = InputBacklog::default();
        backlog.push_command(wingman);
        backlog.push_command(altitude);
        assert_eq!(backlog.commands.pop_front(), Some(wingman));
        backlog.push_command(end);
        assert_eq!(backlog.commands.pop_front(), Some(end));
        assert_eq!(backlog.commands.pop_front(), Some(altitude));
        assert_eq!(backlog.commands.pop_front(), None);
    }

    /// Multiplayer construction/stepping contract: two sessions built for
    /// the same lobby with swapped local slots must stay digest-identical
    /// while each packs only its own lane's record. This is the client-side
    /// counterpart of the server simulation parity contract.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn multiplayer_sessions_swapped_local_slot_stay_digest_identical() {
        let Some(mut vfs_a) = asset_vfs() else { return };
        let Some(mut vfs_b) = asset_vfs() else { return };
        let default_modifiers = crate::net_client::LobbyModifiers::default();
        let (mut session_a, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_a,
            "C1M1",
            320,
            200,
            None,
            2,
            0,
            &default_modifiers,
        );
        let (mut session_b, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_b,
            "C1M1",
            320,
            200,
            None,
            2,
            1,
            &default_modifiers,
        );
        assert_eq!(session_a.sim.digest(), session_b.sim.digest(), "post-construction digests");
        for tick in 0..750u32 {
            let generation = scripted_generation("sortie", tick);
            let pack = |session: &MissionSession| {
                let tuning = session
                    .sim
                    .flight
                    .as_ref()
                    .map(|services| services.tuning)
                    .unwrap_or_else(cg_core::FlightTuning::oracle);
                let stress = session
                    .sim
                    .player
                    .and_then(|id| session.sim.objects.get(id))
                    .map(|player| player.dynamics.stress)
                    .unwrap_or(0);
                cg_core::pack_oracle_generation_control(
                    &generation,
                    tuning.flight_model,
                    &tuning.assists,
                    stress,
                )
                .bytes
            };
            let record_a = pack(&session_a); // client 0 produces its own lane's record
            let record_b = pack(&session_b); // client 1 produces its own
            session_a.sim.step_multiplayer(&[record_a, record_b]);
            session_b.sim.step_multiplayer(&[record_a, record_b]);
            if session_a.sim.digest() != session_b.sim.digest() {
                let mut diffs = Vec::new();
                for object_slot in 0..session_a.sim.objects.len() as u32 {
                    let (object_a, object_b) = (
                        session_a.sim.objects.get_index(object_slot),
                        session_b.sim.objects.get_index(object_slot),
                    );
                    match (object_a, object_b) {
                        (Some(object_a), Some(object_b)) => {
                            macro_rules! cmp_field {
                                ($($name:literal, $get:expr);* $(;)?) => {$(
                                    if $get(object_a) != $get(object_b) {
                                        diffs.push(format!(
                                            "obj{object_slot} {:?} {}: A={:?} B={:?}",
                                            object_a.behavior, $name, $get(object_a), $get(object_b)
                                        ));
                                    }
                                )*};
                            }
                            cmp_field!(
                                "alive", |object: &cg_core::Object| object.alive;
                                "x", |object: &cg_core::Object| object.x;
                                "z", |object: &cg_core::Object| object.z;
                                "alt", |object: &cg_core::Object| object.alt;
                                "vx", |object: &cg_core::Object| object.vx;
                                "vy", |object: &cg_core::Object| object.vy;
                                "vz", |object: &cg_core::Object| object.vz;
                                "pitch", |object: &cg_core::Object| object.pitch;
                                "yaw", |object: &cg_core::Object| object.yaw;
                                "roll", |object: &cg_core::Object| object.roll;
                                "rotor", |object: &cg_core::Object| object.rotor;
                                "age", |object: &cg_core::Object| object.age;
                                "flags", |object: &cg_core::Object| object.flags;
                                "damage", |object: &cg_core::Object| object.damage;
                                "hull", |object: &cg_core::Object| object.hull;
                                "rotor_rail", |object: &cg_core::Object| object.dynamics.rotor_rail;
                                "rotor_moving", |object: &cg_core::Object| object.dynamics.rotor_moving;
                                "collective_eff", |object: &cg_core::Object| object.dynamics.collective_eff;
                                "rotor_out", |object: &cg_core::Object| object.dynamics.rotor_out;
                                "ext_alt", |object: &cg_core::Object| object.dynamics.external_altitude_target;
                                "stress", |object: &cg_core::Object| object.dynamics.stress;
                            );
                        }
                        (slot_object_a, slot_object_b) if slot_object_a.is_some() != slot_object_b.is_some() => {
                            diffs.push(format!("obj{object_slot}: occupancy differs"));
                        }
                        _ => {}
                    }
                }
                let sections_a: std::collections::BTreeMap<_, _> = session_a
                    .sim
                    .debug_state_sections()
                    .into_iter()
                    .collect();
                let sections_b: std::collections::BTreeMap<_, _> = session_b
                    .sim
                    .debug_state_sections()
                    .into_iter()
                    .collect();
                for (name, hash_a) in &sections_a {
                    if let Some(hash_b) = sections_b.get(name) {
                        if hash_a != hash_b {
                            diffs.push(format!("section {name}: A={hash_a:#x} B={hash_b:#x}"));
                        }
                    }
                }
                for (lane, (lane_state_a, lane_state_b)) in session_a
                    .sim
                    .player_slots
                    .iter()
                    .zip(session_b.sim.player_slots.iter())
                    .enumerate()
                {
                    if lane_state_a.object != lane_state_b.object
                        || lane_state_a.current_target != lane_state_b.current_target
                        || format!("{:?}", lane_state_a.weapons)
                            != format!("{:?}", lane_state_b.weapons)
                    {
                        diffs.push(format!("lane{lane}: A.obj={:?} B.obj={:?} A.tgt={:?} B.tgt={:?} A.weap={:?} B.weap={:?}",
                            lane_state_a.object, lane_state_b.object, lane_state_a.current_target, lane_state_b.current_target, lane_state_a.weapons, lane_state_b.weapons));
                    }
                }
                for object_slot in 0..2u32 {
                    for (tag, sim) in [("A", &session_a.sim), ("B", &session_b.sim)] {
                        if let Some(object) = sim.objects.get_index(object_slot) {
                            eprintln!(
                                "{tag} obj{object_slot}: hull={} damage={} alt={:#x} vy={} rail={:#x} rotor_out={:#x} coll_eff={:#x} gear_ch={:#x} stress={}",
                                object.hull, object.damage, object.alt, object.vy,
                                object.dynamics.rotor_rail, object.dynamics.rotor_out,
                                object.dynamics.collective_eff, object.dynamics.gear_channel,
                                object.dynamics.stress
                            );
                        }
                    }
                }
                panic!(
                    "digest divergence at tick {tick}: records {record_a:02x?}/{record_b:02x?}\n{}",
                    diffs.join("\n")
                );
            }
        }
    }

    /// The same swapped-slot determinism contract under a non-stock lobby
    /// gameplay-tuning profile: both builders resolve the START-locked
    /// modifiers identically, so construction digests match each other,
    /// differ from the stock pair, and remain identical while stepping.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn multiplayer_sessions_with_gameplay_tuning_stay_digest_identical() {
        use cg_core::sim::{weapon_toggle, GameplayTuning, TuningSide};
        let Some(mut vfs_a) = asset_vfs() else { return };
        let Some(mut vfs_b) = asset_vfs() else { return };
        let Some(mut vfs_s) = asset_vfs() else { return };
        let Some(mut vfs_t) = asset_vfs() else { return };

        let mut tuning = GameplayTuning::stock();
        tuning.group_mut(TuningSide::Player).health_percent = 150;
        tuning.group_mut(TuningSide::Player).range_percent = 75;
        tuning.group_mut(TuningSide::Player).disabled_weapons = weapon_toggle::CANNON;
        tuning.group_mut(TuningSide::Enemies).health_percent = 50;
        tuning.group_mut(TuningSide::Enemies).ammo_percent = 0;
        let mut tuned_modifiers = crate::net_client::LobbyModifiers::default();
        tuned_modifiers.gameplay_tuning = Some(tuning.clone());

        let stock = crate::net_client::LobbyModifiers::default();
        let (stock_session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_s, "C1M1", 320, 200, None, 2, 0, &stock,
        );
        let stock_digest = stock_session.sim.digest();
        let (mut session_a, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_a,
            "C1M1",
            320,
            200,
            None,
            2,
            0,
            &tuned_modifiers,
        );
        let (mut session_b, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_b,
            "C1M1",
            320,
            200,
            None,
            2,
            1,
            &tuned_modifiers,
        );
        let (reference_session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs_t,
            "C1M1",
            320,
            200,
            None,
            2,
            0,
            &tuned_modifiers,
        );
        assert_eq!(
            session_a.sim.tuning, session_b.sim.tuning,
            "both peers must install the identical START-locked profile"
        );
        assert_eq!(
            session_a.sim.digest(),
            session_b.sim.digest(),
            "tuned post-construction digests"
        );
        assert_eq!(
            session_a.sim.digest(),
            reference_session.sim.digest(),
            "same slot/lobby must reproduce"
        );
        assert_ne!(
            session_a.sim.digest(),
            stock_digest,
            "non-stock tuning must change the simulation"
        );
        for tick in 0..400u32 {
            let generation = scripted_generation("sortie", tick);
            let pack = |session: &MissionSession| {
                let tuning = session
                    .sim
                    .flight
                    .as_ref()
                    .map(|services| services.tuning)
                    .unwrap_or_else(cg_core::FlightTuning::oracle);
                let stress = session
                    .sim
                    .player
                    .and_then(|id| session.sim.objects.get(id))
                    .map(|player| player.dynamics.stress)
                    .unwrap_or(0);
                cg_core::pack_oracle_generation_control(
                    &generation,
                    tuning.flight_model,
                    &tuning.assists,
                    stress,
                )
                .bytes
            };
            let record_a = pack(&session_a);
            let record_b = pack(&session_b);
            session_a.sim.step_multiplayer(&[record_a, record_b]);
            session_b.sim.step_multiplayer(&[record_a, record_b]);
            assert_eq!(
                session_a.sim.digest(),
                session_b.sim.digest(),
                "tuned multiplayer construction diverged at tick {tick}"
            );
        }
    }

    /// MissionView builder: occupied slots ascend in oracle table order,
    /// each entry carries the occupying object's generation, and handle
    /// resolution matches the sim arena exactly - including the strict
    /// generation-keyed entity rule a network replica relies on.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn mission_view_object_ordering_and_generation_identity() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        let view = MissionView::from_sim(&session.sim);

        let arena_count = session.sim.objects.iter_indexed().count();
        assert_eq!(
            view.objects.len(),
            arena_count,
            "the view copies exactly the occupied-slot population"
        );
        assert!(
            view.objects
                .windows(2)
                .all(|pair| pair[0].index < pair[1].index),
            "entries ascend by fixed oracle object-table slot"
        );
        for entry in &view.objects {
            assert_eq!(
                entry.generation, entry.object.generation,
                "entry generation is the occupying object's own"
            );
            let arena_object = session
                .sim
                .objects
                .get_index(entry.index)
                .expect("occupied slot resolves in the arena");
            assert_eq!(
                arena_object.x, entry.object.x,
                "slot {} object state matches the arena",
                entry.index
            );
            // Index-only resolution matches oracle `ObjectArena::get`.
            assert!(
                view.object_by_id(entry.id()).is_some(),
                "handle resolution mirrors the sim arena"
            );
            // Strict (index, generation) resolution accepts the current
            // generation and rejects a stale one.
            assert!(view.object_by_generation(entry.id()).is_some());
            let stale = cg_core::object::ObjectId {
                index: entry.index,
                generation: entry.generation.wrapping_add(1),
            };
            assert!(
                view.object_by_generation(stale).is_none(),
                "a recycled slot's stale generation is a different entity"
            );
            // Type/AI channels resolve per object exactly like the sim
            // accessors at snapshot time.
            assert_eq!(
                entry.ground_ai.is_some(),
                session.sim.ground_ai_state(entry.id()).is_some(),
                "ground AI channel parity at slot {}",
                entry.index
            );
            assert_eq!(
                entry.type_index,
                session.sim.object_type_index(entry.id()),
                "type-index parity at slot {}",
                entry.index
            );
        }
    }

    /// MissionView builder: the HUD/MFD lane state - weapons, targeting,
    /// memory slots, waypoints, objectives, kill stats, wingman lanes,
    /// wind/tick - is copied wholesale and matches the sim accessors the
    /// presentation previously read directly.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn mission_view_copies_hud_lane_state() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        // Advance a few ticks so the lanes carry post-spawn state rather
        // than constructor zeroes.
        for _ in 0..8 {
            session.advance(&empty_input());
        }
        let view = MissionView::from_sim(&session.sim);

        assert_eq!(view.tick, session.sim.tick);
        assert_eq!(view.mission_state, session.sim.mission_state);
        assert_eq!(view.player, session.sim.player);
        assert_eq!(view.selected_weapon, session.sim.selected_weapon);
        assert_eq!(view.current_target, session.sim.current_target);
        assert_eq!(view.previous_target, session.sim.previous_target);
        assert_eq!(view.tm_memory_mode, session.sim.tm_memory_mode);
        assert_eq!(view.tm_priority_mode, session.sim.tm_priority_mode);
        assert_eq!(view.weapons.cannon, session.sim.weapons.cannon);
        assert_eq!(view.weapons.hellfires, session.sim.weapons.hellfires);
        assert_eq!(
            view.target_memory.valid_count,
            session.sim.target_memory.valid_count
        );
        for (copied, direct) in view
            .target_memory
            .slots
            .iter()
            .zip(session.sim.target_memory.slots.iter())
        {
            assert_eq!(copied.id, direct.id, "memory slot object link parity");
            assert_eq!(copied.weight, direct.weight);
            assert_eq!(copied.position, direct.position);
            assert_eq!(copied.valid, direct.valid);
        }
        assert_eq!(view.player_waypoints, session.sim.player_waypoints);
        assert_eq!(view.active_waypoint, session.sim.active_waypoint);
        assert_eq!(view.highest_waypoint, session.sim.highest_waypoint);
        assert_eq!(view.stores_rail, session.sim.stores_rail);
        assert_eq!(view.efams, session.sim.efams);
        assert_eq!(view.wind.strength, session.sim.wind.strength);
        assert_eq!(
            view.objectives_remaining,
            session.sim.mission_objectives_remaining()
        );
        assert_eq!(
            view.objectives_destroyed,
            session.sim.mission_objectives_destroyed()
        );
        assert_eq!(view.last_wingman_order, session.sim.last_wingman_order());
        assert_eq!(
            view.wingman_handoff_target,
            session.sim.wingman_handoff_target_slot()
        );
        for unit in 0..64u32 {
            assert_eq!(
                view.objective_lane(cg_mission::UnitRef(unit)),
                session.sim.objective_lane(cg_mission::UnitRef(unit)),
                "objective lane {unit} parity"
            );
        }
        for slot in 0..10u32 {
            let copied = view.player_kill_stats[slot as usize];
            let direct = session.sim.player_kill_stats(slot);
            assert_eq!(
                copied.targets, direct.targets,
                "kill-stat lane {slot} parity"
            );
            assert_eq!(copied.deaths, direct.deaths);
            assert_eq!(copied.player_kills, direct.player_kills);
        }
        assert_eq!(view.local_player_slot, session.sim.local_player_slot);
        assert_eq!(view.player_slots.len(), session.sim.player_slots.len());
        // The tracking-position helper is gated on the current-target link
        // exactly like the sim export.
        assert_eq!(
            view.target_tracking_position(),
            session.sim.target_tracking_position()
        );
    }

    /// The death-camera latch is session-owned presentation state: two live
    /// sessions must not share it (the retired thread-local leaked latches
    /// across missions), a revived hull clears it on the next alive
    /// observation, and a rebuilt session starts clear.
    #[cfg(feature = "asset-tests")]
    #[test]
    fn player_dead_since_is_session_scoped_and_resets() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session_a, _palette_a) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        let (mut session_b, _palette_b) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        assert_eq!(session_a.player_dead_since, -1);
        assert_eq!(session_b.player_dead_since, -1);

        // Kill only session A's ownship; session B must stay alive-observant.
        let player_a = session_a.sim.player.expect("session A player");
        session_a
            .sim
            .objects
            .get_mut(player_a)
            .expect("session A player object")
            .hull = 0;
        session_a.advance(&empty_input());
        assert!(
            session_a.player_dead_since >= 0,
            "the dead hull latches the death-camera tick"
        );

        session_b.advance(&empty_input());
        assert_eq!(
            session_b.player_dead_since, -1,
            "a second live session never inherits the first session's death latch"
        );

        // Reviving the hull clears the latch on the next alive observation.
        session_a
            .sim
            .objects
            .get_mut(player_a)
            .expect("session A player object")
            .hull = 500;
        session_a.advance(&empty_input());
        assert_eq!(session_a.player_dead_since, -1);

        // A mission restart constructs a fresh session whose latch starts
        // clear - nothing can leak through the retired thread-local.
        let (restarted, _palette_r) = build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        assert_eq!(restarted.player_dead_since, -1);
    }

    /// The staged multiplayer session lives on `active_mp_session` for
    /// exactly one `advance_pointer_net` quantum. Outside that scope -
    /// including after mission end or a lobby reset - the slot is empty,
    /// so no stale transport state can leak into the next mission or
    /// quantum. (`NetSession` cannot be constructed in this module; the
    /// staging round-trip itself is covered by the windowed/e2e hosts.)
    #[cfg(feature = "asset-tests")]
    #[test]
    fn active_mp_session_slot_is_empty_outside_the_staged_quantum() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs,
            "C1M1",
            32,
            20,
            None,
            2,
            0,
            &crate::net_client::LobbyModifiers::default(),
        );
        assert!(session.active_mp_session.is_none());
        assert!(!mp_session_active(&session.active_mp_session));
        session.advance(&empty_input());
        assert!(session.active_mp_session.is_none());
        assert!(!mp_session_active(&session.active_mp_session));
    }
}
