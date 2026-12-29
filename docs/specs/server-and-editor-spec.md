# Dedicated Server, Web Mission Editor, and MCP Specification

This specification defines the unified dedicated multiplayer server, browser-based
mission editor, and Model Context Protocol (MCP) server for the Comanche Gold
clean-room reimplementation.

The game client (`engine/crates/comanche`) is out of scope for this component:
the server and editor live in a dedicated top-level `server/` workspace that
depends directly on the canonical engine libraries (`cg-asset`, `cg-mission`,
`cg-core`) without duplicating proprietary format decoders or modifying engine
client code.

---

## 1. Repository and Workspace Layout

```text
server/
  Cargo.toml                     # Standalone Rust workspace (target-dir: ../build/target-server)
  .cargo/config.toml             # Redirects cargo target-dir to ../build/target-server
  crates/
    cg-mission-edit/             # Pure library: mission read/write, catalog, validator, 2D map renderer
    cg-server/                   # Binary: Axum HTTP/WS admin + MCP + multi-lobby multiplayer server
  web/                           # React + TypeScript + Vite + Tailwind SPA (compiled to static dist/)
  Dockerfile                     # Multi-stage asset-free container image (Node -> Rust -> slim runtime)
  docker-compose.yml             # Mounts host /assets:ro and persistent /data volume
```

### Dependency and Boundary Rules

- `server/Cargo.toml` references `../engine/crates/cg-asset`,
  `../engine/crates/cg-mission`, and `../engine/crates/cg-core` as path
  dependencies.
- `cg-mission-edit` has zero web, network, or UI dependencies.
- `server/` must never modify files under `engine/` or copy copyrighted game
  assets into the repository or Docker image.
- Cargo build output must go to repo-root `build/target-server/` (never inside
  `server/` or `engine/`).

---

## 2. Asset Handling and Legal Cleanliness

The server and mission editor require only two retail archive files supplied by
the operator from their own copy of Comanche Gold:

- `Resource.pff` - retail missions (`.MIS`, `.POS`, `.INF`, `.JIM`, `.ORD`),
  unit definitions (`.AI`), 3D models (`.3DO`), terrain color/elevation/detail
  maps (`.PCX`), sky palettes, and mission audio.
- `Cgold.pff` - menu definitions (`WC3.MNU`), multiplayer missions (`MP01`–`MP09`),
  and archive overrides.

No executables, DLLs, or video files are required.

### Runtime Asset Resolution Order

1. Explicit CLI flag `--assets <dir>`.
2. Read-only mount directory `/assets` (default Docker volume mount).
3. Uploaded asset directory `<data_dir>/assets` populated through the
   authenticated Web UI setup wizard.

When valid `Cgold.pff` and `Resource.pff` archives are absent (verified by
parsing their PFF headers through `cg-asset`), the server reports **setup
mode** until both archives are present. Asset installation requires an admin
session; there is no anonymous archive-write window.

---

## 3. Crate 1 - `cg-mission-edit`

`cg-mission-edit` provides lossless mission editing, validation, catalog
discovery, and 2D terrain map rendering shared by the Web UI, the MCP server,
and live lobby visualization.

### 3.1 Editable Mission Document (`MissionDocument`)

A serializable JSON/Rust model representing one complete mission bundle:

- `stem`: 4–8 character mission identifier (e.g. `CUST01`).
- `header`: terrain camo (`green` | `desert` | `snow`), terrain map filenames
  (color, elevation, character, displacement/shader/color), cloud/sky/celestial/
  starfield assets, sun slope, lowest elevation, cloud ceiling, terrain scale
  bits (`19` | `20` | `21`), gamma/saturation/RGB gains, default ordnance counts
  (cannon, rockets, Stingers, Hellfires, artillery, wingmen), LOS flag, EFAMS
  flag, music playlist letter, mission type (`0` co-op, `1` melee), weather
  (`0` clear, `1` snow, `2` rain).
