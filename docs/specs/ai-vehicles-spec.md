# AI ground vehicles, turrets, routes, and weapon use specification

Oracle analysis for WC3.EXE 3.51.11. Addresses are Ghidra/image-base
absolute addresses. Evidence classes match the rest of the project:
**[BYTES]** direct byte evidence, **[DECOMP]** decompile evidence,
**[DATA]** shipped mission/`.AI` corpus evidence, **[INFER]** inference,
**[OPEN]** unresolved.

This document covers ground-vehicle movement verbs, route assignment,
continuous terrain contact, gun/turret aiming and firing, tower collapse,
and the AI weapon-fire boundary. Target scanning and line of sight are
specified in `visibility-targeting-spec.md`; projectile guidance and the
general destruction lifecycle belong to their own specifications.

## 1. State used by ground AI

Object arrays are indexed by object slot. Unless otherwise noted each
dword array has one entry per object.

| Address | Type | Meaning |
|---|---|---|
| `DAT_0043d2e0[obj]` | dword | object type-record pointer |
| `DAT_0043f2e0/004412e0/004432e0` | dword | x / z / y position arrays |
| `DAT_0047ed80/00480d80/00482d80` | dword | object yaw / pitch / roll attitude arrays |
| `DAT_00449b14` | dword | global simulation tick |
| `DAT_0046b580[obj]` | byte | mission unit code |
| `DAT_0046bd80[obj]` | byte | current waypoint index / route state byte |
| `DAT_0046c580[obj]` | byte | control/capability byte written by POS and `SETA` |
| `DAT_0046cd80[obj]` | dword | hitpoints |
| `DAT_0049cd80[obj]` | dword | death/collapse countdown |
| `DAT_0048ad80[obj]` | dword | current target object index, `-1` = none |
| `DAT_0048ed80[obj]` | dword | desired speed/control rail |
| `DAT_00494d80[obj]` | dword | actual forward speed in the wheeled model |
| `DAT_00492d80[obj]` | dword | desired steering/turn control |
| `DAT_00474d80[obj]` | dword | actual steering/turn rate in the wheeled model |
| `DAT_00496d80/00498d80/0049ad80` | dword | horizontal/vertical velocity or motion-state components |
| `DAT_0045ffb0` | dword[256+] | waypoint x table in compiled mission order |
| `DAT_00460330` | dword[256+] | waypoint z table in compiled mission order |
| `DAT_004606b0` | byte table | route-chain byte table indexed by compiled waypoint |
| `DAT_00462408` | bitfield | waypoint-visited bits indexed by `(unit << 8) + waypoint` |

Angles use the oracle's full-circle dword convention. The 512-entry
sine/cosine tables at `DAT_004531b0/004533b0` are indexed by
`angle >> 0x17`. Useful exact angle constants are:

| Constant | Approximate angle | Use |
|---:|---:|---|
| `0x002d82d8` | 0.25° | normal tracked yaw-rate correction magnitude |
| `0x00b60b60` | 1° | vertical clamp unit and tower tilt increment |
| `0x038e38e0` | 5° | ground steering dead-zone threshold |
| `0x15555540` | 30° | normal wheeled steering-control magnitude |
| `0x1fffffe0` | 45° | wheeled obstacle-avoidance steering-control magnitude |
| `0x00444444` | 0.375° | tracked obstacle-avoidance yaw-rate control value |
| `0x11c71c60` | 25° | roll-slope threshold |
| `0x18e38e20` | 35° | pitch-slope threshold |
| `0x238e38xx` | 40° | GUN2/3/4 upper vertical clamp |
| `0x2aaaaa80` | 60° | GUN1 upper vertical clamp |
| `0x3c71c6e0` | 85° | tower collapse pitch cap |

The exact low bits of the angle immediates vary by a few units because the
original constants are truncations of recurring fixed-point fractions.

## 2. POS-spawned route state

The POS object loader consumes 28-byte records. Byte-level loader evidence
establishes:

```text
raw byte 0: object/type selector
raw byte 1:
    bits 0..5 -> mission unit byte DAT_0046b580[obj]
    bits 6..7 -> ORed into object flags DAT_004452e0[obj] as team bits
raw byte 2 -> DAT_0046bd80[obj]    initial waypoint/route state
raw byte 3 -> DAT_0046c580[obj]    control/capability byte
```

Thus a placed ground vehicle can already carry both a route index and AI
control bits before any trigger runs. The spawn path calls the terrain
contact/alignment helper after placement, so the object starts settled on
the heightfield **[BYTES]**.

Control bits with direct ground/weapon significance observed in the bodies:

| Bit | Meaning |
|---:|---|
| `0x01` | threat-scan front/omnidirectional modifier documented in the visibility specification |
| `0x02` | fast/slow turret-rate selector in the shared servo tail |
| `0x08` | suppresses the TOWR living-state part byte; in the ground threat-scan entry it is also a hold-fire/passive bit - awareness bits are written, but the scanned target is not retained |
| `0x10` | slower turret fire-request cadence modifier |
| `0x40` | selects the fixed rocket/projectile branch in GUN3; clear selects the dynamic type-1 missile spawn |
| `0x80` | double-speed movement order for ground vehicles |

Bit meanings are not all mutually exclusive. The byte is a control bitmask,
not a small integer mode.

## 3. ROUT, SETA, and immediate-kill triggers

### Waypoint operand encoding

The alphanumeric waypoint decoder at `FUN_004644fb` accepts a letter in
the low five bits after subtracting 1 and a digit character `0`–`9`
(bytes `0x30`–`0x3a`). For normal waypoint names the compiled index is:

```text
index = (letter - 'A') * 10 + digit - 1
```

Therefore `A1..A9` occupy indexes 0–8, `B1` is index 10, `C1` is index 20,
and so on through the 16 group letters supported by the table. The decoder
rejects group letters outside the low 16 values **[DECOMP]**.
Index zero doubles as “no route” in the vehicle movement body, so group-A
waypoint zero is not a normal drivable NPC destination.

### `route` mission syntax

Mission evidence uses lines of the form:

```text
route, M, C1
```

The first operand is a mission unit code. The second is the alphanumeric
waypoint at which the unit begins. In the mission data the NPC waypoint
lists are labelled by group letter and contain up to ten numbered points
per group. Examples include multi-leg tank routes in which the group id is
a lowercase or uppercase unit letter and the waypoint operand is a group
letter plus digit **[DATA]**.

### ROUT runtime handler - `00463c93` **[DECOMP, high confidence]**

The handler receives two parsed operands. It scans all `0x800` object
slots. For every object whose `DAT_0046b580[obj]` equals the unit operand,
it writes the decoded waypoint operand into `DAT_0046bd80[obj]`.

Important properties:

- affects every live or dead object carrying that unit code; there is no
  additional type or hitpoint test in the handler;
- the write is one byte;
- no path search occurs at trigger time;
- movement begins on the vehicle's next periodic route-update quantum.

This is the direct route-assignment mechanism for ground vehicles.

### SETA runtime handler - `00463d78` **[DECOMP, high confidence]**

