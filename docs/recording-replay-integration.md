# Recording and replay integration

This file maps the host integration points for `cg-core::replay`. Byte semantics are specified in [`specs/recording-replay-spec.md`](specs/recording-replay-spec.md) and [`specs/menu-flow-spec.md`](specs/menu-flow-spec.md) §7. This is an integration guide, not a second format specification.

## Core API

- `OracleGenerationInput` and `pack_oracle_generation_control` build the packed eight-byte post-assist control frame at the input-mapper boundary. Recordings store these packed bytes, not semantic axes.
- `OracleDemo::new_recording` enters recording state 1. Call `record_input_generation` once per input generation. Use `record_semantic_input_generation` when the host has a generation-level semantic sample, active `FlightTuning`, and player stress value.
- `OracleDemo::to_bytes` produces the exact RECW payload: the eight-byte `C3rm` and mission-token header followed by nine bytes per generation. There is no capacity padding. `cg-core` does not perform file I/O.
- `OracleRec::parse` validates raw `.REC` container structure. Camera-range validation is playback behavior, not container structure. `OracleRec::to_bytes` writes valid streams back out.
- `OracleDemo::start_recl`, `start_recp`, and `start_revp` enter the BAR0 playback modes.
  - RECL first loads and parses `<mission>.REC`. It enters state 2 even for an empty payload and does not run RECP's startup camera validation.
  - RECP validates the in-memory recording in state 2.
  - REVP enters state 6 when in-memory data exists.
- `OracleReplayPump` separates input consumption from application. Call `begin_tick` immediately before integrating a simulation tick and `end_tick` immediately after it.
- Generation zero is the startup preload. Generation `G >= 1` is consumed after tick `12 * (G + 1)` and first affects integration at tick `12 * (G + 2)`.
- `OracleDemo::takeover` and `OracleReplayPump::takeover` implement TAKE. The buffer is truncated at the current read offset, the state becomes recording mode, and the returned masks carry the restoration bits from the last consumed frame. A frame consumed into the input ring but not yet applied remains pending in the pump and belongs to the retained prefix.

## Harness adapter

`cg_harness::replay_session::step_oracle_replay_tick` is the simulation adapter. It:

1. merges any playback generation released by `OracleReplayPump::begin_tick` through `Sim::merge_oracle_control_frame`;
2. steps the simulation with neutral semantic inputs;
3. calls `OracleReplayPump::end_tick` so consumption is associated with the completed mission tick.

`PlaybackConsumption::Consumed` carries the consumed frame. State-2 camera installation happens at that consumption boundary, not when the control generation later leaves the input ring. `AppliedPlaybackFrame` marks control application.

State 6 uses the live camera passed to both pump calls and writes it into the in-memory frame at consumption. `PlaybackConsumption::CorruptedCamera` reports consumption-time camera rejection after generation zero. Because generation zero is preloaded inside `begin_tick`, hosts accepting unvalidated RECL data must also inspect `OracleReplayPump::corrupted_camera()` after that first call.

Validation code should use this adapter rather than duplicating the cadence. The harness round-trip test records packed synthetic generations, serializes and reparses them, replays them, and compares full `Sim::digest` values bit-for-bit.

## BAR0 wiring

The pause menu should dispatch tokens without implementing replay mode logic:

- `RECW`: write `OracleDemo::to_bytes()` to the host-selected `<mission>.REC` path. The retail filename rule overwrites the first four bytes of the `DEMO.REC` template with the mission token. Path creation and error reporting belong to the host.
- `RECL`: restart the mission, read and parse `<mission>.REC`, construct `OracleDemo::start_recl`, install `initial_camera()` before the first rendered frame when present, then drive the new simulation through `OracleReplayPump`.
- `RECP`: restart the mission, construct `OracleDemo::start_recp` from the current `OracleDemo::recording()`, and install the validated initial camera byte before the first rendered frame.
- `REVP`: restart the mission and construct `OracleDemo::start_revp` from the current recording. Pass the live camera byte into pump `begin_tick`/`end_tick`; consumed in-memory frames absorb that camera work and can later be saved with RECW.
- `TAKE`: call `takeover` without restarting. OR `TakeoverRestore::targeting_mode_mask` into host targeting state, OR `control_feature_mask` into host control-feature state, select `weapon_class`, and reset the internal collective lever to `neutral_collective_internal` (`0x200`). Resume live generation recording through `OracleReplayPump::demo_mut` at later input-generation boundaries. Keeping the pump alive preserves a consumed-but-not-yet-applied ring frame. The byte stream contains no camera restoration at takeover.

These actions are not embedded in `bar0.rs`. The menu owns token dispatch; mission/session code owns restart, file access, camera state, and simulation replacement.

## Host responsibilities

- `cg-core` does not sample wall-clock input. The host input mapper supplies generation-level event counts and persistent mode bits in `OracleGenerationInput`. Held-time ratios, press-counter backlog, and collective-delta altitude-lock clearing remain input-mapper behavior.
- The recording machine captures one frame only when the host invokes it. The host must use the five-generation-per-second mission input cadence, not the render rate or the 60 Hz simulation tick rate.
- RECL/RECP/REVP require a mission restart before playback. That restart is session orchestration outside `OracleDemo`.
- End-of-recording mission exit and replay transport controls are menu-flow state. `OracleReplayPump::finished` is the host integration signal.
