# Player flight controls and control coupling - byte-verified specification

Addresses are image-base absolute. Unless noted, file offsets use the
`_TEXT` mapping `file_off = address - 0x400c00`. Confidence tags:
**[BYTE]** direct byte/instruction decode, **[DECOMP]** Ghidra decompile,
**[MENU]** the oracle `WC3.MNU` menu script, **[MANUAL]** period
manual/reference-card documentation, **[INFER]** semantic inference.

This document is the control-input companion to
`flight-model-spec.md`. It covers the player keyboard/control-frame path
and the control-to-attitude/force coupling in the normal vehicle dynamics
body `caseD` at `004aaaef`. The legacy case-1 body is not the normal player
model and is not used for the coupling answers here.

## 1. Answers in brief

1. **Baseline lateral cyclic does not write the yaw-rate state directly.**
   Control byte 0 writes only the roll-attitude state. There is no
   byte-0→yaw-rate instruction in caseD **[BYTE]**.
2. **Lateral cyclic can still turn the helicopter indirectly.** It banks
   the aircraft; bank tilts the lift vector; the resulting horizontal
   velocity direction diverges from the heading; the byte-decoded
   weathervane term then applies yaw rate toward the velocity direction.
   This is automatic turn coordination in the normal physics model, not a
   direct cyclic-to-yaw mixing term **[BYTE]**.
3. **An optional direct mixing term does exist.** When configuration bit
   `DAT_0041263c & 1` is set, the input mapper adds lateral cyclic byte 0
   into fantail byte 2 and clamps the sum to ±0x7f. This is the manual's
   “FANTAIL Mixed with Cyclic” feature. Thus, with that feature enabled,
   lateral cyclic intentionally produces pedal/yaw input **[BYTE + MANUAL]**.
4. **A and S are the fantail keys, not A and D.** Scan `0x1e` (A) is the
   negative fantail direction and scan `0x1f` (S) is the positive fantail
   direction. The manual states A yaws the nose left and S yaws the nose
   right **[BYTE + MANUAL]**. Scan `0x20` (D) cycles HMD detail; it is not
   a flight-control key in the oracle **[DECOMP + MANUAL]**.
5. **The fantail does not produce roll or pitch moments.** Byte 2 enters
   only the yaw-rate equation. It has no direct force term and no direct
   pitch/roll attitude term **[BYTE]**.
6. **Easy and Advanced are not separate physics integrators.** Both use
   caseD. The mode byte changes control-frame flags, damping response,
   and whether pilot assists are forced or optional **[BYTE]**.

## 2. Control-frame layout

`player_input_mapper` (`004acde8`) emits two little-endian dwords at
`DAT_004acd18` and `DAT_004acd1c`. The lockstep copier in
`FUN_00451298` copies them into the per-object eight-byte record at
`DAT_0046ed80 + object*8` **[DECOMP]**. The first dword is copied whole;
byte 4 and byte 5 are accumulated, byte 6 is ORed after preserving local
low actuator bits `&7`, and byte 7 is copied **[DECOMP]**.

| byte | signedness / neutral | meaning |
|---:|---|---|
| 0 | signed, neutral 0 | lateral cyclic; positive sources are the right-side cyclic keys |
| 1 | signed, neutral 0 | longitudinal cyclic; positive sources are the aft/nose-up cyclic keys |
| 2 | signed, neutral 0 | fantail/pedal; positive is the S/nose-right direction |
| 3 | unsigned 0..255, nominal centre 0x80 | collective lever; keyboard neutral detent is internal throttle 0x200 → byte 0x80 |
| 4 | bitfield/counts | low nibble queued fire events; high nibble queued target-scan events |
| 5 | bitfield/counts | normal frame: `0x02` period/map zoom-in, `0x04` comma/map zoom-out, `0x18` two-bit map-mode state advanced by I, `0xe0` W waypoint count; odd frame: `(special_command << 1) \| 1` |
| 6 | bitfield | actuator/feature flags: bits 0/1/2 local gear/rotor/stores motion; bit 0x08 Ctrl-held state; bit 0x10 altitude-lock/external-target path; bit 0x20 Vertical Stabilizer; bit 0x40 HoverHold/centred-stick horizontal damping; bit 0x80 trigger-held |
| 7 | bitfield | low 3 bits weapon class; bit 0x08 advanced-mode response flag; bits 0x10/0x20/0x40/0x80 targeting modes/commands |

Bytes 0–2 are consumed as signed bytes. Byte 3 is collective and must not
be treated as signed-centred cyclic. `DAT_004acd25` is not an output byte;
it is the mapper's previous-collective shadow. `DAT_004acd24` is a pending
injected-command slot **[DECOMP]**.

When `DAT_004acd24` is nonzero the mapper makes byte5 odd:
`byte5 = (command << 1) | 1`. Only the parameter-bearing mapper commands
overwrite the first control dword at the mapper tail: `0x0c` team/wingman
order copies `DAT_00449b38`, and `0x0d` external altitude target copies
`DAT_004acd08`. Tags `0x0e` mission-exit/debrief-exit and `0x0f`
objective-end do not overwrite bytes0..3, so those bytes retain the already
packed flight axes/collective even though consumers treat the odd-byte-5
frame as a command rather than normal flight input **[BYTE + DECOMP]**. The
consumer also recognizes lower command tags 1..7 for loadout/cheat/system
injection paths documented in `weapon-fire-spec.md`; those are not ordinary
mapper key commands.

