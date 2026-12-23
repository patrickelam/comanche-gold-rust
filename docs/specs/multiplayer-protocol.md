# Multiplayer / NovaWorld protocol

Oracle-facing wire and lifecycle facts from the WC3.exe disassembly,
fn-db, and the community CGoldIP bootstrap utility. Address citations
refer to the stock executable; they do not imply that an unobserved
branch has been verified by a live multiplayer capture. The Rust
server's separate lifecycle contract is in `multiplayer-state-spec.md`.

## Architecture summary

Comanche Gold multiplayer has three independent network planes:

1. **Session/lobby plane** - DirectPlay (or a parallel Winsock implementation)
   carrying typed session messages: player-info records, lobby control text,
   in-mission lockstep input, chat, and exit notifications.
2. **NovaWorld master plane** - plaintext-ish key=value session announcements
   and heartbeats over UDP to a hardcoded master server IP, plus the window-
   title channel the NovaWorld browser uses to hand session data to the game.
3. **IP Remote Control telemetry plane** - a separate single-peer UDP channel
   carrying one 24-byte position/orientation datagram, gated to one-player
   sessions; it is not the multiplayer replication mechanism.

The authoritative in-mission replication model is **deterministic lockstep
input exchange**, not position/state synchronisation. Evidence:

- `net_packet_build_send` 0045141f copies the same latched input state dword
  pair (DAT_004acd18/1c) that the demo recorder uses, tags it with a ring-
  buffer sequence byte ORed with 0x80, and emits a **10-byte type-2 message**
  whenever the player count is ≥ 2.
- `net_message_pump` 004516ef dispatches incoming session messages on their
  type byte; type 2 (length 10) writes into the per-player input table.
- The frame barrier in raw disassembly at 00451298 waits for every player's
  sequence-tagged input byte (comparison masked to 7 bits against the
  `or al,0x80` tag), with a 16-byte stride per player slot and 0xfa-tick
  timeout handling. Inputs land in the per-object control bytes at
  DAT_0046ed80 stride 8 - the same control bytes local input writes.
- `object_table_checksum` 004517ff computes a per-frame 32-bit checksum over
  all 0x800 objects' positions/flags/type bytes seeded from RNG state. A
  checksum over world state is only meaningful as **lockstep desync
  detection**; a state-sync game would never need it.

Consequence for the reimplementation: multiplayer correctness requires exact
determinism of the sim tick (fixed-point math, object iteration order, RNG
seeding), because remote players' aircraft are simulated locally from their
inputs. The lockstep input packet is the core of the wire protocol; everything
else is lobby plumbing.

## CGoldIP community mod - what it actually is

`CGoldIP.exe` (v1.00.00 by DavidC99, MinGW-compiled, ~29 KB) is the
widely-used "play Comanche Gold over TCP/IP" mod.
Analysis of its binary shows:

- It is **not a binary patch and not a network proxy**. It imports only
  KERNEL32/msvcrt - no socket functions at all - and never modifies WC3.exe.
- It is a window-text injector. It locates the waiting game's NovaWorld
  browser window (console/window title `Comanche Gold Novaworld=`) and writes
  command text into it using GetWindowText/SetWindowText-style manipulation.
- Injected strings:
  - host mode: `CGold NK=ST=H`
  - join mode: `CGold NK=ST=J&HIP=` followed by the host IP **obfuscated**
    with the same key the game itself uses for session-announcement fields
    (see "Field obfuscation" below).
- The game's stock networking is unmodified DirectPlay-over-TCP/IP. The
  CGoldIP readme references DirectPlay TCP ports 2300–2400 and 47624. The mod
  merely automates typing the session parameters the NovaWorld browser would
  normally supply after a master-server lookup - replacing the dead master
  server with a hand-entered IP.

Consequences:

- There is no modded wire protocol to reimplement. Interop with stock+CGoldIP
  games means speaking the stock DirectPlay session layer over TCP/IP.
- The window-title channel (`Comanche Gold Novaworld=` title, `CGold NK=...`
  command grammar) is part of the oracle's session-bootstrap surface and is
  decoded in the oracle itself: `nw_session_info_parse` 004cfe00 parses this
  grammar, and the obfuscation decoder `FUN_004d038f` is shared. A
  reimplementation can either reproduce the window-text channel for interop
  with the stock browser flow or bypass it entirely (it is only a bootstrap
  mechanism - the session layer does not care how `ST=`/`HIP=` arrived).
- The separate `WC3-DC99-Mod` in the bundle is only a modified WC3.MNU (menu
  unlocks) and has no networking relevance.

## Session announcement grammar and field obfuscation

`nw_session_info_parse` 004cfe00 scans a single text buffer for space-
separated `KEY=VALUE` fields. Keys and their parse widths/destinations:

| key | width | destination | meaning |
|---|---:|---|---|
| `MP=` | int, decode 3 | DAT_004ce48c | max players |
| `MPT=` | int, decode 5 | DAT_004ce4a0 | player count / type int |
| `HIP=` | string ≤0x31 copied, decode 15 | nolist buf +0x47 | host IP (obfuscated digits) |
| `UI=` | 8 raw bytes, decode 8 | DAT_004ce4c0/c4 | user id |
| `GI=` | 8 raw bytes, decode 8 | DAT_004ce4b8/bc | game/session id |
| `ST=` | 1 char, decode 1 | DAT_004ce6f2 | status char; uppercased (`&0xdf`), 'H' sets host flag DAT_004ce490=1 |
| `MSN=` | ≤15 chars, decode 4 | DAT_004ce448 | mission name; literal `****` means none |
| `MIP=` | ≤0x32 chars, decode 15 | DAT_004ce76c | mission/session IP or info string |
| `ML=` | 8 chars, decode 8 | nolist buf +0 | melee/coop label |
| `SL=` | 8 chars, decode 8 | nolist buf +0x18 | second label |
| `SK=` | 1 char, decode 1 | DAT_004ce6e8 | session key char |

Fields terminate on space, `&`, or NUL. After all fields,
`DAT_004ce6e6`/`DAT_004ce6e7` track whether an ST field was ever seen.

### Field obfuscation

Before parsing each field, the parser calls the decoder at 004d038f, which
rewrites the first min(len, width) characters of the value **in place**:

```
plain[i] = encoded[i] - (key[i] - 0x30)    for i < min(len, width)
key = "GOMFHEJLIKMEHIG"                    (15 chars, indexed from 0 per field)
```

