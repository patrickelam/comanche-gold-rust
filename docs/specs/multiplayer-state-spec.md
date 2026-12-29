# Multiplayer Mission Lifecycle Policy

This document defines the simulation-side multiplayer contract and the
lobby lifecycle policy that remain true of the implementation. The wire
protocol itself - frame types, encodings, input transport, world-state
projection, and loss recovery - is specified authoritatively in
`modern-multiplayer.md`; oracle wire and lobby facts are in
`multiplayer-protocol.md`. `MUST`, `MUST NOT`, and `SHOULD` denote
requirements.

## Oracle baseline

The retail lobby is a DirectPlay session, not a central server:

| Decision | Oracle evidence | This server's policy |
|---|---|---|
| Start | The host's `Start Game` handshake needs at least two players and a nonzero OR of roster mode flags; a non-shortcut mission-selection branch exchanges tokens afterward. This is not a unanimous READY vote. | Every joined player must explicitly ready and verify the exact mission bundle hash; a start request freezes a roster, mission hash, modifiers, and epoch. One-player lobbies are a server extension. |
| Mid-mission death | A multi-player death calls the farthest-candidate respawn selector; it is not a match-wide wipe by default. | The server applies the epoch's `death_policy` after each sim step; `manual_respawn` is the default. It uses the same farthest-candidate respawn selector but requires an explicit respawn input, so the oracle's fully automatic respawn is not a selectable policy. |
| End and debrief | `0x0f` objective-end and `0x0e` debrief-exit are in-band control tags, not dedicated end-result packets. Rankings are local menu output. | The server-owned sim reaches the terminal state; the server emits one `MISSION_RESULT` and returns the lobby to `waiting`. |
| Disconnect | BAR0 `DISC` sends the four-byte type-5 `DIE`; its receiver takes the session/frontend cleanup path. | The departed lane is neutralized inside the server sim and survivors continue without a departure boundary negotiation. |
| Restart/rematch | Multiplayer in-game restart is gated off; no result quorum or same-socket rematch has been established in the decoded application handlers. | Administrator reset, and a fresh `START` epoch for rematch, are server features. |

See `multiplayer-protocol.md` for addresses, payloads, and the limits of
this evidence.

## 1. Authority and epoch identity

- The server owns the only gameplay `cg_core::Sim` for a running epoch
  and advances it at the locked 60 Hz tick. Clients are thin
  presentation/prediction endpoints; they never step a mirror sim in
  modern mode. The full authority and replication contract is
  `modern-multiplayer.md`.
- A lobby assigns each player one wire slot. The `START` roster fixes the
  epoch's ordered set of slots; sorted wire slots map to simulation lane
  indices in exactly the same order on the server and every client.
- An **epoch** is one mission run between `START` and its terminal
  reset. The lobby assigns a distinct monotonically advancing epoch
  identifier at each start. All stateful gameplay and terminal messages
  belong to exactly one epoch; the server rejects input stamped with a
  stale epoch.
- A lifecycle declaration is the server's decision, not a client's
  claim: the server observes the authoritative sim's terminal state
  directly and reports it. Clients cannot declare a mission outcome.

## 2. Simulation-side multiplayer model

The deterministic sim supports multiple player lanes independent of any
network transport:

- `Sim::init_player_slots` installs the lane table (one object binding
  per lane plus per-lane state such as EFAMS boundary and loadout
  stores). `Sim::step_multiplayer(&[[u8; 8]])` then advances one tick:
  each lane supplies exactly one packed 8-byte oracle control record,
  lanes integrate in ascending slot order with per-lane state swapped
  into the shared workspace, and the shared wind/trigger/AI/destruction
  phases run once per tick. `Sim::step` remains the single-player and
  replay path.
- `Sim::mission_state` is `0` running, `1` win, `2` end, `3` lose. A
  terminal state stops new respawns; the first terminal event in the
  deterministic sim wins.
- Respawn is lane-local oracle behavior: `mp_respawn_points` holds the
  mission's STARTPOS candidates, `mp_respawn_point_select` picks the
  candidate maximizing distance from the nearest other mapped player
  (alive or dead), and `mp_respawn_player` restores the lane's saved
  snapshot after the death sequence. The selection is a pure function of
  sim state, so it is reproducible across deterministic sims.
