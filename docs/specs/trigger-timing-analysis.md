# Trigger timing and evaluation analysis

Confidence tags: **[BYTES]** direct executable bytes, **[DECOMP]**
Ghidra/disassembly control flow, **[CODE]** current independent implementation
source. This document records the oracle timing model relevant to C1M1 and the
remaining gaps in the independent implementation. Oracle verb-by-verb semantics
are in `trigger-verbs-spec.md`; this file concentrates on cadence, ordering,
and state lifetime.

## 1. Oracle execution cadence and ordering [BYTES+DECOMP]

- The mission tick `DAT_00449b18` runs at 60 Hz.
- `004a7df8` evaluates the trigger interpreter only when
  `(mission_tick & 0x1f) == 0`: one evaluation every 32 mission ticks.
- The same 32-tick branch calls `mission_object_reindex` (00460910) after the
  trigger interpreter. Consequently NEAR/FART/FACE/WAYP reads use object
  positions reindexed after the previous trigger evaluation, not positions
  mutated later in the current object phase.
- `mission_object_reindex` scans object slots downward and copies the X/Z of
  each object with flag bit `0x01` set into the object-position namespace of
  the unified position tables. Lower-numbered slots therefore win when several
  live objects share one group byte.
- The trigger interpreter itself is a threaded-bytecode loop. Rule conditions
  are combined strictly left-to-right; there is no connective precedence.
- The byte following the final condition is `rule_ordinal | 0x80`. Its low
  seven bits select the edge/cooldown arrays. The ordinal counter continues
  across the two compiled trigger sections.
- Edge-gated actions write their rule edge byte only when they fire. Neither
  the interpreter nor the action handlers clear that byte when the combined
  condition later becomes false. Edge-gated actions are therefore once-per-rule
  per mission reset. TIME/COUN/WAYP-style monotonic conditions mask this in
  much stock data, but positional rules can expose the difference.
- The oracle bytecode has no well-formed multi-action list. It calls the first
  action pointer after a rule terminator and then treats the following bytes as
  the next rule. Stock scripts express multiple effects by repeating conditions
  in separate rules.

## 2. Oracle time, distance, altitude, and position units [BYTES+DECOMP]

- `TIME,n` compiles `n*60` and is true only when `compiled_operand < tick`
  (strict). `time,0` is false at tick 0 and first true at the first subsequent
  interpreter evaluation.
- `COUN,n` compiles `n*60` and is true when
  `compiled_operand + counter_baseline <= tick` (inclusive). CLEA stores the
  current tick in the single global baseline.
- Mission waypoint script coordinates shift left 19 (`<< 0x13`) into position
  units. NEAR/FART operands compile feet as `n * 0x15555`; ABOV/BELO compile
  `(n + 8) * 0x15555`; SPEE compiles `n * 0x4cc`.
- NEAR/FART use the oracle wrapped ground-plane octagonal distance and
  inclusive comparisons.
- ABOV/BELO read the player clearance/AGL channel `DAT_004aa640[player]`, not
  absolute terrain-inclusive object altitude. Both comparisons are inclusive.
- Group operands and positional operands use separate decoders. Groups are
  zero-based letters. Positional digit forms are zero-based ten-per-letter grid
  entries, accepted only for base letters A–P; `:` encodes digit ten. Non-digit
  positional forms consume one leading W/w and add the `+0xa0` object-position
  namespace.
- Unpopulated entries in the oracle position tables are zero-filled dwords,
  not absent values. A positional predicate naming an unpopulated entry still
  measures or faces the numeric position `(0,0)`.

## 3. Oracle state lifetimes [BYTES+DECOMP]

- `ALIV`, `INTA`, `KILL`, and `DEST` read dword tables keyed by unit code:
  kill count at `unit*4 + 0x462088`, initial population at
  `unit*4 + 0x461f88`. They are not byte tables.
- `ALIV` is unsigned `kill_count < initial_population`; a nonexistent group
  is false because both values are zero.
- `INTA` is only `kill_count == 0`. It does not test that the group exists,
  so a never-populated group is intact.
- `DEST` requires nonzero initial population and
  `kill_count >= initial_population`.
- WAYP is a sticky `(mover_group, position_designator)` bitmap. The byte-decoded
  proximity scanner sits inside the object behavior's every-8-tick block and
  additionally applies the `0x31` mask, for an effective `(tick & 0x37) == 0`
  cadence (ticks 0 and 8 in each 64-tick period). It scans only occupied
  entries in waypoint blocks A and J: indices `0..byte[0x460790]-1` and
  `0x5a..0x5a+byte[0x4607ea]-1`. It does not scan every unified position-table
  entry or the object-position namespace.
- TAIR/TGND are not player airborne predicates. Both require the player's
  current target object slot to be nonnegative, `(tick & 0x7f) == 0`, equality
  with the previous boundary's cached slot, target object flag bits
  `0x01` and `0x20` set, and bit `0x40` clear. TAIR then requires bit `0x10`
  set and TGND requires it clear. On non-128-tick boundaries both are false.
- ROCK/HELL/STIN are false when the corresponding aircraft capability flag is
  absent, even if the numeric ammo byte would satisfy the comparison.
- DAMA zero-extends a one-byte operand and compares it with the dword at
  `player_index + 0x46cd80`. That unscaled address coincides with normal hull
  addressing only for player object slot zero.