The key string sits in the executable immediately before the `Default`/`Delete`
session text (file offset 0xcdc29 in the CD binary, as a repeated
`GOMFHEJLIKMEHIG` pattern). Encoding is the inverse addition. CGoldIP's join-
mode injector adds per-position constants `[23,31,29,22,24,21,26,28,25,27,29,
21,24,25,23]` - exactly `key[i]-0x30` for i=0..14 - independently confirming
the algorithm. Because the maximum decode width is 15, the key never wraps;
index always restarts at 0 for each field.

Outbound grammar encoding: `+`→`%2B`, space→`+`, CR/LF stripped. Host session
announcements `+`-escape spaces in the game name. Heartbeat: 1 send per 0x259
(601) ticks while hosting; the master-loss timeout is 301 ticks. See
`nw_session_heartbeat` 004cf2e9 and `nw_lobby_poll` 004cf0cf.

### Master server endpoint

- Hardcoded IP `204.242.172.221` (twice - primary/fallback strings at
  0040ebbe/0040ebe1), overridable via NW.CFG (two ints parsed by
  `nw_config_load` 0040ec20 into DAT_0040ec0c/10).
- Master traffic rides the Winsock UDP side channel (netsock_* functions
  004dad10–004db360), not DirectPlay.

## Lobby state machine

`nw_lobby_main` 0040ed45 coordinates transport, roster, start, and mission
agreement. Not every branch or failure outcome has been validated live:

- host 'H' / join 'J' roles in DAT_0040eb51; 10-slot player roster
- transport selector `nw_transport_open` 004ced35: classes 1–4
  (serial/modem/network/IPX-era). Class 4 is the network submenu path and
  remaps submenu choices 4,3,1,other to connection-type values 4,3,1,2 in
  DAT_004ce6cd before session creation.
- `nw_session_host` 004cee96 / `nw_session_join` 004cecd0 publish the local
  0x1c-byte player-info record (see below) through transport vtable +0x48
  (`004da7e0`), with a flag argument of 1 for host, 0 for join. These
  values are arguments to the transport call, **not** identified
  application-message type bytes. Both adopt the assigned player id
  from DAT_004e7ee4.
- Lobby control messages are plaintext dwords compared as first-dword matches
  in `nw_lobby_poll` 004cf0cf:
  - `Start Game\0` - 11 bytes, bytes 4–7 = host session id DAT_004ce460,
    broadcast to all roster ids by `start_game_send` 004cf655; return magic
    0x8a50.
  - `Quit Host` - 10 bytes; return magic 0x9b61.
- The host rebroadcasts the session announcement every 0x259 ticks with
  MSN/SK fields while waiting in the lobby.
- The start helper `004cf655` requires at least two players. The
  lobby host start guard also requires a nonzero OR of roster flag bytes
  at offset 0x15 (DAT_0040eb50). That OR is **not** a unanimous READY
  vote. The non-shortcut mission-selection branch exchanges six-byte
  proposals and uses a 0x167-tick bound; see below.
- `nw_player_list_refresh` 004cf985 bubble-sorts the roster and places the
  host id first. Host-migration behavior after a departure is not established
  by roster order alone.
- Joiner path has a `555-1212` modem placeholder string.

### Lobby application messages and start handshake

These are DirectPlay session payloads, not NovaWorld master-plane
announcements. Their sender identity comes from the transport; the
first dword of each text token is compared by `nw_lobby_poll` 004cf0cf.

| payload | direction / condition | observed receiver action |
|---|---|---|
| `Start Game` template, 0x0b bytes | Non-host sends to host with bytes 4..7 zero; requires at least two roster players (`004cf655`). | Host sets the start latch and rebroadcasts with bytes 4..7 replaced by the host session id (`004cf0cf`, `004cf655`). |
| Same 0x0b-byte payload with nonzero id | Host sends to all other roster ids. | Joiner adopts the id as host id, sets the start latch; poll returns 0x8a50. A zero id is ignored on the joiner path (`004cf0cf`). |
| `Quit Host`, 10 bytes | Host sends to other roster ids on lobby leave while the session is active (`004cef99`). | Poll returns 0x9b61; caller leaves the lobby flow (`004cf0cf`, `0040ed45`). |
| Mission proposal, 6 bytes | Each participant sends after start; `0040ed45` uses `004cf75b(6)`. | Compare the proposed mission token against the local token; first/second agreement passes and mismatch/timeout branches are in `0040ed45`. |

After start, `0040ed45` can launch immediately when the selected
mission token is nonzero and either its aggregated mode flag is set
or its first byte is `M`/`m` (`0040ed45`, branch at `0040f13d`). Otherwise the
mission-selection branch exchanges proposals. For the proposal,
the send sites at `0040f40c`, `0040f453`,
`0040f59e`, and `0040f5e5` fill a one-byte marker `0x01`,
a four-byte mission token, and a one-byte selection/status field
before sending six bytes. The token is compared as a dword at
`0040f45f` and again in the second pass at `0040f5f1`; the two passes
have different UI state fields. The exact meaning of the final byte,
the timeout path for a nonresponding peer, and whether a mismatch
retries or closes the session require a native host/join trace.
The 0x167 bound is a lobby agreement timer, **not** a mission-end
quorum timeout.

The separate DirectPlay **system** join/leave notifications are
handled by `004d4450` and update roster occupancy callbacks. They
are not interchangeable with `Quit Host` or the in-mission type-5
`DIE` payload.

### Oracle lifecycle state mapping

This table maps observed transitions, not Rust server states. Roles,
menus, and network phases are distinct; no `resolving`, `MISSION_RESULT`,
server restart, or rematch epoch is decoded in this application wire.

