# Trigger system - decoded structure

`trigger_compile` (00462f53) compiles plaintext mission trigger rules into
threaded bytecode at mission load. This document is the architecture and
unit-addressing orientation; `docs/specs/trigger-verbs-spec.md` is the
normative byte-level semantics reference for every verb.

`comanche3-decomp`'s C3 trigger census was consulted only as external context.
It is not a code source or compatibility target for this repository.

## Architecture

Mission scripts are text, but are not interpreted as text at runtime. The
compiler tokenizes each script and emits bytecode into `DAT_00460d48`
(capacity approximately 4000 bytes per `DAT_00460d44 < 0xfa6`).

Each instruction starts with a 4-byte handler pointer followed by inline
operand bytes. EBX is the bytecode stream offset at runtime. Each handler
consumes its operands and advances EBX before returning; the interpreter
itself consumes the following connective or rule-terminator byte.

Connective opcodes are single bytes emitted immediately after each condition
instruction:

| opcode | token | algebra |
|---:|---|---|
| 0 | `AND` | accumulator AND next condition |
| 1 | `OR` | accumulator OR next condition |
| 2 | `NOR` | invert the combined OR accumulator |
| 3 | `NAND` | invert the combined AND accumulator |
| 4 | `ORN` | accumulator OR inverted next condition |
| 5 | `ANDN` | accumulator AND inverted next condition |

Folding is strictly left-to-right in stream order; there is no precedence
level for OR or the inverted connectives. At THEN the compiler emits
`rule_ordinal | 0x80` and increments the ordinal. The low seven bits are the
rule ordinal, not a condition count. The interpreter masks off the high bit
and leaves the ordinal in EDX for the action handler.

`trigger_compile_all` (00462efa) compiles twice: first the mission trigger
stream at the mission-file cursor, then the built-in wingman/alert trigger
script embedded in the executable at 00462c1d. Rule ordinals continue across
both passes. Retail mission files contain one mission trigger section; the
second pass is not a second mission section.

The interpreter runs every 32 ticks through `004a7df8`, followed by
`mission_object_reindex` (00460910). Unit-position table entries are the
values reindexed after the previous 32-tick trigger evaluation. The separate
128-tick cache in the interpreter tail is the player current-target validation
value used only by TAIR/TGND.

## Compiler vocabulary

The complete oracle vocabulary has 41 tokens: 27 condition tokens and 14
action tokens. The compiler matches the first four characters of the longer
script forms.

Condition chain:

`SPEE`, `TAIR`, `TGND`, `GEAR`, `FACE`, `NOTF`, `NEAR`, `FART`, `ABOV`,
`BELO`, `ROCK`, `WEAP`, `ARTI`, `DAMA`, `HELL`, `STIN`, `WING`, `TIME`,
`COUN`, `ALIV`, `INTA`, `KILL`, `ATTA`, `DEST`, `SEES`, `ENCO`, `WAYP`

Action chain:

`WIN`, `FLAS`, `END`, `ROUT`, `TEXT`, `PLAY`, `PEND`, `SQUA`, `LOSE`,
`ELIM`, `VAPO`, `SETA`, `CLEA`, `ALER`

Verbs are not shared between chains: a condition spelling cannot cross over
as an action, and an action spelling cannot cross over as a condition. In
particular, `KILL`, `ATTA`, and `DEST` are conditions; `ELIM` and `VAPO`
are actions.

The bytecode has no action-list terminator or action connective. The
interpreter calls the first action pointer after the rule terminator and then
continues decoding the bytes that follow as the next rule. Stock mission
scripts express multiple effects as multiple rules that repeat the
conditions, not as several action verbs in one THEN clause.

## Edge and reset behavior

Condition handlers return their boolean in AL. The interpreter folds the
result into AH. Edge-gated action handlers compare `DAT_00461d08[rule]`
with AH and exit when equal or when AH is zero. On firing they write a
nonzero value to that byte. Nothing writes the byte back to zero when the IF
clause later becomes false; mission reset zeroes it. Edge-gated actions are
therefore once per rule per mission reset, not re-arming false-to-true edge
triggers.