- ELIM writes a random destruction countdown in `1..=256` ticks for each live
  group member; VAPO writes countdown 1. Both zero the hull first.
- WIN and LOSE are mutually exclusive level-sensitive latches: the first
  terminal latch prevents the opposite latch from being set.
- PLAY/PEND/SQUA serialize through the oracle active-sound-token scan. Their
  busy paths occur before the relevant edge/cooldown state is consumed for
  single-action rules.

## 4. Current implementation status [CODE]

Correct or substantially correct in the independent implementation:

- 32-tick trigger evaluation cadence (`engine/crates/cg-core/src/sim.rs`).
- TIME strictness, COUN inclusiveness, compile-time scaling, connective
  algebra, and left-to-right folding (`engine/crates/cg-mission/src/trigger.rs`,
  `runtime.rs`).
- Inclusive NEAR/FART comparisons, oracle octagonal ground distance, AGL for
  ABOV/BELO, remaining-hull input for DAMA, and low-three-bit WEAP equality.
- Zero-based group decoding, positional digit decoding including `:`, W-prefix
  object-position references, wind-row exclusion, `<<19` waypoint positions,
  and a unified position table for the ordinary occupied positions used by C1M1.
- WAYP evaluation itself reads a sticky `(mover,designator)` bitmap rather than
  ordered route progression.
- ROCK/HELL/STIN capability gating: aircraft lanes read the disabled-weapons
  mask, while ground lanes use the fixed armament table. A lane absent from
  that table is incapable even when its numeric count is zero; a zero-capacity
  table entry remains capable because preflight hardpoints can load it.

Remaining cross-cutting mismatches:

1. **Edge lifetime.** `TriggerRuntime::evaluate` clears `state.fired` whenever
   the accumulated condition is false. The oracle never clears the edge byte on
   false evaluations, so edge-gated actions must remain once-only until mission
   reset. This affects TEXT, CLEA, ALER, ROUT, SETA, ELIM, VAPO, FLAS, PLAY,
   and the fire phase of PEND.
2. **Multi-action rules.** The Rust IR supports a vector of actions and has
   per-action sound latches. Oracle bytecode has no valid action-list
   continuation; stock behavior is one action per rule. The Rust mixed-action
   behavior is therefore an extension, not oracle semantics.
3. **Position refresh cadence.** The sim rebuilds object entries only when
   `(tick & 0x7f) == 0`. The oracle reindexes them every 32 ticks immediately
   after trigger evaluation. The sim also treats missing entries as absent and
   returns infinite distance, while oracle zero-filled entries participate as
   position `(0,0)`.
4. **WAYP writer coverage.** The sim scans every occupied position-table entry
   for every helicopter/fixed-wing/vehicle mover. The byte-decoded oracle scan
   covers only occupied A-block and J-block waypoint entries. The independent
   implementation can therefore latch designators the oracle never latches.
5. **FACE/NOTF.** The implementation evaluates the intended script operand
   with a host `atan2` approximation. The oracle compiler overwrites the
   operand byte with the following connective/terminator before execution, so
   oracle-effective input is not the script operand. Its exact cone test is
   also `(diff + 0x1fffffe0) u<= 0x3fffffc0`, not a host rounding of ±45°.
6. **Missing predicates.** ATTA, SEES, ARTI, WING, and GEAR are missing or
   hard false in the current evaluator/world adapter. SEES is additionally
   compiled with the wrong two-operand shape; the oracle verb has one operand.
7. **Terminal and group actions.** WIN/LOSE overwrite one mission-state enum
   rather than enforcing first-terminal-latch mutual exclusion. ELIM and VAPO
   both zero hulls immediately without the oracle destruction-countdown
   distinction. ROUT/SETA update only objects with ground-AI state rather than
   the oracle's universal per-object assignment bytes.
8. **Sound serialization.** The implementation's single logical trigger voice
    approximates the oracle active-token scan well for stock single-action
    rules, but its per-action deferral latches and false-clearing behavior are
    not byte semantics.

## 5. C1M1 implications [CODE+DECOMP]

The original early-audio failure modes caused by wind rows being parsed as
waypoints, mixed position-unit domains, absolute altitude instead of AGL,
accumulated damage instead of hull, missing WEAP evaluation, and ordered player
route progression are addressed in the current implementation. Those repairs
remove the principal tick-zero spatial false positives described in earlier
diagnostics.

C1M1 parity is still not established. The highest-risk remaining behaviors for
its checkpoint sequencing are:

- once-only oracle edge state versus the implementation's false-edge re-arming;
- stale or missing positional state caused by the 128-tick object-position
  refresh and absent-entry handling;
- over-broad WAYP latches outside the oracle's A/J scan domain;
- FACE rules, because oracle-effective operands are compiler-corrupted rather
  than the nominal A3/A4/A8 script operands;
- ATTA/SEES and the unused-but-live predicates if they appear in other
  single-player missions;
- one-action-per-rule bytecode semantics whenever the Rust compiler accepts a
  multi-action THEN clause.

The correct repair order is therefore the cross-cutting execution model first
(edge lifetime, stream shape, position refresh), then the missing predicates,
then the narrower weapon/action fidelity gaps.