- `ai_types`: ordered `.AI` stem list (slot 0 = player type record).
- `placements`: editable list of `.POS` placements (`id`, `ai_type`, `x`, `z`,
  `altitude`, `yaw`, `unit_group`, `route`, `flags`, `tier` for player-count
  gate segments).
- `player_waypoints`: ordered list of `(label, x, z)` coordinates.
- `npc_routes`: keyed route polylines referenced by placement `route` bytes.
- `triggers`: structured trigger rules (conditions + actions) backed by
  `cg-mission::trigger`.
- `briefing`: `.INF` text blocks (`>TEXT` / numbered messages).
- `overview`: `.JIM` map markers and `.ORD` loadout bounds.

### 3.2 Lossless Serializers and Bundle Export

- Writers for `.MIS`, `.POS` (delegating to `cg_mission::pos::serialize`),
  `.INF`, `.JIM`, and `.ORD`.
- Export formats:
  - **Loose mission directory** (`<stem>.MIS`, `.POS`, `.INF`, `.JIM`, `.ORD`)
    saved into `<data_dir>/missions/<stem>/` for immediate server hosting.
  - **Downloadable archive** (`.zip` containing the mission files + manifest,
    and optional `.PFF` archive pack matching `cg-asset::pff` header layout)
    for local client play.

### 3.3 Semantic Operations

Pure functions over `&mut MissionDocument` (returning structured diffs for
WebSocket broadcast and undo/redo stacks):

- `place_unit`, `move_unit`, `update_unit`, `delete_unit`
- `set_player_waypoints`, `set_npc_route`
- `add_trigger`, `update_trigger`, `delete_trigger`
- `set_atmosphere` (weather, sky, clouds, gamma/RGB, terrain set)
- `set_mission_meta` (stem/title plus mission type: `0` co-op, `1` melee)
- `set_loadout_limits`, `set_briefing_text`
- `snap_placement_to_terrain` (reads terrain elevation via `cg-asset` PCX decode)

### 3.4 Asset Catalog and 2D Map Renderer

- `AssetCatalog::from_archives(cgold, resource)`:
  - Lists all retail missions (`C0M1`–`C9M8`, `MP01`–`MP09`) with title,
    theater, weather, and terrain set.
  - Lists all `.AI` unit/structure templates with move verb (`HELO`, `WING`,
    `AIRP`, `TANK`, `TRCK`, `NANU`, `SHAL`, `LCAC`, `CHIN`, `GUN4`, `TGUN`,
    `TRAC`, `COLL`, `TOWR`, `BUST`, `NULL`, etc.), hit points, and category.
  - Lists all available retail terrain sets (`*_c.pcx` + `*_d.pcx` pairs).
- `render_terrain_map_png(color_pcx, elev_pcx, opts) -> Vec<u8>`:
  - Decodes the `1024x1024` terrain color map and elevation map, applies subtle
    directional hillshading from the elevation gradient, and encodes a PNG
    suitable for both the browser `<TacticalMapCanvas />` base layer and MCP
    `render_map_png` previews (optionally with unit/waypoint/route overlays).

### 3.5 Mission Validator

`validate_mission(doc, catalog, archives) -> ValidationReport`:

1. Static checks: valid `.AI` references, slot-0 player type present, placement
   count within 2,048-slot table budget, coordinates within terrain bounds,
   referenced routes exist, trigger section compiles via `cg-mission::trigger`.
2. Optional headless sim smoke check: constructs `cg_core::Sim` with the
   compiled mission and steps 300 ticks (5 seconds of game time) to verify zero
   panics and valid initial object table.

---

## 4. Crate 2 - `cg-server`

A single Rust binary (`axum` + `tokio` + `tower-http`) exposing two network
ports plus an optional stdio MCP subcommand.

### 4.1 Ports and CLI Flags