`WIN`, `LOSE`, and `END` gate directly on AH without the edge-state byte.
`SQUA` does not use the edge byte, and the scheduling half of `PEND`
deliberately returns before writing it.

`trigger_state_reset` (00462e3e) zeroes the trigger-facing unit state on
mission start/restart and restores the object table from backup.

## Unit-addressed object model

Actions that operate on mission units do not address objects directly. Unit
verbs scan all 2048 object slots and apply to every slot whose mission-unit
group byte equals the compiled unit code.

Object-slot arrays:

| array | meaning |
|---|---|
| `DAT_0046b580[slot]` | object slot's mission-unit group byte |
| `DAT_0046b580+0x800+slot` (= `0046bd80`) | per-object route-assignment byte |
| `DAT_0046b580+0x1000+slot` (= `0046c580`) | per-object AI-id byte |
| `slot*4 + 0x46cd80` | per-object hull dword - positive means alive |
| `slot*4 + 0x49cd80` | per-object destruction-countdown dword |

Parallel unit-keyed tables:

| array | meaning |
|---|---|
| `unit*4 + 0x462088` | per-group kill-counter dword, incremented as group members die |
| `unit*4 + 0x461f88` | initial group-population dword (0 = group does not exist) |
| `DAT_00462188[unit]` | acquisition byte, set when the unit's target scan locks a target |
| `DAT_004623c8[unit]` | damage-event byte, set when a unit of the group takes a hit |
| `DAT_004621c8` | relational bitmap, bit index `observer*0x40 + target` |
| `DAT_00462408` | awareness/proximity bitmap, bit index `unit*256 + designator` |
| `DAT_0045ffb0`/`DAT_00460330` | unit-position X/Z dword tables keyed by position-table index |

The scan uses `repne scasb`, so the in-register index is one past the
matching slot; unscaled `+0x7f` and scaled `+0x7c` immediates in action
bodies compensate for that off-by-one.

## Unit-name decoding

Unit operands compile through the extended decoder at 004644fb:

- The first byte is decremented and masked with `0x1f`; ASCII letters fold
  case-insensitively into letter lanes.
- Digit forms are accepted when that masked first-byte value is below `0x10`.
  The digit range includes `:` (0x3a) as digit ten. The low digit nibble is
  decremented before use, so `1` encodes slot zero and `:` encodes slot nine.
  Digit `0` underflows the decrement and contributes no digit offset.
- If the digit fast path is not taken, the fallback consumes one leading
  `W`/`w` and otherwise applies the same non-validating mask arithmetic
  before adding the `0xa0` object-position namespace.
- Malformed punctuation, digits, NULs, and control bytes still produce a
  bytecode value rather than a compile error.

## Compiler and lexer details

Tokens are compare constants read most-significant byte first as ASCII,
space-padded to four characters. "Operator Overstack" means the connective
stack depth was exceeded during compile. "Bad Trigger xxxx" reports an
unknown token with the offending four bytes patched into the error string.

The mission lexer uses semicolon comments, comma separators, decimal numbers
by default, hexadecimal numbers with an `H`/`h` suffix, and 12-character
asset names. Waypoint parser 00460946 stores coordinates shifted left by
`0x13` into fixed-point object-position units.

## Open items

- Empirical calibration of the `0x15555` distance/altitude unit and the
  `0x4cc` speed unit against gameplay-visible numbers.
- The consumer of the ALER alert byte `DAT_00462c18`.
- What writes route-assignment/AI-id bytes at mission load (the initial
  values ROUT/SETA later overwrite).
- Whether any stock or retail-custom mission relies on the invalid
  multi-action stream shape accepted textually by the compiler; the bytecode
  interpreter has no well-formed action-list continuation.