In a normal even byte5, comma scan `0x33` sets bit `0x04` and period scan
`0x34` sets bit `0x02`; the byte order therefore names comma zoom-out and
period zoom-in. Pressing I scan `0x17` steps the low map state through
`0x00 → 0x08 → 0x10 → 0x00`, a three-state `0x18` field. W scan `0x11`
press counts are clamped to three consumed counts per mapper pass, with any
larger backlog left in the press counter, and the consumed amount is added
as `count << 5` in bits `0xe0` **[BYTE]**.

## 3. Keyboard input transfer

### 3.1 Scan arrays

Windows keyboard messages maintain parallel arrays indexed by scan or
virtual scan **[BYTE]**:

```text
state bytes:        004c23a0 + scan
press counters:     004c2420 + scan
held-time counters: 004c24a0 + scan
```

Extended navigation scans `0x47..0x53` are translated upward by `0x29`
into virtual slots `0x70..0x7c`, so dedicated arrow/editing keys are
distinct from same-numbered numpad keys. Extended scans `0x37/0x35/0x45`
map to virtual slots `0x5a/0x7d/0x59`; scan `0x2a` is normalized to
right-shift slot `0x36` **[BYTE]**. Consequently the oracle's Shift-sensitive
paths cannot distinguish left Shift from right Shift: both feed slot `0x36`.

The periodic updater at `004dbc90` adds 2 to an active key's held-time
byte per updater invocation and masks it with `0x7f`. The mask is a
seven-bit wrap mask in the bytes, although normal consumption normally
occurs before visible wraparound **[BYTE]**.

Press-counter consumption is command-specific **[BYTE]**. Fire and target
scan counters are exchanged to zero so every accumulated count enters the
byte4 nibble. Weapon direct/cycle keys, targeting keys, and I decrement one
count per mapper invocation. W subtracts a clamped maximum of three and
leaves any excess backlog. Collective preset counters are exchanged to zero
but any nonzero count selects the detent once. Actuator pulse counters for
G/E/F/backslash are zeroed when seen, collapsing all queued typematic
repeats into one pulse for that invocation.

### 3.2 Weapon inventory table and selection keys

`DAT_0042e1d0` is a runtime-populated seven-dword mission inventory table,
not a scan-code binding table **[BYTE + DECOMP]**. Its order is cannon,
rockets, Stinger, Hellfire, artillery, team handoff/wingman, and Sidewinder.
Hard-coded scans select the first six entries only when their corresponding
dwords are nonzero: Z `0x2c`, X `0x2d`, C `0x2e`, V `0x2f`, B `0x30`, N
`0x31`. There is no direct Sidewinder scan. `[` scan `0x1a` walks nonzero
entries backward and `]` scan `0x1b` walks them forward, wrapping modulo
seven **[BYTE]**.

The mapper reset path chooses the first nonzero inventory entry only among
slots 0..3 (cannon through Hellfire). If all four are zero it selects slot 4
unconditionally, without testing artillery availability; it never initializes
to slots 5 or 6 **[BYTE]**. The low three bits of control byte7 carry the
selected weapon class 0..6.

### 3.3 Read-clear ratio

At `004ad249` the mapper computes `elapsed = DAT_004e85a0 - DAT_004acd14`,
stores the new timebase, and skips consumption while `elapsed < 4`
**[BYTE, file offset 0xac649]**. Otherwise each direction's held-time
bytes are read with `xchg`, which simultaneously clears them. Direction
sources are ORed, shifted left by 10, unsigned-divided by elapsed, and
clamped to ±0x3fc **[BYTE]**:

```text
positive = min((OR(positive counters) << 10) / elapsed, +0x3fc)
negative = max(-((OR(negative counters) << 10) / elapsed), -0x3fc)
```

Positive directions are measured first. If positive is nonzero, the
negative direction is not consumed that pass; positive dominates rather
than canceling **[BYTE]**.

The oracle key-up handler (`004c2601`) clears only the key-state byte; it
does not zero the held-time counter, so oracle counters are cleared
exclusively by the mapper's `xchg` consumption **[BYTE]**. The
reimplementation adopts the spec-permitted marked reconstruction of
resetting a key's counter when the key is physically released: oracle
residue behavior would re-emit input for up to a full consumption window
after release, and dominance-suppressed opposing-direction residue can
survive several windows before surfacing as phantom opposite input.
Resetting on release preserves the read-clear ratio for held keys exactly
while making every released axis reach zero at the first consumption at
most one window later.

### 3.4 Cyclic key map

The byte-exact source sets at `004ad273..004ad330` are **[BYTE]**:

| axis/sign | scan or virtual scan sources | physical keys |
|---|---|---|
| lateral positive | `0x4d`, `0x76`, `0x49`, `0x51` | numpad 6, extended Right, numpad 9/PgUp, numpad 3/PgDn |
| lateral negative | `0x4b`, `0x74`, `0x47`, `0x4f` | numpad 4, extended Left, numpad 7/Home, numpad 1/End |
| longitudinal positive | `0x50`, `0x79`, `0x51`, `0x4f` | numpad 2, extended Down, numpad 3/PgDn, numpad 1/End |
| longitudinal negative | `0x48`, `0x71`, `0x47`, `0x49` | numpad 8, extended Up, numpad 7/Home, numpad 9/PgUp |

The diagonal numpad keys feed both axes. This matches the manual's
statement that arrow keys or numpad keys may be used for cyclic **[MANUAL]**.
Pushing the stick/forward cyclic direction pitches the nose down; pulling
back pitches the nose up **[MANUAL]**. The byte-positive longitudinal
direction is the pull-back/aft/nose-up direction; forward cyclic is the
negative byte direction.

### 3.5 Fantail key map and sign

At `004ad335..004ad3b7` the byte-exact fantail sources are **[BYTE]**:

| fantail sign | held-time bytes | scan meaning |
|---|---|---|
| positive | `DAT_004c24bf`, `DAT_004c24f3` | scan `0x1f` = A/S-row **S**; scan `0x53` = numpad Delete/decimal |
| negative | `DAT_004c24be`, `DAT_004c24f2` | scan `0x1e` = **A**; scan `0x52` = numpad Insert/zero |

These scans are byte-exact. The manual states **[MANUAL]**:

```text
A = yaws nose left
S = yaws nose right
```

Therefore positive control byte 2 is nose-right and negative byte 2 is
nose-left. Numpad Insert/zero duplicates A/nose-left; numpad
Delete/decimal duplicates S/nose-right. Dedicated extended Insert/Delete
are translated to virtual slots and are not these scan-`0x52/0x53` inputs.

The fantail path has an additional timestamp/shift-select refinement. The
positive and negative sides have independent timestamp shadows at
`DAT_004acd10` and `DAT_004acd0c`. When that side's ORed held-time counter
is smaller than the mapper elapsed value, the shadow is overwritten with the
current timebase. Each side normally shifts the ORed counter left by 10,
but uses 9 while `timebase - timestamp < 0x78`. The exact instructions are
byte-visible at `004ad343..004ad367` and `004ad385..004ad3a9` **[BYTE]**.
This halves the magnitude of a weak/first pedal contribution for a short
persistence window instead of immediately using the full cyclic response
curve; the cyclic paths do not implement this hysteresis.

The scan-`0x20` D key is outside this control path. D cycles the HMD
detail state **[DECOMP + MANUAL]**.

### 3.6 Collective keys

The byte-decoded persistent presets at `004ad3bc..004ad4d8` are **[BYTE]**:

| key input | scan / virtual scan | internal collective |
|---|---:|---:|
| backquote `` ` `` or NumLock virtual `0x59` | `0x29` / `0x59` | 0x000 |
| `1` | `0x02` | 0x066 |
| `2` | `0x03` | 0x0cc |
| `3` | `0x04` | 0x132 |
| `4` | `0x05` | 0x199 |
| `5` | `0x06` | 0x1ff |
| `6` | `0x07` | 0x265 |
| `7` | `0x08` | 0x2cc |
| `8` | `0x09` | 0x332 |
| `9` | `0x0a` | 0x398 |
| `0` or keypad `/` virtual `0x7d` | `0x0b` / `0x7d` | 0x3ff |
| keypad `*` | `0x37` | 0x200 |

Digit-row presets 1..9 are read only when `DAT_004b3ba0 == 0`; the mapper
skips that digit block in other mission/playback states. Keypad `*`, digit
0/keypad `/`, and backquote/NumLock are outside that digit-block gate
**[BYTE]**.

Momentary endpoints are state-key inputs rather than persistent lever
writes **[BYTE]**:

| input | scans | effect |
|---|---|---|
| main `-` or keypad `-` | `0x0c`, `0x4a` | force output collective byte 0 while held; dominates the up branch |
| main `=` or keypad `+` | `0x0d`, `0x4e` | force output collective byte 0xff while held when no down source is active |

If a momentary-up endpoint is used with no persistent collective detent,
the mapper seeds internal collective `0x200` before applying the endpoint
logic **[BYTE]**.

### 3.7 Trigger and actuator keys

The byte-visible control-byte production at `004ad147..004ad243` includes
these flight-relevant inputs **[BYTE]**:

| input scan(s) | control effect |
|---|---|
| held Space `0x39` or numpad 5 `0x4c` | byte6 bit `0x80` trigger-held |
| held Ctrl `0x1d` | byte6 bit `0x08` |
| pressed G `0x22` | byte6 bit `0x01` gear-rail request |
| pressed Alt+E (`0x12` while scan `0x38` Alt is held) | byte6 bit `0x02` rotor-rail request |
| pressed F `0x21` or `\` `0x2b` | byte6 bit `0x04` stores/bay-rail request |
| pressed J `0x24` | toggles configuration bit `DAT_0041263c & 0x10` (Hover Hold) |
| pressed K `0x25` | sets byte6 bit `0x10`; with Alt clear also posts pending command `0x0d` |
| pressed L `0x26` | toggles byte6 bit `0x10` when Alt is clear |
| pressed Alt+K or Alt+L | enters the numeric altitude-entry modal instead of the unmodified K/L command path |

Unmodified E does not simply duplicate the rotor actuator. Its byte path
can emit pending command `0x0f` when the objective-completion bytes are
nonzero; Alt+E is the rotor-rail input **[BYTE]**. This distinction
matters because the end-of-mission menu text also tells the player to
press E.

The fire/target quantum byte is produced earlier in the same mapper:
Space `0x39` and numpad 5 `0x4c` increment the low nibble of byte4;
Enter `0x1c` and CapsLock `0x3a` increment the high nibble. Each nibble is
kept modulo 16 **[BYTE]**. Ctrl scan `0x1d` does not increment either
quantum; its held state is byte6 bit `0x08`.

Byte6 bit `0x10` is an altitude-lock/external-target control bit. The mapper
clears it whenever the newly output collective byte differs from the
previous mapper collective byte by more than 8, and either momentary
collective endpoint clears it unconditionally **[BYTE]**. This is in
addition to the unmodified-K set path and unmodified-L toggle path.

Alt+K and Alt+L are the same byte-decoded numeric-entry command. When modal
flag `DAT_004b7f80 bit 1` is clear, the mapper sets input mode
`DAT_004be602 = 2` and resets a hyphen insertion point in the prompt string.
The modal accepts up to four ASCII digits, Backspace edits, Escape cancels,
and Enter parses the decimal input. It queues pending command `0x0d` with
parameter `(value + 8) * 0x15555` in `DAT_004acd08` **[BYTE,
`004bfc48..004bfd5e`]**. No distinction between Alt+K and Alt+L survives
into the modal path.

### 3.8 Targeting, HMD, and shell-key ownership

Control byte7 is assembled as follows **[BYTE]**:

| bits | meaning/source |
|---|---|
| `0x07` | selected weapon class 0..6 |
| `0x08` | nonzero/advanced flight-model response flag |
| `0x10` | one-shot target-break command from Backspace scan `0x0e` |
| `0x20` | one-shot immediate target-memory scan/rebuild command |
| `0x40` | persistent target-memory/TM-HOLD mode |
| `0x80` | persistent target-priority mode |

The exact targeting transitions are **[BYTE]**:

- plain Tab scan `0x0f` sets bit `0x40`; if neither Ctrl scan `0x1d` nor
  Alt scan `0x38` is held it also sets bit `0x20`;
- Ctrl+Tab or Alt+Tab sets bit `0x40` without the immediate `0x20` pulse;
- Q scan `0x10` toggles bit `0x80` only when bit `0x40` was previously
  clear, then clears bit `0x40`;
- O scan `0x18` clears bits `0x40` and `0x80`;
- P scan `0x19` sets bit `0x80` and clears bit `0x40`;
- Backspace sets the one-shot bit `0x10`.

D scan `0x20` and H scan `0x23` are not inputs to the packed control frame.
They are handled by the in-mission shell dispatcher at `004c01ce..004c0219`:
D increments HMD detail byte `DAT_00412633` modulo 4; H increments HMD
color-mode byte `DAT_004aee57` modulo 4 and copies the indexed color pair
from `DAT_004aee58/5c` into `DAT_004aee55/56` **[BYTE]**. The H-mode
initializer at `004aee6d..004aeec1` starts in mode 0 and initializes only
three primary entries (`4aee58/59/5a`) and three secondary entries
(`4aee5c/5d/5e`); mode 3's entries `4aee5b/5f` remain zero **[BYTE]**. H
therefore has a fourth zero-entry mode rather than a repetition of mode 0.
H/D do not explain byte6 bits `0x20/0x40`, which are flight assists.

Other continuous inputs are split by owner: comma/period are mapper-produced
control-byte map-zoom bits, while semicolon/quote optical zoom and
editing-cluster freelook are shell/display state. The camera table is
selected by unmodified F1..F12 scans `0x3b..0x44`, `0x57`, `0x58` for rows
0..11 and Ctrl/Alt-modified forms for rows 12..23 **[BYTE]**.

### 3.9 Internal-axis to control-byte conversion

At `004ad51d..004ad56f` the three signed axes are converted as **[BYTE]**:

```text
byte_axis = (internal_axis + 4) >> 3   # arithmetic shift
if byte_axis >= 0x80:
    byte_axis -= 1