`SETA` scans all `0x800` objects in the same way. For every object whose
unit byte matches its first operand, it writes the second numeric operand
to `DAT_0046c580[obj]`.

Thus mission lines such as:

```text
setai, D, 0
```

replace the control/capability byte of all unit-`D` objects. Since bit
`0x80` doubles ground speed, bit `0x02` selects turret traverse rate, bit
`0x10` changes fire cadence, and bit `0x40` changes the GUN3 payload branch,
`SETA` is a compact mission-authoring interface to vehicle behavior rather
than merely a boolean AI enable. It does not write the separate eight-byte
weapon-control record at `DAT_0046ed80[obj*8]`.

### Immediate destruction handler family

The adjacent handlers `FUN_00463cd2` and `FUN_00463d29` form the
VAPO/destroy family. They scan by unit code and write zero hitpoints plus
a death timer into `DAT_0049cd80[obj]`. One variant applies the immediate
zero-timer form; the other uses a delayed positive count. The exact verb
name-to-address split remains **[OPEN]**, but the mechanism is direct unit
mass-destruction rather than a weapon effect.

## 4. Ground-vehicle verb composition

### Secondary placement hook - `0045e419` **[BYTES]**

All eight ground-vehicle move verbs use secondary hook `0045e419`:

```text
call 0043711d-ish common object initialization helper
call terrain contact/alignment helper in the 004a82xx body
DAT_00486d80[obj] = 0
DAT_00484d80[obj] = 0
return
```

The exact first call target is the common initialization body adjacent to
`0043711d`; the second call enters the terrain-contact routine in the
`004a82xx` cluster. The hook is a placement/reset hook, not the per-tick
movement body.

### Tick-entry stubs

The tick entries at `0045e434..0045e475` are exact 11-byte composites:

```text
call weapon_or_turret_helper
call movement_body
ret
```

The two movement bodies are:

| Body | Address | Model |
|---|---:|---|
| TRCK | `0045e048` | wheeled/truck model with speed and steering inertia |
| TRAC | `0045e476` | tracked/simple direct-drive model |

TRAC is itself the full body; a composite that needs the tracked model
calls `0045e476` as its second call. TRCK is likewise the full wheeled
body.

The weapon helpers use overlapping entries inside the standalone gun bodies:

| Helper entry | Used by | Interpretation |
|---:|---|---|
| `0045a0fb` | TGUN, WGUN | GUN1+0x17; skips the standalone velocity-clearing prefix but retains the gun death/test and aiming body |
| `0045a859` | WMSL, TNK2 | GUN3+0x17; skips the standalone velocity-clearing prefix and enters the missile/rocket turret/fire body |
| `0045a45a` | WTNK, TANK | GUN2+0x17; skips the standalone velocity-clearing prefix and enters the cannon/turret body |

Decoded combinations **[BYTES]**:

| Verb | Tick entry | First helper | Movement body | Stock use examples |
|---|---:|---:|---|---|
| `TRCK` | `0045e048` | none | own wheeled body | HMMWV, M977 |
| `TRAC` | `0045e476` | none | own tracked body | MLRS |
| `WTNK` | `0045e434` | `0045a45a` | `0045e048` TRCK | not prominent in stock corpus |
| `TGUN` | `0045e43f` | `0045a0fb` | `0045e476` TRAC | ZSU-23 uses `tgun` |
| `WGUN` | `0045e44a` | `0045a0fb` | `0045e048` TRCK | BRDM, WZ551 use `wgun` |
| `WMSL` | `0045e455` | `0045a859` | `0045e048` TRCK | SA-8, SA-9 use `wmsl` |
| `TANK` | `0045e460` | `0045a45a` | `0045e476` TRAC | T80, M1A2 use `tank` |
| `TNK2` | `0045e46b` | `0045a859` | `0045e476` TRAC | BMP, M3, SA-13, WZ504, 2S6M use `tnk2` |
| `NANU` | `0043a4fb` | `00458e00` | `0045e6d0` naval | NANUCHKA, NEUSTRA use `nanu` |
| `SHAL` | `0043ac7a` | `0043ac85` | `0045e6d0` naval | SHALDAG uses `shal` |
| `LCAC` | `0043b087` | inline prefix | own extended body | LCAC, LCAC2 use `lcac` |

This explains the class parameter in `.AI` files: it selects the weapon /
turret helper, while the verb selects both that helper and the chassis.
`TANK` is not merely a synonym for `TRAC`; it is a composite of a cannon
helper and the tracked chassis.

## 5. Shared route-following logic

Both chassis bodies implement the same basic mission route algorithm,
with chassis-specific constants and integration.

### Route update cadence

Waypoint steering is recalculated only when:

```text
(DAT_00449b14 & 0x1f) == 0
```

`DAT_00449b14` is not a plain global tick inside object execution. The
frame prologue stores `mission_tick + 1` there, XORs the object-table index
into the cell before each behavior call, and XORs it back afterward. Every
cadence test inside the ground movement/turret helpers therefore uses:

```text
phase = (mission_tick + 1) xor object_table_index
```

The resulting desired speed and turn controls persist between an object's
own phased 32-tick recalculations **[BYTES]**.

If `DAT_0046bd80[obj] == 0`, the object has no active route. Both desired
speed and desired turn are cleared to zero.

### Desired speed

Wheeled TRCK uses:

```text
desired = 0x4000
if control_byte & 0x80:
    desired *= 2
DAT_0048ed80[obj] = desired
```

Thus the normal wheeled desired forward speed is `0x4000`, doubled to
`0x8000` by control bit `0x80` **[BYTES]**.

Tracked TRAC stores the same logical speed in a 16-bit-shifted rail:

```text
normal   DAT_0048ed80 = 0x40000000
doubled  effective value doubles when control bit 0x80 is set
```

At integration the tracked body uses `speed >> 0x10`, so
`0x40000000 >> 16 == 0x4000`, matching the wheeled speed scale **[BYTES]**.

Obstacle avoidance lowers speed. The wheeled body writes `0x2194` during
an avoidance correction. The tracked body writes `0x20000000`, equivalent
to `0x2000` after its `>>16` scaling.

### Bearing and waypoint capture

For current waypoint index `w = DAT_0046bd80[obj]`:

```text
dx = waypoint_x[w] - object_x        using DAT_0045ffb0/0043f2e0
dz = waypoint_z[w] - object_z        using DAT_00460330/004412e0
bearing, range = fixed_atan2_helper(00453c63 family)
```

The exact operand order is byte-evident but the helper's return registers
are register-convention based; the comparison below is certain:

```text
if range <= 0x00855534:
    capture waypoint
else:
    steer toward bearing
```

`0x00855534` is the same scale family as the trigger distance constant
`0x15555`; it is approximately 100 of those mission-distance units
(about 100 ft under the current empirical interpretation) **[BYTES,
unit calibration OPEN]**.

### Visited-bit write

On capture the vehicle computes:

```text
bit_index = (mission_unit << 8) + waypoint_index
DAT_00462408[bit_index >> 3] |= 1 << (bit_index & 7)
```