```text
cg-server serve \
  --assets <dir> \
  --data <dir> \
  --admin-bind 127.0.0.1:8080 \
  --game-bind 0.0.0.0:7777 \
  [--web-dir <dir>]

cg-server mcp --assets <dir> --data <dir> [--server-url http://127.0.0.1:8080 --token <token>]
```

| Flag | Subcommand | Default | Meaning |
| --- | --- | --- | --- |
| `--data <dir>` | both | `data` | Persistent state root (`server.json`, sessions, missions, `assets/`). |
| `--assets <dir>` | both | — | Directory containing `Cgold.pff` + `Resource.pff`. Probe order: flag → `/assets` → `<data>/assets`. |
| `--admin-bind <addr>` | `serve` only | `127.0.0.1:8080` | Admin HTTP (REST, web UI, WebSockets). Localhost-only by default; bind `0.0.0.0`/LAN IP for remote access. |
| `--game-bind <addr>` | `serve` only | `0.0.0.0:7777` | Client game port; serves TCP **and** UDP on the same port number. |
| `--web-dir <dir>` | `serve` only | auto | SPA bundle override; auto-resolves `web/dist`, `../web/dist`, `server/web/dist`. Without a bundle, a built-in login/asset-setup page is served. |
| `--secure-cookies` | `serve` only | off | Marks session cookies `Secure` and emits HSTS; use only behind HTTPS termination. |
| `--server-url <url>` | `mcp` only | — | Proxy MCP calls to a running server's admin API. Requires `--token`. |
| `--token <token>` | `mcp` only | — | Scoped MCP Bearer token (`cg_mcp_...`); requires `--server-url`. |

`serve` optionally reads `CG_SERVER_ADMIN_PASSWORD` before startup. When set
and non-empty, the plaintext value is hashed into process memory with Argon2id
and used as the admin credential for that process; non-UTF-8 values and values
shorter than eight characters are startup errors. When the variable is unset
or empty, startup proceeds with admin authentication disabled and the admin
plane intentionally accepts unauthenticated requests. Neither the plaintext nor
the hash is written to `server.json`; a legacy persisted `admin_password_hash`
is ignored and removed when the state file is loaded. This credential mechanism
is the single intentional environment-variable exception in the project.

- `--admin-bind` defaults to `127.0.0.1:8080` (safe local-only default unless
  explicitly bound to `0.0.0.0`).
- `--game-bind` defaults to `0.0.0.0:7777`.
- Static React assets from `server/web/dist` are served by `axum` when
  present; otherwise the built-in setup page (`api/builtin.rs`) is served.

### 4.2 Authentication and Security Model

1. **Optional Environment-Configured Admin Credential**:
   - `CG_SERVER_ADMIN_PASSWORD` is optional when `serve` starts; there is no
     interactive password-claim endpoint.
   - When configured, the plaintext is hashed with Argon2id and retained only
     in process memory.
   - When unset or empty, admin authentication is disabled. This mode is for
     localhost or trusted-network deployments; anyone able to reach the admin
     port can change settings, upload archives, manage missions/lobbies, and
     create MCP tokens.
   - `POST /api/setup/assets/{name}` accepts `Cgold.pff` and `Resource.pff`
     when `/assets` is not pre-mounted; it follows the admin-plane
     authentication mode and validates both files with `cg-asset::PffArchive`
     before committing to disk.