| Phase | Entry and outbound action | Received action / next phase | Evidence |
|---|---|---|---|
| Discovery | NovaWorld master announces host/session data via the obfuscated key=value grammar, or CGoldIP injects bootstrap parameters. | Choose host/join and transport; no lockstep input yet. | `004cfe00`, `004cf2e9`, `0040ed45` |
| Session open | Host creates a DirectPlay session; joiner opens one. Both publish the 0x1c-byte player-info record and acquire a player id. | Roster refresh and compatibility checks precede start. | `004cee96`, `004cecd0`, `004cf985`, `0040ed45` |
| Lobby waiting | Host periodically advertises; both roles poll for `Start Game` and `Quit Host`. | At least two players plus the host start guard permit the request/broadcast handshake. `Quit Host` exits the lobby flow. | `004cf0cf`, `004cf655`, `004cef99`, `0040ed45` |
| Start negotiation | Joiner sends a zero-id request to the host; host rebroadcasts an id-bearing start token to peers. | Accepted start returns 0x8a50 and proceeds to a launch/selection branch, not directly to the first simulation tick. | `004cf655`, `004cf0cf`, `0040ed45` |
| Mission agreement | On the non-shortcut branch, peers exchange six-byte token proposals in two passes. | A nonzero token with the aggregate mode flag or an `M`/`m` first byte takes a direct launch path instead. On the proposal path, matching tokens proceed to mission loading; mismatch and timeout outcomes are not fully established. | `0040ed45` |
| In mission | Each player sends type-2 input; type-3 requests a missing ring entry. Objective commands `0x0e/0x0f` ride *inside* type-2 control records, not as lobby text. | The frame barrier waits for matching tagged input; type-4 chat is displayed, and type-5 `DIE` triggers frontend/session cleanup on receipt. | `0045141f`, `00451298`, `004516ef`, `004b72c2` |
| Death or objective end | A multi-player player-death branch calls the respawn selection/initialization path; win/lose/end triggers and command tags update game state. | The debrief shows co-op or melee rankings; local menu exit may tear down the session. No separate mission-end consensus packet is established. | `00437eac`, `00464474..004644ab`, `004b0e79`, `004b72c2` |
| Leave / cleanup | BAR0 `DISC` sends `05 44 49 45`; host lobby leave sends `Quit Host`. | A received type-5 length-4 payload invokes mission/frontend cleanup, not a neutral-input substitution for that player. Local teardown releases the session. | `004b72c2`, `004516ef`, `004b7a80`, `004cef99` |

The oracle's **pre-mission mission-token agreement is not an end-of-mission
quorum**. The decoded in-mission message dispatcher accepts types 2..5,
and the decoded exit path is a teardown, not an outcome declaration.
No equivalent of a server-collected `{tick,state,digest}` result or
same-socket rematch has been established from these paths. This is
negative evidence limited to the inspected application handlers, not
proof that every DirectPlay/system message or external NovaWorld service
has been exhaustively captured.

The retail game has an in-band objective-end tag `0x0f` and a distinct
debrief-exit tag `0x0e` (`004acde8`); neither is a dedicated network
packet. Multiplayer `RMIS`/playback controls are gated off in the ESC
menu when player count is at least two (`004b72c2`). BAR0 `DISC`
sends `DIE` and tears down. A player killed during an active
multiplayer mission instead uses `00437eac` to choose a respawn point
farthest from other player positions. These facts establish an
Oracle-first default death/exit behavior; a coordinated server
restart and end-declaration quorum are separate product rules.

### Player-info record (0x1c bytes, base DAT_0040eb60)

| offset | size | meaning |
|---:|---:|---|
| 0x00 | 4 | version/build key - compared byte-swapped against peers; a peer advertising a *higher* value aborts the launch (`version too new` path) |
| 0x04 | 4 | game/session compatibility key - compared for equality; mismatch aborts |
| 0x08 | 12 | player name (copied from pilot record) |
| 0x14 | 1 | unknown/padding |
| 0x15 | 1 | mode flag: bit 0x80 of DAT_0041262d - ORed across roster into DAT_0040eb50 (vote/mode accumulator) |
| 0x16 | 1 | mode flag: bit 0x40 of DAT_0041262d - summed across roster into DAT_0040eb4f |
| 0x18 | 4 | mission preference dword; when zero the host adopts the lobby selection DAT_004ce448. Value first char 'M'/'m' selects the melee launch path |

Version enforcement detail: the comparison byte-swaps both dwords (network
order) and rejects peers whose version is *greater* than ours - an older
executable refuses to play with a newer one, but not vice versa.

## Session-message types (in-mission)

`net_message_pump` 004516ef dispatches on the first byte:

| type | length | meaning |
|---:|---:|---|
| 2 | 10 | lockstep input packet - the core replication message |
| 3 | 4 | synchronisation/generation packet (handler 0045152d) |
| 4 | ≤64 | text chat |
| 5 | 4 | player exit |

Sending goes through the wrapper at 004cf75b: ebx==0 selects the broadcast
form FUN_004da8c0, otherwise the directed form FUN_004da880 to one roster
slot.

### Type 2 - lockstep input packet (10 bytes)

Produced per frame by `net_packet_build_send` 0045141f. The exact application
payload layout is:

| offset | size | meaning |
|---:|---:|---|
| 0x00 | 1 | type byte `0x02` |
| 0x01 | 4 | first latched input-state dword, little-endian |
| 0x05 | 4 | second latched input-state dword, little-endian |
| 0x09 | 1 | ring-sequence byte, always ORed with `0x80` |

The construction writes the two input dwords at offsets 1 and 5 and writes the
sequence byte at offset 9 (raw disassembly 0045161a–00451626 and decompile
0045141f). The two dwords are the same latched input-state pair
(DAT_004acd18/DAT_004acd1c) consumed by the demo recorder, so replays and
network play share one input representation. A ring buffer of 8 slots holds
recently sent input states; each entry is tagged with a sequence byte ORed
with 0x80. Type-2 messages are emitted only when player count ≥ 2.

The frame barrier at 00451298 waits until every active player's next sequence
number has arrived (sequence comparison masked to 7 bits, matching the 8-slot
ring). Received inputs are written into the per-object control bytes at
DAT_0046ed80 stride 8 - the same control bytes the local input path writes -
so the sim tick cannot distinguish local from remote aircraft. The receiver
uses the sender/player slot implicitly associated with the transport message,
not a player-id byte inside the type-2 payload.

### Type 3 - input retransmission request

Type 3 is a 4-byte retransmission request for the lockstep ring, not an
object-table checksum packet. The sender at 00451631 constructs:

| offset | size | meaning |
|---:|---:|---|
| 0x00 | 1 | type byte `0x03` |
| 0x01 | 1 | requested sequence byte, ORed with `0x80` |
| 0x02 | 1 | player/slot byte supplied in BL by the timeout path |
| 0x03 | 1 | zero |

