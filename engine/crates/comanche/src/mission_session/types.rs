use super::*;

/// Host-level mission transitions requested by the BAR0 escape overlay.
/// The session cannot rebuild itself because mission construction needs the
/// asset source; menu and direct-mission hosts both consume these requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MissionHostRequest {
    /// BAR0 `RMIS`: rebuild the current mission at its current resolution.
    RestartMission,
    /// BAR0 `REVP`: rebuild the current mission and enter state-6 playback
    /// of the in-memory recording captured before the rebuild.
    PlaybackMission,
    /// BAR0 `EXIT`: terminate the game process's run loop immediately.
    ExitGame,
    /// BAR0 `DISC`: leave a networked session - the protocol EXIT frame is
    /// already on the wire; the host unwinds to wherever its flow dictates
    /// (frontend lobby for the menu shell, process exit for `--connect`).
    Disconnect,
    /// BAR5 `SMIS`: object-table bytes in exact oracle `.POS` writer form.
    /// The mission machine cannot know which loose-file/archive backend the
    /// host uses, so filesystem ownership remains outside the session.
    SaveMissionObjects(Vec<u8>),
    /// BAR5 `SWIN`: the oracle editor cheat also writes `b` into the active
    /// pilot's campaign grid. That image is host-owned persistence, so the
    /// session exposes the write instead of reaching across the boundary.
    MarkMissionBeaten,
    /// The lobby reset to `waiting` underneath a running mission (admin
    /// restart/stop/empty, or a server terminal reset while this client was
    /// mid-flight). The host unwinds to the lobby screen with the connection
    /// intact - rematch-ready - rather than disconnecting.
    LobbyReset,
}

/// Human-readable primary keyboard binding for prompt text. The fallback is
/// the oracle default used when an action has been unbound entirely.
pub(crate) fn prompt_key_label(keybinds: &Keybinds, action: &str, fallback: &str) -> String {
    keybinds
        .keys(action)
        .first()
        .cloned()
        .unwrap_or_else(|| fallback.to_string())
}

/// Parenthesized pad binding suffix for prompt text, empty when the action
/// carries no gamepad tokens. The mask comes from the unified binding
/// table: whatever gamepad elements the action lists are the inputs the
/// hint names.
pub(crate) fn prompt_pad_hint(keybinds: &Keybinds, action: &str) -> String {
    input::pad_button_hint(input::action_pad_mask(keybinds, action))
}

/// Select the world position anchoring the active TD box. CPU rendering
/// preserves the oracle's cached owner-target triple; GPU presentation uses
/// the live direct-lock position so the CPU-drawn overlay remains registered
/// with GPU-moving objects. TM-HOLD deliberately keeps last-known memory
/// positions in both renderers because that staleness is gameplay state.
pub(crate) fn hud_target_position_for_renderer(
    renderer_mode: RendererMode,
    tm_memory_mode: bool,
    cached: (i64, i64, i64),
    live: (i64, i64, i64),
) -> (i64, i64, i64) {
    if renderer_mode == RendererMode::Gpu && !tm_memory_mode {
        live
    } else {
        cached
    }
}

/// Edge-triggered input held until a packed generation is emitted. Counts
/// saturate only at the packed field width; every edge remains accounted for
/// exactly once. Continuous axes and absolute weapon/mode levels deliberately
/// are not stored here - they are sampled fresh at the generation boundary.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InputEdgeAccum {
    pub(crate) fire_events: u8,
    pub(crate) target_scan_events: u8,
    pub(crate) waypoint_events: u8,
    pub(crate) gear_pulse: bool,
    pub(crate) rotor_pulse: bool,
    pub(crate) stores_pulse: bool,
    pub(crate) target_break: bool,
    pub(crate) target_memory_scan: bool,
}

