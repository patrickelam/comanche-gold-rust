# Recording and replay semantics

Oracle `.REC` recording/playback facts, byte-evidenced. Operational harness
usage is maintainer-only and not part of this repository; this document is
the semantic contract the Rust replay must reproduce.

## Stream layout and cadence

- File header: 8-byte `C3rm` magic/version; recorder offsets exclude it.
- One recording frame = 9 bytes: 8 packed control bytes + 1 camera byte.
- One frame is one input generation covering twelve 60 Hz simulation
  ticks; nominal input-generation rate 5 Hz.
- Capacity compare uses payload offset `0x12318`: exactly
  `0x12318 / 9 = 8280` input generations, 27.6 minutes of nominal mission
  time.
- Playback consumes packed post-assist control bytes - replayed input must
  be injected as packed bytes, not re-derived semantic axes, or pilot
  assists are double-applied.

## Consumption and application timing

Proven by the native state trace at post-input-copy site `004b7ffe`:

- Generation 0 is consumed at mission tick 0 before the first replay
  integration (startup preload).
- Generation `G >= 1` is consumed when mission tick `12 * (G + 1)` has
  completed.
- Consumption is not application: the input stream first fills the input
  ring at `004516c2..004516da`; the every-twelfth-step distributor at
  `00451298` later copies the matching ring entry into the per-object
  control array. Generation `G >= 1` first affects integration at mission
  tick `12 * (G + 2)` - one generation of ring delay.
- C1M4 proof: the high-collective generation copied at tick 2544 first
  produces airborne integrator state at tick 2556.
- The conditional-log breakpoint row is emitted after control bytes are
  copied but before the read offset increments, so row `frame` numbers are
  one-based and `read_offset = (frame - 1) * 9`.

## Playback modes

- `RECL` selects state-2 playback: recorded camera bytes are
  force-installed exactly as flown. This is the trusted validation path.
  The native loader at `004b8119` reads `<mission>.REC` beside the oracle
  executable and performs no camera-range validation while loading. A
  state-2 camera byte above `0x17` is rejected only when that generation is
  consumed, producing the oracle's corrupted-demo failure.
- `RECP` restarts the in-memory recording in the same state-2 mode, but its
  validation at `004b809e` rejects an initial camera byte above `0x17`
  before playback starts. This initial-camera check is RECP validation state,
  not `.REC` container structure.
- `REVP` selects state-6 playback: the viewer's live camera is written back
  into each consumed in-memory frame. State-6 entry at `004b80f6` has no
  camera validation. Diagnostic only.
- Camera installation is a consumption-side effect in state 2; it is not
  delayed by the control-input ring. State-6 live-camera writeback likewise
  happens when a generation is consumed.

## Recording and takeover

- `demo_record_start` (`004b8057`) enters state 1, writes the `C3rm` header
  and mission token, and appends packed control bytes plus the current camera
  byte once per input generation.
- The capacity compare is against payload offset `0x12318`. The frame ending
  exactly at capacity is writable; the next append attempt silently disables
  recording.
- `RECW` (`004b8183`) serializes the header plus the current recording
  prefix. No unused capacity padding is written.
- `TAKE` (`demo_record_toggle`, `004b81aa`) converts playback to recording at
  the current read offset. Already consumed generations remain as the prefix
  and later generations are truncated. If takeover happens before generation
  zero is consumed (`read_offset == 0`), the old buffer is discarded and the
  result is a fresh recording.
- Takeover restoration reads the last consumed generation: byte 7 low bits
  restore weapon class, byte 7 bits `0xc0` restore targeting modes, and byte
  6 bits `0x70` restore control-feature modes. The internal collective lever
  resets to neutral `0x200`. The camera mode is not restored by this path.

## Master RNG stream

- FUN_00450876, state at DAT_00449b08: rotate-left-9 then conditionally
  add `0x1abb09` - a single shared additive-feedback stream.
- Consumption regimes: exactly 1 step/tick during ground spool (wind
  update only); exactly 2 steps/tick from liftoff onward (wind + player
  turbulence). Additional consumers appear as per-tick bumps and must be
  identified byte-for-byte, never hidden with seed adjustments.
- Inversion for seed derivation: undo the conditional addition before
  un-rotating; validity is witnessed by the pre-add sign bit.
- Three distinct per-tick states must not be conflated: the pre-tick seed,
  the post-wind-update value, and the post-object-update value logged at
  aircraft checkpoints.
- NPC helicopter wind application: the z wind global is subtracted from z
  velocity (`00459e2e..00459e34` forms `edx += DAT_00455c30` then
  `sub [zvel], edx`).
- The collective controller's ground/air gate is the DAT_004a2d80 latch,
  cleared each tick in the flight path and re-set only when that tick's
  contact resolution engages - the pre-integration contact test delayed by
  exactly one tick. During the liftoff overlap tick the oracle consumes
  turbulence and integrates airborne-style while attitude still holds
  ground values.

## Oracle math primitives the replay depends on

- Sine table DAT_004531b0: 512 entries/circle, cosine at +128, amplitude
  2^31, ideal round-half-even f64 rounding of sin with peak saturation;
  10 of 640 entries carry ±1–2 LSB of oracle generation noise (reproduced
  verbatim).
- `oracle_vector_angle` (FUN_00453c63): halved inputs, carryless XOR-abs
  (deliberately off by one for negatives), 8-entry base table at
  DAT_00453cfc (four entries themselves off by one from ideal octants),
  arctan fragment index `(minor << 10) / major` into the embedded
  1025-entry table at DAT_00453d1c, XOR-merged. Also returns the magnitude
  approximation `2 * (major + 5 * (minor >> 4))` - the airspeed formula.
  Angle and sideslip subtraction both use PRE-integration velocity/yaw.
- An overflow-avoidance path rescales by 0xb5040000 and XORs the fragment
  base with 0x1fffffff when `minor * 3` wraps u32 - unreachable at any
  replay-observed velocity, documented but not implemented.
- `terrain_height_expand` (00454db7): elevation bytes expand as `H << S`
  with S = mission-header terrain scale bits; readers divide by 8, so one
  elevation byte = `1<<(S-3)` object units (scale-20: 0x20000).

## Coordinate frame

Physical forward is `(-sin yaw, -cos yaw)`; yaw zero faces negative world
z; positive yaw turns toward negative world x; positive x is screen right
at yaw zero; positive longitudinal model displacement is aft; object pitch
is positive nose-up.
