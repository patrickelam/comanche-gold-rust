# Modern Server-Authoritative Multiplayer

This specification defines the multiplayer architecture. The server is the
only gameplay authority; clients render a replicated presentation world and
predict only their own airframe.

## 1. Authority and presentation boundary

- Exactly one server-owned `cg_core::Sim` advances at 60 Hz for a running
  epoch. `cg-core` remains deterministic and sequential and never learns
  about sockets, wall-clock time, rendering, or threads.
- Clients never step a complete mirror `Sim` in modern mode. The local
  presentation world is a typed replica assembled from authoritative server
  snapshots and deltas.
- Single-player and multiplayer presentation consume the same typed
  mission-view boundary. The view exposes object transforms/velocities,
  object type identity, visual AI channels, player lane state, mission/HUD
  state, terrain-independent render inputs, and one-shot presentation events.
  It exposes no mutable `Sim` and no gameplay-authority write path.
- Ownship prediction is a client-side presentation/prediction layer. It uses
  the canonical packed-control conversion and airframe integrator, but writes
  only predicted presentation state. Authoritative server snapshots rebase
  it; prediction never decides hits, damage, deaths, objectives, mission end,
  or remote entity state.

## 2. Versioning, admission, and mode selection

- Lobbies use `sync_mode: "modern"` and require the capability token
  `modern_mp_v2`. Join is rejected clearly when the token is absent.
  `"modern"` is the server, REST, MCP, and web-create default when a new
  lobby omits `sync_mode`; the legacy mode names `"lockstep"` and
  `"authoritative"`, and clients without `modern_mp_v2`, receive explicit
  rejections rather than a fallback.
- The outer lobby control frames occupy the `0x01..=0x22` range; modern
  epoch state occupies `0x40..=0x4f`.
- A client requests a seat with `JOIN` (`0x01`). Its JSON payload carries
  the outer `PROTO_VERSION`, `lobby_id`, `player_name`, `capabilities`,
  `mission_sha256`, and `modern_codec_version`. The legacy `password`
  field remains in the schema, but current clients leave it empty.
- The server answers with `JOIN_ACCEPT` (`0x02`) or `JOIN_REJECT`
  (`0x03`). Acceptance carries the assigned slot, lobby identity and
  state, roster, mission reference/hash/size, modifiers, enhancement
  permissions, optional UDP port/token, `sync_mode`, and the server codec
  revision. Rejection carries a JSON `reason` string.
- `JOIN` advertises the capability tokens the client understands.
  `"mission_sync"` and `"modern_mp_v2"` are mandatory for every lobby:
  the former certifies the mission-bundle transfer/hash handshake, and the
  latter certifies the thin-client wire family. `"join_auth"` is required
  only when the target lobby has a join password.
- `JOIN` carries the client's exact `MODERN_CODEC_VERSION`. The server
  rejects a missing or mismatched codec before seating with a reason
  naming both revisions, and `JOIN_ACCEPT` echoes the server codec for the
  client to verify. `MODERN_CODEC_VERSION` is also carried in every modern
  state message; a post-negotiation decode mismatch is corrupt or hostile
  traffic rather than a supported peer configuration. The current version
  is 7; version 7 lane entries add multi-cannon servo command/state lanes.
- `PROTO_VERSION` has one shared definition in `cg-netproto`; client and
  server do not maintain independent copies.
- Epochs use the existing lobby epoch counter. Entity identity is always
  `(object_index, generation)`; a recycled slot with a new generation is a
  new entity and must not inherit interpolation, events, or render state.

### Password-protected join handshake

A lobby with `join_password` never accepts the password on the wire. The
client must advertise `join_auth`, leave `JOIN.password` empty, and answer
the server's challenge:

1. The server sends `JOIN_CHALLENGE` (`0x21`) as JSON:
   `{scheme, password_salt, nonce, join_sha256}`.
2. `scheme` is `cg-join-auth-v1`. `password_salt` is the lobby verifier's
   salt. `nonce` is fresh for the challenge. `join_sha256` is the SHA-256
   of the exact JOIN payload bytes, binding the proof to that request.
3. The client computes `password_hash` as the lowercase hex SHA-256 of
   the UTF-8 bytes of `password_salt` followed by the UTF-8 password
   bytes, then computes `response` as the lowercase hex SHA-256 of the
   UTF-8 bytes of `"cg-join-auth-v1|" + nonce + "|" + join_sha256 + "|" +
   password_hash`.
4. The client sends `JOIN_AUTH` (`0x22`) as JSON `{response}`. The server
   recomputes the expected proof from the stored salted verifier and
   compares it in constant time; the plaintext password and verifier hash
   never leave the server.

