# Player-Driveable Ground Vehicles — Implementation Spec

This document is a self-contained handoff for implementing player-selectable,
player-driveable ground vehicles in the Comanche Gold reimplementation. It was
written after a design exploration with the user; every decision marked
**[LOCKED]** is a user decision and should not be re-litigated without asking.
Items marked **[OPEN]** are deliberately left to the implementer.

Line numbers below were accurate when written but drift constantly — always
locate code by function/type name first.

## 1. Feature overview

The playable-helicopter roster (cg-aircraft) lets players fly airframes other
than the Comanche. This feature extends the same idea to ground vehicles: at
mission setup the player may select a land vehicle instead of a helicopter and
drive it manually — no waypoint following, no NPC driving AI — with manual
turret control, weapon cycling, collision, death/respawn, and full multiplayer
support. It is explicitly a fun/unbalanced feature; missions are designed
around helicopter speed and altitude and nobody pretends otherwise.

### Non-goals [LOCKED]

- **No naval vehicles.** `NANU`, `SHALDAG`, `LCAC` and anything sea-going is
  out of scope entirely.
- **No waypoint following / driving autopilot.** Driving is fully manual.
- **No NPC-style threat scan for the player vehicle.** Firing is manual;
  the player vehicle never auto-acquires or auto-fires.

### First roster: two-vehicle proof [LOCKED]

1. **HMMWV** (`HUMVEE.AI`) — wheeled, unarmed, 15 hp, `trck` move verb.
   Driving proof: isolates driving/collision/camera bugs from weapon bugs.
2. **T80** (`T80.AI`) — tracked, armed, 80 hp, `tank` move verb, articulated
   turret, high-priority target flag. The armed proof.

Unarmed vehicles beyond the HMMWV may join the roster eventually but are not
in the first pass. Guided-missile slot mapping is decided per vehicle when
such vehicles are added.

### Confirmed asset facts (verified against Resource.pff)

| Asset | Move verb | HP | Dead template | Notes |
|---|---|---|---|---|
| `HUMVEE.AI` | `trck` | 15 | `DEADHUM.AI` exists | plot: `tire,0,5` + `1prt` LODs |
| `T80.AI` | `tank` | 80 | `DEADT80.AI` exists | plot: `tank,0,10`/`tank,4,35`/`1prt,8`; high-priority flag set |
| `BMP-2.AI` | `tnk2` | 50 | `DEADBMP2.AI` exists | composite candidate for later |
| `BRDM.AI` | (wgun family) | — | `DEADBRDM.AI` exists | later |
| `M977.AI` | `trck` | — | `DEADM977.AI` exists | later |
| `M1A2.AI` | `tank` | 90 | **NO dead template exists** | do not pick for the proof; this is exactly the dead-template-absent hazard discussed in §7 |

The `.AI` files are text descriptors inside `Resource.pff` (extract with
`cg-tools pff extract`). Team bits in the stock files are 0/0 — missions
assign teams per object, and the player spawn path forces player team bits
regardless.

### Current player-roster survivability and reverse-speed baseline

The HP column is the player hull override, not necessarily the stock `.AI`
hit-point fact above. Reverse speeds are effective miles per hour before
fixed-point rounding.

| Vehicle | Player HP | Max reverse mph |
|---|---:|---:|
| BRDM-2 | 60 | 22.5 |
| BMP-2 | 100 | 18 |
| T-80 | 160 | 10.5 |
| T-90 | 180 | 9 |
| M1A2 Abrams | 180 | 22.5 |
| M3 Bradley | 100 | 18 |
| WZ551 | 100 | 21 |
| HMMWV | 30 | 27 |
| ZSU-23-4 | 100 | 15 |
| 2S6M Tunguska | 100 | 16.5 |
| SA-8 Gecko | 100 | 19.5 |
| SA-9 Gaskin | 100 | 22.5 |
| SA-13 Gopher | 100 | 16.5 |
| M109 Howitzer | 100 | 13.5 |
| M35 Truck | 30 | 18 |

## 2. Locked design decisions

### 2.1 Driving [LOCKED]