This is a persistent per-unit/per-waypoint visited bitmap. The movement
body does not clear bits; mission initialization is responsible for the
initial zero state **[BYTES]**.

### Route-chain advance

The capture path then performs byte-exactly:

```text
chain = DAT_004606b0[current_waypoint]
if chain == 0xff:
    next = current_waypoint + 1
else:
    next = chain
DAT_0046bd80[obj] = next
```

Thus `0xff` in the chain table is the “use the next sequential compiled
waypoint” sentinel. Any other chain byte is an explicit jump/loop target.
Mission compilation initializes the table to `0xff` and links the final
populated waypoint in each ten-point positional group back to that group's
base index. Intermediate entries therefore chain sequentially while the
final populated entry loops the route **[BYTES]**.

### Normal steering

For a non-captured waypoint the bearing error is formed as:

```text
error = desired_bearing - current_yaw
```

The error magnitude uses the oracle sign-xor pseudoabs. When that magnitude
is strictly below `0x038e38e0` (approximately 5°), no large steering
correction is applied. Outside the deadband TRCK bytes `0045e12e..152` and
TRAC bytes `0045e55d..581` first select same-sign ±K, then execute an
unconditional final `neg ebx`. The stored control therefore opposes the
bearing error **[BYTES]**:

```text
error >= +deadband -> -K
error <= -deadband -> +K

TRCK desired steering control magnitude K = 0x15555540   ; DAT_00492d80
TRAC yaw-rate control magnitude       K = 0x002d82d8     ; DAT_00488d80
```

`0x15555540` is a 30° steering-control magnitude in the wheeled model.
`0x002d82d8` is approximately 0.25° per tick as a direct tracked yaw-rate
increment. TRAC subtracts this control from yaw during integration, so the
opposite-sign stored value is the angle-closing direction.

The original sign test uses the oracle's sign/xor idiom rather than a
modern normalized angle helper. A compatible implementation must preserve
dword wraparound and pseudoabs low-bit semantics.

### Obstacle avoidance

After normal steering the bodies call the sorted-neighbour proximity scan
in the `0044ff83/00450054` cluster. If the scan reports a blocking object:

1. the bearing from the vehicle to that object is computed;
2. the bearing error from current yaw is formed;
3. desired steering is forced away from the obstacle;
4. desired speed is reduced.

Wheeled constants:

```text
steering magnitude 0x1fffffe0
speed              0x2194
```

Tracked constants:

```text
steering/control value 0x00444444
speed rail             0x20000000   ; effective 0x2000
```

The output control is byte-exactly `signmask(error) xor K` at
`0045e183..194` (TRCK) and `0045e5b0..5c1` (TRAC):

```text
error positive -> +K
error negative -> bitwise-not-K = -K-1
```

The tracked body uses a different control scale, so the two raw steering
constants are not directly comparable. The exact collision object returned
by the scan is register-convention state and requires further byte-level
modelling **[OPEN]**.

## 6. Terrain contact and slope behavior

Ground vehicles do re-settle continuously. Both movement bodies call the
terrain contact/alignment helper when:

```text
(DAT_00449b14 & 0x0f) == 0
```

so terrain clamping and pitch/roll alignment are refreshed every 16 ticks
while the driving portion of the movement body runs **[BYTES]**. This is in
addition to the initial placement call. The tracked no-route branch zeroes
speed/steering and returns before this alignment block; therefore an
unrouted TRAC object is not continuously re-settled by its tick. Wheeled
objects continue into their damping/integration path even with desired
speed zero.

After alignment the bodies inspect pitch and roll. The thresholds are the
fixed-point angles:

```text
pitch threshold 0x18e38e20   approximately 35°
roll  threshold 0x11c71c60   approximately 25°
```

Steep pitch or roll modifies/injects steering or angular-rate state. The
wheeled correction magnitude is exactly:

```text
0x0fa4fa40    approximately 22.5°
```

Byte-exact wheeled structure:

```text
ebp = 0x11c71c60                    # 25° roll threshold
if abs_fixed(pitch) > 0x18e38e20:   # 35°
    ebp = 0                         # make the following roll test easy
    desired_steering = +0x0fa4fa40
if abs_fixed(roll) > ebp:
    eax = abs_fixed(roll)           # nonnegative in ordinary cases
    eax = signmask(eax) xor 0x0fa4fa40
    desired_steering = eax
```

The roll-sign use is an original-game defect preserved for compatibility:
`0045e1f2..45e20e` takes the sign mask after EAX already holds the
nonnegative roll pseudoabs, so ordinary nonzero roll slopes store positive
`0x0fa4fa40` regardless of the original roll sign. A steep pitch still makes
even a small roll sufficient.

The tracked body shares the SAME threshold-zeroing interaction, byte
sequence `0045e60c..0045e647`:

```text
ebp = 0x11c71c60                    # 25° roll threshold
if abs_fixed(pitch) > 0x18e38e20:   # 35°
    ebp = 0                         # xor ebp,ebp - roll test always fires
    DAT_00488d80[obj] = abs_fixed(pitch) >> 4
if abs_fixed(roll) > ebp:
    DAT_00488d80[obj] = abs_fixed(roll) >> 5
```

Both writes are the nonnegative sign-xor pseudoabs magnitude; the slope
direction sign is not preserved. Because a steep pitch zeroes the roll
threshold, the smaller `roll >> 5` overwrite almost always replaces the
`pitch >> 4` value on severe slopes - as the spinning hull rotates, the
slope redistribution therefore collapses the injected yaw rate toward the
smaller lateral component, and the route steering quantum can win back
the lane. This ordering is what lets tracked convoys escape steep spawn
terrain instead of pirouetting in place; treating the two thresholds as
independent traps vehicles in a permanent fast spin (C8M6 WZ504 oracle
comparison evidence).

## 7. Wheeled TRCK motion model

TRCK at `0045e048` is a full independent movement body, not a stub.

### Death branch

At entry:

```text
if hitpoints <= 0:
    jump to shared ground-vehicle death body 0045a79a
```

This means composite wheeled verbs need not repeat death handling in their
weapon helpers **[BYTES]**.

### Engine sound state

While alive it writes sound/effect bytes derived from actual forward speed
`DAT_00494d80[obj]`:

```text
sound id byte = 0x25
pitch/rate dword DAT_00467580[obj] = (speed + 1) * 2
volume/range byte DAT_00466d80[obj] =
    max(4, 10 - (speed >> 12))
```

The comparison and byte truncation are original integer operations, not
floating point **[BYTES]**.

### Speed and steering inertia

The desired controls are not applied instantaneously. Each tick:

```text
speed_error = actual_speed - desired_speed
actual_speed -= speed_error >> 6

turn_error = actual_turn - desired_turn
actual_turn -= turn_error >> 5
```

Thus forward speed approaches its target with approximately 1/64 error
correction per tick and steering with approximately 1/32 correction per
tick **[BYTES]**.

### Low-speed and straight-line integration

The low-speed and straight-line cases are distinct **[BYTES]**:

```text
if actual_speed <= 0x4cc:
    vx = 0
    vz = 0
    return

if actual_turn == 0:
    ti = yaw >> 0x17
    sx = mul31(actual_speed, SIN[ti])
    cz = mul31(actual_speed, COS[ti])
    vx = -sx
    vz = -cz
    x += vx
    z += vz
```

The original multiplies are signed 32×32→64 operations whose high dword
is doubled (`add edx,edx`) before use. The velocity components are then
negated; this is the oracle physical-forward convention, not an arbitrary
sign choice.

### Turning integration

For speed above `0x4cc` with nonzero turn rate, TRCK uses exact
circular-arc integration **[BYTES]**. Define:

```text
mul31(a,b) = 2 * hi32s((int64)a * (int64)b)
```

The byte-exact sequence is:

```text
old_x = x; old_z = z
r = type+0xa4
h0 = yaw >> 0x17
arc_x = old_x + mul31(r, SIN[h0])
arc_z = old_z + mul31(r, COS[h0])

ti = (actual_turn xor 0x80000000) >> 0x17
cos_speed = mul31(actual_speed, COS[ti])
sin_speed = mul31(actual_speed, SIN[ti])

num64 = (int64)sin_speed * 0x20000000
delta_yaw = num64 / (2*r)         # signed x86 IMUL/IDIV, quotient truncates toward zero
yaw += delta_yaw
DAT_00488d80[obj] = delta_yaw

h1 = yaw >> 0x17                  # after the yaw update
arc_x += mul31(cos_speed, SIN[h1])
arc_z += mul31(cos_speed, COS[h1])
arc_x -= mul31(r, SIN[h1])
arc_z -= mul31(r, COS[h1])

vx = arc_x - old_x
vz = arc_z - old_z
x = arc_x
z = arc_z
```

The first and last radius terms are both positive-table products in the
machine instruction order; the signs are part of the arc geometry and
must not be “corrected” to the forward-vector negation used by the
straight-line path. Division by a zero or tiny `type+0xa4` has the x86
`idiv` fault/quotient behavior of the original; stock wheeled types have
nonzero geometry-derived radii.

Before this branch the body also zeroes `DAT_0049ad80[obj]` every tick
and accumulates the sum of the previous horizontal velocity components
into `DAT_00490d80[obj]` **[BYTES]**.

## 8. Tracked TRAC motion model

TRAC at `0045e476` shares the route, capture, obstacle, terrain-contact,
and slope structure but has a simpler final drive model.

After terrain/slope processing the exact per-tick integration is **[BYTES]**:

```text
DAT_0049ad80[obj] = 0
DAT_00490d80[obj] += vx + vz          # previous velocity arrays
yaw -= DAT_00488d80[obj]              # yaw control is subtracted

speed = DAT_0048ed80[obj]
if control_byte & 0x80:
    speed += speed
speed = speed >>> 0x10                # logical SHR in the oracle bytes
ti = yaw >> 0x17

sx = hi32s(speed * SIN[ti])           # high dword only; no doubling
cz = hi32s(speed * COS[ti])
vx = -sx
vz = -cz
x += vx
z += vz
```

Because of the `>>16`, tracked normal cruise `0x40000000` corresponds to
wheeled speed `0x4000` before the multiply-high scaling; obstacle speed
`0x20000000` corresponds to `0x2000` **[BYTES]**. The normal desired rail
is written as `0x40000000` on the route-update quantum regardless of bit
`0x80`; doubling happens only in this integration sequence.

The tracked model has no separate `DAT_00494d80` exponential speed filter
in its final integration. It is closer to direct pivot/tracked movement,
with the route controller and slope injection providing most of the
smoothing. The no-route branch clears the speed/yaw controls and all
three velocity arrays and returns before the terrain-alignment block, so
unrouted tracked objects are not continuously re-settled.

## 9. Naval unit chassis (NANU/SHAL) - `0045e6d0`

`NANU` (tick `0043a4fb`) and `SHAL` (tick `0043ac7a`) are composite verbs:
each calls a weapon/threat prefix (`00458e00` for NANU, `0043ac85` for
SHAL) and then the shared naval chassis `0045e6d0`. The chassis shares the
TRAC lane layout and integration tail but has its own route, slope, and
speed-ramp rules **[BYTES]**.

### Route quantum

Every 32 ticks (`phase & 0x1f == 0`) with a nonzero route byte
`DAT_0046bd80[obj]`:

```text
if DAT_0048ed80[obj] != 0x40000000:
    DAT_0046ed86[obj*8 + 6] |= 0x02    # arm the speed ramp
```

The quantum never writes the speed rail directly; the per-tick ramp below
owns `DAT_0048ed80`. Waypoint fetch uses the same
`DAT_00460330`/`DAT_0045ffb0` coordinate arrays and `DAT_004606b0` link
table as TRAC, but the capture window is `0x010aaa68` (~33 cells), much
wider than the land `0x00855534`. Capture writes the same
`DAT_00462408` visited bitmap (bit index `unit_group*256 + route`) and
advances the route byte through the link table.

Steering uses deadband `0x016c16c0` and magnitude `0x000b60b6` with the
same select-±K-then-unconditional-NEG sequence as TRAC, stored directly
into `DAT_00488d80[obj]`. There is no `0044ff83` obstacle scan in this
body.

### Slope block

Every 16 ticks (`phase & 0x0f == 0`) after `0044a82f1` contact alignment:

```text
if abs_fixed(pitch) > 0x18e38e20:     # 35°
    DAT_00488d80[obj] = abs_fixed(pitch) >> 5
    DAT_0048ed80[obj] = 0x20000000
if abs_fixed(roll)  > 0x15555540:     # ~28.6°
    DAT_00488d80[obj] = abs_fixed(roll) >> 5
    DAT_0048ed80[obj] = 0x20000000
```

Both branches shift `>>5` and both halve the speed rail; the roll
threshold differs from the land chassis.

### Per-tick speed ramp

Unconditional each tick (still inside the routed path):

```text
if DAT_0046ed86[obj*8 + 6] & 0x02:
    step = DAT_004a3580[obj] & 0x08 ? -0x00400000 : +0x00400000
    next = DAT_0048ed80[obj] + step            # dword arithmetic
    if next <= 0x40000000 (unsigned):
        DAT_0048ed80[obj] = next
    else:
        DAT_0046ed86[obj*8 + 6] &= ~0x02
        DAT_004a3580[obj] ^= 0x08
```

From a zero rail the ramp slews up at `0x400000` per tick (~256 ticks to
cruise); overshooting the rail disarms it and flips the direction bit, so
the lane oscillates around `0x40000000` after slope events.

### Integration tail

Identical to TRAC: `vy` lane zeroed, `DAT_00490d80 += vx + vz`,
`yaw -= DAT_00488d80`, control bit `0x80` doubles the rail, `>>16`
logical shift, raw high-dword sine/cosine products negated into the
velocity lanes, positions advanced by the velocities. The route==0 branch
clears `DAT_00488d80`, `DAT_0048ed80`, and all three velocity lanes and
returns before alignment, exactly like TRAC.

### LCAC variant - `0043b087` **[BYTES]**