A nonempty `JOIN.password`, a missing `join_auth` capability, a malformed
challenge response, or a response for different JOIN bytes is rejected
before seating. This handshake prevents password transmission and casual
replay, but it is not transport encryption: a passive observer can still
offline-guess a weak lobby password from the visible challenge/proof.
Operators should use strong unique lobby passwords.

## 3. Input transport and application policy

`MODERN_INPUT` (`0x40`, client→server, UDP preferred, TCP accepted) is a
binary frame. UDP is an optimization, not a correctness requirement: the
client starts on UDP when a binding exists and moves all modern input to TCP
when the UDP uplink proves stale, while preserving the same sequence spaces
and exactly-once edge rules:

```text
u8  codec_version
u32 epoch
u32 input_seq
u8  flags
u8  edge_count
[u8;8] packed_oracle_control_record
```

- `input_seq` is monotonic per client epoch inside one of two independent
  sequence spaces. `flags & 0x01 == 0` is the continuous space, sampled once
  per client 60 Hz input quantum. `flags & 0x01 != 0` is the dense edge
  space, in which a sequence number is allocated only when an edge exists.
  Sequence zero is reserved as the empty acknowledgement frontier in both
  spaces.
- Continuous state is bytes 0..3 plus the held level bits of bytes 6..7.
- Edge content is the one-shot content of the packed record: fire/scan
  quanta, waypoint-cycle quanta, actuator pulses, targeting pulses, command
  frames, and their parameters. `edge_count` is nonzero exactly when the
  record carries edge content, and the edge-sequence flag must agree with
  that classification.
- An edge-bearing input quantum is emitted as two records: first the exact
  edge record in the edge sequence space, then the stripped continuous-only
  axes/levels record in the continuous sequence space. The client
  retransmits edge-bearing records, unchanged and with the same edge
  sequence, until the server acknowledges their application or the epoch
  ends. Continuous-only records are never retransmitted.
- Uplink transport health is measured on the continuous sequence space only.
  The client compares the newest sent continuous sequence with the applied
  continuous frontier carried by input acknowledgements and coherent lane
  snapshots. If inputs remain outstanding and that frontier does not advance
  for one second while server traffic is still arriving, the client logs the
  transition once and sends subsequent continuous and edge records over TCP.
  Edge records keep their independent dense sequence space and retransmission
  rules; only the carrier changes. The fallback is a property of the client
  connection and survives an epoch reset on that connection.
- The server deduplicates by `(slot, epoch, sequence space, input_seq)`. It
  never blocks a tick waiting for input.
- For each lane, the newest received continuous record supplies the current
  axes/held levels. Continuous hold is bounded: while the stream is silent
  the newest axes fly for at most `CONTINUOUS_HOLD_LIMIT_TICKS` (60 ticks,
  one second) so ordinary loss and jitter never neutralize an actively
  flying player; beyond that window the lane flies the neutral record
  (centered axes, midpoint collective) until input resumes. An unattended
  failure therefore cannot hold a full-collective climb or a hard bank
  indefinitely near other players, and resumption is immediate with no
  reconnect ceremony. Departure neutralizes immediately.
- Pending edge-bearing records are applied in dense edge
  sequence order, at most one record's edge content per server tick, merged
  onto the newest continuous state (or the neutral record when the hold has
  expired). A later edge waits for a missing dense
  predecessor; retransmission therefore provides at-least-once transport
  while the applied frontier preserves exactly-once effect. Late edges are
  not dropped or reordered: because the client retransmits unacknowledged
  edges indefinitely, a lost predecessor is always repaired, and an edge
  applied after its original moment is the deliberate price of exactly-once
  dense-order semantics. Actuator pulses and fire quanta are safe under this
  policy because their physical/gameplay effect is idempotent-free exactly
  once regardless of application delay. Edge records do
  not refresh continuous axes, so retransmitted old stick positions cannot
  regress newer input.
- Server-side validation rejects malformed lengths, wrong epochs, sequence
  regression duplicates, impossible lane counts, and command frames whose
  bytes cannot encode the claimed command. Invalid frames are dropped and
  counted; they never mutate the sim.
- There is no fixed input lead. A record arriving before the next server
  tick is eligible for that tick. Network transit remains, but the protocol
  does not add an eight-tick structural delay.

`MODERN_INPUT_ACK` (`0x41`, server→client, UDP preferred) is emitted at
least whenever the acknowledgement frontier changes and periodically with
world updates:

```text
u8  codec_version
u32 epoch
u64 server_tick
u32 newest_input_seq_seen
u32 newest_edge_seq_applied
u32 continuous_input_seq_applied
u32 dropped_invalid_inputs
```

`newest_input_seq_seen` is diagnostic transport telemetry only because the
continuous and edge spaces are independent. Correctness uses the explicit
applied frontiers: `continuous_input_seq_applied` in the continuous space
and `newest_edge_seq_applied` in the dense edge space. The continuous
frontier is also the client's uplink-health signal described above.