```

For the keyboard's ±0x3fc limit this yields the signed byte range
approximately −127..+127. Byte 0 comes from internal axis
`DAT_0040d584`, byte 1 from `DAT_0040d588`, and byte 2 from
`DAT_0040d58c`. Collective byte 3 is derived from internal throttle
`DAT_0040d590 >> 2` using the byte-exact low-byte subtraction
`al = low8(scaled) - bits8_15(scaled)`. For the valid 10-bit throttle range
0..0x3ff this equals `scaled & 0xff`; keyboard neutral detent 0x200
therefore produces 0x80 **[BYTE]**.

### 3.10 Joystick transfer

Joystick menu/config state is byte-decoded at `0040d5e4..0040d904`
**[BYTE]**. Menu variable J `DAT_00412635` is zero for no joystick and
nonzero to enable the reader; the reader always probes WinMM joystick ids
0..2 and retains the first capability-bearing device, normally the Windows
primary joystick. J=1 is the ordinary selection. Higher legacy values pass
through the same reader after menu coercion: J=4/5 force the throttle-enable
bit clear, J=6 forces both throttle and pedal enables clear, and J=`0x0f`
is canonicalized to 3 before comparison **[BYTE]**. Menu variable T
`DAT_0041263f` has these flight-input bits:

| bit | meaning |
|---:|---|
| `0x01` | enable throttle/collective |
| `0x02` | enable twisting stick or pedals/fantail |
| `0x04` | reverse throttle |
| `0x08` | reverse pedals |

The reader requests `JOYINFOEX` with size `0x34` and flags `0x4cf`. Axis
routing is fixed: X (+8) feeds internal lateral axis `DAT_0040d584`, Y
(+0x0c) feeds longitudinal axis `DAT_0040d588`, R (+0x14) feeds fantail
axis `DAT_0040d58c` when enabled, and Z (+0x10) feeds internal collective
`DAT_0040d590` when enabled **[BYTE]**.

The cyclic/pedal scaler at `0040d7f1` is:

```text
positive displacement = raw - 0x8800 for raw >= 0x8800
negative displacement = raw - 0x7800 for raw < 0x7800
output = high32_signed(2 * 0x08866400 * displacement)
```

The nominal centre is `0x8000` and deadzone half-width `0x800`. Full raw
16-bit travel yields roughly −2046..+2045 internal units, exceeding the
keyboard clamp ±0x3fc. The byte-level code does not clamp joystick axes
before the common signed control-byte conversion, so extreme output can
wrap in the packed byte if a driver truly reports the full 16-bit range
**[BYTE]**.

Throttle scaling is separate **[BYTE]**:

```text
if raw_z >= 0x7ff:
    value = min(high32_unsigned(0x04432c00 * (raw_z - 0x7ff)), 0x3ff)