The frame barrier at 004512fc–00451360 invokes this sender after the
0xfa-tick stuck-peer timeout. The receiver at 0045152d treats byte 1 as the
requested tagged sequence (`ch` in the raw loop at 00451553), scans the local
eight-entry sent-input ring for that sequence, and retransmits the matching
10-byte type-2 record. It ignores bytes 2 and 3. DAT_00449b2c suppresses
repeated processing of the same request dword. If the requested sequence is
not present in the ring, the handler takes the error/teardown path at
0045155e–004515c8 (nine calls to 004d78a0 followed by 004dbea0) rather than
inventing replacement input. If a ring entry is present but its stored
sequence-copy byte does not match the request, the handler either returns
without retransmission or takes the stale-input teardown branch; only the
exact-match case emits the replacement type-2 packet.

### Type 4 - chat

See "Text chat and macros" below - fully decoded.

### Type 5 - player exit

Exactly four bytes: `05 44 49 45` - type byte 5 followed by ASCII `DIE`.
The ESC-menu disconnect handler writes all four bytes at 00451508–00451513
(reached from 004b72c2) and sends length 4 before tearing down the session.
The dispatcher accepts type 5 only when the message length is exactly 4;
on receipt `004516ef` calls `004b7a80` followed by `0040eaae`, the
frontend/session cleanup path. It does not substitute neutral inputs for
just the departing player's object in that receiver.

## Transport stack

- The stock session layer is DirectPlay. `net_init` 004d3790 imports
  `DirectPlayCreate`, creates an IDirectPlay object, and allocates an
  0x8000-byte message buffer. `net_open` 004d4360 is the DirectPlay `Open`
  call (vtable+0x18) with flags 0x100 when hosting; DAT_004e7ee8 is the host
  player id.
- `net_select_protocol` 004da540 chooses between two vtables:
  - table 004e40c0 - DirectPlay implementation: net_init 004d3790,
    open-session variants 004d3900/3a10/3b70/3cb0, enum-sessions 004d3e70,
    etc. This is the default table, selected with parameter zero.
  - table 004e41d8 - a parallel implementation whose transport-specific
    entries are thin wrappers around the shipped `NETSOCK.DLL`. Its wire
    protocol is decoded below.
- The Winsock table is nevertheless experimental/dead in the stock CD binary:
  the only statically present call to `net_select_protocol` is at 004cf0b6
  and passes zero, selecting DirectPlay; the function's address is not taken
  elsewhere. In addition, vtable entry +0x68 (the broadcast-send slot by
  analogy with DirectPlay entry 004d4870) points to the initialized-flag
  stub 004d60c0 rather than to a send implementation. It ignores its message
  arguments and returns 1 once initialised; entry +0x70 is the same stub,
  while its DirectPlay counterpart is not a datagram send routine. Thus the
  NETSOCK format is a useful reimplementation-native or patched-client
  transport, but it is not a complete unmodified-stock-game interop path.
- Stock DirectPlay-over-TCP/IP uses TCP ports 2300–2400 and 47624 (per the
  DirectPlay standard and the CGoldIP readme). The game never hardcodes
  these; they are DirectPlay service-provider internals.
- The small AF_INET/SOCK_DGRAM wrappers at 004dad10–004db360 inside WC3.EXE
  are a different, simple UDP side channel used for NovaWorld master traffic
  and IP Remote Control telemetry. They are not the NETSOCK.DLL session
  transport despite the similar names.

### Winsock vtable inventory (004e41d8)

Entries are byte offsets in the abstract network table. Entries 0–5 are the
same connection-record list helpers in both tables.

| offset | function | semantics |
|---:|---|---|
| 0x00 | 004d56b0 | create connection-record list entry |
| 0x04 | 004d57f0 | destroy connection-record list entry |
| 0x08 | 004d3750 | destroy all connection records |
| 0x0c | 004d5850 | find connection record by its first 16-byte key |
| 0x10 | 004d3770 | find connection record by ordinal |
| 0x14 | 004d5880 | renumber connection records |
| 0x18 | 004d58a0 | initialise: call `netsock_Init`, allocate the 0x8000-byte `Net Message Buffer` |
| 0x1c | 004d58d0 | shutdown: call `netsock_Close`, free the message buffer, clear state |
| 0x20 | 004d5900 | initialise TCP/IP: dereferences its argument once and passes that dword to `netsock_InitTCPIP` |
| 0x24 | 004d3a10 | inherited DirectPlay service-provider connector |
| 0x28 | 004d3b70 | inherited DirectPlay service-provider connector |
| 0x2c | 004d3cb0 | inherited DirectPlay service-provider connector |
| 0x30 | 004d5920 | close TCP/IP through `netsock_CloseTCPIP` when active |
| 0x34 | 004d59d0 | start session enumeration through `netsock_EnumSessions`; callback 004d5950 converts replies into connection records |
| 0x38 | 004d5a40 | stop enumeration (`netsock_StopEnumSessions` jump) |
| 0x3c | 004d5a50 | join session through `netsock_JoinSession` |
| 0x40 | 004d5b90 | host session through `netsock_HostSession` |
| 0x44 | 004d5cd0 | close session (`netsock_CloseSession` jump) |
| 0x48 | 004d5ce0 | create local player through `netsock_CreatePlayer`; hosting copies the player id to DAT_004e7ee8 |
| 0x4c | 004d5da0 | destroy local player through `netsock_DestroyPlayer` |
| 0x50 | 004d5ec0 | stub returning zero |
| 0x54 | 004d5ed0 | receive pump: `netsock_GetMessage` into the 0x8000-byte buffer; control events are filtered by 004d5dc0 |
| 0x58 | 004d5f50 | send application data to server (`netsock_SendToServer`) |
| 0x5c | 004d5f50 | same entry point; the reliable/unreliable distinction collapses because the transport is UDP |
| 0x60 | 004d5fd0 | send application data to one client (`netsock_SendToClient`) |
| 0x64 | 004d5fd0 | same entry point; reliability distinction collapses |
| 0x68 | 004d60c0 | broadcast slot in the abstract interface, but implemented only as an initialized-flag/no-op stub |
| 0x6c | 004d6050 | get player name through `netsock_GetPlayerName` |
| 0x70 | 004d60c0 | second broadcast slot, same no-op stub |
| 0x74 | 004d60d0 | query host/server player id through `netsock_GetServerId` |
| 0x78 | 004d60f0 | cancel pending join (`netsock_CancelJoin` jump) |