## 4. State projection

The server projects authoritative state into three independent streams.

### 4.1 Initial/key baseline

`MODERN_BASELINE_CHUNK` (`0x42`, server→client, TCP only):

```text
u8  codec_version
u32 epoch
u32 baseline_id
u64 server_tick
u16 chunk_index
u16 chunk_count
u32 total_payload_len
bytes payload_chunk
```

The reassembled payload is the canonical binary `ModernWorldBaseline`
encoding. Chunks are bounded well below the transport frame ceiling; no
baseline relies on UDP or IP fragmentation. Baselines are sent on session
start, after a resync request, after an epoch mismatch recovery, and
periodically as refresh keyframes.

The baseline contains:

- epoch, baseline id, server tick, mission state/end latch, wind vector;
- every live or residue-visible replicated object, including index,
  generation, behavior, mission unit reference, type index, flags, hull,
  damage, age, position, velocity, attitude, effect/ordnance channels,
  collision extents needed by presentation, visual aircraft/ground AI
  channels, paint byte, ordnance owner slot, and object-slot lifecycle state;
- all player lanes: object identity, weapons and capacity, selected weapon,
  target links, target memory, target-tracking cache, independent active
  player-route waypoint cursor, stores-rail state, EFAMS flag, fire-control
  state, lane-resolved landing-support cue state, and complete ownship
  helicopter dynamics;
- player kill/death statistics, objective lanes and totals, shared highest
  waypoint progression, wingman state/order/handoff, guided-missile links
  needed by HUD ranges;
- baseline mission outcome state.

The client answers with `MODERN_BASELINE_ACK` (`0x43`, client→server, TCP):

```text
u8 codec_version
u32 epoch
u32 baseline_id
u64 applied_server_tick
```

The server records per-client baseline acknowledgements for telemetry and
resync decisions. A client that has not completed a baseline may render only
its loading state and local cockpit chrome, not stale world objects.

### 4.2 Incremental world updates

`MODERN_WORLD_DELTA` (`0x44`, server→client, UDP preferred, TCP fallback)
is a bounded datagram-sized application frame:

```text
u8  codec_version
u32 epoch
u64 update_seq
u64 server_tick
u32 baseline_id
u16 object_count
u16 event_count
u8  lane_count
u8  flags
...
```

- `update_seq` is a single monotonically increasing server stream sequence
  per epoch. Coherent world projection runs every sixth 60 Hz server tick
  (10 Hz). If one update produces multiple datagrams, each datagram receives
  its own sequence. Every update tick emits at least one heartbeat datagram,
  even when no object changed. Input acknowledgements are emitted every third
  server tick (20 Hz) and whenever an application frontier changes.
- Ordnance allocation is a narrow low-latency exception to the coherent
  update cadence. When a cannon round, rocket, or missile is allocated on a
  non-update tick, the server emits a supplementary
  `WORLD_DELTA_FLAG_ORDNANCE_PRIORITY` fragment in the same tick containing
  the newborn ordnance's complete object state and that tick's stable-id
  events. These fragments use ordinary stream sequences and complete-state
  recovery rules, but they are not coherent world snapshots: they carry no
  lane entries, do not heartbeat the world stream, and must not advance
  lane/mission state or re-anchor the remote interpolation clock. The next
  six-tick heartbeat remains the coherent lane/object snapshot stream.
- Fire-control lane state is a second narrow exception. When an authoritative
  target link, owner target-tracking cache, selected weapon, active waypoint
  cursor, or commanded cannon/rocket servo lane changes, the server emits a
  supplementary `WORLD_DELTA_FLAG_LANE_PRIORITY` fragment in that tick. These fragments
  carry complete entries for the changed lanes plus the exact-tick player
  object entry belonging to each changed lane; they carry no non-player
  object entries or events. The player object entries are required because
  ownship rebasing deliberately accepts only a coherent same-tick object,
  lane-dynamics, and input-frontier triple. Lane-priority fragments may
  advance lane/mission state at their own server tick, yet they are still not
  coherent object-world snapshots: they do not heartbeat the object stream
  and must not re-anchor the remote interpolation clock. Their player object
  entries may nevertheless join the per-entity interpolation sample history,
  which retains enough samples to span the remote presentation delay even
  when these fragments are dense. Routine per-tick servo chase is
  client-predicted and does not itself emit these fragments; the heartbeat
  remains the loss-tolerant fallback when one is dropped.
- Object entries are complete quantized object states. Coarse object-level
  change detection suppresses unchanged static objects; an entry is never a
  fieldwise patch against an unacknowledged datagram.