- **True reverse is required.** Not forward-plus-brake.
- Fully manual driving; no route following, no obstacle avoidance.
- Speed and drive feel use **per-vehicle roster constants**, not a global
  user/lobby tuning knob. Constants cover at least: max forward speed, max
  reverse speed, acceleration/braking/coast response, steering limits
  (angle for wheeled, yaw-rate for tracked), pivot-steering capability.
  Tracked acceleration additionally follows a chassis-level speed curve:
  4.87 times the roster rate at a standstill, linearly rising to 23.38
  times the roster rate at the directional speed cap. Wheeled acceleration
  is flat.
  Roster tracked braking is deliberately softer than an instantaneous stop,
  with full-speed stops in roughly the 2.4-3.0 tick range. Reduced-throttle
  and neutral-throttle tracked coasting is firmer than wheeled coasting,
  with an ideal full-speed coastdown in roughly 30 ticks.
- Constants must be deterministic integers/fixed-point. Human-readable
  authoring helpers (mph→units/tick, degrees→binary angle) at construction
  time are fine — cg-aircraft already does exactly this (`deg()`, `scale()`
  helpers in `cg-aircraft/src/lib.rs`). The object-unit scale is
  `0x15555` units/foot at 60 ticks/sec, so
  `mph × 0x15555 × 1.46667 / 60` gives units/tick.
- User-facing controls are new arcade vehicle controls — helicopter control
  semantics (collective/cyclic) must not leak into the UX, even though the
  wire representation reuses the same bytes (§3).

### 2.2 Turret [LOCKED]

- Hybrid manual-trim-over-lock-on model:

  ```text
  no lock:
      manual input slews an absolute manual turret command
  locked:
      fire control computes the baseline aim solution each refresh
      manual input increments persistent yaw/pitch trim
      commanded angles = baseline + trim, clamped to vehicle turret limits
  always:
      actual turret chases commanded angles at the vehicle's traverse rate
  reset:
      target change, target break, or explicit recenter action → trim = 0
      losing lock → current aim becomes the new manual baseline (no snap)
  ```

- Manual input wins while active *because it writes the trim*; there is no
  separate "override mode" — trim persistence is the mechanism.
- Turret input is designed as **quantized per-tick deltas**. Gamepad/keyboard
  produce rate-scaled deltas; mouse aim is a later addition because the
  shell currently exposes cursor position/buttons/wheel but no relative
  mouse-motion channel. Do not block the feature on mouse aiming.
- Firing is manual (trigger). The turret servo still enforces the vehicle's
  traverse rate — no instant aiming.
- **[OPEN]** tuning details: input deadzone, trim rate scaling, whether trim
  has a maximum independent of hard turret limits.

### 2.3 Weapons [LOCKED]

- Weapon cycling reuses the existing `WeaponSlot` availability machinery —
  direct-select actions plus cycle next/previous, exactly like helicopters.
- Each ground vehicle profile carries a small **weapon table** rather than a
  single stock `GroundWeapon` enum value. Entries carry the slot
  (`WeaponSlot`), ammo capacity/default, projectile/discharge kind,
  direct-hit damage against airborne and ground victims, cadence,
  mount/attachment info, and muzzle velocity. The damage split is roster
  data even when both sides initially preserve the oracle payload; it is
  the balancing lever that separates anti-air autocannons, ground-use guns,
  weak high-capacity coaxial guns, medium autocannons, and heavy tank/ATGM
  armament without inventing additional projectile behavior families.
- Stock fact that shapes this: `tnk2` vehicles (BMP etc.) are NOT independent
  cannon+rocket+missile systems in the oracle — the TNK2 helper is one GUN3
  discharge with control bit `0x40` selecting fixed-rocket vs missile spawn.
  A BMP with cannon + rockets + missiles is a player-only composite loadout.
  That is fine and intended, but implement it as a composite, not as exposure
  of stock behavior.
- Slot mapping: direct-fire primary guns → `Cannon`, coaxial machine guns →
  `Coax`, unguided rockets → `Rockets`, fire-and-forget guided missiles →
  `Stingers`, and beam-riding SACLOS anti-tank missiles → `Hellfires`. The
  `Hellfires` name is only the ammunition-lane/HUD compatibility label for
  ground vehicles: the discharge is `GroundDischargeKind::Atgm`, captures
  no target object, and rides the launcher-maintained barrel/designator
  beam. It is not the helicopter's laser-guided Hellfire behavior.