2. **Web Admin / Editor Sessions**:
   - When authentication is enabled, `POST /api/auth/login` verifies the admin
     password and sets an `HttpOnly; SameSite=Strict; Path=/` random 256-bit
     session cookie with `Max-Age` matching the 7-day server-side TTL.
     `--secure-cookies` adds `Secure` for HTTPS-terminated production
     deployments. When authentication is disabled, the endpoint reports success
     without creating a session because no session is needed.
   - Password verification runs on bounded blocking workers; repeated failures
     temporarily lock out the source address, and a small global attempt
     window prevents distributed sources from keeping verification saturated.
   - Sessions persist across server restarts: `<data_dir>/sessions.json`
     stores only the SHA-256 of each live cookie token with its issue time;
     expired rows are dropped on load.
   - `POST /api/auth/logout` invalidates the session.
   - When authentication is enabled, all `/api/*` and `/ws/*` routes (except
     `/api/health`, `/api/setup/status`, and `/api/auth/login`) require a valid
     admin session cookie. When authentication is disabled, those routes are
     intentionally open.
   - Browser mutation and WebSocket requests with a cross-origin `Origin` are
     rejected; responses carry conservative security and no-store headers.
     `server.json`, `sessions.json`, and the audit log use owner-only
     permissions on Unix.
3. **MCP Endpoint Authentication (`/mcp`)**:
   - Authenticates exclusively via **dedicated scoped Bearer tokens**
     (`Authorization: Bearer cg_mcp_<hex>`), never the raw admin password.
   - Tokens are created, labeled, listed, and revoked via
     `GET/POST/DELETE /api/tokens` (protected by an admin session when
     authentication is enabled, open when it is disabled).
   - Only SHA-256 hashes of tokens are persisted in `<data_dir>/server.json`;
     plaintext is returned once at creation and verified in constant time.
   - **Scopes**:
     - `editor:read` - catalog queries, mission inspection, map PNG rendering.
     - `editor:write` - create, mutate, validate, and save custom missions.
     - `lobby:admin` - opt-in scope for creating/stopping lobbies (off by
       default).
   - Every MCP mutating call records an entry in the server audit log and
     broadcasts a live document update over `/ws/editor/<mission_id>`.
     The same audit log records admin authentication, setup, token, lobby,
     and mission operations with actor, subject, and peer metadata where
     available.
4. **Game Lobby Passwords**:
   - Each lobby has an **optional** `join_password` (none/open by default).
   - When set, the game-port join handshake verifies the password before
     assigning a player slot. The server stores only a salted hash and never
     logs the password.
   - Capable clients advertise `join_auth`, send an initial JOIN without the
     plaintext password, answer `JOIN_CHALLENGE` with `JOIN_AUTH`, and prove
     knowledge with a nonce-bound SHA-256 response over the exact JOIN-frame
     digest and salted password verifier. The full wire contract is in
     `docs/specs/modern-multiplayer.md`.

### 4.3 Multi-Lobby Game Protocol (Port `:7777`)

Clean Rust-native framed TCP/UDP protocol (legacy DirectPlay interop is out of
scope). Every lobby runs modern server-authoritative multiplayer: the server
owns the only gameplay `cg-core::Sim` per epoch and clients are thin
presentation/prediction endpoints. `sync_mode` is always `"modern"`; lobby
creation rejects `"lockstep"` and `"authoritative"` with "modern multiplayer
is required", join rejects clients lacking the `modern_mp_v2` capability, and
persisted lobby defaults are forced to modern on load. The full wire contract
is `docs/specs/modern-multiplayer.md`; the lifecycle policy is
`docs/specs/multiplayer-state-spec.md`.

Reusable lobby settings are remembered in `<data_dir>/server.json`. A
successful lobby creation records its mode, player bounds, deterministic
modifiers (including `death_policy`), gameplay enhancements,
render-distance permission, and non-stock gameplay-tuning profile as the
defaults for subsequent creates; successful waiting-lobby gameplay-settings
edits replace those defaults with the lobby's effective values. Creation
requests that omit an optional setting inherit the remembered value, while
explicitly supplied values override it. Lobby name, mission selection, and
join password are never remembered.