else:
    value = 0
if reverse-throttle configured:
    value ^= 0x3ff
```

Pedal reversal negates the signed internal pedal axis. No X/Y inversion
bits exist **[BYTE]**.

Keyboard and joystick cyclic/pedal axes are merged per axis at
`004ad4da..004ad4fb`: the keyboard integrator value `DAT_004acd50/54/58`
wins whenever nonzero; otherwise the joystick backup `DAT_0040d594/598/59c`
is copied into active axis `DAT_0040d584/588/58c`. They are not summed
**[BYTE]**. Collective is merged differently at `004ad4fd..004ad518`: if
joystick collective backup `DAT_0040d5a0` is nonzero it wins and clears the
keyboard lever `DAT_004acd5c`; otherwise the keyboard lever is copied into
active collective `DAT_0040d590` **[BYTE]**. Thus zero joystick throttle is
treated as no override rather than as an authoritative zero lever.

Joystick buttons are injected into the same scan-state/press arrays used
by the keyboard. The runtime default table written at `004c1bd5` is:
button 0 Space `0x39`, button 1 Enter `0x1c`, button 2 `]` `0x1b`, button
3 L `0x26`, buttons 4..9 Z/X/C/V/B/N (`0x2c..0x31`), button 10 Q `0x10`,
and button 11 Tab `0x0f` **[BYTE]**. The POV calculation maps cardinal
quadrants to bits 12..15; diagonal high-end results can become bit16 and
therefore fall outside the 16-bit injection loop **[BYTE]**.

When configuration bit `DAT_0041263c & 0x04` is clear, hat north/east/
south/west emulate F2/F4/F1/F3. When set, they emulate keypad `+`, numpad
decimal, keypad `-`, and numpad zero respectively **[BYTE]**.

## 4. Control-to-attitude coupling in caseD

The byte-verified aircraft-only attitude block starts at `004ab44a`
**[BYTE, file offset 0xaa84a]**. It contains the normal dynamics body's
direct control-to-attitude and control-to-yaw-moment writes for bytes 0,
1 and 2.

### 4.1 Roll channel - byte 0

At `004ab456..004ab478` **[BYTE]**:

```asm
movsx eax, byte [edi*8 + 0x46ed80]  ; control byte 0
lea   eax, [eax + eax*2]            ; byte0 * 3
shl   eax, 0xf                      ; byte0 * 0x18000
sub   [edi*4 + 0x482d80], eax       ; R -= byte0*0x18000
mov   eax, R
sar   eax, 8
lea   eax, [eax + eax*4]            ; 5*(R>>8)
sub   R, eax                        ; R -= 5*(R>>8)
```

Thus:

```text
ΔR_control = -0x18000 * sx8(control[0])
R damping  = R - 5*(R >> 8)
```

There is no write to yaw rate `DAT_00488d80` in this byte-0 path **[BYTE]**.

### 4.2 Pitch channel - byte 1, and its roll-dependent yaw coupling

At `004ab47f..004ab4c0` **[BYTE]**:

```asm
mov   esi, R
movsx ebx, byte [edi*8 + 0x46ed81]  ; control byte 1
shr   esi, 0x17
lea   ebx, [ebx + ebx*2]
shl   ebx, 0xf                      ; byte1 * 0x18000
add   P, ebx                        ; P += byte1*0x18000
add   ebx, ebx                      ; byte1 * 0x30000
mov   eax, sine_table[esi]
imul  ebx                           ; signed 64-bit product
sar   edx, 6                        ; high32(product) >> 6
sub   yaw_rate, edx
mov   eax, P
sar   eax, 8
lea   eax, [eax + eax*4]
sub   P, eax                        ; P -= 5*(P>>8)
```

Thus:

```text
ΔP_control = +0x18000 * sx8(control[1])

ΔW_pitch_bank =
    -sar32(hi32s(SIN[R >> 23] * (sx8(control[1]) * 0x30000)), 6)

P damping = P - 5*(P >> 8)
```

Equivalently the composite shift is `>> 0x26` of the full signed product.
This is the only direct cyclic-input cross-coupling into yaw rate in
caseD, and it is specifically **longitudinal-cyclic × sine(roll)**. It is
not a byte-0 lateral-cyclic term **[BYTE]**.

### 4.3 Pedal channel - byte 2

At `004ab545..004ab580` **[BYTE]**:

```asm
movsx edx, byte [edi*8 + 0x46ed82]  ; control byte 2
; if engine health < 6: edx >>= 1
; if engine health < 1: edx -= 0x14
mov ebx, edx
shl ebx, 9                          ; pedal * 0x200
shl edx, 0xc                        ; pedal * 0x1000
sub edx, ebx                        ; pedal * 0xe00
; damping/weathervane sum in esi
add esi, edx
mov yaw_rate, esi
```

The direct pedal term is exactly:

```text
ΔW_pedal = +0xe00 * sx8(control[2])
```

Engine damage modifies the effective pedal first **[BYTE]**:

```text
if engine_health < 6: pedal >>= 1
if engine_health < 1: pedal -= 0x14
```

Yaw integration is negative **[BYTE]**:

```text
W = yaw_rate
Y = Y - W
```

Because the manual establishes positive byte 2 (S) as nose-right, positive
pedal producing negative angular increments defines the aircraft's
positive yaw-angle direction as the opposite angular sense from a
nose-right turn. Implementations must preserve the byte sign convention,
not replace it with a convention chosen for mathematical convenience.

There is no byte-2 write to pitch `DAT_00480d80`, roll `DAT_00482d80`,
translational force scratch `DAT_004a7dc4/c8/cc`, or velocities in this
block **[BYTE]**. The fantail turns; it does not directly lean the
helicopter.

### 4.4 Attitude rotation after yaw

After integrating yaw, caseD rotates the pitch/roll pair by the yaw
increment. At `004ab587..004ab612` **[BYTE]**:

```text
idx = ((-W) + 0x400000) >> 23     # table index domain

