// DTOs mirroring the cg-server REST/WS JSON contracts (spec §4.4/§5).

export interface SetupStatus {
  needs_password: boolean;
  assets_present: boolean;
  asset_dir: string | null;
  needs_setup: boolean;
}

export interface CatalogMission {
  stem: string;
  title: string;
  theater: string;
  weather: string;
  terrain_set: string;
  mission_type: number;
  source: string;
  placement_count: number;
  waypoint_count: number;
  /** `.MIS` header music field — playlist letter(s) resolving to `<first>.MPL`. */
  music: string;
}

export interface CatalogUnit {
  stem: string;
  move_verb: string;
  move_family: string;
  hit_points: number;
  object_class: number;
  category: string;
  display_name: string;
  collidable: boolean;
  projectile: boolean;
  good_team: boolean;
  bad_team: boolean;
  /** Turret/gun assembly part or fire-capable move routine. */
  armed: boolean;
}

export interface CatalogTerrain {
  stem: string;
  color_map: string;
  elevation_map: string;
  character_map: string | null;
  width: number;
  height: number;
}

export interface MissionInfo {
  id: string;
  stem: string;
  title: string;
  placements: number;
  mission_type: number;
  saved: boolean;
}

export interface Placement {
  id: number;
  type_index: number;
  unit_group: number;
  team_bits: number;
  route: number;
  control: number;
  x: number;
  z: number;
  alt: number;
  yaw: number;
  pitch: number;
  roll: number;
  tier: number;
}

export interface WaypointDoc { name: string; x: number; y: number }
export interface NpcRouteDoc { letter: string; points: [number, number][] }
export interface WindDoc { start: number; stop: number; heading: number; speed: number }

export interface HeaderDoc {
  terrain_camo: string;
  color_map: string;
  elevation_map: string;
  character_map: string;
  char_displacement: string;
  char_shader: string;
  char_color: string;
  cloud_layer: string;
  sky_gradient: string;
  sun_object: string;
  star_field: string;
  sun_slope: number;
  lowest_elevation: number;
  cloud_layer_feet: number;
  terrain_scale_bits: number;
  gamma: number;
  saturation: number;
  rgb: [number, number, number];
  cannon_rounds: number;
  rockets: number;
  stingers: number;
  hellfire: number;
  artillery: number;
  wingmen: number;
  sidewinders: number;
  line_of_sight: number;
  show_efams: boolean;
  music: string;
  mission_type: number;
  copilot: number;
  ideal_altitude: number;
  magic_pal: number;
  obj_weight: number;
  snowfall: number;
  fixed_loadout_suppression: number;
}

export interface MissionDocument {
  stem: string;
  title: string;
  header: HeaderDoc;
  ai_types: string[];
  placements: Placement[];
  trailing_separators: number;
  player_waypoints: WaypointDoc[];
  npc_routes: NpcRouteDoc[];
  wind_segments: WindDoc[];
  trigger_sections: string[][];
  briefing: { loading_text: string[]; rm_text: Record<string, string> };
  overview: Record<string, unknown> & { objectives?: string[] };
  next_placement_id: number;
  /** Retail mission stem whose `<STEM>_PAL.PCX` master palette this
   *  mission inherits; unset keeps the terrain color-map fallback. */
  palette_stem?: string | null;
}

export interface EditDiff {
  op: string;
  placement_ids: number[];
  summary: string;
  detail: unknown;
}

export interface ValidationIssue {
  severity: string;
  code: string;
  message: string;
  placement_id?: number;
}

export interface ValidationReport {
  ok: boolean;
  errors: number;
  warnings: number;
  issues: ValidationIssue[];
  sim_smoke?: {
    ticks_run: number;
    objects_spawned: number;
    spawn_failures: number;
    player_spawned: boolean;
    final_object_count: number;
    digest: number;
    mission_state: number;
    panic: string | null;
  } | null;
}

/** One tuning group's wire shape (`modifiers.tuning.<side>`): bounded
 *  25-step percentages (100 = stock; ammo also accepts 0) and the list of
 *  DISABLED weapon-category tokens. */
export interface TuningGroup {
  health: number;
  range: number;
  ammo: number;
  weapons: string[];
}

export interface GameplayTuning {
  player: TuningGroup;
  allies: TuningGroup;
  enemies: TuningGroup;
  /** Percentage of initial hostile mission placements spawned (25-400). */
  enemy_count: number;
}

export interface RosterEntry {
  slot: number;
  name: string;
  ready: boolean;
  /** Whether the player acknowledged the lobby's current mission hash. */
  mission_synced?: boolean;
  mission_sync_error?: string;
}

/** Latest authoritative player-helicopter position sample. `x`, `z`, and
 *  `alt` are the oracle's wrapping low-dword fixed-point object-position
 *  lanes (`cell = pos >> 19`); `yaw` is the u32 full-circle angle. */
export interface LobbyPlayerPosition {
  slot: number;
  x: number;
  z: number;
  alt: number;
  yaw: number;
  /** Oracle velocity lanes — the moving-map velocity-vector strokes. */
  vx?: number;
  vz?: number;
  /** Registered `.AI` object class — retail map glyph is `class + 1`. */
  class?: number;
  alive: boolean;
}

