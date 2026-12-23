# Trigger verb semantics - implementer specification

Byte-level semantics of every trigger verb in the Comanche Gold oracle,
decoded from the handler bodies, the compiler emission logic in
`trigger_compile` (00462f53), the interpreter (00463b7c), and a census of
all 103 stock `.MIS` mission scripts in the shipping PFF archives.

Audience: the clean-room reimplementation (`engine/crates/cg-mission`).
Companion docs: `docs/fn-db/trigger-system.md` (compiler architecture,
unit addressing), `docs/specs/visibility-targeting-spec.md` (scan writers),
`docs/specs/audio-spec.md` (sound pipeline).

## Execution model invariants

- EBX is the bytecode stream offset; handlers read operands inline and
  advance EBX past their instruction before returning. The interpreter
  consumes the following connective/terminator byte itself (`inc ebx`).
- Condition handlers return their boolean in AL; the interpreter folds it
  into the AH accumulator. Folding is strictly left-to-right in stream
  order. There is no precedence level for OR or the inverted connectives.
- Connective opcodes are single bytes emitted into the stream immediately
  after each condition instruction. Values: 0 AND, 1 OR, 2 NOR, 3 NAND,
  4 ORN, 5 ANDN. At THEN the compiler instead emits `rule_ordinal | 0x80`
  and increments the ordinal; the low seven bits are the rule ordinal, not
  a condition count. The interpreter masks off the high bit and leaves that
  ordinal in EDX for the action handler.
- Confirmed connective algebra from the interpreter body: OR/NOR combine
  then NOR additionally inverts the total; AND/NAND likewise; ORN computes
  `acc OR (NOT next)`; ANDN computes `acc AND (NOT next)` - opcodes 4/5
  invert the operand (xor al,1 before combining), opcodes 2/3 invert the
  combined accumulator (xor ah,1 after combining). This exactly matches
  `Connective::apply` in the Rust implementation.
- Edge-gated action handlers first compare `DAT_00461d08[rule]` with AH
  and exit when equal or when AH is zero. On firing they write a nonzero
  value to that byte. Nothing in the interpreter writes the edge byte back
  to zero when the IF clause later becomes false; the byte is zeroed only
  by mission reset. Edge-gated actions are therefore once-per-rule per
  mission reset, not re-arming false→true edge triggers. WIN/LOSE/END gate
  directly on AH without the state byte. SQUA does not use the edge byte,
  and the scheduling half of PEND deliberately returns before writing it.
- The bytecode has no action-list terminator or action connective. The
  interpreter calls the first action pointer after the rule terminator and
  then continues decoding whatever bytes follow as the next rule. Stock
  mission scripts therefore express multiple effects as multiple rules that
  repeat the conditions, not as several action verbs in one THEN clause.
- The mission tick `DAT_00449b18` runs at 60 Hz. `004a7df8` calls the
  trigger interpreter and then `mission_object_reindex` (00460910) every
  32 ticks. Object entries in the unit-position tables are therefore the
  values reindexed after the previous 32-tick trigger evaluation, not a
  128-tick position cache. The 128-tick cache in the interpreter tail is
  the player current-target object-slot validation value used only by TAIR/TGND.

## Unit-addressed object model

Actions that operate on mission units do not address objects directly.
The object table has parallel arrays keyed by object slot (0–2047):

| array | meaning |
|---|---|
| `DAT_0046b580[slot]` | the object slot's mission-unit group byte |
| `DAT_0046b580+0x800+slot` (= 0046bd80) | per-object route assignment byte |
| `DAT_0046b580+0x1000+slot` (= 0046c580) | per-object AI-id byte |
| `slot*4 + 0x46cd80` | per-object hull dword - positive means alive |
| `slot*4 + 0x49cd80` | per-object destruction-countdown dword |

Unit verbs scan all 2048 slots and apply to every slot whose group byte
equals the compiled unit code - group operations, not single-object
operations. The scan uses `repne scasb`, so the in-register index is one
past the matching slot; the unscaled `+0x7f`/scaled `+0x7c` immediates in
the action bodies compensate for that off-by-one. The effective addresses
are the table entries shown above.