P' = 2*(hi32s(P, COS[idx]) - hi32s(R, SIN[idx]))
P' = clamp(P', -0x22000000, +0x22000000)

R' = 2*(hi32s(R, COS[idx]) + hi32s(P, SIN[idx]))
R' = clamp(R', -0x24000000, +0x24000000)
```

The original captures temporaries for P and R before either store. This
rotation is attitude-coordinate transport during yaw; it is not a pedal
roll/pitch torque. Large pre-existing pitch/roll angles can visibly
exchange while yawing, but a centred-attitude pedal input does not create
roll or pitch through this rotation **[BYTE]**.

## 5. Weathervane and automatic turn coordination

The horizontal velocity helper `FUN_00453c63` is called at `004ab4dc`
with x/z velocities. Its result is stored as **[BYTE + DECOMP]**:

```text
airspeed DAT_004aa3c0 = ECX result
sideslip DAT_004aa3e8 = velocity_direction - yaw
```

The weathervane gate and torque are byte-visible at
`004ab4e1..004ab543` **[BYTE]**:

```asm
; c = COS[sideslip >> 23]
; magnitude_gate = hi32u32(c ^ (c >> 31), airspeed)
cmp edx, 0x2ff8
jbe no_weathervane

eax = sideslip + 0x40000000
if eax >u 0x80000000:
    eax = sideslip + 0xc0000000
eax = eax - 0x40000000        # wrapped signed angular error

ecx = -airspeed
ecx = ecx*5
ecx = ecx*4                   # -20*airspeed
imul ecx
weathervane = edx             # high32 signed product
```

Thus **[BYTE]**:

```text
abs1(x) = x ^ (x >> 31)     # x when nonnegative, -x-1 when negative

if hi32u32(abs1(COS[sideslip]), airspeed) > 0x2ff8:
    weathervane = hi32s(wrapped_sideslip_error, -0x14 * airspeed)
else:
    weathervane = 0
```

Yaw-rate damping and integration are **[BYTE]**:

```text
sum = weathervane + W
W = sum - (sum >> 5) + pedal*0xe00
Y = Y - W
```

This is the oracle's automatic turn coordination. A lateral cyclic input
first creates lateral acceleration through banked lift. The velocity
direction then diverges from heading; when the projected airflow magnitude
passes the gate, the weathervane term yaws the nose toward the velocity
vector. Because the gate uses the magnitude of cosine of the angular
error, it is strongest for small angular errors and forward/reverse flow
rather than for pure sideways flow. The term is therefore a small-angle
turn coordinator/weathervane, not a cyclic-to-yaw torque constant.

## 6. Force generation from collective/attitude

Control bytes 0 and 1 do not appear in the force-vector construction.
They affect force only by first changing attitude. Byte 2 does not appear
there at all. The byte-verified force block is `004ac7d3..004ac940`
**[BYTE, file offset 0xabbd3]**.

### 6.1 Sideslip drag

```text
drag_shift = 7 if control[7] bit 0x08 set else 5
lateral_drag = -sar32(hi32s(SIN[sideslip], airspeed), drag_shift)
body_lateral_force = lateral_drag
```

### 6.2 Forward-speed/pitch coupling into instantaneous lift

```text
coupling = hi32s(hi32s((-COS[sideslip]) >> 4, SIN[pitch]), airspeed)
total_lift = max(0, coupling + DAT_00494d80)
half_lift = total_lift >> 1
```

`DAT_00494d80` is the collective/rotor lift magnitude computed earlier in
caseD. There is no direct cyclic-force input **[BYTE]**.

### 6.3 Body force decomposition

```text
vertical_force +=
    hi32u32((hi32u32(COS[roll], COS[pitch]) * 4) as u32, half_lift)

body_longitudinal_force +=
    mul31(mul31(half_lift, COS[roll]), SIN[pitch])

body_lateral_force -=
    mul31(mul31(half_lift, COS[pitch]), SIN[roll])
```

where `mul31(a,b) = 2*hi32s(a,b)`. The first vertical expression preserves
the original unsigned/wrapping multiply sequence **[BYTE]**.

### 6.4 World force application

```text
xvel += mul31(body_longitudinal_force, SIN[yaw])
zvel += mul31(body_longitudinal_force, COS[yaw])

xvel += mul31(body_lateral_force, COS[yaw]) + wind_x
zvel -= mul31(body_lateral_force, SIN[yaw]) + wind_z

