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
3. Uploaded asset directory `<data_dir>/assets` populated through the first-run
   Web UI setup wizard.

When valid `Cgold.pff` and `Resource.pff` archives are absent (verified by
parsing their PFF headers through `cg-asset`), the server starts in
**setup mode**: only setup/health endpoints are active until an admin password
is set and both archives are present.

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
| `--web-dir <dir>` | `serve` only | auto | SPA bundle override; auto-resolves `web/dist`, `../web/dist`, `server/web/dist`. Without a bundle, a built-in first-run setup/login page is served. |
| `--server-url <url>` | `mcp` only | — | Proxy MCP calls to a running server's admin API. Requires `--token`. |
| `--token <token>` | `mcp` only | — | Scoped MCP Bearer token (`cg_mcp_...`); requires `--server-url`. |

- `--admin-bind` defaults to `127.0.0.1:8080` (safe local-only default unless
  explicitly bound to `0.0.0.0`).
- `--game-bind` defaults to `0.0.0.0:7777`.
- Static React assets from `server/web/dist` are served by `axum` when
  present; otherwise the built-in setup page (`api/builtin.rs`) is served.

### 4.2 Authentication and Security Model

1. **First-Run Setup (`POST /api/setup`)**:
   - Enabled only while no admin password hash exists in `<data_dir>/server.json`.
   - Sets the admin password (hashed with Argon2id, random salt).
   - Accepts optional upload of `Cgold.pff` and `Resource.pff`
     (`POST /api/setup/assets`) when `/assets` is not pre-mounted; validates
     both files with `cg-asset::PffArchive` before committing to disk.
2. **Web Admin / Editor Sessions**:
   - `POST /api/auth/login` verifies the admin password and sets an
     `HttpOnly; SameSite=Strict; Path=/` random 256-bit session cookie with
     `Max-Age` matching the 7-day server-side TTL.
   - Sessions persist across server restarts: `<data_dir>/sessions.json`
     stores only the SHA-256 of each live cookie token with its issue time;
     expired rows are dropped on load.
   - `POST /api/auth/logout` invalidates the session.
   - All `/api/*` and `/ws/*` routes (except `/api/health`, `/api/setup*`, and
     `/api/auth/login`) require a valid admin session cookie.
3. **MCP Endpoint Authentication (`/mcp`)**:
   - Authenticates exclusively via **dedicated scoped Bearer tokens**
     (`Authorization: Bearer cg_mcp_<hex>`), never the raw admin password.
   - Tokens are created, labeled, listed, and revoked via
     `GET/POST/DELETE /api/tokens` (protected by admin session).
   - Only SHA-256 hashes of tokens are persisted in `<data_dir>/server.json`;
     plaintext is returned once at creation and verified in constant time.
   - **Scopes**:
     - `editor:read` - catalog queries, mission inspection, map PNG rendering.
     - `editor:write` - create, mutate, validate, and save custom missions.
     - `lobby:admin` - opt-in scope for creating/stopping lobbies (off by
       default).
   - Every MCP mutating call records an entry in the server audit log and
     broadcasts a live document update over `/ws/editor/<mission_id>`.
4. **Game Lobby Passwords**:
   - Each lobby has an **optional** `join_password` (none/open by default).
   - When set, the game-port join handshake verifies the password (stored as
     salted hash in lobby state, never logged) before assigning a player slot.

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
  deterministic `Modifiers`.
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
  `death_policy` is one of `manual_respawn` (default), `oracle_respawn`,
  `spectate_until_wipe`, or `hardcore_wipe`; it is fixed into `START` and
  applied by the server epoch driver after each sim step.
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
  - Lobby state snapshots (roster, mission-sync state, modern epoch
    telemetry, and enhancement flags) feed `/ws/lobbies`.

### 4.4 REST and WebSocket API Surface (Port `:8080`)

| Area | Endpoints |
|---|---|
| Health & Setup | `GET /api/health`, `GET /api/setup/status`, `POST /api/setup`, `POST /api/setup/assets` |
| Auth & Tokens | `POST /api/auth/login`, `POST /api/auth/logout`, `GET /api/auth/me`, `GET/POST /api/tokens`, `DELETE /api/tokens/:id` |
| Asset Catalog | `GET /api/catalog/missions`, `GET /api/catalog/units`, `GET /api/catalog/terrains`, `GET /api/terrains/:stem/map.png` |
| Mission Library & Editor | `GET /api/missions`, `POST /api/missions` (new or clone from retail), `GET/PUT/DELETE /api/missions/:id`, `POST /api/missions/:id/ops` (semantic edit op), `POST /api/missions/:id/validate`, `GET /api/missions/:id/export.zip`, `GET /api/missions/:id/export.pff` |
| Lobbies | `GET/POST /api/lobbies`, `GET/PUT/DELETE /api/lobbies/:id`, `POST /api/lobbies/:id/start`, `POST /api/lobbies/:id/stop`, `POST /api/lobbies/:id/restart`, `POST /api/lobbies/:id/kick/:slot`, `GET /api/lobbies/:id/players` |
| WebSockets | `WS /ws/lobbies` (live lobby list and lobby snapshots: roster, mission-sync state, modern epoch telemetry), `WS /ws/editor/:mission_id` (live mission document diffs from Web UI and MCP) |
| MCP | `POST /mcp` (Streamable HTTP JSON-RPC 2.0, Bearer token required) |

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

1. **Setup / Login Gate**: first-run admin password + `Cgold.pff`/`Resource.pff`
   status & drag-and-drop upload wizard; standard login screen thereafter.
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

Multi-stage build containing **zero game assets and zero Node runtime**:

1. **Stage 1 (`node:22-slim`)**: `npm ci && npm run build` inside `server/web/`.
2. **Stage 2 (`rust:1.85-slim`)**: builds `cg-server` release binary.
3. **Stage 3 (`debian:bookworm-slim`)**: copies only `cg-server` binary +
   `web/dist/`, exposes `8080/tcp` and `7777/tcp` (`7777/udp`), declares volumes
   `/assets` (read-only) and `/data` (read-write).

Operators start the container with their own retail archives mounted:

```bash
docker compose up -d
# with ./assets containing Cgold.pff and Resource.pff
```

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
     test, first-run setup + session cookie auth test, MCP Bearer token
     scope enforcement test, and MCP `create_mission` -> `place_unit` ->
     `validate_mission` -> `save_mission` end-to-end test).
3. **`server/web/`**:
   - `npm run typecheck` (`tsc --noEmit`) and `npm run build` (`vite build`)
     pass cleanly with zero errors.
4. **Engine non-interference**:
   - `git diff engine/` is empty for all `server/` workstreams, and
     the maintainer oracle gate stays 100% green.