Parallel unit-keyed tables:

| array | meaning |
|---|---|
| `unit*4 + 0x462088` | per-group kill-counter dword - incremented as group members die |
| `unit*4 + 0x461f88` | initial group-population dword (0 = group does not exist) |
| `DAT_00462188[unit]` | acquisition byte - set to 1 when the unit's target scan locks a target |
| `DAT_004623c8[unit]` | damage-event byte - set when a unit of the group takes a hit |
| `DAT_004621c8` | relational bitmap, bit index `observer*0x40 + target` - set when observer's scan locks target |
| `DAT_00462408` | awareness/proximity bitmap, bit index `unit*256 + designator` - sticky latch set by the periodic proximity scan |
| `DAT_0045ffb0`/`DAT_00460330` | unit-position X/Z dword tables keyed by position-table index; waypoint designators are pseudo-units in these tables |

All of these are zeroed on mission start/restart by `trigger_state_reset`
(00462e3e), which also restores the object table from backup.

## Verb census - stock missions

From all `.MIS` files in CGOLD.PFF, RESOURCE.PFF, MISSIONS.PFF, KDV.PFF
(103 missions). Stock mission files provide one mission trigger section; the
oracle separately compiles a built-in wingman/alert script after the mission
stream. Scripts write long verb forms; the compiler matches the first four
characters. Column "use" is count of missions containing the verb in a
mission trigger section.

| script form | oracle token | kind | operand shape in data | use |
|---|---|---|---|---|
| alive | ALIV | cond | unit | 78 |
| destroyed | DEST | cond | unit | 83 |
| encounter | ENCO | cond | unit,unit | 78 |
| waypoint | WAYP | cond | unit,unit | 79 |
| intact | INTA | cond | unit | 36 |
| time | TIME | cond | int (seconds) | 93 |
| counter | COUN | cond | int (seconds) | 51 |
| nearer | NEAR | cond | int,unit | 56 |
| farther | FART | cond | int,unit | 7 |
| killed | KILL | cond | unit,int | 48 |
| attacked | ATTA | cond | unit | 49 |
| sees | SEES | cond | unit | 21 |
| hellfire | HELL | cond | int | 34 |
| stinger | STIN | cond | int | 28 |
| rocket | ROCK | cond | int | 14 |
| artillery | ARTI | cond | int | 6 |
| damage | DAMA | cond | int | 16 |
| above | ABOV | cond | int | 11 |
| below | BELO | cond | int | 1 |
| faces | FACE | cond | unit | 3 |
| weapon | WEAP | cond | int | 3 |
| play | PLAY | act | filename | 75 |
| pend | PEND | act | filename,int | 46 |
| text | TEXT | act | int (0–99) | 91 |
| route | ROUT | act | unit,unit | 77 |
| setai | SETA | act | unit,int | 39 |
| clearcounter | CLEA | act | - | 51 |
| win | WIN | act | - | 84 |
| lose | LOSE | act | - | 44 |
| end | END | act | - | 9 |
| vaporize | VAPO | act | unit | 17 |
| eliminate | ELIM | act | unit | 8 |
| flash | FLAS | act | int,int | 2 |

Verbs in the oracle's table that NEVER appear in stock mission scripts:
`squa` (SQUA), `speed` (SPEE), `tair`/`tgnd`/`gear` (TAIR/TGND/GEAR),
`notfaces` (NOTF), `wingman` (WING), `alert` (ALER). These are still live
compiler/interpreter paths and must be implemented; they are simply unused
by the stock data. Every other oracle verb appears in the census above -
the verb table is complete: there are no undecoded verbs beyond the 41
harvested tokens (27 condition tokens and 14 action tokens).

Additional notes from operand shapes in data:

- NEAR/FART operands are `distance, unit` - the integer comes first in
  script text, matching the bytecode layout (dword at +4, unit byte at +8).