`LCAC` tick `0043b087` does not call `0045e6d0` - but its inlined body
`0043b0a6..0043b2dd` is instruction-identical to the naval chassis in
every route, capture, steering, slope, and speed-ramp detail (same
`0x10aaa68` capture range, `0x16c16c0`/`0xb60b6` steering, independent
`0x18e38e20`/`0x15555540` slope thresholds both `>>5`, half-rail
`0x20000000`, ±`0x400000` ramp). The ONLY chassis difference is the
integration shift **[BYTES]**:

```text
naval  0045e8cb:  shr ebp, 0x10     # rail >> 16
lcac   0043b2a1:  shr ebp, 0x0f     # rail >> 15 - twice the speed
```

A cruising landing craft covers exactly twice the ground per tick of a
NANU/SHAL at the same `0x40000000` rail. There is no weapon prefix -
landing craft never fire.

The tick wrapper additionally accumulates `(type+0xb0) << 0x13` into the
per-slot lane `DAT_00484d80` each tick before the body. On turreted
units that lane is the actual-turret-yaw servo state; turretless LCACs
reuse it as a free-running cosmetic phase. It is never read by the
movement body and is not ported. LCAC/LCAC2 `.AI` files share the `lcac`
verb.

### NANU weapon prefix - `00458e00` **[BYTES]**

The prefix opens with the type+0xb0 radar-spin/frame advance into
`DAT_00474d80` and the `0045a79a` death branch on non-positive hitpoints.
Targeting then shares the GUN-family shape: the aim quantum is every 16
ticks, a missing/invalid/LOS-blocked target or the 512-tick-aligned
quantum invokes scanner `00450302`, and scan quanta jump straight to the
servo tail.

Fire-mode selection runs BEFORE the aim solution is replaced, keyed on
the stale desired-yaw lane `DAT_0047ad80`:

```text
if pseudoabs(DAT_0047ad80) <= 0x1c71c700:        # ±40° bow arc
    if phase & 0x1f == 0 and (control & 0x10 == 0 or phase & 0x40 == 0):
        DAT_0046ed87[obj*8] = 1                  # mode 1: missiles
        DAT_0046ed84[obj*8] = 1                  # fire request
else:
    diff = DAT_0047ad80 - DAT_00484d80           # desired - actual turret yaw
    if pseudoabs(diff) <= 0x2d82d80 and (control & 0x10 == 0 or phase & 0x20 == 0):
        DAT_0046ed87[obj*8] = 0                  # mode 0: guns
        DAT_0046ed84[obj*8] = 1
```

The aim solution is the GUN1-family form including ballistic drop lead
(`(t²+t)/2 · gravity · -3 >> 3` for `t = range / 0xd5552`), clamped to
`[0x0b60b60, 0x2aaaaa80]` elevation. Turret servos chase at the standard
rates (`0x641fdb` slow / `0xfedcb9` fast by control bit 0x02) with the
`0x2222220` deadband; recoil bytes decrement on odd phases exactly like
the land family.

The discharge consumer runs every 8 ticks. Mode 1 (missiles,
`0045908f..0045914c`):

1. toggles the barrel byte bit 0 BEFORE the mount lookup and evaluates
   body-mount attachment `(parity & 1) + 1` at depth 1 through
   interpolated `00425744`;
2. temporarily adds `0x0b60b600` (16°) to the hull pitch lane
   `DAT_00480d80`, invokes guided-missile constructor `004a846d` with
   `ebx=1`, then restores the lane - the pop-up launch profile;
3. calls threat scanner `00450302` immediately after the launch.

Mode 0 (guns, `00459151..0045925f`): copies the actual turret lanes into
the fire lanes (`DAT_00484d80 → DAT_00472d80`, `DAT_00486d80 →
DAT_00478d80`/`DAT_00476d80`), toggles the barrel byte, evaluates
body-mount attachment 0 through non-interpolated `00428b71`, then the
turret-mount attachment 0 at depth 2 through `00425744` with stack
`[hull, {0,0,actual turret yaw}]`, and discharges the tracer constructor
`004a8ac5`. Recoil charges by post-toggle parity exactly like the land
GUN1 family.

### SHAL weapon prefix - `0043ac85` **[BYTES]**

Same scan/aim-solution shape as NANU (including the ballistic lead and
the `[0x0b60b60, 0x2aaaaa80]` clamp), but the mode select inverts the
arc geometry and the launcher gets its own slew lane:

```text
if pseudoabs(DAT_0047ad80) < 0x71c71c00 (unsigned):   # inside ±160° bow arc
    compare DAT_0047ad80 - DAT_00484d80               # gun turret error
    mode = 0 when aimed
else:                                                  # rear ±20° wedge
    compare DAT_0047ad80 - DAT_00472d80               # launcher slew error
    mode = 1 when aimed
```

Both branches use tolerance `0x2d82d80` and the control bit 0x10 /
`phase & 0x20` gate. The SHAL turret servos run at half the standard
rate (`0x48d159` slow / `0x91a2b3` fast), and the launcher lane
`DAT_00472d80` chases the same desired yaw at TWICE that rate
(`add ecx,ecx` at `0043aec7`) - the rear launcher physically slews
toward astern targets. The SHAL recoil lanes differ too: byte
`DAT_004a7580` is not a countdown but a barrel-cycle lane incrementing
every four ticks modulo 5 (values 0..4), while only `DAT_004a6d80`
decrements.

The SHAL discharge (every 8 ticks) is byte-distinct from NANU: BOTH
modes fire through tracer constructor `004a8ac5` - there is no guided
missile spawn. The body-mount attachment index is the fire-mode byte
itself (0 gun / 1 launcher), evaluated through `00428b71`. Gun mode adds
the depth-2 turret-mount stage and copies the actual turret yaw into the
`DAT_00472d80` fire lane first (the lane is pushed/popped around the
whole discharge); launcher mode uses the slew residue as-is. Recoil
`DAT_004a6d80 = 4` is written in gun mode only.

## 10. Ground-vehicle death and dead-type transition

The shared death body at `0045a79a` is reached by TRCK/TRAC and the
standalone gun prologues when hitpoints are non-positive. Its byte-decoded
structure is more specific than the generic aircraft death path **[BYTES]**.

### First death tick - immediate re-template and burst

On entry the body clears the animation/sound byte
`DAT_00466d80[obj]`. It then uses `DAT_00464580[obj]` as a death-stage
marker. If that dword is not `0x7c`, the first-death path runs:

1. writes `DAT_00464580[obj] = 0x7c`;
2. calls the kill-bookkeeping body in the `0043a7c8` cluster;
3. advances the object type pointer by exactly `0x100` bytes:
   `DAT_0043d2e0[obj] += 0x100`;
4. copies the new type template flag byte `type+0xad` into
   `DAT_004452e0[obj]`;
5. sets the debris loop count to 10;
6. calls debris-spawn body `004386d1` ten times;
7. tail-calls explosion/effect spawner `004a86dc`.

The `+0x100` step is the size of one runtime type record. Stock mission
type ordering places live/dead pairs adjacently (`T80`/`DEADT80` and
similar), so this is the direct in-place live-to-dead re-template. It is
not a mission trigger effect and does not allocate a fresh replacement
object for the vehicle hulk **[BYTES, DATA]**.