- Coaxial-gun presence is explicit weapon-table data: a vehicle carries a
  `Coax` entry only when the roster intends the weapon to exist, and that
  entry owns its cadence, capacity, mounts, muzzle velocity, and damage
  independently from the primary gun.
- Fire-report audio: the ground discharge constructors submit the oracle
  positional direct-fire report (`gun.wav` for the GUN1 family,
  `tankboom.wav` for GUN2) at the muzzle per accepted shot — including
  player shots — so the invented flat ownship cannon voice does not apply
  to ground platforms. That voice exists only because the helicopter
  player class-0 constructor submits nothing to the oracle mixer; for a
  ground vehicle it would double every shot, and the staged aircraft
  cannon asset is the wrong timbre for a ground gun besides. Multi-barrel
  mounts therefore pan correctly with each alternating barrel position.
- Direct-fire gun entries also carry a light/medium/heavy presentation class.
  Light guns and coaxial guns keep the stock cannon sight. Medium guns add
  bold centered holdover dots at 100/200/300/400 yards below that sight.
  Heavy guns use a compact tree at 200/400/600/800 yards without separate
  lead marks. Holdover positions are generated from the entry's muzzle
  velocity and the projectile integrator's discrete gravity, then projected
  in world azimuth/elevation so the gravity ladder does not lean with a
  sloped hull and remains correct under optical zoom. Because reticle
  coordinates are angular, equal range increments produce nearly equal
  visual spacing in the no-drag direct-fire model even though linear drop
  at the target grows quadratically.
- Trigger cadence is a flat continuous rate rather than a burst model. The
  baseline autocannon tuning uses practical real-world rates: BRDM-2 14.5mm
  at 24 ticks (150rpm) with 3/3 damage as the light-medium exception,
  BMP-2 30mm at 12 ticks (300rpm) with 15/15 medium damage, M3/WZ551 25mm
  at 18 ticks (200rpm) with 15/15 medium damage, and tank coaxial machine guns
  at 5 ticks (720rpm) with deliberately weak 1/1 light damage. Heavy
  direct-fire weapons retain the oracle 51/51 payload.

### 2.4 Collision [LOCKED]

- Collision *shape* is already per-vehicle via `CollisionProfile`
  (coarse/horizontal radius, lower/upper vertical extent), derived from type
  registration / 3DO parts. No new shape work is needed.
- Collision *response* becomes platform-dispatched: helicopter keeps the
  existing caseD response (gear underside, deck seating, hover cue, stability
  damage, yaw kick); ground vehicles get a new response.
- The ground response must NOT be velocity pushback alone: ground chassis
  integration rewrites `vx/vz` every tick, so impulses don't persist. Use
  pre-move blocking/sliding against the intended displacement and/or
  post-integration positional separation plus speed loss. Damage pulses via
  the central damage bookkeeping, tuned per vehicle (mass/collision-damage
  may become roster constants).
- **[OPEN]** exact response policy (hard stop vs slide vs bounce) — pick the
  simplest that feels acceptable; refine in the game-feel pass.

### 2.5 Multiplayer [LOCKED — full MP in scope]

- Full multiplayer support is part of the initial feature, using **input
  reinterpretation approach #1** (§3): the same packed 8-byte oracle control
  frame is reused with platform-branched semantics. The network layer was
  verified to treat control records as opaque `[u8; 8]` end-to-end
  (`comanche/src/net_client/epoch.rs`, server `simulation_driver.rs`) — no
  wire-format, relay, or replay-format changes are needed.
- `mp_respawn_player` (`cg-core/src/sim/player.rs`) currently hardcodes
  `Behavior::Helicopter` and must become platform-aware.