The directed-send wrappers 004d5f50/004d5fd0 treat a zero DLL result as
success, result 0x10 as a transient busy/full condition, any other nonzero
result as error 1, and exhaustion as error 2. While the busy result persists
they pump the game's message loop through 004dbde0 and retry up to 0x800
times. This retry is a local queue-policy behavior, not a network
acknowledgment or retransmission protocol.

The receive filter at 004d5dc0 consumes NETSOCK queue message types
0x1050–0x1053. It invokes the installed join/leave/session callbacks at
DAT_004e7f1c/20/28/2c and only forwards packets whose queue tag is a nonzero
player id to the game as application data.

## NETSOCK.DLL session wire protocol

`NETSOCK.DLL` is a 15,872-byte shipped DLL. Its exported functions are at
image base 0x10000000; the relevant evidence addresses below are
`netsock_InitTCPIP` 10001070, socket initialisation 10003200–10003340,
`netsock_send_inner` 10003350, `netsock_receive_inner` 10003450, enumeration
100021d0–100023f0, join negotiation 10002430–10002660, player management
10002820–10002e80, and the host/client network threads 10002070/10003060.

### UDP endpoints and addressing

- Protocol: IPv4 UDP only (`socket(AF_INET, SOCK_DGRAM, 0)` at 10003290).
  There is no TCP listener and no TCP mode.
- The receive socket is bound to `INADDR_ANY`, UDP port **3874** (0x0f22),
  and put in nonblocking mode (100032d7–10003302).
- A second, unbound UDP socket is used for sending (10003320). Consequently
  the source port is ephemeral, but every destination sockaddr is explicitly
  built with port 3874 (100033e9–1000342d). Source ports in incoming packets
  are discarded; peer identity is only the IPv4 address.
- `netsock_InitTCPIP` stores the dotted-quad target string through
  `inet_addr` (10003340). Enumeration probes are directed to that one
  configured address. This is point-to-point discovery, not LAN broadcast
  discovery, unless the configured string itself is a broadcast address.
  Because replies are sent to fixed port 3874 rather than the sender's
  ephemeral UDP source port, there is no NAT-traversal behavior; Internet
  use presumes a directly reachable/forwarded UDP 3874 endpoint.
- Both socket send and receive buffer sizes are requested as 64 KiB. The
  staging allocation is the reported receive-buffer size plus four bytes.
- There is no transport-level acknowledgment, retransmission, ordering, or
  duplicate suppression for application data. Retries exist only for the
  session-control handshakes. Application messages are best-effort UDP.

### Outer datagram framing and checksum

Every UDP datagram payload consists of a little-endian 32-bit check word
followed by one inner NETSOCK packet. There is no outer length field; the
inner length is `udp_payload_length - 4`.

Let `P` be the inner packet and `L` its byte length. First compute
`crc32_mpeg2(P)`: MSB-first polynomial 0x04c11db7, initial value 0xffffffff,
no final XOR. This exact table-driven implementation is at 1000338c–100033ad
and the table begins at 10005010; the standard check value for ASCII
`123456789` is 0x0376e6e7.

For `L < 32` the datagram is:

| UDP payload offset | contents |
|---:|---|
| 0x00 | little-endian CRC32/MPEG-2 of `P` |
| 0x04 | `P[0..L-1]` unchanged |

For `L >= 32`, the first 32 inner bytes are bit-transposed rather than sent
in clear. Encoding is:

```text
packed = 0
for i in 0..31:
    packed |= (P[i] & 1) << i
    Q[i] = (P[i] & 0xfe) | ((crc >> i) & 1)
for i in 32..L-1:
    Q[i] = P[i]
datagram = u32le(packed) || Q
```

Thus bit 0 of each of the first 32 inner bytes is replaced by successive
CRC bits, least-significant CRC bit first; the removed original low bits are
packed into the first UDP dword. The receiver applies the inverse permutation
at 100034f7–10003538, recomputes the CRC over the restored inner packet, and
rejects the datagram if it differs (10003570–10003598). This is an integrity
check plus low-bit obfuscation, not encryption.

All integer fields inside the inner NETSOCK packet are little-endian x86
fields. IP byte order appears only in sockaddr structures, not in these
packet bodies.

### Inner control-packet grammar

Every inner packet starts with:

| offset | size | meaning |
|---:|---:|---|
| 0x00 | 2 | little-endian message type |
| 0x02 | 2 | little-endian total inner length, including these four bytes |
| 0x04 | variable | type-specific body |

Decoded control types:

| type | length | direction/use | body layout |
|---:|---:|---|---|
| 0x1010 | 0x14 | enum probe to configured target | +0x04: 16-byte application GUID |
| 0x1011 | 0x104 | enum reply | +0x04: complete 0x100-byte session descriptor |
| 0x1020 | 0x54 | join request | +0x04: 16-byte application GUID; +0x14: 64-byte password field |
| 0x1021 | 0x0c | join response | +0x04 u16 status; +0x06 u16 reason; +0x08 u32 host/server player id or -1 |
| 0x1030 | 0x90 | create-player request | +0x04 u32 client creation serial; +0x08: 0x88-byte player record |
| 0x1031 | 0x0c | create-player response | +0x04 u32 status (`0` success); +0x08 i32 assigned player id or -1 |
| 0x1032 | 0x08 | destroy-player request | +0x04 u32 player id |
| 0x1033 | 0x08 | destroy-player response | +0x04 u32 status |
| 0x1040 | 0x04 | client-leave notification | no body |
| 0x1041 | 0x08 | leave response | +0x04 u32 status |
| 0x1052 | 0x04 | host shutdown/connection-loss notification | no body |
| 0x1080 | app len + 0x0c | application data | see below |

Types 0x1050, 0x1051, and 0x1053 are local queue events generated inside the
DLL (player-created, player-destroyed, and link-statistics notifications);
they are not transmitted as wire control packets. Type 0x1052 is both a wire
shutdown notification sent by the host to its endpoints and the local event
enqueued when a client-side silence timeout declares the connection lost.

### Session descriptor (0x100 bytes)

The type-0x1011 enum reply carries this descriptor verbatim at body offset
4. WC3's constructor at 004d5b90 establishes the layout:

| descriptor offset | size | meaning |
|---:|---:|---|
| 0x00 | 4 | structure size, always 0x100 little-endian |
| 0x04 | 4 | flags; WC3 uses base value 7 and `netsock_HostSession` ORs in bit 0x08 when a nonempty password is present |
| 0x08 | 4 | maximum player count |
| 0x0c | 4 | zero/unused in the oracle path |
| 0x10 | 0x80 | NUL-terminated session name |
| 0x90 | 0x40 | NUL-terminated password field |
| 0xd0 | 0x10 | connection/session key used to match an enumerated session in the local cache |
| 0xe0 | 0x10 | application GUID |
| 0xf0 | 0x10 | four little-endian user/descriptor dwords copied from host-session arguments |

The application GUID bytes are
`11 2a 6e b4 d2 85 d1 11 a6 de 00 00 c0 94 ba bf`, the memory form of
`{B46E2A11-85D2-11D1-A6DE-0000C094BABF}`. In a private/session-password
reply the host zeroes the 0x40 password bytes before sending the descriptor
(10002907–1000291a). WC3's host constructor leaves the +0xd0 connection key
zero; because enumeration is directed at one configured host address, this
still selects that host in the normal direct-IP flow.

The 0x88-byte player record carried in type 0x1030 has this WC3-constructed
layout (004d5ce0):

| record offset | size | meaning |
|---:|---:|---|
| 0x00 | 0x80 | NUL-terminated player name bytes |
| 0x80 | 4 | opaque user-data pointer/value supplied by the caller, copied verbatim |
| 0x84 | 4 | opaque user-data length supplied by the caller |

NETSOCK copies all 0x88 bytes transparently and does not dereference the
+0x80 value as a wire address. In the WC3 call path that value is a pointer
into the sender process and therefore has no meaningful remote address
semantics; it should be treated as opaque compatibility data.

### Session state machine

1. `netsock_InitTCPIP` creates/binds the UDP sockets. `netsock_EnumSessions`
   starts a thread that sends type 0x1010 probes to the configured target IP.
   It retransmits one probe every 50 loop iterations of approximately 20 ms
   (about once per second) until stopped.
2. A host receiving a probe whose application GUID matches sends type 0x1011
   with its session descriptor. The client caches up to 32 replies by sender
   IP and invokes the WC3 enumeration callback for each.
3. `netsock_JoinSession` looks up the requested descriptor's +0xd0 key in
   that enumeration cache to obtain the server IP, then sends type 0x1020
   join requests approximately once per second.
4. The host validates the application GUID, compares the NUL-terminated
   password when the private bit is set, and allocates an endpoint slot.
   Only the NUL-terminated password string is interpreted; bytes after the
   NUL in the fixed 64-byte join-request field are uninitialized sender
   padding in the oracle but remain inside the length and CRC. Type-0x1021
   rejection uses status 2 with reason 1 (bad password), 2
   (application/session key mismatch), or 3 (no endpoint/slot). Acceptance
   uses status 1, reason 0, and returns the host's server player id in the
   +0x08 dword. The joining client then enters client mode and starts its
   network thread.
5. Player creation is a confirmed transaction: client type 0x1030 carrying
   the fixed 0x88-byte player record; host response type 0x1031. Player
   destruction likewise uses type 0x1032 and response 0x1033. Client leave
   uses 0x1040 and response 0x1041. Host shutdown uses 0x1052.
6. Control handshakes are retried by the DLL threads. Application data is
   not retransmitted. Host-side endpoint bookkeeping also has silence-based
   cleanup; these timers affect peer eviction but do not alter the wire
   layout.

### Application-data framing (type 0x1080)

For an application message `A` of length `N`, both `netsock_SendToServer`
(10001ae0) and `netsock_SendToClient` (10001a10) construct:

| inner offset | size | contents |
|---:|---:|---|
| 0x00 | 2 | `0x1080` little-endian (wire bytes `80 10`) |
| 0x02 | 2 | `N + 0x0c` little-endian |
| 0x04 | 4 | reserved/unspecified padding |
| 0x08 | N | application bytes `A[0..N-1]` |
| 0x08+N | 4 | reserved/unspecified trailing padding |

The DLL does not initialise either four-byte padding field. Because all
messages are staged in one reusable heap buffer, stock bytes there are reuse-
dependent; they are not sequence numbers, ids, checksums, or otherwise
interpreted. Receivers discard them by stripping 0x0c from the total length
and returning only the `N` bytes at +0x08. A compatible implementation may
send zero padding and must include it in the CRC because it is part of the
inner packet.

Host-to-client packets are directed to the endpoint IP associated with the
target player id. Client-to-host packets are directed to the server IP. The
UDP bit-transposition/CRC wrapper above is then applied. No ordering or
reliability is added.

### Concrete lockstep datagram

The common 10-byte type-2 application message (`N=10`) therefore has inner
length 22 (0x16). Before outer framing its logical bytes are:

| inner offset | contents |
|---:|---|
| 0x00–0x01 | `80 10` |
| 0x02–0x03 | `16 00` |
| 0x04–0x07 | four unspecified padding bytes |
| 0x08 | `02` game message type |
| 0x09–0x0c | first input-state dword, little-endian |
| 0x0d–0x10 | second input-state dword, little-endian |
| 0x11 | sequence byte ORed with 0x80 |
| 0x12–0x15 | four unspecified trailing padding bytes |

Because 22 < 32, no bit transposition is applied. The UDP payload is exactly
26 bytes: a little-endian CRC32/MPEG-2 of those 22 inner bytes followed by
the inner bytes verbatim. UDP destination port is 3874.

`WC3.MNU` user-facing transport tree:

- `>MULT<` `Multi-Player War Games` rows: `NovaWorld~NOV0` → `>MNOV<`,
  `IPX Network~IPX1` → `>MIPX<`, `Modem~MOD3` → `>PHON<`,
  `Serial~SER4` → `>MSER<`, and `Define Chat Macros~CMAC` → `>CMAC<`.
  - NovaWorld submenu: `Browser` (`|BA=0`) or `NovaWorld Client` (`|BA=1`),
    then `Connect~NEJ4`.
  - IPX submenu: `Join an IPX Game~NEJ1` / `Host an IPX Game~NEH1`.
  - Modem: five phone-book entries `PL00`–`PL04` plus `Wait for Call~ANSW`.
  - Serial: COM1–COM4 selector (`|AA=0`–`|AA=3`), then
    `Join a Serial Game~NEJ4` / `Host a Serial Game~NEH4`.