- **Multiple concurrent lobbies**: each lobby has an ID, name, mode (`coop` |
  `melee`), `min_players` (`1`..=`10`, explicitly supporting **1-player
  solo-on-server** sessions), `max_players` (`1`..=`10`), optional
  `join_password`, selected mission (`retail:<stem>` or `custom:<id>`), and
  deterministic `Modifiers`. The mission header remains the gameplay authority:
  lobby creation and waiting-lobby edits reject a mode that disagrees with the
  selected mission's `mission_type` (`0` co-op, `1` melee). Each lobby tracks
  the type of the mission bundle actually locked into it, so editing a custom
  mission document does not retroactively invalidate an existing lobby; when a
  restart rebuilds that custom bundle, the lobby mode follows the edited
  header. Changing modes on an existing lobby therefore happens atomically
  with a compatible mission swap, and mission listings expose `mission_type`
  so admin UIs can filter the picker before offering missions.
- **Deterministic `Modifiers` struct** (locked into the lobby `START`
  packet before tick 0 so the server epoch and every client resolve
  identical values):
  ```json
  {
    "ammo_multiplier": 1.0,
    "player_damage_scale": 1.0,
    "enemy_damage_scale": 1.0,
    "infinite_ammo": false,
    "invulnerable_players": false,
    "weather_override": null,
    "death_policy": "manual_respawn",
    "custom_flags": {}
  }
  ```
  `death_policy` is one of `manual_respawn` (default; presented as
  “Infinite Respawns”), `spectate_until_wipe`, or `hardcore_wipe`. It is
  editable while the lobby is waiting, fixed into `START`, and applied by
  the server epoch driver after each sim step. Creation and waiting-lobby
  edits reject unknown values; a persisted legacy `oracle_respawn` default
  migrates to `manual_respawn` when server configuration loads. The current
  selection is mirrored to joined clients in `LOBBY_STATE.death_policy`
  for the waiting-lobby display.
- **Custom mission sync**: lobby handshake includes `mission_sha256`; clients
  lacking that bundle fetch it over the lobby channel before ready-up. Every
  client must advertise the `mission_sync` capability so pre-sync clients are
  rejected explicitly instead of remaining seated without launch permission.
- **Waiting-lobby roster edits**: clients publish loadout selections with
  `LOADOUT` (`0x1e`) and display-name edits with `RENAME` (`0x1f`). Loadout
  changes reset ready flags because they are locked into START; display names
  are roster presentation metadata and preserve readiness. Both are mirrored
  to every client through `LOBBY_STATE`.
- **Modern server-authoritative epochs**: the server owns the only gameplay
  `cg-core::Sim`, advances it at 60 Hz from resolved per-lane control
  records, applies the epoch's `death_policy` after each step, journals the
  applied input schedule, and projects epoched baselines, 10 Hz world
  deltas, and 20 Hz input acknowledgements through the shared `cg-netproto`
  codec. Lane state carries the lane-resolved landing cue; the one-tick
  FARP service pulse rides as a stable-id positional sound event. Clients
  are thin presentation/reprediction endpoints rather than deterministic
  mirror sims. The full contract is `docs/specs/modern-multiplayer.md`.
- **Transport split**:
  - TCP carries the handshake, lobby lifecycle, mission bundle, chat,
    baseline chunks, and recovery control; the modern hot path (inputs,
    world deltas, input acknowledgements) rides UDP when the server binds
    its UDP game socket. `JOIN_ACCEPT` advertises `udp_port` plus a
    per-join `udp_token`; the client's first datagram is `UDP_BIND`
    (`u32 lobby_id | u8 slot | u64 token`), which attributes the sender's
    UDP address to its slot and is refreshed periodically to heal NAT
    rebinding. Clients that never bind keep the full protocol on TCP.
  - Modern world deltas and input acknowledgements are sequence-tolerant
    state: the newest update supersedes older transforms, so a lost
    datagram is ordinary loss rather than a barrier stall. Baselines and
    lifecycle traffic stay on reliable TCP. Epoch input carries a wire
    epoch checked against the running epoch, and applied-input frontiers
    travel inside lane snapshots so client ownship rebasing is always
    tick-coherent.
  - Epoch lifecycle: `START` stamps a fresh epoch, mission hash, ordered
    roster, modifiers, and loadout selections. A reseated player joining a
    running lobby reclaims a still-vacant lane and receives a targeted
    in-progress `START`. On terminal sim state the server broadcasts
    `MISSION_RESULT{tick, state}` after a bounded debrief grace and resets
    the lobby to `waiting`; administrator restart/stop and kicks produce
    the distinct outcomes described in `multiplayer-state-spec.md`.
  - Lobby state snapshots (roster, mission-sync state, live player positions,
    modern epoch telemetry, and enhancement flags) feed `/ws/lobbies`.