- Lane entries carry the small player/HUD state set, including that pilot's
  independent active waypoint cursor, selected weapon, weapon stores, target
  link, and the lane-resolved landing-support cue when that pilot is above a
  landable support object. Clients present the cursor from their own lane,
  not from the shared mission trailer. Team-mate and spectator HUDs resolve
  the observed player object back to its lane with full generation identity,
  so a remote pilot's selected weapon, ammunition counter, target link,
  target-tracking cache, and target-memory presentation follow that pilot
  rather than falling back to the local lane or cannon.
  Mission/objective/wingman state rides in a fixed trailer.
- One-shot events have server-stable `event_id` values. Ids are monotonic
  per epoch and cover positional sounds, direct voices, trigger effects,
  object allocation/retirement, weapon fire constructors, explosions, deaths,
  objective outcomes, respawns, and FARP rearm service reports. Clients
  deduplicate by id, so retransmits cannot double-play or double-apply an
  event.
- The server projection represents weapon-fire constructors, explosions,
  deaths, and respawns through their canonical scalar carriers:
  positional-sound constructor events, object lifecycle allocate/retire
  edges, and the per-tick object/lane state entries. The reserved event kinds
  `PLAYER_RESPAWN` (18), `EXPLOSION` (19), and `OBJECT_DEATH` (20) are not
  separately emitted; clients must derive those presentation edges from the
  canonical carriers rather than waiting for dedicated kinds.
- A FARP service pulse exists for one 60 Hz simulation tick and is therefore
  not represented as a sampled lane boolean in the 10 Hz world stream. The
  server projects each lane-resolved accepted service quantum as a stable-id
  positional sound event (sound 14, range class 5) at the serviced player
  object. This preserves exactly-once audible feedback under repetition and
  loss while ammunition state remains the only authoritative gameplay effect.
- Multiplayer player-cannon acceptance emits a stable-id positional sound
  event at the muzzle position. The event's object reference is generation-
  checked identity for the firing player, and its sound number/range class
  come from that lane's airframe profile (`GUN.WAV` 7/2, `TANKBOOM.WAV`
  10/1, or `CANNON.WAV` 12/2). Remote peers mix this event positionally.
  The firing peer suppresses the authoritative copy of its own cannon report
  because the oracle-style flat ownship voice and thin-client trigger
  prediction already provide local feedback; this suppression is presentation
  filtering only and does not consume or alter the replicated event stream.
  Single-player cannon construction retains the byte-evident oracle behavior
  of no positional constructor report.
- The server repeats one-shot events in heartbeat updates for roughly one
  second of epoch time. Repetition is loss tolerance, not new information:
  copies share one stable id and client deduplication makes them idempotent.
- Clients do not voice events at datagram-arrival time. Arrival time is a
  per-client accident of ingress scheduling, jitter, and loss recovery, so
  arrival-time playback voices the same trigger line at different moments
  on different machines and detaches positional audio from the interpolated
  world state it belongs to. Instead, clients hold each deduplicated event
  against its emission `server_tick` and release it once the presentation
  interpolation clock's server-tick estimate passes the emission tick plus
  the remote-interpolation delay — the same moment the interpolated visual
  world shows the state that produced the event. Every client slews its
  clock toward the same authoritative stream position, so release moments
  agree across clients within a presented quantum regardless of each
  client's individual network timing. Events arriving after their aligned
  release time (late loss recovery) voice immediately rather than not at
  all; a baseline application drops pending scheduled events because the
  clock reset invalidates their alignment.
- Targeted recovery baselines (resync replies, stale-ack repair) carry the
  stream's current baseline id without advancing it. Only broadcast keyframe
  baselines — session start and periodic refresh — advance `baseline_id`,
  so a recovering client never forces healthy replicas through a rebase.
- Updates are idempotent. Out-of-order application is safe because every
  object entry carries its server tick and clients never regress an object's
  last authoritative tick.
- A missing update sequence is tracked through a bounded reorder timer for
  diagnostics and late-fill accounting, but an isolated fragment gap does not
  by itself trigger resync: entries are complete states, movers are emitted
  again on later ticks, and periodic keyframes bound static-object loss.
  Extended starvation with no fresh heartbeat triggers `MODERN_RESYNC_REQ`
  and a fresh baseline. Stale objects are removed on authoritative
  retirement; missing updates never freeze input or rendering.

`MODERN_RESYNC_REQ` (`0x45`, client→server, TCP or UDP):

```text
u8 codec_version
u32 epoch
u32 last_baseline_id
u64 highest_update_seq_seen
u8 reason
```

Reasons are explicit: missing baseline, sequence gap, epoch mismatch,
object-generation inconsistency, decode failure, or reconnect.

## 5. Client replication and interpolation

- The replica store is indexed by `(index, generation)` and bounded to the
  oracle object-table domain. Spawn and despawn edges are authoritative.