- ROUT's second operand is unit-shaped, not a plain integer: scripts write
  `route, b, j` style - a waypoint-group designator that passes through the
  same extended unit decoder.
- NEAR unit operands include the colon form (`nearer, 30, J:`) and
  letter-pair forms (`WC`, `WW`, `WO`, `J1`…). The colon is inside the
  extended decoder's digit range (0x30–0x3a inclusive): the low nibble is
  decremented, so `1` encodes slot zero and `:` encodes slot nine; `J:` =
  group J index ten in script notation → byte value 99. Digit decoding is
  accepted when the masked first-byte value `(first-1)&0x1f` is below 0x10,
  not merely when the first byte is an alphabetic A–P character. A `0` digit
  underflows the decrement and returns the ten-per-letter base without
  adding a digit offset; it does not wrap to slot −1. If the digit fast path
  is not taken, the fallback consumes a leading W/w and otherwise applies
  the same non-validating mask arithmetic before adding the 0xa0 object
  namespace, so malformed retail operands still compile to byte values.
- `waypoint, P, A1` style dominates: first operand the mover unit,
  second the waypoint designator.

## Exact semantics per verb

### Condition verbs

**TIME** (00464022) - true when `operand < mission_tick`. Compile scales
the script integer (seconds) ×60 into ticks. Strictly less-than: a rule
`time, 1200` first becomes true on tick 72001.

**COUN** (00464305) - true when `operand + counter_baseline <= mission_tick`.
The baseline `DAT_00460d3c` is a single GLOBAL timestamp shared by all
rules, set by the CLEA action. Inclusive comparison (differs from TIME).

**NEAR** (00464146) / **FART** (00464158) - shared helper 0046416a computes
the ground-plane distance between the player object position
(`DAT_0043f2e0`/`DAT_004412e0` object arrays indexed by `DAT_004a7d94`)
and the unit position (`DAT_0045ffb0`/`DAT_00460330` keyed by the unit
operand byte). Distance formula is the octagonal approximation with
truncating abs (negative inputs are off by one):

```
dx, dz   = player.xz - unit.xz            (dword fixed point)
ax, az   = approx abs (xor with sign, no correction)
dist     = max(ax,az) + (min(ax,az) >> 4) * 5
```

NEAR is true when `dist <= operand`; FART when `operand <= dist`
(both inclusive). Compile scales the script integer ×0x15555.

**ABOV** (0046404e) / **BELO** (0046412c) - compare operand against the
altitude dword `DAT_004aa640[player_index]`. ABOV true when
`altitude >= operand` (inclusive); BELO true when `altitude <= operand`.
Compile scales `(script_int + 8) × 0x15555` - the +8 bias is compile-time.

**SPEE** (00464068) - true when object-speed dword table entry
`player_index*4 + 0x4aa3bc` is `>= operand` (inclusive). Compile scales
×0x4cc.

**ALIV** (00434e→0046434e) - true when
`kill_count[unit] < initial_population[unit]` - at least one group member
remains. Both tables are dword arrays keyed by unit code; a group that
never existed has population 0 and therefore is never "alive".

**INTA** (0046436b) - true when `kill_count[unit] == 0` - the group has
not lost a single member.

**KILL** (0046431e) - true when `n <= kill_count[unit]` - at least n
members of the group have been killed. Two operands: unit byte at +4,
count byte at +5.

**DEST** (00464383) - true when the group exists
(`initial_population[unit] != 0`) AND
`initial_population[unit] <= kill_count[unit]` - the group is wiped out.

**ATTA** (0046433c) - returns byte `DAT_004623c8[unit]` nonzero. That byte
is the group's damage-event flag, written by the damage pipeline when a
member takes a hit (`ai-behavior-spec` line ~915). `attacked, x` means
"unit group x has been attacked/damaged". Pure condition - there is no
attack-order action in the oracle; the action-chain token list has no ATTA.
Note: `route`/`setai` are the unit-order actions; see below.