- The epoch's `death_policy` (locked into `START` as
  `modifiers.death_policy`) selects the post-step death rule applied by
  the server epoch driver:
  - `manual_respawn` (default; presented as “Infinite Respawns”): a dead
    lane respawns only when its control record carries the respawn-request
    command after the 12-tick death delay; with no respawn candidates, any
    death is a shared loss.
  - `spectate_until_wipe`: dead lanes never respawn; loss occurs when
    no player lane is alive. After the local crash cinematic reaches its
    terminal spin, the client pins the spectator camera to the wingman /
    remote-player view for that death only.
  - `hardcore_wipe`: the first player death latches both the shared loss
    state and end-of-mission sequencing. Surviving lanes therefore advance
    to the debrief with every other peer instead of remaining airborne
    behind a loss banner they could ignore.
  The policy is editable while the lobby is waiting, fixed at `START`, and
  cannot change mid-epoch. It applies only to multi-lane epochs; a
  one-player epoch uses the single-player death-to-debrief flow. Lobby
  creation and waiting-lobby edits reject unrecognized policy values. A
  persisted legacy `oracle_respawn` lobby default migrates to
  `manual_respawn` when server configuration loads; the epoch driver's
  defensive fallback for an otherwise impossible unrecognized in-memory
  value is also the `manual_respawn` rule.
- Deterministic modifiers (`ammo_multiplier`, damage scales,
  `infinite_ammo`, `invulnerable_players`, `weather_override`,
  `custom_flags`, `death_policy`) are resolved once at epoch
  construction from the `START` payload. Numeric modifiers MUST be
  finite, bounded, and canonicalized identically on every consumer; the
  unmodified values preserve single-player and oracle-default behavior.

## 3. Lobby states and lifecycle

| State | Joins | Gameplay | Exit |
|---|---|---|---|
| `waiting` | Accepted subject to capacity, version, credentials, and capabilities | No epoch running | All joined players ready, roster reaches `min_players`, and the mission bundle is verified, then an explicit start request |
| `running` | Rejected unless the joiner can reclaim a vacant lane of the running epoch | Server-owned epoch streams inputs, baselines, deltas, and acknowledgements | Terminal state emits `MISSION_RESULT` and resets to `waiting`; administrator reset or empty roster ends the epoch |

`READY` changes a joined player's ready flag but does not itself start a
mission. A player-originated start request MUST require every joined
player to be ready, the roster to reach `min_players`, and every roster
member to have verified the current mission bundle hash. An
administrator may force-start only through an explicit, separately
authorized operation; the resulting roster is still fixed for that
epoch, and the bundle-verification gate applies to force-start too.

A running lobby MAY seat a returning player into a still-vacant lane of
the live epoch (lane rejoin); the rejoiner receives a targeted in-progress
`START` and repairs world state through the ordinary baseline resync
path. A lane with no vacant slot cannot be reclaimed mid-epoch.

Mission bundle synchronization is a hard launch gate. `JOIN` may offer
a `mission_sha256`; on mismatch the client requests the bundle
(`MISSION_REQUEST`/`MISSION_CHUNK`/`MISSION_DONE`), verifies the hash,
and acknowledges with `MISSION_ACK`. A client MUST NOT set ready on
stale or missing assets, and `START` MUST be refused while any roster
member has not verified the current hash. A mission change while
waiting clears ready flags, invalidates every per-player acknowledgement
of the prior hash, and requires each client to obtain and verify the
replacement bundle before it can ready or launch. A synchronization
failure MUST remain visible in server/client state and MUST NOT be
treated as permission to load stale assets.

Before tick zero, the epoch's `START` fixes the epoch identifier,
mission hash, ordered roster, deterministic modifiers, loadout
selections, and the `allow_enhanced_render_distance` permission. A hash
mismatch MUST block local launch; the client must resynchronize the
bundle or leave and rejoin. A ready flag does not bypass the hash check.

## 4. Departures, termination, and rematch

A player's in-game `EXIT`/connection close removes the roster seat and
broadcasts `PEER_LEFT`. Inside the authoritative sim the departed lane
is neutralized - it supplies neutral control records - while the epoch
continues for the remaining lanes. There is no departure boundary
negotiation and no effective-tick agreement requirement because no
peer runs a mirror sim. A returning player may reclaim the vacant lane
per section 3. The last player's departure from a running lobby returns
it to `waiting`.

On a terminal sim state the server waits a bounded wall-clock debrief
grace, then broadcasts `MISSION_RESULT{tick, state}` and resets the
lobby to `waiting`. The result is the server's observation of
authoritative state, not a quorum of client claims. Clients enter the
matching debrief from authoritative world state; a `LOBBY_STATE`
`waiting` transition observed without a preceding `MISSION_RESULT`
means the lobby was reset underneath the mission (administrator
action) and MUST be surfaced as a lobby reset, not a mission outcome.