- Remote entities interpolate between the newest two authoritative states
  at a render time offset of twelve simulation ticks (two full update
  intervals, 200 ms). The offset must span at least one full update
  interval: world updates arrive six ticks apart, so any delay below six
  ticks leaves the presentation clock permanently beyond the newest sample
  and every remote entity visibly steps back onto its sampled path each
  time an update arrives. The twelve-tick buffer means one entirely lost
  update still leaves a bracketing sample pair. This delay applies only to
  remote presentation; ownship input response is predicted and unaffected.
  Extrapolation from velocity is
  limited to a short missing-update window (`REMOTE_EXTRAPOLATION_CAP_TICKS`);
  after that the entity holds its
  last authoritative transform rather than flying indefinitely. Per-entity
  quanta spent interpolating, extrapolating, or holding are aggregated into
  the validation report (`remote_interp_quanta`/`remote_extrap_quanta`/
  `remote_hold_quanta`); clean-link playback should be dominated by
  interpolation.
- Ordnance is a deliberate low-latency exception to the twelve-tick entity
  buffer. Cannon rounds, rockets, and missiles are fast and short-lived, so
  holding them behind that buffer makes shots appear late and detached from
  the launcher. Newborn ordnance normally arrives in a same-tick priority
  fragment rather than waiting for the next six-tick coherent update. Its
  newest authoritative sample becomes visible as soon as that fragment or
  update arrives and is extrapolated by velocity across only the current
  update gap, still bounded by the same missing-update cap. The next complete
  authoritative sample replaces that estimate. Priority fragments never
  re-anchor the remote presentation clock because they are not coherent
  snapshots of the other entities. Non-ordnance aircraft, vehicles, objects,
  and wreckage retain the bracketing interpolation delay.
- The remote presentation clock advances by the number of fixed quanta
  represented by the presented frame, including catch-up quanta. Fresh
  authoritative updates establish a target clock rather than re-assigning it.
  That target is a moving stream position and advances by the same elapsed
  quanta; the clock slews toward it by at most 0.125 server ticks per
  displayed quantum. Advancing the target is required for stable playback:
  treating it as a fixed attractor would drag a synchronized clock backward
  between updates and then race it forward after each refresh, producing a
  velocity sawtooth in every remote mover. The bounded correction avoids a
  simultaneous visible jump in every remote object after a delayed frame or
  recovery update while still reconverging to newest tick minus twelve.
  Ownship prediction does not use this remote clock and receives no added
  latency from it.
- The render path never waits for every server tick. It consumes the newest
  complete replica state available at frame presentation time.
- Interactive clients schedule network work around input response. For each
  presented-frame batch, every fixed quantum first produces, publishes, and
  locally predicts its input. Nonblocking ingress and queued world-state
  service then run only on the final quantum that can affect that presented
  frame; earlier catch-up quanta never wait behind an inbound burst.
- The interactive ingress poll moves at most 32 kernel UDP datagrams into
  client queues per presented frame. Queued world-state decode/application
  has a 1200 µs display-thread budget per presented frame. Budget exhaustion
  is not loss: raw and decoded datagrams remain queued in ingress order and
  drain on later presented frames, with at least one queued unit processed
  after exhaustion so a large update cannot be stranded forever.
- Baseline decode is staged across presented frames in fixed-width entry
  steps. A baseline becomes visible only after its canonical payload has
  completely decoded, then application is an atomic full-replica reset; no
  half-applied baseline is presented.
- Network receive queues are bounded. The modern raw world-datagram queue
  holds 256 frames, the decoded delta queue holds 96 frames, and complete
  decoded baselines are bounded to two. Overflow preferentially drops a
  transform-only datagram: the fixed world-delta header exposes the event
  count without decoding the object entries, so obsolete complete-state
  transforms are expendable while once-only event carriers are retained
  whenever any transform-only victim exists. A pathological backlog made
  entirely of event carriers still cannot grow without bound; dropping one
  of those copies is explicit diagnostics-visible loss, and recovery relies
  on the server's bounded stable-id repetition window or resync. Stable
  event identifiers, input acknowledgements, baseline identifiers, and
  resync ordering are correctness state and are never treated as ordinary
  expendable transform data.
- Events are drained once into the same audio/effects presentation consumers
  used by single-player. Duplicate event ids are dropped before drain.
- Local periodic audio cadences must not consume the newest coherent server
  tick directly: that value is quantized to world-update arrival bursts and
  can remain unchanged across several presented quanta. WARNLOCK instead uses
  the smooth presentation-clock server-tick estimate with stateful absolute
  32-tick boundary detection. Repeated views of one tick cannot overlap
  voices, a catch-up or recovery jump emits at most one warning voice, and
  backward clock slew cannot replay a boundary that already fired.