- Prediction (`comanche/src/prediction.rs`) is platform-branched. Ground
  ownship prediction integrates the same bit-exact drive-lane, chassis,
  and turret servo math the authoritative scan turn runs, shared as free
  functions in `cg-core/src/sim/ground.rs`
  (`player_ground_drive_lanes_tick`, `player_ground_chassis_tick`,
  `player_ground_manual_turret_tick`, `player_ground_turret_servo_chase`).
  The predictor carries the drivetrain/turret servo lanes alongside the
  object body (they are not part of `cg_core::Object`) and reseeds them at
  each rebase from the replicated articulation lanes: wire visual-ai slots
  2–6 carry steering and turret angles, slot 7 carries the signed speed
  lane. Authority-only state — collision response, fire control, the
  lock-on tracking baseline, magnetism — is never predicted; the
  rebase/visual-error machinery absorbs its divergence exactly like
  helicopter weapons and damage.
- Locked turrets are the one approximation: the tracking baseline depends
  on live target state the client cannot reproduce, so while a lock is
  held the predicted turret chases the rebased desired angles only and
  trim input applies at server round-trip latency. Unlocked (manual)
  turrets integrate trim bit-exactly and respond at input latency.
- Remote ground entities ride the replica's interpolated stream as before;
  the replica interpolates the ground visual-ai articulation lanes
  (steering, desired/actual turret angles) alongside the transform lanes.
  The behavior-polymorphic byte lanes (route/control, aircraft packed
  bytes, missile guidance state) never interpolate.

## 3. Multiplayer input reinterpretation (approach #1)