Reset clears the epoch's input journal view, baseline reassembly state,
and ready flags; it retains connected roster slots. A rematch requires
fresh `READY` votes, bundle-hash verification, and a new `START` with a
new epoch. Clients discard all old-epoch reassembly and sequence state
at that boundary; in-flight old-epoch modern frames MUST be rejected
rather than misread as the new epoch's first packets.

An administrator restart interrupts an epoch, reports reset rather than
a completed mission result, and returns joined players to `waiting`.
An administrator stop closes the affected mission connections with a
reason; it must not be presented as a recoverable same-socket rematch.
A kick removes only the targeted player and presents a distinct kick
reason locally. Voluntary `EXIT` closes local membership without
declaring a completed mission.

## 5. Enhancement settings and client capabilities

Several lobby settings extend the stock game. Gameplay enhancements
default to off, gameplay tuning defaults to stock, and every gameplay
value is fixed for an epoch: settings MAY be edited only while the lobby
is `waiting`; once `START` is broadcast they are immutable until the
next epoch.

- **`enhanced_rockets`** is a server-authoritative gameplay option. The
  server injects it into every peer's `START` as
  `modifiers.custom_flags["enhanced_rockets"]` (JSON bool; the strings
  `"true"`/`"false"` also parse, absent/malformed means stock). Because
  it rides the modifier set, every participant resolves the identical
  value inside mission construction before tick 0 - local client
  configuration MUST NOT influence a networked session's rocket
  behavior.
- **`enhanced_cannon`** is a server-authoritative gameplay option. The
  server injects it into every peer's `START` as
  `modifiers.custom_flags["enhanced_cannon"]` under the same JSON bool,
  tolerant string, absent-or-malformed-means-stock contract as
  `enhanced_rockets`.
  Every participant resolves the identical value inside mission
  construction before tick 0 - local client configuration MUST NOT
  influence a networked session's cannon fire control.
- **`allow_enhanced_render_distance`** is a visual permission, carried
  as a top-level `START` flag (mirrored in `JOIN_ACCEPT` and lobby
  snapshots). A client MAY enable its local
  `[enhancements] terrain_distance`/`object_distance` presets only when
  the lobby permits it; rendering never enters the authoritative
  simulation, so peers may legitimately render different ranges.
- **`gameplay_tuning`** is a server-authoritative per-group gameplay
  profile, carried in `START` as `modifiers.tuning`: an object with
  optional `player`/`allies`/`enemies` groups, each
  `{health, range, ammo, weapons[]}`, plus a top-level `enemy_count`
  percent. The percents are integers on a bounded 25-step grid
  (health/range/enemy_count 25-400, ammo 0-400; 100 = stock) and
  `weapons` lists disabled weapon-category name tokens. Absent or `null`
  means stock. The profile resolves inside epoch construction before
  tick 0 on every consumer; local `[tuning]` configuration MUST NOT
  influence a networked session. "Player" covers every human player's
  helicopter; "Allies" covers friendly NPCs only. A present-but-malformed
  profile MUST fail `START` parsing outright - a peer never silently
  simulates different values.

**Capability negotiation.** `JOIN` advertises the client's understood
capability tokens (`capabilities`). `"mission_sync"` and
`"modern_mp_v2"` are mandatory protocol support in every lobby:
`"mission_sync"` certifies the bundle transfer and verified-hash
acknowledgement handshake, and `"modern_mp_v2"` certifies the modern
thin-client wire family. A joiner lacking either MUST be rejected rather
than seated without launch permission, and `start()` re-checks the
roster so no path can lock an incompatible peer into the epoch.

`"join_auth"` is conditional protocol support: it is required only when
the target lobby has a `join_password`. Such clients MUST leave the
legacy `JOIN.password` field empty and complete the nonce-bound
`JOIN_CHALLENGE`/`JOIN_AUTH` proof specified in
`modern-multiplayer.md`; the password itself MUST NOT be serialized into
a JOIN frame or any later lobby frame.

A lobby with `enhanced_rockets` or `enhanced_cannon` enabled, a
non-stock `gameplay_tuning` profile, or any selected player loadout
MUST reject joiners lacking the corresponding optional capability
(`enhanced_rockets`, `enhanced_cannon`, `gameplay_tuning`,
`loadout_selection`) - silently admitting one would pair stock and
enhanced simulations, or stock and tuned simulations, in the same
epoch. The same rule binds the other direction: enabling the setting on
a waiting lobby MUST fail while any joined player lacks the capability.
Stock lobbies impose no optional-enhancement capability requirement.