- Render bindings must survive in-place type morphs in both directions.
  Aircraft death retemplates the object slot to a fixed wreck type record,
  and the render binding is wholesale-rebound to that type's template. The
  replaced live binding is preserved on the binding itself, because the
  reverse transition exists in multiplayer: respawn returns the object to
  its live type, and the player airframe's sentinel live type has no entry
  in any dead-template table. Without restoration the wreck binding is
  permanent, the type-validity render gate rejects the object every frame,
  and the respawned player is invisible to every peer forever.
- Radar terrain visibility in thin-client mode must probe the oracle
  line-of-sight ray march with endpoints taken from the replicated view.
  The object-indexed probe reads positions from the local startup sim,
  which never ticks in modern mode; probing through it silently compares
  stale spawn poses and the scope stays empty regardless of what the
  replica holds. The terrain height field itself is static, so the same
  ray march is exact once its endpoints come from the view.

## 6. Ownship prediction and reconciliation

- Each input quantum produces the same packed oracle control record sent to
  the server. The client immediately applies its continuous airframe content
  to a predicted ownship object for the next presented frame.
- Prediction uses `OracleControlFrame::physics_control_frame` and the shared
  airframe dynamics implementation. It carries the complete
  `HelicopterDynamics` state and uses the mission terrain/wind services.
- Once the replicated ownship hull is dead, input records remain queued for
  acknowledgement-frontier accounting but no longer run the live-airframe
  integrator locally. The server death head and wreck verb are authority-only;
  treating pilot records as live-airframe inputs in that interval manufactures
  wreck motion that every subsequent snapshot has to correct.
- Prediction is not exact where authoritative state depends on the single
  shared master RNG stream, object collisions, damage, weapon recoil, other
  players, or server-side actuator/lane mutation. These divergences are
  expected and are handled by bounded correction, not hidden.
- Authoritative ownship updates rebase prediction, but only from a coherent
  same-tick sample: the object pose, the lane's complete helicopter
  dynamics, and both applied-input frontiers must all describe the SAME
  authoritative server tick and object generation. To make such samples
  exist, every lane snapshot carries its `continuous_input_seq_applied` and
  `newest_edge_seq_applied` frontiers in the lane wire state itself (wire
  codec version 3); the client pairs the lane entry with the object entry
  at exactly the lane's server tick. Heartbeat player objects are never
  suppressed server-side, and lane-priority fragments carry their changed
  lanes' player objects at the same tick for this purpose. A missing
  exact-tick object entry therefore means its datagram was lost; prediction
  is then retained unchanged rather than rebased from mixed-tick state, and
  the next lane-priority fragment or coherent heartbeat provides a usable
  pair. Rebasing from mixed-tick state replays the wrong input
  window: inputs already integrated into the newer object state are
  integrated a second time, producing velocity-proportional correction
  jumps at every rebase — the dominant hitching mechanism observed in
  real play.
- Inputs already applied by
  the server are discarded; unacknowledged inputs are replayed in sequence
  over the authoritative base. Replay provenance covers both frontiers
  independently: a pending input whose edge sequence is still beyond the
  snapshot's edge frontier replays its original edge-bearing record (an
  unapplied actuator pulse must not disappear), while one whose edge the
  server has applied replays its continuous-only record (no actuator ever
  integrates twice). Each rebase resets to the authoritative base before
  replaying, so repeated rebases never accumulate duplicate pulses.
- Routine baseline refreshes do not reset prediction. A delayed TCP
  baseline whose server tick is older than already applied UDP state is
  rejected; a newer baseline is reconciled through the ordinary rebase
  path with the outstanding input queue and visual smoothing intact. Only
  epoch changes, object generation changes, death/respawn, or genuine
  teleport-scale discontinuities force a prediction reset.
- Small translational and attitude errors are smoothed over a bounded time.
  Large discontinuities, death, respawn, teleport, generation changes, or
  lifecycle transitions snap immediately and clear the prediction error.
- Local weapon firing may show a muzzle/trigger effect immediately, but it
  creates no confirmed hit, damage, ammunition consumption, objective effect,
  or authoritative ordnance. The authoritative ordnance spawn event remains
  the only confirmed world effect.
- The implemented thin-client trigger effect is the ownship cannon report:
  while the cannon is selected and replicated eligibility state permits fire,
  the client plays the flat CANNON.WAV ownship voice immediately on the first
  held quantum and then at the oracle's eight-tick cannon cadence. This is
  presentation-only prediction. It does not mutate the replicated ammunition
  lane or spawn local ordnance, and packet loss/server rejection can make it
  a false positive that later reconciliation simply leaves unconfirmed.
  Rocket/missile launch objects and their positional reports remain
  authoritative-server effects.
- Ground-platform lanes never use the unconfirmed feedback voice. Their
  discharge constructors submit the positional direct-fire report per
  accepted authoritative shot (the oracle mixer submission the helicopter
  class-0 path lacks), so the correct ownship report already arrives with
  the world stream; the feedback voice would double every shot, and both
  its cadence window and its staged sample come from the aircraft fallback
  profile rather than the ground roster.