**SEES** (004643a6) - returns byte `DAT_00462188[unit]` nonzero. The byte
is set to 1 when that unit's target scan (004503bb/004500a0 family) locks
a target, and is never cleared until mission reset. `sees, x` means "unit
x has acquired a target at least once this mission". SEES takes one unit
operand; the separate two-unit bitmap test is WAYP.

**ENCO** (004643b8) - relational bit test in `DAT_004621c8`: bit index
`op0*0x40 + op1`; true when set. The bit is set when unit op0's target
scan locks unit op1 (same write site as the SEES byte). `encounter, a, b`
means "a has acquired b at least once".

**WAYP** (00463fd3) - bit test in `DAT_00462408`: byte index
`(op0*256 + op1) >> 3` (= `op0*32 + op1/8`), bit `op1 & 7`; true when set.
Both operands pass through the extended unit decoder. The bitmap bits are
sticky latches ORed in by the object-update proximity scan. That scan sits
inside the object behavior's every-8-tick block and additionally tests the
object-phase tick byte with mask `0x31`; the effective cadence is
`(tick & 0x37) == 0`, which occurs at ticks 0 and 8 within each 64-tick
period. The scanner does not enumerate the whole unified
position table. Its byte-decoded loops test only occupied entries in two
ten-per-letter waypoint blocks: indices `0..byte[0x460790]-1` (the A/player
block) and indices `0x5a..0x5a+byte[0x4607ea]-1` (the J block). It does not
scan the B–I or K–P grid blocks and does not scan the `+0xa0` object-position
namespace. For each scanned entry the range helper's ECX result is accepted
when `ecx <= 0x42aa9a0` (`004ab0d2`/`004ab16c`); the helper halves both input
deltas before its octagonal accumulation and doubles the accumulated result,
so the commonly quoted effective capture radius is `0x42aa9a1` in position
units. When accepted, the bit keyed `(scanner_unit << 8) | designator` is set
and never cleared until mission reset. Mission scripts use this as the
waypoint-arrival test: `waypoint, P, A1` = "unit P has come within capture
range of waypoint designator A1 at least once". Range only - no line-of-sight
or field-of-view test. The visibility spec's attribution of this handler to
SEES was a mislabel; the scan semantics documented there apply to this
bitmap.

**FACE** (004641b1) / **NOTF** (004641fc) - compute the bearing from the
player object to a unit-position table entry via the atan2-style helper
00453c63, subtract the player yaw dword `DAT_0047ed80[player*4]`, and test
the wrapped difference with `(diff + 0x1fffffe0) u<= 0x3fffffc0`. FACE is
true inside that inclusive cone; NOTF uses the complementary unsigned
`seta` test. This is a hair under ±45° in the oracle's 2^32-per-revolution
angular units.

The operand layout is an oracle compiler defect, not just an unresolved
encoding detail: the compiler writes the decoded operand byte at
instruction+5 and advances the stream length by 5, while the following
connective or THEN terminator is subsequently emitted at that same byte.
The handler also reads instruction+5 and advances EBX by 5. The script
operand is therefore overwritten before execution. Effective oracle input
is the connective opcode for a non-final condition or `rule_ordinal|0x80`
for a final condition. Copying the nominal script operand would not be
oracle-exact, even though that is clearly the intended mission-language
behavior.

**ROCK** (00464266) / **HELL** (0046428a) / **STIN** (004642e1) - ammo
tests against per-object bytes at `0x4a3d7f`/`0x4a457f`/`0x4a4d7f` indexed
by player object index. True when `ammo_byte <= operand`. Each is gated on
a capability flag (`DAT_0042e1d4` rockets, `DAT_0042e1dc` hellfire,
`DAT_0042e1d8` stinger): when the aircraft does not carry the weapon type
the condition is FALSE regardless of the byte.

**ARTI** (00464035) - true when object byte `DAT_004a5580[player_index]`
is `<= operand` - the artillery-rounds-remaining byte.