- After a transport session exists, `>NETX<` is the battlefield picker and
  `>MP01<` is the melee arena submenu. `>NETX<` also carries
  `Break Connection~DISC`.

## UDP position telemetry packet (IP Remote Control)

`multiplayer_position_packet_send` 004b8321 and
`multiplayer_position_packet_receive` 004b841e form a separate single-peer UDP
telemetry channel. Both functions require `DAT_00412658 != 0` and
`DAT_0040eb48 == 1` - a one-player gate making clear this is not the session
replication path. `WC3.MNU` exposes an `IP Remote Control` edit option, but
the exact option-variable linkage to DAT_00412658 remains unproven.

### Wire layout

The normal transmitted datagram is exactly 0x18 bytes. There is no type,
magic, player id, sequence number, timestamp, checksum, or length word - only
six big-endian 32-bit words:

| offset | source/object state | meaning |
|---:|---|---|
| 0x00 | `DAT_0043f2e0[obj]` | world x, fixed-point |
| 0x04 | `DAT_004412e0[obj]` | world z, fixed-point |
| 0x08 | `DAT_004432e0[obj]` | world y/altitude, fixed-point |
| 0x0c | `DAT_0047ed80[obj]` | yaw, 32-bit angular units |
| 0x10 | `DAT_00480d80[obj]` | pitch, 32-bit angular units |
| 0x14 | `DAT_00482d80[obj]` | roll, 32-bit angular units |

The object index is `[DAT_004a7d94]`, the first entry in the player-object
mapping table. The sender reads each little-endian object word, executes
`bswap`, stores the outgoing copy at 004b82d8–004b82ef, and sends those 24
bytes. It also maintains a second byte-swapped copy at 004b82c0–004b82d7;
that adjacent copy is the receive staging area, not additional wire data.

The receiver loops while `netsock_bytes_available` reports data, receiving
every pending datagram into the same 0x18-byte buffer at 004b82c0. Only after
the drain does it `bswap` the six words back and write them to the object
arrays, so when several datagrams are pending only the final drained datagram
produces a visible object update. The receive call supplies a 0x18 buffer
length but the dispatch does not validate that a datagram was exactly 0x18
bytes, does not inspect a sender identity, and has no sequence ordering. The
final drained datagram is applied to the first mapped player object.

### Endpoint and rate

- First-use initialisation resolves the NUL-terminated host string buffer at
  0041ba70 through `netsock_resolve_host` 004dafd0 and calls `netsock_init`
  004daf70. Both endpoint port fields involved in this path are initialised
  with 2000 (0x07d0). The host buffer is empty in the static image and is
  filled by command-line/configuration parsing.
- `netsock_buffer_init` sets 64 KiB socket send/receive buffers and allocates
  the packet staging buffer.
- Both the camera-tail send gate and the receive pre-pass invoke the sender
  only while `DAT_004b82b0 == 0`. The first invocation initialises the
  endpoint, sets `DAT_004b82b0 = 1`, builds and sends one datagram. No direct
  later write returning this flag to zero appears in the executable. Thus the
  byte-exact static behavior is a one-shot initial position/announcement
  datagram, followed by receive draining every presented camera frame. If a
  runtime path re-arms the flag indirectly it has not been identified; there
  is no evidence for a recurring per-frame position stream.

## Player slots and object indices

Several similar-looking index spaces must not be conflated:

- `DAT_0040eb44` is the local player slot number, treated as one-based by the
  camera/mapping code.
- `DAT_0040eb48` is the active player count used by lobby, sim, chat, and
  lockstep gates.
- `DAT_004a7d8c` is the currently selected/tracked object index.
- `DAT_004a7d90` is the local-player object-index alias used by camera and
  HUD paths.
- `DAT_004a7d94 + 4*n`, n=0..9, is the ten-entry multiplayer player-slot →
  object-index mapping table. Mission initialisation fills these ten entries
  with -1, and player object creation writes object indices in join/spawn
  order. `sim_frame_step` iterates entries 0..`DAT_0040eb48-1` from this
  table.
- Camera table indexing uses `[slot*4 + 004a7d90]`; because player slots are
  one-based, slot 1 resolves to `DAT_004a7d94`, the first real mapping entry.

`mp_respawn_point_select` 00437eac evaluates candidate respawn objects against
the current positions of all mapped players except the respawning player;
the selection loop does not check the other players' hull/alive bytes.
It uses the octant horizontal distance approximation and chooses the
candidate whose nearest other player is farthest away, then copies
that point's position/orientation into the spawn state. It iterates
candidate indices downward and accepts equal scores, so an equal-score
tie chooses the lower candidate index. The resulting object index is
written back into the next free `DAT_004a7d94` entry.

The `<10` special cases in targeting and HUD code are object-index tests, not
DirectPlay player-id tests. Object indices 0–9 are the special aircraft cohort
(player/wingman/human-controlled objects) and are the only indices with six
entry target-memory tables. `hud_target_box_draw` uses a memorized position
triple for targets in object slots 0–9 and live positions for ordinary
objects. Memorized positions refresh only while line of sight is maintained,
so special aircraft can be painted at a stale last-seen position; ordinary
objects do not receive that treatment.

## Cooperative and melee structure

Mission headers define the mode explicitly:

```text
Mission Type (0=COop 1=Melee)
```

- The multiplayer menu's battlefield screen (`NETX`) offers
  `Head-2-Head: Comanche Melee` plus co-op entries for the campaign
  operations: Gallant Venture, Frozen Friendship, Firm Resolve, Desert
  Endeavor, Swift Justice, Providence, Far Reach, Kingpin, and Southern Star.
- The melee submenu contains eight arenas: Red Rock Mesa (`MP01`), Cool
  Desert Night (`MP02`), Snow Island (`MP03`), Meadow Land (`MP04`), Wild
  Wetlands (`MP09`), Storm Troopers (`MP06`), River Runner (`MP07`), and
  Frozen Free-For-All (`MP08`).
- All shipped `MP01`–`MP09` mission headers inspected use mission type 1
  (Melee). `MP05` exists in `RESOURCE.PFF` as an additional melee arena even
  though it is absent from the shipped menu list. Campaign co-op missions use
  mission type 0; `C2M1` is a representative type-0 mission.