### Thirty-tick dead-type activation

When the death-stage marker already equals `0x7c`, the body instead
increments `DAT_0049cd80[obj]`. At count `0x1e` (30) it performs a second
activation step:

1. calls the simple spawn/effect constructor in the `004a88d2` cluster;
2. reads the now-current dead type template;
3. copies `type+0xad` into object flags;
4. copies `type+0xa0` into hitpoints `DAT_0046cd80[obj]`;
5. clears `DAT_00466d80[obj]`;
6. copies `type+0x28` into the object behavior vector
   `DAT_0043b2e0[obj]`.

Thus the visual/type pointer changes immediately on the first death tick,
but the dead template's own hitpoints and movement/destruction behavior are
activated after the 30-tick transition. Dead variants can therefore have
their own later COLL/BUST/FALL-style behavior rather than being inert
prefab wrecks **[BYTES]**.

The exact semantic identity of the `004a88d2` simple object spawned at the
activation quantum remains **[OPEN]**.

## 11. GUN1–GUN4 standalone verbs and helper entries

The move table binds four standalone gun emplacements:

| Verb | Tick entry | Body span |
|---|---:|---|
| GUN1 | `0045a0e4` | `0045a0e4..0045a442` region |
| GUN2 | `0045a443` | `0045a443..0045a841` region |
| GUN3 | `0045a842` | `0045a842..0045abe1` region |
| GUN4 | `0045abe2` | `0045abe2..0045af2e` region |

Composite ground vehicles do not call the standalone entries. The `+0x17`
entries skip only the standalone velocity-clearing prefix; the GUN1/GUN2
death test remains inside those composite paths. WMSL/TNK2 call GUN3+0x17
at `0045a859`, not the GUN1 overlap at `0045a259` **[BYTES]**.

### Target validation and scan cadence

The clearest byte-complete cadence is GUN1. After the death prologue it
tests the object-phased behavior cell `DAT_00449b14 & 0x0f`; nonzero phases
jump directly to the servo/fire tail. The target geometry below therefore
runs at most once every 16 ticks for each object index, while servoing and
recoil countdowns continue on the other ticks **[BYTES]**.

On a 16-tick aiming quantum the current target must satisfy:

```text
target index >= 0
(target object flags & 0xe0) != 0
line_of_sight_check(004506e7 family) reports visible
```

If any of those tests fails, or if `(phase & 0x1ff) == 0`, the body jumps to
the overlapping entry at `0045a259`. That entry calls the alternate
target-scan entry point `00450302`, which initializes scan state and enters
the threat-weighted target scanner. Thus a targetless or invalidated gun
rescans on its next object-phased 16-tick aiming quantum, while a healthy
current target is periodically reconsidered on the object-phased
512-tick-aligned quantum. A scan quantum proceeds directly to the servo/fire
tail; it does not also perform the normal aim/fire-request block in the same
tick **[BYTES]**.

The scanner still writes the unit awareness/relational bits when it finds a
target. If control bit `0x08` is set, the entry then exits through the
clear-current/previous-target branch, so the vehicle can see and trigger
`SEES`/`ENCO` without retaining a fire-control target. Clearing bit `0x08`
with SETA therefore changes passive placements into firing vehicles without
changing the scan geometry **[BYTES for the branch structure; INFER for the
hold-fire label]**.

GUN2/3/4 copy the same broad structure with variant-specific masks and
weapon construction. GUN1/GUN4 use the direct tracer tail described below;
GUN2 uses the heavier direct-fire constructor; GUN3 has the missile/rocket
branch and the distinct request/discharge cadence documented below.

### Aim-state arrays

Byte decoding of GUN1 establishes four distinct turret angle channels:

| Address | Meaning |
|---|---|
| `DAT_0047ad80[obj]` | desired turret yaw relative to the hull |
| `DAT_00484d80[obj]` | actual/servoed turret yaw |
| `DAT_0047cd80[obj]` | desired turret pitch/elevation |
| `DAT_00486d80[obj]` | actual/servoed turret pitch |

The shared ground secondary hook zeroes the two actual/servoed channels at
placement. The desired channels are recomputed from the target **[BYTES]**.

### Target geometry and fire-request write

On an aiming quantum the body first tests the previous desired yaw already
stored in `DAT_0047ad80[obj]` against the actual servo yaw:

```text
yaw_error = DAT_0047ad80[obj] - DAT_00484d80[obj]
signxor_abs(yaw_error) <= 0x02d82d80      ; approximately 4°
```

Only inside this roughly ±4° laying tolerance does it write:

```text
byte[DAT_0046ed84 + obj*4] = 1
byte[DAT_0046ed87 + obj*4] = 0
```

After that fire-request test it recomputes the target bearing with the
fixed-point atan2 helper, subtracts hull yaw `DAT_0047ed80[obj]`, and stores
the result in desired yaw `DAT_0047ad80[obj]`. It then derives a vertical
angle from horizontal range, target/object height difference, and
type-record vertical extent fields, subtracts hull pitch, clamps the signed
result, and stores it in desired pitch `DAT_0047cd80[obj]`. Thus the fire
cone belongs to the previous aiming quantum, not same-tick fresh geometry
**[BYTES]**.

The first byte is the gun-tail one-shot fire request. In the GUN1-family
logic control bit `0x10` changes the cadence: when the bit is clear the
request can be written on the normal aiming quantum; when set, the
object-phased `(phase & 0x20)` must also be zero. Thus bit `0x10` is a
slower fire/control cadence modifier **[BYTES]**.

The horizontal lay test is therefore independent of the `0x00b60b60`
constant; that constant belongs to the vertical clamp and to tower tilt.

### Servoed horizontal and vertical movement

The shared tail beginning after the overlapping `0045a259` entry servo-
drives both actual angle channels toward the desired channels. The rate
selector is control bit `0x02`:

```text
if control & 0x02 clear: rate = 0x00641fdb   ; about 0.55 deg/tick
if control & 0x02 set:   rate = 0x00fedcb9   ; about 1.40 deg/tick
```

The error dead-zone is approximately ±`0x02222220` (about 3.125°).
Outside the dead-zone the actual channel is corrected by the selected rate;
inside it the residual error is halved before being applied. Both axes use
the same structure:

```text
pitch: DAT_00486d80 tracking DAT_0047cd80
yaw:   DAT_00484d80 tracking DAT_0047ad80
```

Turret motion is therefore rate-limited and lags fast target motion. The
exact sign application is byte-preserved but should be implemented by
following the original branch layout rather than replacing it with a
floating-point shortest-angle helper **[BYTES]**.

### Vertical clamps

The vertical angle is clamped into a signed fixed-point interval whose
lower endpoint is approximately 1° and whose upper endpoint depends on
variant:

| Variant | Upper clamp | Lower clamp |
|---|---:|---:|
| GUN1 | `0x2aaaaa80` ≈ 60° | `0x00b60b60` ≈ 1° |
| GUN2 | `0x238e38c0` ≈ 40° | `0x00b60b60` ≈ 1° |
| GUN3 | `0x238e3800` ≈ 40° | `0x00b60b60` ≈ 1° |
| GUN4 | `0x238e3800` ≈ 40° | `0x00b60b60` ≈ 1° |

The comparisons are signed dword comparisons. Because the height/bearing
atan2 orientation is inverted in places, these endpoints should be treated
as byte-exact clamp endpoints rather than named “up” and “down” until the
plot-part sign is confirmed **[BYTES, OPEN]**.

## 12. Gun firing and projectile selection

### Fire-request consumption in the GUN1-family tail

The GUN1-family tail does not use `DAT_00492d80` for fire control; that
array belongs to the chassis/animation users. The actual one-shot request
is the stride-4 byte written by the aiming block:

```text
fire_request = byte[DAT_0046ed84 + obj*4]
```

The shared tail then performs the following cadence **[BYTES]**:

1. When `(tick & 1) == 0`, nonzero recoil/flash bytes
   `DAT_004a6d80[obj]` and `DAT_004a7580[obj]` are decremented. These are
   two barrel/part animation countdowns.
2. When `(tick & 7) != 0`, no shot is emitted.
3. On the every-8-tick quantum, a zero fire request suppresses the shot.
4. A nonzero fire request is decremented and exactly one discharge path is
   taken. Since the aiming block writes 1, the normal case is one shot per
   accepted aim quantum rather than continuous automatic fire.

GUN3/WMSL/TNK2 uses a distinct cadence rather than this every-8 tail. Its
fire-request write requires all of:

```text
yaw lay within tolerance
(phase & 0x30) == 0
if control bit 0x10 set: (phase & 0xe0) == 0
```

Its discharge tail consumes a nonzero request only when `(phase & 0x1f)
== 0`, decrementing the request byte once before projectile construction
**[BYTES]**.

Before projectile construction the tail copies object x/z/y into spawn
globals `DAT_004242b4/b8/bc`, copies a radius/height value into
`DAT_00424464`, and transforms hardpoint offsets from type-record fields
`type+0x30` and `type+0x34` through the object attitude. The two offset
operations are sequential hardpoint/articulation stages contributing to the
single discharge position. It toggles `DAT_004a3580[obj] & 1` as the barrel
selector and sets either
`DAT_004a6d80[obj]` or `DAT_004a7580[obj]` to 4 as the recoil/flash
countdown. Finally it calls the tracer constructor `004a8ac5`.

The exact purpose of the stride-4 control bytes adjacent to
`DAT_0046ed84` is still **[OPEN]**. They are not the same addressing form
as the eight-byte player/AI input control record at `DAT_0046ed80[obj*8]`.

### Projectile constructors

Relevant spawn/effect entries:

| Address | Role |
|---:|---|
| `004a8ac5` | tracer/bullet constructor using the fixed projectile type; sound parameter bytes encode `0x702` |
| `004a9e65` | heavier direct-fire projectile constructor in the same type family; sound parameter bytes encode `0xa01` |
| `004a846d` | generic dynamic spawn; with `ebx=1` in GUN3 launches the fixed missile/Stinger-family type |
| `004a8df9` | fixed type-5 rocket/projectile constructor |
| `004a8bee` | simple fixed type-7 spawn used by the central cannon/tracer path |

GUN1/GUN4 are direct tracer/bullet gun variants. GUN2 is the heavier
cannon/direct-fire variant. GUN3 contains the missile/rocket branch:

```text
if control byte bit 0x40 clear:
    ebx = 1
    call 004a846d          ; dynamic type-1 missile-family spawn
else:
    DAT_00476d80[obj] = 0
    call 004a8df9          ; fixed projectile/rocket spawn
```

The jump skips exactly the twelve-byte dynamic-spawn sequence when bit
`0x40` is set, so this polarity is byte-certain. High-level display names
still depend on runtime type-table population **[BYTES, INFER]**. In
practice `.AI` data uses the TNK2/WMSL family for missile carriers.

### GUN4 two-part gun

GUN4 at `0045abe2` contains additional barrel/part offset arithmetic for a
two-part gun. It copies muzzle positions through the same spawn globals,
uses barrel offsets, and alternates/recoils part state. Its class-4 use in
stock data is the Vulcan emplacement (`gun4`, hit points 10) **[DATA,
BYTES]**.

## 13. Central aircraft weapon-use boundary

The caseD weapon machinery belongs primarily to the player aircraft and
other objects using the packed eight-byte control record. It is separate
from the ground-turret one-shot byte described above. `weapon-fire-spec.md`
is the authoritative detailed specification; the facts needed to interpret
AI vehicle fire are summarized here.

### Packed control record

`DAT_0046ed80[obj*8..7]` is an eight-byte packed input/control record.
Important fields are **[BYTES]**:

- `+4` / `DAT_0046ed84`: low nibble = queued fire events, high nibble =
  queued target-scan events;
- `+6` / `DAT_0046ed86`: trigger-held and mechanism state bits;
- `+7` / `DAT_0046ed87`: low three bits select weapon class; upper bits
  select target-memory/priority behavior.

This record is not written by `SETA`; `SETA` writes only
`DAT_0046c580[obj]`.

### Weapon classes

The canonical seven-class ordering is **[BYTES]**:

| Class | Weapon | Runtime count cell | Launch behavior |
|---:|---|---|---|
| 0 | cannon | dword `DAT_004a0d80[obj*4]` | decrements by 2 and spawns the type-7 tracer through `004a8bee` |
| 1 | rockets | byte `DAT_004a3d80[obj]` | decrements by 1, calls `004a8df9` |
| 2 | Stinger | byte `DAT_004a4d80[obj]` | decrements by 1, calls `004a846d` with type parameter 1 |
| 3 | Hellfire | byte `DAT_004a4580[obj]` | decrements by 1, calls `004a846d` with type parameter 6 |
| 4 | artillery | byte `DAT_004a5580[obj]` | spawns the fire-support controller through the class-4 path |
| 5 | wingman handoff | no ammunition cell | target handoff rather than a projectile |
| 6 | Sidewinder | byte `DAT_004a5d80[obj]` | Hellfire-model dynamic spawn, then tick vector patched to homing tick `004a96f5` |

The fire dispatch for classes 1, 2, 3, and 6 does not itself require a
valid target lock. Guidance may consume the current target inside the
spawned projectile, but launch is not lock-gated at the dispatch level
**[BYTES]**.

### Cannon fire gate

The direct cannon path requires the every-8-tick fire quantum, a queued or
held fire input, positive engagement timing state, and nonzero cannon
ammunition. It subtracts two rounds per tracer, copies the precomputed gun
mount positions from `DAT_004aa190/1b8/1e0` into the spawn globals, applies
recoil/angular impulses, sets muzzle state, and spawns the tracer. The
odd-count cannon defect and exact cadence are specified in
`weapon-fire-spec.md` **[BYTES]**.

### Target position feed

When a target is acquired, its live position triple is copied into:

```text
DAT_004aa6e0[obj]
DAT_004aa708[obj]
DAT_004aa730[obj]
DAT_004aa7bc[obj] = 1
```