### 4.4 REST and WebSocket API Surface (Port `:8080`)

| Area | Endpoints |
|---|---|
| Health & Setup | `GET /api/health`, `GET /api/setup/status`, `POST /api/setup/assets/{name}` |
| Auth & Tokens | `POST /api/auth/login`, `POST /api/auth/logout`, `GET /api/auth/me`, `GET/POST /api/tokens`, `DELETE /api/tokens/:id` |
| Asset Catalog | `GET /api/catalog/missions`, `GET /api/catalog/units`, `GET /api/catalog/terrains`, `GET /api/terrains/:stem/map.png` |
| Mission Library & Editor | `GET /api/missions`, `POST /api/missions` (new or clone from retail), `GET/PUT/DELETE /api/missions/:id`, `POST /api/missions/:id/ops` (semantic edit op), `POST /api/missions/:id/validate`, `GET /api/missions/:id/export.zip`, `GET /api/missions/:id/export.pff` |
| Lobbies | `GET/POST /api/lobbies`, `GET/PUT/DELETE /api/lobbies/:id`, `POST /api/lobbies/:id/start`, `POST /api/lobbies/:id/stop`, `POST /api/lobbies/:id/restart`, `POST /api/lobbies/:id/kick/:slot`, `GET /api/lobbies/:id/players` |
| WebSockets | `WS /ws/lobbies` (live lobby list, lobby snapshots, player-position and entity-position events), `WS /ws/editor/:mission_id` (live mission document diffs from Web UI and MCP) |
| MCP | `POST /mcp` (Streamable HTTP JSON-RPC 2.0, Bearer token required) |

Administrative lobby snapshots carry a `positions` array while an epoch is
running. Each entry is `{slot, x, z, alt, yaw, vx, vz, class, alive}` for one
player lane; `x`, `z`, and `alt` are the oracle's wrapping low-dword
fixed-point object positions (`cell = pos >> 19`), `yaw` is the u32
full-circle angle, `vx`/`vz` the per-tick velocity lanes, and `class` the
registered `.AI` object class. The same array is embedded in full lobby
snapshots, while `/ws/lobbies` emits
lightweight `{type: "player_positions", lobby_id, tick, positions}` updates at
the coherent 10 Hz world cadence. The feed is presentation telemetry only:
game clients continue to consume the authoritative baseline/delta protocol.

Non-player entities follow the same pattern through an `entities` array of
`{id, x, z, alt, yaw, vx, vz, class, kind, team, alive}` entries, where `id`
is the oracle object-table slot, `kind` is `aircraft`/`vehicle`/`ordnance`,
`team` is `blue`/`red`/`neutral` from the object team flags, and `class` the
registered `.AI` object class (zero for unregistered dynamic objects such as
ordnance). Structures are excluded:
they never move and the mission's static placement layer already represents
them. The stream is delta-compressed — `/ws/lobbies` emits
`{type: "entity_positions", lobby_id, tick, full, entities}` where ordinary
emissions carry only changed entries plus `alive: false` removal markers and
receivers merge by `id`, while `full: true` emissions replace receiver state
outright. A full emission leads every epoch and recurs every ten seconds as
the sole loss-recovery mechanism, so the broadcast channel never retransmits.
The lobby merges the same stream into its snapshot cache, giving late-joining
viewers complete current state without waiting for the next full emission.