impl InputEdgeAccum {
    pub(crate) fn absorb(&mut self, generation: &cg_core::OracleGenerationInput) {
        self.fire_events = self
            .fire_events
            .saturating_add(generation.fire_events)
            .min(15);
        self.target_scan_events = self
            .target_scan_events
            .saturating_add(generation.target_scan_events)
            .min(15);
        self.waypoint_events = self
            .waypoint_events
            .saturating_add(generation.waypoint_events)
            .min(3);
        self.gear_pulse |= generation.gear_pulse;
        self.rotor_pulse |= generation.rotor_pulse;
        self.stores_pulse |= generation.stores_pulse;
        self.target_break |= generation.target_break;
        self.target_memory_scan |= generation.target_memory_scan;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Input-generation backlog owned by the mission input mapper. The packed
/// format carries one command per record, so commands generated inside one
/// generation form a FIFO; end-of-mission jumps the queue because it is the
/// terminal priority command in the ordinary mapper.
#[derive(Debug, Default)]
pub(crate) struct InputBacklog {
    pub(crate) edges: InputEdgeAccum,
    pub(crate) commands: std::collections::VecDeque<cg_core::OracleSpecialCommand>,
}

impl InputBacklog {
    pub(crate) fn push_command(&mut self, command: cg_core::OracleSpecialCommand) {
        if command.tag == cg_core::OracleControlFrame::COMMAND_END_MISSION {
            self.commands.push_front(command);
        } else {
            self.commands.push_back(command);
        }
    }
}

/// Immutable mission-load configuration copied out of the startup Sim at
/// session construction. In thin-client mode `self.sim` never
/// steps, so live authority state comes from `MissionView`/the predictor
/// while these construction-time values remain the static mission data
/// both modes share: route positions, the flight-assist derivation, the
/// mission wind vector, the enhanced-rocket flag, flight tuning, and the
/// lobby player-slot layout.
#[derive(Clone)]
pub(crate) struct MissionConfig {
    /// Player route waypoints in object/world units.
    pub(crate) player_waypoints: Vec<(i64, i64)>,
    /// Waypoint capture radius in world units.
    pub(crate) waypoint_capture_radius: i64,
    /// Hover-hold/Easy-flight-model assist fact derived from the mission
    /// flight tuning at load - the same derivation `MissionView` carries
    /// for HUD production.
    pub(crate) hover_hold_assist: bool,
    /// Mission flight tuning services snapshot (`None` without a
    /// helicopter flight model, matching the oracle-default fallback).
    pub(crate) flight_tuning: Option<cg_core::FlightTuning>,
    /// Mission-header wind vector state.
    pub(crate) wind: cg_mission::WindState,
    /// `[enhancements] enhanced_rockets` mission flag.
    pub(crate) enhanced_rockets: bool,
    /// Mission loadout capacity caps - static configuration consumed by
    /// weapon-availability gating.
    pub(crate) weapon_capacity: cg_core::WeaponStores,
    /// Lobby player-slot count frozen at construction; zero in
    /// single-player sessions.
    pub(crate) player_slot_count: usize,
    /// Player aircraft behavioral profile frozen at construction. Mirrors
    /// the sim's construction input for host-side prediction.
    pub(crate) vehicle: cg_core::VehicleProfile,
    /// Full player platform selection frozen at construction. Ground
    /// platforms switch input production, prediction, and presentation
    /// away from every helicopter-specific consumer of `vehicle`.
    pub(crate) platform: cg_core::PlayerPlatform,
    /// Theater selector for the player aircraft's byte-authored hardpoint
    /// attachment table.
    pub(crate) player_theater: cg_mission::Theater,
}

impl MissionConfig {
    pub(crate) fn from_sim(sim: &cg_core::Sim) -> Self {
        MissionConfig {
            player_waypoints: sim.player_waypoints.clone(),
            waypoint_capture_radius: sim.waypoint_capture_radius,
            hover_hold_assist: sim
                .flight
                .as_ref()
                .map(|services| {
                    services.tuning.assists.hover_hold
                        || services.tuning.flight_model == cg_core::FlightModel::Easy
                })
                .unwrap_or(false),
            flight_tuning: sim.flight.as_ref().map(|services| services.tuning),
            wind: sim.wind,
            enhanced_rockets: sim.enhanced_rockets,
            weapon_capacity: sim.weapon_capacity,
            player_slot_count: sim.player_slots.len(),
            vehicle: sim.player_vehicle,
            platform: sim.player_platform,
            player_theater: sim.player_theater,
        }
    }
}

/// Whether the host has staged a multiplayer session for this quantum. The
/// session owns the staged `NetSession` in `active_mp_session` for exactly
/// one `advance_pointer_net` call; outside that scope the slot is empty.
pub(crate) fn mp_session_active(mp_session: &Option<net_client::NetSession>) -> bool {
    mp_session.is_some()
}

/// Run `f` against the staged multiplayer session. The guard never escapes the
/// option's scope - the session's own state carries everything between ticks.
pub(crate) fn with_mp_session<R>(
    mp_session: &mut Option<net_client::NetSession>,
    callback: impl FnOnce(&mut net_client::NetSession) -> R,
) -> Option<R> {
    mp_session.as_mut().map(callback)
}

/// Stage `net` on `session` through the per-quantum slot for one
/// `advance_pointer` call and return it to the caller. This is the shared
/// staging every owning host uses - `DirectMissionHost` for `--connect`,
/// `GameApp` for the frontend lobby flow - so mission code only ever sees
/// the oracle's global-link shape regardless of which host drives the frame.
pub(crate) fn advance_pointer_net(
    session: &mut MissionSession,
    net: net_client::NetSession,
    input: &InputState,
    mouse: &cg_shell::MouseState,
) -> (net_client::NetSession, bool) {
    debug_assert!(session.active_mp_session.is_none());
    session.active_mp_session = Some(net);
    let running = session.advance_pointer(input, mouse);
    let net = session
        .active_mp_session
        .take()
        .expect("multiplayer session staged for one quantum");
    (net, running)
}

/// One trigger-channel `sound_play` row surfaced by the deterministic
/// replay path. Oracle serialized PLAY WAVs submit a raw SAMP pointer
/// (`sound_number` is null in the oracle capture), while the TEXT verb
/// plays the fixed numbered confirmation sample 0x29 through the same
/// oracle call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TriggerSoundRow {
    /// Serialized PLAY/PEND/SQUA WAV: audited by asset name.
    Serialized(String),
    /// Numbered-table sample submitted by a trigger action (the TEXT
    /// beep, oracle `sound_play(0x29, 0x6400, 0x10000)`).
    Numbered(u8),
}

/// Oracle team-handoff HUD branch: unavailable/down team mate is Not
/// Responding; an active mate branches on the sign of DAT_004a7d80.
pub(crate) fn team_link_state(
    team_state: cg_core::sim::WingmanTeamState,
    handoff_slot: i64,
) -> hud::TeamLinkState {
    match team_state {
        cg_core::sim::WingmanTeamState::Active => {
            if handoff_slot < 0 {
                hud::TeamLinkState::LinkReady
            } else {
                hud::TeamLinkState::LinkActive
            }
        }
        cg_core::sim::WingmanTeamState::Unavailable | cg_core::sim::WingmanTeamState::Down => {
            hud::TeamLinkState::NotResponding
        }
    }
}

pub(crate) fn cycle_volume_index(index: u8, forward: bool) -> u8 {
    let index = index.min(7);
    if forward {
        if index >= 7 {
            0
        } else {
            index + 1
        }
    } else if index == 0 {
        7
    } else {
        index - 1
    }
}

/// Oracle serialized trigger-voice ownership interval in mission ticks.
/// The oracle voice stays bound to DAT_00460d40 for roughly twice the
/// decoded WAV duration: the c1m4 oracle stream defers each queued PLAY
/// by 2x the sample length rounded to the next 32-tick evaluation
/// boundary (INST073's 99-tick decode occupied the channel through
/// evaluation 320, firing the next PLAY at 352). The doubled interval
/// reproduces that serialization deterministically without depending on
/// a wall-clock mixer.
pub(crate) fn serialized_voice_busy_ticks(duration_ticks: i64) -> i64 {
    duration_ticks.saturating_mul(2).max(1)
}

/// Frame-local presentation lookup state. The binding table is valid because
/// neither simulation objects nor render bindings mutate during one render pass.
pub(crate) struct PresentationFrameState<'a> {
    pub(crate) object_binding_lookup: &'a [usize],
    pub(crate) sensor_selection: mfd::SensorTadsSelection,
}