The oracle control frame is `OracleControlFrame` in `cg-core/src/replay.rs` —
8 bytes, copied per tick by lockstep networking, replays, and the modern
server relay. Byte semantics for helicopters (see the type's accessors):

| Byte | Helicopter meaning | Ground vehicle meaning [LOCKED] |
|---|---|---|
| 0 | roll cyclic (signed) | **steering** (signed; wheeled = steering angle demand, tracked = yaw-rate demand) |
| 1 | pitch cyclic (signed) | **throttle** (signed — positive forward, negative reverse; signedness gives true reverse for free) |
| 2 | pedal (signed) | **turret yaw delta** (signed, rate-scaled per tick) |
| 3 | collective (unsigned) | **turret pitch delta** — see encoding note below |
| 4 | fire quanta (low nibble) + target-scan quanta (high nibble) | unchanged — platform-neutral |
| 5 | command-packet tag (low bit) + waypoint-cycle count bits | unchanged — platform-neutral |
| 6 | gear/rotor/stores pulses, altitude lock, vertical stabilizer, hover hold, **trigger held** | trigger held unchanged; the six helicopter actuator bits are free for ground reuse — suggested: one bit = **brake**, one bit = **turret recenter/trim reset** |
| 7 | weapon class (low bits) + target break/memory/priority bits | unchanged — platform-neutral |

Encoding notes:

- Byte 3 is unsigned in helicopter semantics (0..255 collective). For turret
  pitch deltas, define a signed interpretation (e.g. excess-128 or
  reinterpret as i8 — pick one, document it in the code, and implement it in
  exactly one shared encoder/decoder pair so peers cannot diverge).
- Bytes 0–3 are copied verbatim into the merged generation latch by
  `merge_control_frame`, so axis-style ground inputs behave correctly through
  the existing latch machinery with no changes. Byte 6 latch bits already
  survive correctly too.
- Special-command packets (odd byte 5: end-mission, respawn request, etc.)
  are platform-neutral and must keep working.
- Host-side input production lives in `comanche/src/input.rs` /
  `mission_session.rs` where keyboard/gamepad state is packed into these
  bytes. The ground vehicle needs its own integrator producing the same byte
  layout with ground semantics — this is the "arcade controls" layer. New
  keybinds go in the table-driven `KEYBIND_SPECS` (`cg-core/src/config.rs`)
  plus `[gamepad]` axis support as needed.
- The sim must branch control-frame interpretation by the player object's
  platform, NOT by any global flag — mixed helicopter/tank multiplayer
  sessions are the whole point.

## 4. Architecture guidance

### 4.1 What `run_player_object_scan_turn` actually is

Despite the name, it is not a target scanner. It is the player object's turn
in the deterministic ascending object scan, hoisted ahead of the batched NPC
ground/aircraft passes so shared-RNG consumption order matches the oracle. It
owns, in order: the 256-tick music/alert scan, player weapon dispatch,
death/caseD sequencing, the player-object collision scan decision, helicopter
physics integration, collision response side effects, and projectile
insertion at the correct scan position. See
`cg-core/src/sim/ordnance/fire.rs` and the call sites in `cg-core/src/sim.rs`
(`step` and the multiplayer per-slot loop).

Implication: a ground player needs an equivalent deterministic player-turn
branch — driving, firing, collision, death, projectile insertion at the same
scan discipline. Either a platform branch inside this function or a parallel
arm called from the same sites. NPC behavior must stay byte-identical when no
ground player exists (digest-preservation requirement, §8).

### 4.2 Reuse vs skip in the ground AI

`update_ground_ai` (`cg-core/src/sim/ground.rs`) per NPC vehicle: threat scan,
aim recompute, fire-request write, turret servo chase, fire discharge, route
control, obstacle avoidance, chassis integration.

| Piece | Player vehicle |
|---|---|
| threat scan / aim recompute | REPLACE with manual/lock-trim control |
| fire-request write | REPLACE with trigger/ammo/cadence logic |
| turret servo chase (`desired/actual_turret_yaw/pitch`) | REUSE |
| discharge constructors | REUSE where the weapon matches |
| route control | SKIP entirely |
| obstacle avoidance | SKIP entirely |
| terrain contact/alignment | REUSE — but see the route-gate warning |
| chassis integration | REPLACE with player arcade controller (below) |

Important: `integrate_ground_vehicle` treats route byte 0 as inactive —
clears control/velocity lanes and returns before integration — and terrain
alignment currently lives inside the routed branch on a 16-tick cadence. Do
NOT fake a nonzero route: route following writes waypoint-capture latches
that can fire mission triggers. Extract or replicate the terrain-alignment
step for the manual-drive path instead.

Also important: stock ground weapon aim writes
`ai_state.desired_turret_yaw = bearing - object.yaw` — hull-relative angles.
The player lock-on baseline must use the same hull-relative convention, which
is exactly what the helicopter cannon fire control already computes
(bearing-minus-hull-yaw, azimuth clamped by a gun window) in
`update_cannon_fire_control` / `solve_mount_fire_control`
(`cg-core/src/sim/ordnance/gun.rs`). Strong reuse candidate for the baseline
solution math, including ballistic lead/drop.

### 4.3 Why the stock chassis integrator can't be the player controller

Verified properties of `integrate_ground_vehicle` / the TRCK/TRAC bodies:

- No reverse anywhere in either chassis.
- Tracked vehicles apply yaw rate regardless of speed (pivot steering is
  natural) and their speed is nearly direct/instant — no inertia model.
- Wheeled vehicles use circular-arc integration with a speed servo; below a
  small speed threshold steering recenters and motion stops; they cannot
  turn in place.
- Slope correction can seize the steering lane in oracle-specific ways that
  would feel like the car driving itself.
- Stock speed rail `0x4000` units/tick (×2 with control bit 0x80) is only
  about 7.7/15.3 mph — far too slow for fun.
- `vx/vz` are overwritten every tick from yaw×speed — they are outputs, not
  persistent velocity state, which is why velocity-pushback collision
  response doesn't work (§2.4).

Build a player-specific deterministic arcade chassis controller (integer
math only, no floats in sim) that uses the stock math as reference: wheeled
circular-arc with signed speed (reverse arcs naturally if you remove the
speed-floor shutdown; decide whether steering inverts in reverse — **[OPEN]**,
recommend yes for wheeled, no/independent pivot for tracked), tracked
yaw-rate pivot, speed servo with separate accel/brake/coast rates from the
roster constants. Keep populating the `GroundAiState` lanes
(`desired/actual` steering/turret lanes) because the renderer reads them for
articulation (`comanche/src/mission_objects.rs` articulation pass).

### 4.4 Profile/roster architecture

`VehicleProfile` (`cg-core/src/vehicle.rs`) is deeply helicopter-shaped:
rotor spool, collective response, flapback, translational lift, gear/bay,
EFAMS, hardpoints, autorotation. Do NOT weld ground fields onto it.

Recommended shape: a new `GroundVehicleProfile` plus a platform enum:

```text
PlayerPlatform
├── Aircraft(VehicleProfile)
└── Ground(GroundVehicleProfile)
```

Follow the cg-aircraft pattern (`engine/crates/cg-aircraft/src/lib.rs`):
per-module SPEC constants, `profile: fn() -> GroundVehicleProfile` function
pointers, compile-time shared between client and server, roster tests that
pin invariants. A new crate `cg-vehicles` mirroring cg-aircraft is the
natural home — check crate-layering rules with
`tools/check_architecture_boundaries.py` when adding it.

`GroundVehicleProfile` suggested fields: display name, `.AI` asset name,
chassis kind (wheeled/tracked), drive constants (§2.1), turret yaw/pitch
limits + traverse rates, target-scan range/aperture geometry, weapon table
(§2.3), hull override or use-`.AI` policy, collision mass/damage scaling,
camera offsets, articulation metadata. Scan geometry is the ground
counterpart of the aircraft sensor-range lever: `sensor_range_scale`
scales the observer-side acquisition radius, while circular/acquisition
horizontal half-angles shape the sweep in turret azimuth and the vertical
half-angle controls elevation tolerance about the scan plane. The
stock-equivalent profile preserves the oracle cone inequalities;
custom values switch the affected axis to a fixed-point tangent cone.

Spawn: `profile_spawn_facts` (`cg-core/src/sim/player.rs`) already parses a
selected `.AI` asset generically for hit points/model/collision and forces
player team bits — extend it for vehicle types rather than duplicating.
Mission construction already loads non-player `.AI` types into
`ObjectTypeRegistration`s with move verb/collision/attachments
(`cg-mission-build/src/mission_setup.rs`); the player-chosen vehicle type
must be present in the type table even when the mission script doesn't use
it — check how cg-mission-build currently injects the player aircraft type
and mirror that.

`MissionBuildOptions` already has `vehicle` + per-slot
`slot_vehicles: Vec<VehicleProfile>`; these need to become platform-aware
(e.g. `Vec<PlayerPlatform>` or a parallel list) through cg-mission-build,
the host menu/lobby, and the server.

### 4.5 Weapon dispatch branching

The player scan turn currently invokes the helicopter weapon-processing path
for every player. A ground vehicle must not fire helicopter cannon/rockets/
Hellfires through that path and ground turret weapons through another
simultaneously. Branch by platform: helicopter → existing path; ground →
ground discharge path driven by trigger/cadence/ammo. Weapon stores
(`WeaponStores`) can be reused conceptually — cannon rounds for guns,
rockets/Stingers/Hellfires lanes per the vehicle's weapon table — so rearm,
HUD counts, and loadout logic keep working.

### 4.6 Death, respawn, detection

- Player slots are deliberately excluded from the generic ground-vehicle
  death transition (`cg-core/src/sim/destruction/death.rs`) because
  helicopters use caseD death. Decide per platform: recommended for ground
  players is the authentic vehicle death transition (debris, explosion,
  wreck activation) since `DEADHUM.AI`/`DEADT80.AI` exist — but the dead
  template must be registered in the mission type table or the transition
  retires the object. Handle the absent-dead-template case explicitly
  (mission-failure-only fallback) because e.g. M1A2 has no dead template
  and future roster additions may lack one.
- MP respawn hardcodes `Behavior::Helicopter` — platform-aware respawn
  required.
- Detection: keep the vehicle `.AI` scanner priority bits exactly; do NOT
  force the airborne flag. Ground vehicles do not use the helicopter's
  dynamic altitude/stores/gear detection-signature formula. Their own
  observability remains the static type-registration radius, while their
  ability to detect targets is explicit roster data through
  `GroundScanProfile`: sensor range scale, horizontal scan apertures
  centred in azimuth on the composed turret direction, and vertical scan
  tolerance about the scan plane. A future per-vehicle detectability/
  stealth lever would be separate from this sensor profile.

### 4.7 Presentation minimum

- External or bumper/turret camera; no helicopter cockpit. Camera offsets go
  in the roster profile.
- Ownship articulation gap: `PlayerModelKind::Assembly` in
  `comanche/src/mission_objects.rs` currently passes no ground articulation
  state — plumb turret/steering lanes through for the ownship model.
  Mission-object rendering of OTHER ground vehicles already articulates.
- Simplified HUD is fine (speed/hull/ammo/lock target); full vehicle cockpit
  is a later polish pass.
- Input UX: new keybind entries in `KEYBIND_SPECS` with a vehicle/ground
  flavor; mouse-aim shell plumbing deferred.

## 5. File map (locate by name — line numbers drift)

Core sim (`engine/crates/cg-core/src/`):

- `sim/ordnance/fire.rs` — `run_player_object_scan_turn` (player scan-turn
  ownership), player weapon dispatch, projectile insertion.
- `sim/ground.rs` — `GroundAiState` (the control lanes), `update_ground_ai`,
  `integrate_ground_vehicle`, wheeled/tracked bodies, turret servo chase,
  discharge constructors.
- `sim/ordnance/gun.rs` — `update_cannon_fire_control`,
  `solve_mount_fire_control`: bearing-minus-hull-yaw baseline math,
  ballistic lead/drop, per-mount solutions.
- `sim/collisions.rs` — object-vs-object scan; subject filter currently
  helicopter-only; `CollisionProfile` lives in `sim.rs`.
- `replay.rs` — `OracleControlFrame` byte accessors, merge/latch semantics.
- `sim/replay_control.rs` — `decode_tick_control_input`: where packed frames
  enter the sim per tick.
- `sim/player.rs` — `profile_spawn_facts`, `mp_respawn_player`.
- `sim/destruction/death.rs` — player-slot exclusion from ground death.
- `sim/targeting.rs` — detection-signature early return.
- `vehicle.rs` — `VehicleProfile` (helicopter-shaped; do not extend).
- `weapons.rs` — `WeaponStores`, `WeaponSlot`, initial-selection scan.
- `sim/tests/multiplayer.rs` — the model for MP lane tests.

Host (`engine/crates/comanche/src/`):

- `input.rs` — keybind table compilation, gamepad axes, input integrators,
  packing into oracle bytes; `KEYBIND_SPECS` itself is in
  `cg-core/src/config.rs`.
- `mission_session.rs` — weapon cycling actions, input routing, pause menu.
- `mission_objects.rs` — articulation pass; `PlayerModelKind::Assembly` gap.
- `prediction.rs` — ownship predictor (platform-branched; see §2.5).
- `mission_setup.rs` — mission/session construction, enhancement plumbing.
- `camera.rs` — camera system for the external/bumper view.

Build/net:

- `cg-mission-build/src/mission_setup.rs` — type registration loading,
  `MissionBuildOptions` (in `cg-mission-build/src/lib.rs` or nearby).
- `cg-aircraft/src/lib.rs` — the roster pattern to mirror.
- `comanche/src/net_client/epoch.rs` — proof that control records are opaque
  `[u8; 8]` on the wire.
- `server/crates/cg-server/src/simulation_driver.rs` — server-side relay/
  construction; per-slot vehicle selection wiring for lobbies.
- `docs/specs/ai-vehicles-spec.md` — the decoded oracle ground-vehicle
  behavior reference; read the chassis/weapon-prefix/control-bit sections
  before touching `ground.rs`.

## 6. Staged implementation order

Each stage is independently verifiable; keep `main`-branch tests green at
every stage. When no ground vehicle is selected, all digests and existing
tests must remain bit-identical — this is the primary regression invariant.

**Stage 1 — roster + spawn.** `cg-vehicles` crate (or module), two profiles
(HUMVEE, T80), platform enum, spawn construction from `.AI` facts, type-table
injection. Verify: unit tests pin roster invariants; spawning a mission with
a ground selection produces the right model/collision/hp in the object table
(inspect via a sim test, not by playing).

**Stage 2 — scan-turn branch + arcade chassis (drive-only).** Player-ground
branch in the scan turn; arcade controller with throttle/reverse/brake,
wheeled vs tracked steering, terrain alignment; skip route/avoidance; no
weapons yet. Verify: sim tests driving fixed input sequences and pinning
positions/headings; digest unchanged for helicopter sessions.

**Stage 3 — turret + weapons.** Manual turret deltas, lock-on baseline +
trim state machine, servo chase, weapon table → `WeaponSlot` cycling, ammo,
discharge. Verify: sim tests pinning turret angles against scripted locks
and trims; fire-consumption/cadence tests mirroring the ordnance tests.

**Stage 4 — collision.** Shared narrow-phase, ground positional response,
damage pulses. Verify: scripted collision scenarios in sim tests.

**Stage 5 — death/respawn.** Platform-aware death transition with dead
templates, absent-template fallback, MP respawn. Verify: destruction tests
plus `sim/tests/multiplayer.rs`-style lane tests.

**Stage 6 — presentation minimum.** Camera, ownship articulation, simplified
HUD, basic audio. Verify: manual playtest + existing render/session tests
stay green.

**Stage 7 — MP semantics.** Input production for ground controls, byte
encoder/decoder pair, per-platform interpretation, prediction branch or
explicit input-delay fallback, lobby/per-slot wiring. Verify: two-player
sim tests with one helicopter + one tank in the same session; server test
suite.

## 7. Verification

- `cd engine && cargo test --workspace --release --locked`
- `cd server && cargo test --workspace --release --locked`
- `python tools/check_architecture_boundaries.py` (after any crate/module
  boundary change)
- Optional asset-backed tests:
  `cd engine && cargo test -p comanche --release --locked --features asset-tests`
  (requires the user's game install; the `game/install` tree in the main
  checkout qualifies — note the worktree shares nothing automatically, point
  at the absolute path)
- Determinism: multiplayer digest tests must pass with mixed platforms.
  Roster constants are compile-time so all peers agree by construction —
  never make drive constants user-configurable at runtime without digest-
  mixing them (cf. `GameplayTuning` in `sim/tuning.rs` for the pattern if
  that ever changes).

Manual playtest checklist: drive forward/reverse/brake; wheeled vs tracked
turning feel; slope behavior; turret manual slew; lock + trim + recenter;
weapon cycling and ammo depletion; collision with buildings/vehicles; death
and wreck appearance; MP with one tank + one helicopter.

## 8. Risks and open decisions

- Byte-3 signed encoding for turret pitch — pick excess-128 or i8, document,
  single shared encode/decode. **[OPEN]**
- Wheeled reverse steering inversion. **[OPEN — recommend inversion]**
- Water/impassable terrain: no stock constraint model exists; players can
  drive into water. **[OPEN — acceptable for v1, document behavior]**
- Prediction is platform-branched (§2.5); the locked-turret tracking
  baseline is the one authority-only approximation.
- Trim deadzone/rate/max tuning. **[OPEN]**
- T80 secondary weapons beyond the main gun. **[OPEN — recommend gun-only]**
- Dead-template-absent vehicles: explicit fallback required; M1A2 is the
  proof case (no `DEADM1A2` exists in Resource.pff).
- Mission balance is knowingly broken for ground vehicles — document it in
  user-facing text if any UI mentions it.

## 9. Project rules reminders (from AGENTS.md — read it fully first)

- NEVER read or modify files via shell commands — use the read/edit/write
  and grep/glob tools. Shell is for running programs only (builds, tests,
  git, cg-tools).
- Cargo output goes in the repo-root `build/` tree only; never create
  alternate target dirs. This worktree has no `build/` yet — engine builds
  will create `build/target` here via `engine/.cargo/config.toml`.
- Scratch/debug artifacts go in `analysis/` or `work/`, never in `engine/`
  or `server/`.
- No environment-variable behavior toggles — CLI flags or config files.
- `cg-core` stays deterministic: no threads, no wall clock, no unordered
  iteration, no unseeded RNG. Object order and shared-RNG order are
  behavioral requirements.
- New subsystem code goes in the matching `sim/` child module, not the
  `sim.rs` root. Presentation reads sim state but never writes it.
- Don't commit game assets or decompiler output; docs/specs and Rust code
  are the committable artifacts.