The web map renders both layers with the retail moving-map presentation:
`GET /api/map-glyphs/:code` serves the `HUD*.FNT` font glyph at the decimal
character code — the oracle's object marker is character `class + 1` (class 0
generic boxed-X, 1 tracked vehicles, 2 fixed-wing, 3 helicopters, 4 guns, 5
missile launchers, 6 the FARP) — rendered white-on-transparent so the client
tints it with the team pen color (hostile `rgb(255,103,103)`, friendly
`rgb(51,203,255)`, unscanned `rgb(193,193,193)`, velocity strokes
`rgb(161,161,161)`, byte-decoded from the oracle standard color table). While
a lobby runs, static placements of mobile categories are hidden in favor of
the live entity layer; structures and other immobile placements remain
static. The Mission Editor renders the same glyphs from the catalog's
per-type object class, so editor and observer presentations match.

### 4.5 MCP Tool Contract (`/mcp` and `cg-server mcp`)

| Tool | Required Scope | Description |
|---|---|---|
| `list_terrains` | `editor:read` | List available retail terrain sets and dimensions |
| `list_units` | `editor:read` | Filterable list of `.AI` unit/structure templates and move verbs |
| `list_missions` | `editor:read` | List retail and custom server missions |
| `load_mission` | `editor:read` | Return structured `MissionDocument` JSON for a retail or custom mission |
| `render_map_png` | `editor:read` | Render a 2D tactical preview PNG (terrain + units + routes + waypoints) |
| `create_mission` | `editor:write` | Create a new custom mission (blank on a terrain set or cloned from retail) |
| `place_unit` | `editor:write` | Add a unit/structure placement (with optional terrain-height snap) |
| `move_unit` | `editor:write` | Reposition or rotate an existing placement |
| `delete_unit` | `editor:write` | Remove a placement |
| `set_waypoints` | `editor:write` | Replace player waypoints or an NPC patrol route |
| `add_trigger` | `editor:write` | Append a validated trigger rule |
| `set_atmosphere` | `editor:write` | Configure weather, sky, clouds, terrain scale, and default ordnance |
| `set_briefing` | `editor:write` | Update `.INF` briefing and radio text blocks |
| `validate_mission` | `editor:read` | Run static validation and optional 300-tick headless `cg-core::Sim` smoke test |
| `save_mission` | `editor:write` | Persist mission files to `<data_dir>/missions/<stem>/` for immediate hosting |

---

## 5. Frontend Web UI (`server/web/`)

Stack: **React + TypeScript + Vite + Tailwind CSS**.

### Shared Map Component (`<TacticalMapCanvas />`)

One reusable HTML5 Canvas component shared by both tabs:

- Renders the mission's decoded `1024x1024` terrain PNG from
  `/api/terrains/:stem/map.png` with smooth wheel zoom, click-drag pan, grid
  coordinates, and scale bar.
- Draws unit icons colored by team/category with heading indicators, player
  waypoint polylines, NPC patrol routes, and hover tooltips.
- Mode `live` (Lobbies tab): read-only real-time entity & player position overlay
  fed by `/ws/lobbies`.
- Mode `edit` (Mission Editor tab): click-to-select, drag-to-move units and
  waypoints, palette click-to-place units, route drawing, and live updates when
  an external MCP agent edits the open mission.
- Placement overlays honor the cumulative `.POS` player-count tier gates. The
  Mission Editor toolbar previews a selected player count (default: one player)
  or every tier; the Lobbies map uses the current connected roster size.

### Application Views

1. **Setup / Login Gate**: optional environment-credential login plus
   `Cgold.pff`/`Resource.pff` status & drag-and-drop upload wizard. The login
   step is skipped when admin authentication is disabled.