yvel += (((random >> 23) + gravity_bias) >> 1) + vertical_force
```

The z-wind term is inside the subtracted expression exactly as byte
decoded. `gravity_bias DAT_004a7dd8 = -0x610` is byte-proven **[BYTE]**.

## 7. Coupling matrix

Direct per-tick control effects in caseD **[BYTE]**:

| input | pitch attitude P | roll attitude R | yaw rate W | body force |
|---|---|---|---|---|
| byte 0 lateral cyclic | 0 | `-0x18000*byte0` | 0 direct | 0 direct |
| byte 1 longitudinal cyclic | `+0x18000*byte1` | 0 | `-sar32(hi32s(SIN[R]*(byte1*0x30000)),6)` | 0 direct |
| byte 2 fantail/pedal | 0 | 0 | `+0xe00*byte2` | 0 direct |
| byte 3 collective | 0 | 0 | 0 direct as an attitude control | collective/rotor lift magnitude only |

Indirect but mandatory physics couplings **[BYTE]**:

| cause | path | result |
|---|---|---|
| lateral cyclic/bank | byte0 → roll → `SIN[roll]` term in body lateral lift → lateral velocity | sideslip/weathervane yaw response |
| longitudinal cyclic/pitch | byte1 → pitch → `SIN[pitch]` term in longitudinal lift and forward-speed lift coupling | horizontal acceleration plus lift change |
| pedal yaw | byte2 → yaw rate → yaw angle | heading change and attitude-coordinate rotation |
| collective | byte3 → effective collective → rotor lift | vertical force and attitude-tilted thrust |

### 7.1 Sign audit relevant to right-input/left-turn reports

The byte signs form a chain that must not be “corrected” accidentally
**[BYTE]**. The table bytes themselves confirm the trig sign convention:
`SIN[0] = 0`, `SIN[1] = 0x01921d20` positive, and `COS[0] = 0x7fffffff`
**[BYTE]**.

1. Positive byte 0 (the right-side cyclic keys) subtracts from R, so a
   small right-key input makes R negative.
2. For small negative R, positive-sine-table lookup `SIN[R]` is negative.
3. The lateral lift term subtracts a product containing `SIN[R]`, so that
   negative sine produces positive body-lateral force.
4. In the force rotation, positive body-lateral force lies in the
   increasing-yaw direction: forward is `(SIN[Y], COS[Y])`, while positive
   lateral is `(COS[Y], -SIN[Y])`, the derivative direction of forward as
   Y increases.
5. Positive byte 2 (the S key, documented as nose-right) makes positive W,
   but integration is `Y -= W`. Therefore increasing Y is the opposite of
   the manual's positive-pedal/nose-right direction.

Thus the byte algebra can produce a right-cyclic-input/left-turning
sensation without any direct byte0→W term: right input creates a positive
lateral-force/velocity direction in this sign chain, and the weathervane
turns toward that velocity. This does not by itself prove that retail
rendering visually banks right for negative R; render-side roll/orientation
sign is a separate validation input. The important control-system fact is
that the turn is indirect physics/weathervane behavior unless the optional
Fantail-mixed input bit is enabled **[BYTE + INFER]**.

## 8. Optional control-response mixing and limiting

### 8.1 FANTAIL Mixed with Cyclic

At `004ad5fb..004ad62a` **[BYTE, file offset 0xac9fb]**:

```asm
test byte [0x41263c], 1
je   no_mix
movsx eax, byte [0x4acd18]   ; byte 0 lateral cyclic
movsx ebx, byte [0x4acd1a]   ; byte 2 fantail
mov  ecx, 0x7f
mov  edx, -0x7f
add  eax, ebx
clamp eax to [-0x7f,+0x7f]
mov  [0x4acd1a], al          ; byte 2 = mixed sum
```

Exact result **[BYTE]**:

```text
if DAT_0041263c bit 0x01 set:
    control[2] = clamp(control[2] + control[0], -0x7f, +0x7f)
```

This is direct lateral-cyclic-to-fantail mixing in the input layer. The
manual describes it as an Easy Flight Model feature that coordinates the
turn and warns that it makes sideways flight difficult because the
helicopter turns rather than maintaining heading **[MANUAL]**.

### 8.2 Limit Cyclic Range

At `004ad62f..004ad671` **[BYTE]**:

```text
scaling active when:
    (cfg bit 0x02 set and Right Shift scan 0x36 state is clear)
    OR
    (cfg bit 0x02 clear and Right Shift scan 0x36 state is nonzero)

if active:
    control[0] = (control[0]*3) >> 3   # arithmetic
    control[1] = (control[1]*3) >> 3   # arithmetic
```

Byte 2 is not scaled. Right Shift is the momentary override/toggle key for
the cyclic-range limiter **[BYTE + MANUAL]**.

### 8.3 Limit Collective to Avoid Overtorque

At `004ad671..004ad6a4` **[BYTE]**:

```text
if (mode_byte == 0 OR cfg bit 0x08 set)
   and player_index < 10
   and stress DAT_004aa438[player] >= 0x190
   and control[3] > 0xcb:
       control[3] = 0xcc
```

The stress threshold comparison is byte-exactly `cmp eax,0x190` followed
by `jl`, so the cap applies at stress values `>= 0x190` (400 decimal)
**[BYTE]**.

## 9. Easy versus Advanced flight model

### 9.1 Mode/config bytes

`DAT_00412634` is menu variable `I`, the Easy/Advanced flight-model
selector. The menu variable array starts at `DAT_0041262b`; letter index
`I & 0x1f = 9` lands exactly at `00412634`. Menu write operators update
this byte indirectly rather than through a direct textual store in the
flight code. The Options screen explicitly contains `Easy Flight Model`
with write operator `|I=0` and `Advanced Flight Model` with `|I=1`, so the
user-facing values are exactly 0 and 1 **[MENU]**. Its static/default
value is zero **[BYTE]**.

`DAT_0041263c` is the assist/configuration bit byte. Its relevant bits
are **[BYTE + MANUAL]**:

| bit | feature |
|---:|---|
| `0x01` | FANTAIL Mixed with Cyclic |
| `0x02` | Limit Cyclic Range default state; Right Shift toggles it momentarily |
| `0x04` | POV-hat mode: clear = view switching, set = collective/fantail |
| `0x08` | Limit Collective to Avoid Overtorque |
| `0x10` | HoverHold option state |
| `0x20` | Vertical Stabilizer option state |
| `0x40` | HMD Help Labels, not a flight assist |
| `0x80` | Full Screen Target Window, not a flight assist |

`WC3.MNU` confirms these assignments literally through menu variable `Q`:
`Q.0` Fantail mixed with Cyclic, `Q.1` Limit Cyclic Range, `Q.2` Hat
Switch Controls Collective/Fantail, `Q.3` Limit Collective to avoid
Overtorque, `Q.4` Hover Hold (J), `Q.5` Vertical Stabilizer, `Q.6` HMD
Help Labels, and `Q.7` Full Screen Target Window **[MENU]**. The Limit
Collective menu line is hidden when `I=0` because Easy applies that cap
unconditionally rather than making it optional **[MENU + BYTE]**.

At `004b73cd` the menu token path for `EASY` executes **[BYTE]**:

```asm
or byte [0x41263c], 0x3b
```

`0x3b = 0x01+0x02+0x08+0x10+0x20`, exactly the five flight-assist bits.
This byte-decodes the manual's statement that Easy features can be toggled
on collectively **[BYTE + MANUAL]**.

### 9.2 Mode-dependent mapper behavior

At `004acf7a..004acf88` **[BYTE]**:

```text
if DAT_00412634 != 0:
    control byte 7 |= 0x08