## 7. Server mission construction

The server constructs the authoritative `cg_core::Sim` from the same
verified mission bundle bytes the client uses:

- The mission bundle zip is extracted to a private temporary directory and
  mounted through `cg_asset::vfs::Vfs` above the retail `Cgold.pff`,
  `Resource.pff`, and `Kdv.pff` archives in the client's mount order. This
  gives the server the same precedence as the client's verified mission
  installation and loose-layer replacement.
- Terrain is loaded through `cg-render` with the mission header fields,
  matching the client's `FlightServices` closures
  (`direct_height_world`/`terrain_character`). `cg-render` supplies pure
  math/asset functionality; no windowing or presentation dependency enters
  the server.
- Mission objects spawn through the simulation half of the client spawn
  path: POS parsing with `separator_threshold`, `.AI` type parsing, enemy
  POS scaling, per-placement construction with the two
  `advance_oracle_rng_at` master-RNG draws per spawned object, dead-type
  registration, move-behavior configuration, cadence-lane seeding, and WING
  suppression.
- Player helicopters spawn into reserved object slots from consecutive
  STARTPOS slots with `mp_spawn_pose` deconfliction and the per-player
  common-init RNG draws.
- `init_player_slots` installs the per-slot lanes; each roster entry's
  `LoadoutSelection` is applied before tick 0 in roster slot order,
  matching client launch order. Aircraft lanes apply through
  `set_player_slot_loadout`; ground lanes compose through the same
  deterministic roster-table resolver as single-player construction
  (`cg_mission_build::ground_stores`), so the lobby byte counts overwrite
  only the families the vehicle's hardpoint fit allows and vehicles
  without a loadout profile keep their roster stores regardless of the
  bytes.
- Lobby modifiers resolve identically to the client: `ammo_multiplier`,
  damage scales, `infinite_ammo`, `invulnerable_players`,
  `gameplay_tuning`, and the `enhanced_rockets`/`enhanced_cannon`/
  `enhanced_hellfires` flags (`epoch_assets::options_from_modifiers`).
  Enhanced Hellfires keep ammunition, capacities, selection order, and HUD
  naming in the normal Hellfire lane; the flag changes only the guidance law
  of player-launched Hellfire rounds. `enhanced_render_distance` remains
  a client-local visual permission and never enters the simulation.
  `FlightTuning` is pinned to `FlightTuning::oracle()` because the server is
  the sole tuning authority.
- `local_player_slot` is 0 on the server. `Sim::digest()` hashes per-slot
  lanes in slot order and does not hash the workspace lane identity, so the
  server digest equals the client construction digest for the same applied
  inputs.

Each tick the server calls `sim.step_multiplayer(&records)` where
`records[lane]` is the `[u8; 8]` oracle control record for that lane. Every
player intent — axes, trigger level, fire quanta, weapon select, scan edges,
and commands — is encoded by the client's canonical
`pack_oracle_generation_control` path before transport.

Mission construction is one host-neutral implementation: both the client
(`mission_setup::build_mission_session_multiplayer`, which adds
presentation work on the result) and the server (`modern_epoch::run_epoch`)
call `cg_mission_build::build_mission` with explicit options. Correctness is
enforced by digest equivalence: the same mission stem, player count,
modifiers, and scripted per-slot control schedule must produce identical
`Sim::digest()` sequences on both hosts. The pinned construction digest
`0x2eacc4182eb45a23` and terminal digest `0x945d2f6cdc8dc585` for the fixed
C1M1 two-player schedule live in
`server/crates/cg-server/tests/mission_construction.rs` and the client-side
twin in
`engine/crates/comanche/src/session_tests/construction_parity.rs`. Modern
thin clients do not depend on construction details for rendering or input
response; they consume server-projected state.

## 8. Lifecycle

- Modern mission end is server-decided. Client `MISSION_END` declarations do
  not decide outcomes. The server broadcasts terminal mission state in world
  updates and then follows the existing lobby reset/rematch lifecycle.
- Disconnect freezes that lane's continuous input to neutral after any
  already queued edges drain. A reconnecting client may reuse the vacated
  roster slot while the epoch is running: it receives the frozen lane roster
  in a targeted in-progress START, repairs through a recovery baseline, and
  resets only that lane's transport/input sequence contract. Other lanes are
  not rebased or interrupted by the rejoin.
- Late join into an additional slot while running remains rejected.
  Spectating is a separate future mode, not implicit modern-mode behavior.

## 9. Instrumentation contract

Both server and client must report, at minimum:

- input-to-next-presented-frame latency and its p50/p95/p99 distribution;
- displayed-frame intervals and long-frame counts;
- remote update gaps, interpolation/extrapolation/hold time, resync count;
- ownship translational and pitch/yaw/roll correction magnitudes before
  smoothing, plus snap count;