This launcher-side aim cache is separate from the stale target-memory
positions used by memory targeting and the HUD **[DECOMP]**.

## 14. TOWR live tower verb - `00438b07`

TOWR is a small animated-structure tick. It is not a route-following
vehicle body.

### Living animation

At entry:

```text
edx = zeroextended type+0xb0
edx <<= 0x13
DAT_00484d80[obj] += edx
```

Then, when `(tick & 3) == 0`, the frame index in `DAT_00492d80[obj]` is
incremented modulo the frame count byte at `type+0xaf`. This is the same
rate/frame convention used by other animated structures: the low-rate byte
is scaled by `0x80000` per tick **[BYTES]**.

The radar descriptor line “speed of spin” consumed by `tips`/tower-like
movers is therefore a real runtime rate parameter, not comments-only data.
For rotating radar objects the `.AI` numeric move parameter reaches
`type+0xb0` and controls this animation rate **[BYTES, DATA]**.

### Living part byte

While hitpoints are positive the body examines `DAT_00466580[obj]` and
control bit `0x08`:

```text
if DAT_00466580[obj] == 0 or (control & 0x08) != 0:
    DAT_00466d80[obj] = 0
else:
    DAT_00466d80[obj] = type+0xb2
```

`DAT_00466d80` is the same small byte used elsewhere as an animation /
sound / part-state selector. Its exact renderer meaning is **[OPEN]**.

### Death countdown and initial burst

When hitpoints fall to zero or below, TOWR decrements
`DAT_0049cd80[obj]` each tick.

- Positive result: return immediately.
- Exactly zero: set loop count 4, call debris-spawn body `004386d1` four
  times, then tail-call the explosion/effect spawner in the `004a86xx`
  cluster with `ebx=0xb`.
- Negative result: enter the physical toppling phase.

Thus the first zero crossing is a four-debris burst plus an explosion, not
immediate removal **[BYTES]**.

### Toppling phase

While the countdown is negative the tower pitch is increased by:

```text
DAT_00480d80[obj] += 0x00b60b60     ; approximately 1° per tick
```

until pitch reaches at least:

```text
0x3c71c6e0                         ; approximately 85°
```

Before the cap the function returns after each increment. At the cap it:

1. sets loop count 10;
2. calls debris-spawn body `004386d1` ten times;
3. calls `004a863a` (`spawn_structure`);
4. calls kill bookkeeping `0043a7c8`;
5. clears object flags `DAT_004452e0[obj]` to zero;
6. returns.

`004a863a` chooses between runtime-populated type records at
`DAT_0042e404` and `DAT_0042e504` based on the terrain attribute byte at
the object position, then spawns a static terrain-aligned structure /
effect. Because runtime type records are `0x100` bytes and the table base
is `DAT_0042e204`, these are fixed type-record slots 2 and 3. Their exact
display names depend on the loaded `.AI` type ordering **[DECOMP, BYTES]**.

### TOWR→BUST conclusion

The TOWR bytes contain **no direct write** of the live object's type
pointer or behavior vector to BUST. The exact replacement mechanism is:

```text
live TOWR object topples by pitch
at pitch cap it spawns a terrain-dependent replacement through 004a863a
the old object is cleared by zeroing DAT_004452e0[obj]
```

Therefore “TOWR re-templates into BUST in-place” is not correct. If the
replacement object's populated template uses BUST, the transition is
indirect through `spawn_structure`; otherwise TOWR's visible collapse is
completed by its own pitch animation plus debris/explosion replacement.
This resolves the missing-link question at byte level while leaving the
runtime identity of templates `DAT_0042e404/e504` data-dependent **[BYTES,
OPEN]**.

## 15. `.AI` class evidence

Representative stock `.AI` move lines establish the intended combinations
**[DATA]**:

| Unit/type family | Move verb | Notes |
|---|---|---|
| T80, M1A2 | `tank` | tracked cannon tank |
| BMP, M3, SA-13, WZ504 | `tnk2` | tracked second weapon family |
| 2S6M | `tnk2` with rate param 32 | rate documented in data as radar spin speed |
| SA-8, SA-9 | `wmsl` | wheeled/mobile missile family |
| BRDM, WZ551 | `wgun` | wheeled gun family |
| ZSU-23 | `tgun` | tracked/towed gun family |
| M109 | `tank` class 4 | artillery uses tank chassis with class parameter |
| MLRS | `trac` | unarmed tracked mover |
| HMMWV, M977 | `trck` | unarmed wheeled mover |
| Vulcan | `gun4` class 4 | standalone two-part gun |

The extra numeric move parameters are written into the type record at
least through `type+0xb0` and are consumed as animation rates by TOWR and
as scan/spin rates by radar-like units. The exact per-verb meaning of all
three optional parameters remains **[OPEN]**.

## 16. Implementation shape

A clean-room implementation should separate these services:

```text
RouteService
    alphanumeric waypoint compile/indexing
    ROUT/SETA trigger operations
    route-chain table semantics
    waypoint-visited bitmap

GroundMovementService
    TRCK wheeled integrator
    TRAC tracked integrator
    32-tick route control updates
    16-tick terrain contact refresh
    obstacle proximity correction
    exact fixed-point trig/multiply-high arithmetic

TurretService
    target validity/LOS refresh cadence
    target-bearing desired angles
    horizontal and vertical servo tracking
    vertical clamp endpoints
    one-shot fire-request handoff

WeaponControlService
    control nibble countdowns
    ammo byte decrement rules
    muzzle/hardpoint spawn globals
    projectile constructor dispatch

TowerCollapseService
    animated spin/frame accumulation
    zero/positive/negative death-count phases
    4-debris burst, pitch integration, 10-debris final burst
    indirect replacement spawn and old-object clearing
```

Bit-exact requirements include:

- byte writes to `DAT_0046bd80` and `DAT_0046c580` without type filtering;
- `(tick & 0x1f)` route cadence and `(tick & 0xf)` terrain cadence;
- route-chain explicit-link versus `0xff` sequential-next rule;
- `(unit << 8) + waypoint` visited-bit indexing;
- dword angle wraparound and sign/xor idioms;
- signed multiply-high use of the 512-entry trig tables;
- exact turret clamps and fire-cone comparison;
- TOWR pitch increment/cap and replacement ordering.

## 17. Open items

1. Exact constructor and branch-level pseudocode for hidden helper
   `0045a259`, including how it differs from the GUN1/GUN2-derived helper
   entries.
2. Exact runtime meaning of `DAT_00466d80` as sound/part/animation state.
3. Data-dependent identities of replacement templates `DAT_0042e404` and
   `DAT_0042e504` used by `spawn_structure` after tower collapse.
4. Exact nested scan-mask polarity in GUN2 and GUN4.
5. Empirical calibration of mission-distance unit `0x15555` and hence the
   real-world size of waypoint capture radius `0x00855534`.
6. Whether any stock replacement type spawned by TOWR uses BUST; the
   in-place TOWR→BUST transition is disproven, but the indirect template
   identity remains data-dependent.