- End-of-mission text distinguishes the modes: melee uses the kills/deaths
  ranking template (`MPS1`/`MPS2`), while co-op uses the team targets/other/
  deaths template (`COP1`/`COP2`).
- Neither the lobby roster nor the session-announcement grammar exposes a
  team selector. Co-op is mission-selected and team-oriented; melee is the
  free-for-all/head-to-head mode. Any finer faction assignment is mission
  object data rather than a lobby negotiable.

## Text chat and macros

No networked digitized-voice protocol appears in the multiplayer dispatcher.
The voice-sounding audio helpers are local radio/copilot sample playback. The
networked communication system decoded here is text only.

- Scan code 0x13 (`R`) opens message capture when the game is not in the
  playback/modal state that diverts keys through `DAT_004be5f8`. Activation
  sets `DAT_004be602=1`, clears the first editable character, initialises
  `DAT_004be60c=1`, and writes the low byte of the local player slot
  `DAT_0040eb44` to `DAT_004be610`.
- While `DAT_004be602==1`:
  - scan 0x01 (Esc) cancels;
  - scan 0x1c (Enter) accepts/sends;
  - scan 0x0e (Backspace) deletes, never erasing the sender byte at index 0;
  - printable ASCII in the key event is appended at `DAT_004be610[len]`
    while `len < 0x3e`;
  - `|`, `<`, `>`, and `~` are explicitly rejected.
  Thus the editable text is at most 61 bytes after the leading sender byte.
- F1–F9 insert the nine user-definable chat macros configured by the
  `Define Chat Macros` menu. Macro text is copied through pointer table
  004be594, with up to 28 bytes scanned for the 0x1e terminator. The macro
  text replaces/loads the editable buffer before Enter.
- On accept the input buffer is NUL-terminated, copied into the display buffer
  at `DAT_004be65f`, and given a 900-unit display lifetime in
  `DAT_004be608`. If at least two players are active it is also emitted as a
  type-4 session message. The emitted packet is at most 64 bytes total:
  byte 0 = type 4, payload byte 0 = sender slot byte, payload bytes 1..n =
  ASCII text plus NUL; short payloads are padded to a minimum payload copy of
  four bytes. The send path uses the broadcast/player-zero form of the player
  data sender.
- Incoming type-4 messages strip the type byte, copy the payload into the
  same `DAT_004be65f` display buffer, force NUL termination, set
  `DAT_004be608=900`, and play the message notification. The display lifetime
  is decremented by the camera/HUD update path. `DAT_004be602==2` is a
  separate numeric-input mode, not chat and not voice.

## Pilot stats record (NovaWorld ranking)

```
TIME= MISS= TYPE= RANK= HKIL= HDIE= KILL= CHTR= FLT= SCR= VER=3.51.11 CD= CO= NAM=
```

(nw_stats_submit - see fn-db notes). The `VER=3.51.11` field shows protocol
version discrimination exists; the reimplementation can negotiate its own
version space. The `R`/`D` digits embedded in the stats template at fixed
offsets come from the player-record mode bytes DAT_0040eb75/76 (`|0x30`).

## Implementation plan for the Rust networking layer

Dependency order, each stage testable against oracle evidence:

1. **Deterministic sim core** - prerequisite for everything. Lockstep is only
   as good as the determinism: fixed-point math, object iteration order, RNG
   seeding must exactly match the oracle or desync detection fires instantly.
   Validate with demo playback (same input dwords) before any networking.
2. **Input representation** - reproduce the latched input dword pair
   (DAT_004acd18/1c semantics) shared by demo recorder and netplay. This is
   the payload of the type-2 packet.
3. **Local loopback lockstep** - implement the ring-buffer sequence tagging,
   the frame barrier, and the input-table write path as transport-agnostic
   Rust traits; test with two in-process peers before touching sockets.
4. **Session transport** - implement the typed message layer (types 0/1
   player-info, 2 input, 3 input-resend, 4 chat, 5 exit) with the oracle's
   broadcast/directed semantics. The decoded NETSOCK UDP format is the
   practical first transport for reimplementation-to-reimplementation play:
   it is small, exact, and avoids DirectPlay. Do not treat it as unmodified-
   stock interop, because the stock binary never selects the Winsock table
   and that table's broadcast slots are no-op stubs. Stock-game interop
   still requires either a DirectPlay-compatibility shim over TCP
   2300–2400/47624 (much harder; DirectPlay protocol emulation) or a patched
   oracle client that selects/completes the NETSOCK table.
5. **Lobby/roster** - player-info record exchange, version checks, roster
   sort, Start Game/Quit Host, mission-token agreement. Host migration
   after a departure remains unverified; sorted roster order alone
   cannot specify its behavior.
6. **Session discovery** - replacement master server speaking the key=value
   grammar with the `GOMFHEJLIKMEHIG` field obfuscation. The window-title
   channel is an optional bootstrap path for stock-client interop.
7. **Chat/macros** - already fully specified; implement exactly.
8. **Host migration** - transport disconnect and host succession need
   native validation before treating roster order as a complete algorithm.
9. **Skip** - modem/serial transports, IPX, and the IP Remote Control
   telemetry plane are dead weight; do not implement except as documented
   stubs. NovaWorld ranking/stats upload can be a community-server feature
   later.

## Remaining open items

- How the frame barrier completes peer timeout/drop handling after the
  0xfa-tick retransmission-request path, and how host migration interacts
  with in-mission state.
- Mission-token agreement: the two six-byte proposal passes are visible
  in `0040ed45`, but the status byte, mismatch recovery, and the
  0x167-tick timeout's user-visible result need a trusted host/join trace.
  Player-info bytes 0x15/0x16 are mode/roster aggregates, not a
  demonstrated unanimous READY protocol.
- End-of-mission consensus: no application-level end-quorum packet is
  present in the decoded lobby or in-mission handlers. A native
  two-player win/lose/debrief capture is needed to determine whether
  there are any other transport/system events on those paths.
- Exact lobby semantics of the four user/descriptor dwords at session-
  descriptor offsets 0xf0–0xff. They are transported verbatim in NETSOCK
  enumeration replies but are not needed for the UDP checksum/framing layer.
- The exact bytes in type-0x1080 padding are sender-generation dependent in
  the oracle because the DLL reuses an uninitialised staging buffer. They
  are semantically irrelevant and receiver-discarded; this is not a dynamic
  protocol unknown, but captures can confirm that zero padding is accepted
  in interoperability tests.