**WEAP** (00464247) - true when `(object_weapon_byte & 7) == operand`,
the weapon byte read at `DAT_0046ed87` indexed `player_index*8`. Tests
the currently selected weapon slot (low 3 bits).

**DAMA** (004642c6) - the compiler stores the operand as one byte. The
handler zero-extends that byte and compares it with the dword at
`player_index + 0x46cd80`, using an unscaled byte index. This is not the
normal scaled hull addressing `player_index*4 + 0x46cd80`; for player
object slot zero the two expressions coincide, but for any nonzero player
slot DAMA reads an overlapping neighboring hull dword. Hull counts downward
as damage accrues, so the intended meaning of `damage, n` is "hull at or
below n".

**WING** (00464001) - true when the wingman-event mailbox byte
`DAT_0042e1bc` equals the operand; on match the mailbox is cleared to 0 -
consume-once semantics, so the same wingman event can fire only one rule.

**TAIR** (00464082) / **TGND** (004640d7) - not player airborne/on-ground
tests. Both handlers first load the player's current-target object slot from
`player*4 + 0x48ad7c`, require it nonnegative, require `(tick & 0x7f) == 0`,
and require it to equal the interpreter-tail cache `DAT_00460b24`. The cache
is updated after trigger evaluation on those same 128-tick boundaries, so a
stable target first passes this validation on the boundary after it is
cached. Both handlers then require the TARGET object's flag bits `0x01` and
`0x20` set and bit `0x40` clear. TAIR additionally requires bit `0x10` set;
TGND requires bit `0x10` clear. They are complementary only after those
shared gates; on all other ticks, without a stable current target, or with a
target lacking the friendly-fire-system flag bits, both return false.

**GEAR** (004642ae) - true when gear dword `player*4 + 0x492d7c` is greater
than or equal to `0x40000000` (`setae` after comparison with that constant).

### Action verbs

**WIN** (00464474) - if AH nonzero and `DAT_00462c17` (lose latch) is
clear, set `DAT_00462c16 = 1`. **LOSE** (004644ab) mirrors it: sets
`DAT_00462c17 = 1` only if the win latch is clear. First terminal state
wins; win/lose are mutually exclusive latches.

**END** (0046448c) - if AH nonzero: if byte `DAT_004b3ba0` is 0 call
004b76e0 (end-of-mission sequencing), then set `DAT_004b3ba0 = 2`.

**TEXT** (00464408) - edge-gated. Renders the operand byte (0–99) as two
decimal ASCII digits appended to "RM", forming the resource name
(`RM00`–`RM99`) of the message string in the mission INF; displays for
900 frames (`DAT_004aedbc = 900`) via the font manager. Missing resource
produces a fallback error string built in place.

**CLEA** (004643e6) - edge-gated. Sets the global counter baseline
`DAT_00460d3c = mission_tick`. One global baseline shared by all COUN
conditions in all rules.

**ALER** (004644c3) - edge-gated. Writes the operand byte into the global
alert-level byte `DAT_00462c18`.

**ROUT** (00463c93) - edge-gated. Scans all 2048 object slots; for every
slot whose group byte `DAT_0046b580[slot]` equals operand0 (the unit
code), writes operand1 into the parallel route-assignment byte at
`slot + 0x800` in the same table family. The scan continues after each
match - every object of the group is re-routed. Operand1 is unit-decoded
at compile (scripts pass a waypoint-group designator), so ROUT assigns the
group to fly the named waypoint list.

**SETA** (00463d78) - identical scan, writing operand1 into the AI-id byte
at `slot + 0x1000`. Scripts pass a plain integer (`setai, b, 2`); the AI
id selects the behavior set the objects run.

**ELIM** (00463cd2) - edge-gated action despite the condition-sounding
name. For every object slot of the group whose hull dword is still
positive: call 00450876 (random source), zero the hull dword, and store
`(rand & 0xff) + 1` into the destruction-countdown dword - group members
die with staggered explosion delays of 1–256 ticks.