```

Control byte 7 bit `0x08` selects the weaker/gentler damping shifts in
caseD: sideslip drag shift 7 instead of 5, vertical damping shift 10
instead of 9 **[BYTE]**. Thus the nonzero mode is the less-damped,
advanced response mode **[BYTE + INFER]**.

At `004ad076..004ad0a1` **[BYTE]**:

```text
control byte 6 &= 0x9f    # clear bits 0x20/0x40 before rebuilding
if cfg bit 0x10: control byte 6 |= 0x40
if cfg bit 0x20: control byte 6 |= 0x20
if mode_byte == 0: control byte 6 |= 0x60
```

Therefore **[BYTE]**:

| mode byte | response | assist bits |
|---:|---|---|
| 0 | byte7 bit 0x08 clear; stronger damping shifts | byte6 bits 0x20 and 0x40 forced on |
| nonzero | byte7 bit 0x08 set; weaker damping shifts | byte6 bits 0x20/0x40 only from cfg bits 0x20/0x10 |

The manual says V-STAB is automatically on in the Easy model and optional
in Advanced **[MANUAL]**, which identifies mode byte 0 as Easy and nonzero
as Advanced. The same byte-6 write also forces bit `0x40` on in mode 0;
that bit is the centered-stick horizontal-damping path in caseD. The
manual presents HoverHold as an Advanced optional feature, so the precise
player-facing distinction between the forced Easy stabilization bit and
the toggleable Advanced HoverHold feature remains a documentation
contradiction, not a code ambiguity **[BYTE + MANUAL + INFER]**.

### 9.3 Shared physics in both modes

No alternate lateral/yaw coupling coefficients exist for Easy and
Advanced. Both modes execute the same caseD attitude and force equations.
Mode-dependent differences are **[BYTE]**:

1. control byte 7 bit 0x08 drag/damping response;
2. forced versus optional byte6 assist bits 0x20/0x40;
3. overtorque collective cap unconditional in mode 0 versus cfg-bit-0x08
   gated in nonzero mode;
4. input-layer assist configuration, not a different integrator.

The legacy case-1 body at `004a7ed7` is not the user-facing Easy model.
It lacks the rotor/engine/overtorque/collective-control structure and is
best treated as legacy/direct-key code **[DECOMP]**.

## 10. Stability augmentation summary

| mechanism | exact byte-decoded form | effect |
|---|---|---|
| pitch/roll attitude spring | `angle -= 5*(angle >> 8)` per tick | returns attitude toward level; no angular-rate state |
| yaw-rate damping | `sum -= sum >> 5` before pedal input | approximately 31/32 retention of existing yaw rate plus inputs |
| weathervane | thresholded `hi32s(wrapped_sideslip, -0x14*airspeed)` | turns nose toward horizontal velocity when the cosine-projected airflow magnitude passes the gate |
| HoverHold/centred-stick bit | byte6 bit 0x40, only when airspeed `< 0x2ff8` and cyclic byte magnitudes sum `<5` | halves/otherwise modifies horizontal damping shift path in the exact original control flow |
| Vertical Stabilizer | byte6 bit 0x20; target gain `0xf2`, PD shifts 12 and 6 | collective stick commands target clearance/altitude instead of directly passing collective |
| advanced/easy response bit | byte7 bit 0x08 | weaker drag/damping shifts when set |
| damaged-engine yaw bias | pedal halved below engine health 6; `pedal -= 0x14` below 1 | degraded/offset yaw authority |

The HoverHold branch in caseD reuses the decompiler-visible `uVar7` value
after loading the packed control dword. That control-flow detail is part
of byte-compatible behavior and is documented in `flight-model-spec.md`
**[DECOMP]**.

## 11. Implementation consequences

1. Do not inject a direct byte0→yaw-rate term to imitate coordination.
   Use roll → tilted lift → sideslip → weathervane.
2. Implement Fantail Mixed with Cyclic exactly as input-layer
   `byte2 = clamp(byte2 + byte0, ±0x7f)` and make it an option.
3. Do not let keyboard remapping concatenate independent key sets. In the
   oracle, arrows/numpad are cyclic and A/S are pedals; D is HMD detail.
4. Do not implement pedal as roll or lateral cyclic. Byte 2 only affects
   yaw rate.
5. Preserve sign conventions: positive byte0 sources are the right-side
   keys; positive byte2 is S/nose-right; yaw integration subtracts the
   yaw-rate state.
6. Preserve the difference between input mixing (optional) and physics
   coupling (mandatory). They answer different user-facing behaviors.