export interface LobbyKillFeedEntry {
  tick: number;
  /** Lobby seat slot when the victim is a player lane; null/absent for AI
   *  objects. */
  victim_player?: number | null;
  /** Lobby seat slot when the attacker is a player lane; null/absent for
   *  AI objects and suicide/self damage. */
  attacker_player?: number | null;
  /** Mission type-table index of the victim at destruction — resolves to
   *  a display name through the mission document's `.AI` type list. */
  victim_type_index: number;
  /** Victim instance flags at fatal damage (team/priority scanner bits). */
  victim_flags: number;
  /** Attacker resolved to a registered wingman object — display as
   *  "Griffin 2-7" rather than a generic AI label. */
  attacker_wingman?: boolean;
  /** Victim is a registered wingman object. */
  victim_wingman?: boolean;
}

export interface LobbyEntityPosition {
  /** Oracle object-table slot — the merge key for delta updates. */
  id: number;
  x: number;
  z: number;
  alt: number;
  yaw: number;
  /** Oracle velocity lanes — the moving-map velocity-vector strokes. */
  vx?: number;
  vz?: number;
  /** Registered `.AI` object class — retail map glyph is `class + 1`. */
  class?: number;
  kind: string;
  /** `blue` friendly / `red` enemy / `neutral`. */
  team: string;
  alive: boolean;
}

export interface LobbyState {
  lobby_id: number;
  name: string;
  mode: string;
  state: string;
  min_players: number;
  max_players: number;
  password: boolean;
  mission_ref: string;
  mission_sha256?: string;
  mission_size?: number;
  roster: RosterEntry[];
  /** Latest live player positions while the epoch is running; empty or
   *  absent before the first sample and after the epoch resets. */
  positions?: LobbyPlayerPosition[];
  /** Latest live non-player entity states (aircraft, vehicles, ordnance)
   *  while the epoch is running; merged from the server's delta stream. */
  entities?: LobbyEntityPosition[];
  /** Rolling kill feed while the epoch is running; newest entries last,
   *  capped server-side. Cleared when the epoch resets. */
  kill_feed?: LobbyKillFeedEntry[];
  /** Server→client frames dropped at a saturated per-player queue —
   *  the slow-client backpressure signal. */
  outbound_drops?: number;
  /** Simulation authority locked at creation. Always `"modern"`; the value
   *  remains explicit for protocol consumers. */
  sync_mode?: string;
  /** Latest modern-epoch health telemetry: input validation/reordering
   *  counters, resync traffic, packet/byte volumes, and tick overruns.
   *  Refreshed while an epoch runs and retained after it ends. */
  modern_stats?: {
    tick: number;
    journal_rows: number;
    pending_inputs: number;
    input_drops: number;
    invalid_inputs: number;
    malformed_inputs: number;
    conflicting_inputs: number;
    wrong_epoch_inputs: number;
    duplicate_inputs: number;
    obsolete_continuous_inputs: number;
    rate_limited_inputs: number;
    tick_overruns: number;
    max_step_micros: number;
    resync_requests: number;
    baseline_acks: number;
    update_seq: number;
    update_packets: number;
    update_bytes: number;
    baseline_chunks: number;
    baseline_bytes: number;
    input_acks_sent: number;
    event_copies_sent: number;
    outbound_drops: number;
    coalesced_transforms: number;
    dropped_events: number;
    retained_events: number;
  } | null;
  /** Gameplay enhancement locked into START (`modifiers.custom_flags
   *  ["enhanced_rockets"]`); joiners need the matching client capability. */
  enhanced_rockets?: boolean;
  /** Gameplay cannon fire-control enhancement locked into START
   *  (`modifiers.custom_flags["enhanced_cannon"]`); joiners need the
   *  matching client capability. */
  enhanced_cannon?: boolean;
  /** Gameplay fire-and-forget Hellfire guidance enhancement locked into
   *  START (`modifiers.custom_flags["enhanced_hellfires"]`); joiners need
   *  the matching client capability. */
  enhanced_hellfires?: boolean;
  /** Visual permission: clients may enable local extended render distance. */
  allow_enhanced_render_distance?: boolean;
  /** Gameplay permission: players may select non-Comanche aircraft in the
   *  loadout flow. When false, selections are rejected and every player
   *  flies the Comanche. */
  allow_aircraft_selection?: boolean;
  /** Effective gameplay tuning profile (`modifiers.tuning` wire shape),
   *  present only while non-stock. Editable by admins while Waiting. */
  gameplay_tuning?: GameplayTuning | null;
  /** Respawn/death ruleset locked into START; editable while Waiting. */
  death_policy?: string;
}

/** `GET /api/lobbies/{id}/players` — poll-friendly live roster feed. */
export interface LobbyPlayers {
  lobby_id: number;
  state: string;
  mission_ref: string;
  players: RosterEntry[];
}

/** Last-used server-side lobby creation defaults. Identity fields (name,
 *  mission, password) are deliberately not remembered. */
export interface LobbyDefaults {
  mode: string;
  min_players: number;
  max_players: number;
  modifiers?: Record<string, unknown>;
  enhanced_rockets: boolean;
  enhanced_cannon: boolean;
  enhanced_hellfires: boolean;
  allow_enhanced_render_distance: boolean;
  allow_aircraft_selection: boolean;
  gameplay_tuning?: GameplayTuning | null;
  sync_mode: string;
}

/** `GET /api/settings` — persisted server toggles (server.json). */
export interface ServerSettings {
  mcp_connection_log: boolean;
  lobby_defaults: LobbyDefaults;
}

export interface TokenInfo {
  id: number;
  label: string;
  scopes: string[];
  created_unix: number;
  last_used_unix: number;
}

export interface AuditEntry {
  unix: number;
  actor: string;
  identity: string;
  action: string;
  subject?: string;
  detail: string;
}

export type EditOp = Record<string, unknown>;