**VAPO** (00463d29) - same scan, but writes countdown 1 unconditionally -
instantaneous vaporize of the whole group.

**KILL (as a verb)** - there is NO kill action in the oracle. KILL exists
only as the condition described above. Scripts express attrition goals as
`killed` conditions plus `eliminate`/`vaporize` actions.

**FLAS** (00463c50) - edge-gated. Exclusive HUD flash: before firing, scan
flash slots 14 down to 0 (`DAT_00417d4` family at `DAT_004b17d4`); if ANY
slot countdown is positive, the action is dropped entirely **before the
rule edge byte is written**, so the flash retries on a later true
evaluation after the countdown expires. Otherwise the rule edge byte is
written first; then, if the slot operand byte is < 15, write the duration
dword into `DAT_004b17d4[slot]`. Compile scales the second operand
(seconds) ×60 - the ×3×5×4 LEA chain visible in the compiler. Script
shape `flash, slot, seconds` - census shows slots up to 14.

**PLAY** (00463e5c) - edge-gated one-shot. Dedup pass over the 16-entry
active-sound pointer table: if the last-played token `DAT_00460d40` is
still active anywhere, the play is dropped **before the rule edge byte is
written**. In a single-action PLAY rule the drop therefore retries on a
later true evaluation; in an invalid multi-action stream a later action can
consume the rule edge first and permanently lose the sound. When the scan
is clear the edge byte is written before the audio-enable gates. Copies the
12 operand bytes (the zero-padded 8.3 filename) into `DAT_00462c08/0c/10`,
then through 00463fb9 into the audio preload/playback path
(004016f3/00401642) gated on `DAT_004b3ba0 == 0 && DAT_0041ba60 != 0`.

**PEND** (00463ee4) - two-phase delayed audio sharing a single global
serialization channel `DAT_00460b20`:

- while the rule's slot `DAT_00461d88[rule]` is 0 (scheduling phase):
  when the global channel deadline has passed, set
  `DAT_00460b20 = tick + delay_operand` and copy it into the rule slot.
  The compile-time operand (script integer) is scaled ×30 - half-seconds,
  per the audio spec. If the channel is busy nothing happens this tick -
  the edge gate is not yet consumed, so scheduling retries every tick
  until the channel frees: PEND sounds queue.
- once the rule slot is nonzero and `tick >= rule_slot` (fire phase):
  consume the edge (state byte = 1), copy the filename and play through the
  same path. The active-playlist dedup scan runs before both phases, so a
  busy serialized channel also delays firing without consuming the edge.
  The rule slot is not re-zeroed after firing. Because edge state is never
  cleared on a false IF value, there is no later re-edge in normal oracle
  execution.

**SQUA** (00463db9) - NOT edge-triggered. While AH is nonzero and the
rule's cooldown deadline `DAT_00461d88[rule]` has passed: dedup against
the active playlist; if clear, set
`cooldown_deadline = tick + operand_dword` (compile scales the script
integer ×60 - seconds), copy the filename, and play through the shared
path. Repeats for as long as the condition holds.

### Sound and music effects beyond PLAY/PEND/SQUA

None. The complete 41-token compiler table contains no other audio verbs.
Music is not trigger-controllable: the mission music playlist is a header
field (single MPL playlist letter, see `docs/specs/mission-format.md` and
`docs/specs/music-spec.md`). FLAS is a HUD effect, not audio. The audio
spec's PLAY/PEND/SQUA coverage is therefore the complete trigger-audio
surface.

## Open items

- Empirical calibration of the 0x15555 distance/altitude unit and the
  0x4cc speed unit against gameplay-visible numbers.
- The consumer of the ALER alert byte `DAT_00462c18`.
- What writes route-assignment/AI-id bytes at mission load (the initial
  values ROUT/SETA later overwrite).
- Whether any stock or retail-custom mission relies on the invalid
  multi-action stream shape accepted textually by the compiler; the bytecode
  interpreter has no well-formed action-list continuation.