2. **Lobbies Tab**: list concurrent lobbies, "Create Lobby" modal (mission
   picker covering retail + custom server missions, 1–10 player cap including
   solo-on-server, optional join password, modifiers toggles), live lobby
   detail panel (roster, kick, mission-sync state, modern epoch telemetry,
   shared `<TacticalMapCanvas mode="live" />`).
3. **Mission Editor Tab**: open retail mission as template or create/edit custom
   mission; left unit/asset palette, center `<TacticalMapCanvas mode="edit" />`,
   right inspector tabs (Selection, Atmosphere/Ordnance, Routes/Waypoints,
   Triggers, Briefing), top toolbar (**Validate + Sim Smoke Test**, **Save to
   Server**, **Launch Lobby with This Mission**, **Download `.zip`/`.pff`**),
   and live MCP activity toast feed.
4. **Settings & MCP Tokens Tab**: asset status, MCP connection snippet,
   create/revoke scoped Bearer API tokens, and recent MCP audit log.

---

## 6. Docker Packaging (`server/Dockerfile` and `server/docker-compose.yml`)

`server/Dockerfile` is a four-stage build containing **zero game assets and
zero Node runtime** in the final image:

1. **`cargo-about`**: pinned license-audit tool used for the Rust
   third-party notice.
2. **`node:22-slim`**: installs web dependencies, runs the npm audit and
   license-notice checks, and builds `server/web/dist`.
3. **`rust:1.100.1-slim-bookworm`**: builds `cg-server` with
   `cargo build --release --locked` and generates the Rust third-party
   notice with `cargo about`.
4. **`debian:bookworm-slim`**: copies only the `cg-server` binary,
   `web/dist`, the project license, and generated notices. It creates the
   non-root `cg` user (uid `10001`), owns `/data`, declares `VOLUME
   ["/data"]`, exposes `8080/tcp` and `7777/tcp`/`7777/udp`, and runs
   `cg-server serve`.

`server/docker-compose.yml` is the local-development deployment: it mounts
`./assets` read-only at `/assets`, persists `cg-data` at `/data`, and adds
container hardening (`read_only` root filesystem, bounded `/tmp`,
`cap_drop: ALL`, `no-new-privileges`, and `pids_limit`). It passes
`CG_SERVER_ADMIN_PASSWORD` through when the operator sets it; omitting the
variable disables admin authentication. Operators can start it with their own
retail archives present:

```bash
CG_SERVER_ADMIN_PASSWORD='choose-a-strong-password' docker compose up -d
# with ./assets containing Cgold.pff and Resource.pff
```

For public exposure, apply the deployment rules in
`docs/server-hosting.md`; the checked-in compose file is a convenient local
baseline rather than a complete reverse-proxy configuration.

---

## 7. Verification Gates

All work packages in `server/` must pass these automated checks before handoff:

1. **`cg-mission-edit`**:
   - `cargo test -p cg-mission-edit --release` (includes full round-trip
     parse -> serialize -> re-parse test across all retail missions in
     `Resource.pff`, PNG map render smoke test, and 300-tick headless
     `cg-core::Sim` validation test).
2. **`cg-server`**:
   - `cargo test -p cg-server --release` (includes: 1-player solo-on-server
     lobby test, modern-capability gate and legacy `sync_mode` rejection
     tests, unanimous-ready START gate test, running-lobby lane rejoin and
     last-player-exit reset tests, optional lobby password accept/reject
     test, environment-configured login + session cookie auth test,
     unauthenticated-mode legacy-hash scrub test, MCP Bearer token
     scope enforcement test, and MCP `create_mission` -> `place_unit` ->
     `validate_mission` -> `save_mission` end-to-end test).
3. **`server/web/`**:
   - `npm run typecheck` (`tsc --noEmit`) and `npm run build` (`vite build`)
     pass cleanly with zero errors.
4. **Engine non-interference**:
   - `git diff engine/` is empty for all `server/` workstreams, and
     the maintainer oracle gate stays 100% green.