- input packets sent/retransmitted/dropped/invalid, critical-control drops,
  and ack lag;
- separate packet/byte totals for coherent world updates, ordnance-priority
  fragments, lane-priority fragments, continuation fragments, input ACKs,
  events, baseline broadcast traffic, and targeted baseline recovery traffic;
- per-client UDP/TCP byte totals and rates, largest world-update burst,
  baseline burst size, queue depths, queue drops, UDP send errors,
  stale/duplicate update counts, resync count, coalesced transforms, dropped
  events, network-service budget exhaustion, and server tick overruns.
  Server epoch stream byte totals are canonical world-delta payload bytes
  before the three-byte transport envelope; per-client transport-edge totals
  include that envelope.

The interactive client also has an opt-in correlated windowed-frame log,
enabled with `--frame-diag <path>`. Each simultaneous client must select a
distinct path. From the repository root, append a client-specific flag to the normal client
invocation, for example
`build\target\release\comanche.exe --connect <host:port> --name <name> --frame-diag work\frame-diag-player1.log`. When it
is disabled, recording entry points cost only one atomic enable check.
Presented frames receive a monotonically increasing shell frame id and
monotonic microsecond timestamps. Ordinary frames are aggregated in bounded
120-frame windows; the log writes percentile rows for those windows rather
than one row per frame. Aggregate rows carry their frame-id range and
monotonic window start/end timestamps so they can be aligned with sparse
outliers. A frame whose interval or total work reaches 25 ms,
which consumed catch-up quanta, or which exhausted a network budget also
writes one sparse correlated outlier row containing the frame id, all stage
times, packet/byte counts, server update tick, catch-up quanta, pre-service
ingress queue depths/ages and post-service residual queue depths/ages, camera
translation/attitude deltas, translational and angular ownship correction,
remote interpolation mode counts, and baseline/resync/lifecycle transitions.
Post-service fields are residual backlog only; they must not be read as the
burst depth that entered service. `correction_*` is the pre-smoothing
authoritative/prediction mismatch, while `visual_correction_*` is the
presentation-only residual offset being decayed. Camera deltas are
the total visible motion; comparing them with those correction fields
separates input-driven movement from reconciliation-driven smoothing.
Aggregate rows percentile the positive positional magnitudes directly and
the absolute values of the signed attitude/correction components; sparse
outlier rows retain the signed components.

Frame timing definitions are explicit:

- `interval_us` is start-of-presented-frame to start-of-next-presented-frame.
- `total_us` ends when the shell's GPU present/submit call returns. That
  return is not a photon, scanout, or vsync measurement.
- `input_predict_us` is the parent span from input processing/publication
  through local prediction for the quanta in the presented batch;
  `flight_predict_us` is the nested airframe-integrator portion.
- `udp_receive_us` and `tcp_poll_us` are nonblocking ingress cost only.
  World datagrams counted there have not yet been decoded or applied.
  `udp_world_datagrams_deferred`, `udp_world_datagram_bytes`,
  `udp_input_ack_packets`, and `udp_input_ack_bytes` split the two dominant
  UDP frame classes before the coherent/ordnance/lane service breakdown.
- `baseline_decode_us`, `delta_decode_us`, `baseline_apply_us`,
  `delta_apply_us`, and `rebase_us` are the bounded queued-state service
  stages. Queue ages are residence time since release into the
  client-visible ingress stream, not network RTT or artificial impairment
  transit.
- `mission_view_us`, `presentation_update_us`, `camera_prepare_us`,
  `camera_update_us`, `audio_update_us`, `mission_render_us`,
  `convert_upload_us`, and `present_us` cover typed-view construction,
  panel/end/effects/music housekeeping, camera snapshot/missile-scan
  preparation, camera tracking/pose computation, positional/loop audio,
  indexed framebuffer rendering, shell framebuffer copy/upload, and GPU
  present/submit-call return respectively. `advance_us` remains the parent
  advance span, so unaccounted residue is the difference between it and the
  measured child stages rather than a named subsystem.
- `input_to_framebuffer_us` starts at the first modern input publication in
  a presented batch and ends at indexed framebuffer completion. Catch-up
  quanta cannot overwrite it with a later, artificially lower latency.
- `input_to_present_call_us` is `input_to_framebuffer_us` plus the measured
  shell conversion/upload and present-call durations. It is still not a
  photon/scanout latency.

The periodic netplay `DIAG` line uses `advance_call_us_avg` rather than a
per-confirmed-tick average: modern quanta return `Idle` even though their
publish/predict/service work is real, so dividing by only `Advanced`
outcomes would hide modern cost.

Digest parity remains a correctness check for the server journal, but it is
not evidence of smooth play by itself.
