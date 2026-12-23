# Weapon fire mechanics oracle decode

Confidence tags: **[BYTES]** byte-verified, **[DECOMP]** visible in the
Ghidra decompile, **[INFER]** semantic inference, **[MANUAL]** external
period-documentation input, **[OPEN]** unresolved.
Addresses are image-base absolute. `obj` is the firing object slot unless
noted. The nominal simulation rate is 60 Hz **[INFER]**.

This document covers selection, ammunition accounting, trigger cadence,
hardpoint/bay presentation, and the class-4/5 artillery and team-handoff
paths in the player aircraft tick `004a7ec0` (`caseD`). Projectile flight,
impact damage, and visual effects are covered by `ordnance-effects-spec.md`;
target scanning and the wingman AI consumer are covered by
`visibility-targeting-spec.md` and `targeting-spec.md`.

## 1. Weapon classes and state

The weapon namespace is the same seven-entry ordering used by the mission
header, the selection table, and the low three bits of the packed control
byte **[BYTES + DECOMP]**:

| class | weapon | mission count dword | per-aircraft count cell |
|---:|---|---|---|
| 0 | cannon | `DAT_0042e1d0` | dword `DAT_004a0d80[obj*4]` |
| 1 | rockets | `DAT_0042e1d4` | byte `DAT_004a3d80[obj]` |
| 2 | Stinger | `DAT_0042e1d8` | byte `DAT_004a4d80[obj]` |
| 3 | Hellfire | `DAT_0042e1dc` | byte `DAT_004a4580[obj]` |
| 4 | artillery | `DAT_0042e1e0` | byte `DAT_004a5580[obj]` |
| 5 | wingman / team handoff | `DAT_0042e1e4` | none |
| 6 | Sidewinder | `DAT_0042e1e8` | byte `DAT_004a5d80[obj]` |

Important state distinctions **[BYTES]**:

- `DAT_004acd22` is the input mapper's selected class index.
- `DAT_0046ed87[obj*8] & 7` is the class latched into the object's packed
  control record and is the selection normally tested by the fire logic.
- `DAT_0042e1f0` is **not** a persistent selected-weapon variable. It is a
  shared dword scratch global. In the ordnance dispatch its low byte is
  temporarily written with the class being launched, but unrelated explosion
  and debris routines reuse the same dword as a loop counter. Cannon,
  artillery, and wingman branches do not update it as a selection state.
  Only its low byte is meaningful in the weapon dispatch comparisons.

## 2. Weapon selection

### Direct keys and cyclic order

The input mapper `004acde8` implements direct selection through count bytes
`DAT_004c244c` through `DAT_004c2451` **[DECOMP]**:

| input count byte | class selected if available | manual key |
|---|---:|---|
| `DAT_004c244c` | 0 cannon | `Z` [MANUAL] |
| `DAT_004c244d` | 1 rockets | `X` [MANUAL] |
| `DAT_004c244e` | 2 Stinger | `C` [MANUAL] |
| `DAT_004c244f` | 3 Hellfire | `V` [MANUAL] |
| `DAT_004c2450` | 4 artillery | `B` [MANUAL] |
| `DAT_004c2451` | 5 wingman handoff | `N` [MANUAL] |

There is no direct-scan byte for class 6. Sidewinder is reached through the
cyclic weapon ordering.

Cyclic backward/forward inputs `DAT_004c243a/b` scan the seven dword mission
availability entries `DAT_0042e1d0..e8`, wrapping at 0 and 6 and skipping
entries whose dword is zero **[DECOMP]**. Therefore Sidewinder is included in
the cyclic order. These entries are loadout maxima, not live per-aircraft
ammunition; the global table is not decremented when a shot is fired, so a
depleted weapon remains selectable if its mission maximum was nonzero
**[BYTES]**.

Initialization `004acd60` chooses the first nonzero entry in the order
cannon → rockets → Stinger → Hellfire, falling back to class 4 if all four
are zero **[DECOMP]**. It never initializes to class 5 or 6, even when those
are the only nonzero availability entries.

## 3. Ammunition widths, units, and editor-count contradiction

### Load command widths

Player control command 2 reloads mission ammunition in `004a7ec0` at the
byte-verified block around `004ab7b3` **[BYTES]**:

```text
cannon:     dword DAT_0042e1d0 -> dword DAT_004a0d80[obj*4]
rockets:    low byte of DAT_0042e1d4 -> byte DAT_004a3d80[obj]
Stinger:    low byte of DAT_0042e1d8 -> byte DAT_004a4d80[obj]
Hellfire:   low byte of DAT_0042e1dc -> byte DAT_004a4580[obj]
artillery:  low byte of DAT_0042e1e0 -> byte DAT_004a5580[obj]
Sidewinder: low byte of DAT_0042e1e8 -> byte DAT_004a5d80[obj]
```

No wingman ammunition cell is copied. Control command 3 is the cheat/full
load variant: cannon dword 5000 and byte 99 for rockets, Stingers, Hellfires,
artillery, and Sidewinders **[BYTES]**.

Consequences:

- Cannon is the only full 32-bit runtime ammunition pool.
- Every expendable non-cannon pool is one byte. Mission counts are truncated
  to the low 8 bits when loaded onto an aircraft.
- A mission count of 256 therefore becomes zero; 257 becomes 1; 300 becomes
  44. The original dword remains in the selection/maximum table, so the
  weapon can remain selectable even when its low-byte pool truncated to zero.
- The editor/manual allowance of large rocket counts, including values up to
  65,535, describes the editor/header input, not the usable runtime width.
  Runtime effective range is 0..255 after modulo-256 truncation **[BYTES]**.
- Trigger predicates that test per-object rocket/missile counts are correctly
  reading the same byte pools used by firing. They do not imply a hidden
  wider runtime count.
- In the preference-override mode at `00436930` lines 178-184, rocket,
  Stinger, and Hellfire mission dwords are themselves replaced by zero-
  extended bytes from `DAT_004bc318/314/310`, making those loadout paths
  inherently 0..255 even before aircraft initialization **[DECOMP]**.

### Units per firing event

| class | decrement | unit meaning |
|---:|---:|---|
| 0 cannon | `-2` dword | rounds; one visible tracer object represents two rounds |
| 1 rockets | `-1` byte | one physical rocket projectile |
| 2 Stinger | `-1` byte | one missile projectile |
| 3 Hellfire | `-1` byte | one missile projectile |
| 4 artillery | `-1` byte | one fire-support controller/barrage, not one shell |
| 5 wingman | none | target handoff; no consumable use count |
| 6 Sidewinder | `-1` byte | one missile projectile |

Rockets are not decremented by four and are not consumed as pods or pairs.
Hardpoint/pod language is loadout packaging; the runtime spawn path creates
one rocket object and subtracts one byte per accepted fire quantum **[BYTES]**.

### Cannon odd-count defect

The cannon gate tests the dword only for equality with zero, then subtracts
two **[DECOMP]**:

```text
if cannon_rounds != 0:
    cannon_rounds -= 2
```

Because subtracting two preserves parity, an odd positive count never reaches
zero. For example 1 becomes `0xffffffff` and remains nonzero forever. Thus an
odd cannon mission count, including the editor-advertised 65,535 maximum,
produces effectively inexhaustible cannon ammunition in the oracle logic.
Even counts behave normally. This follows mechanically from the decoded code
**[DECOMP, high confidence]**.

### Resupply widths and priority

The depot/resupply fragment around `004ac5dc` runs only after the object scan
has selected the landable support seating branch - victim flags contain the
Landable bit `0x08` and the octagonal horizontal distance satisfies
`distance + 0x3ffff <= victim type+0x90` - and only when
`(master_tick & 7) == 0` and the contacted object's type byte at `type+0xac`
is 6. It services at most one weapon family per such service tick, in priority
order cannon → rockets → Stinger → Hellfire → Sidewinder **[BYTES + DECOMP]**:

| family | increment | cap used |
|---|---:|---|
| cannon | +10 | full dword mission count |
| rockets | +2 | low byte of mission count |
| Stinger | +1 | low byte of mission count |
| Hellfire | +1 | low byte of mission count |
| Sidewinder | +1 | low byte of mission count |

Artillery and wingmen are absent from this cascade. The same modulo-256
cap/truncation issues apply to non-cannon resupply: a mission cap whose low
byte is zero never resupplies that family **[BYTES]**. Cannon and rocket
increments use machine-width wrapping arithmetic before their cap comparison;
in particular a byte rocket count of 254 serviced against cap 255 becomes zero
rather than clamping. Single-missile increments cannot cross their cap except
by the same byte wrap when the cap is 255.

When any family accepts service, the tail immediately invokes the positional
one-shot helper with packed `AX=0x0e05`: sound number 14 (`WARNLOCK.WAV`),
attenuation/range class 5 **[BYTES]**. If every family is already at or above
its effective cap, the cascade jumps past that sound call.

## 4. Fire quantum and cadence gates

### Packed input state

The fire logic uses these packed control bytes **[BYTES]**:

| byte | relevant bits | meaning |
|---|---|---|
| `DAT_0046ed84[obj*8]` | low nibble `0x0f` | queued fire-event quantum count |
| `DAT_0046ed86[obj*8]` | bit `0x80` | trigger-held input, used by cannon |
| `DAT_0046ed86[obj*8]` | bits `0x01/0x02/0x04` | local mechanism animation request/state bits |
| `DAT_0046ed87[obj*8]` | low bits `0x07` | selected weapon class |

Input mapper `004acde8` accumulates the low nibble of the fire byte from the
input-event bytes `DAT_004c2459` (Space, scan code `0x39`) and
`DAT_004c246c` (keypad 5, scan code `0x4c`) modulo 16, then clears those
source bytes **[DECOMP]**. The high nibble is a separate queued target-scan
count fed by Enter and another scan input. These are count bytes rather than
simple booleans, so input repeat can queue multiple fire events. Joystick
trigger production of the same low-nibble events is outside the exported
mapper path **[OPEN]**.

### Ordnance/fire-support quantum consumption

At the start of the class-4/5/6-capable fire path **[BYTES]**:

1. If pending hardpoint byte `DAT_004aa7d0[obj]` is nonzero, it becomes the
   class for this tick, is cleared, and the low fire nibble is incremented
   modulo 16.
2. Otherwise the class is `control_byte7 & 7`.
3. If the low fire nibble is zero, no class-4/5/ordnance action occurs.
4. If it is nonzero, one quantum is decremented and the class branch runs.

There is no `mission_tick & 7` or similar periodic mask for rockets,
missiles, artillery, or wingman handoff. Repetition is determined by the
upstream production of fire-event quanta. If multiple quanta are present,
the logic can consume one per simulation tick. Do not add a rocket- or
missile-specific hard-coded refire delay in a reimplementation **[BYTES]**.

The trigger-held bit `0x80` is not a substitute for an ordnance fire quantum.
It appears only in the cannon entry condition.

### Cannon cadence

Cannon is selected when the pending hardpoint class is absent and
`control_byte7 & 7 == 0`. The cannon branch has these gates **[BYTES]**:

```text
(master tick & 0x07) == 0
and ((fire_nibble != 0) or trigger_held_bit_0x80)
and cannon_serviceability > 0
and (cannon_serviceability > 5 or (master tick & 0x31) == 0)
and cannon_rounds != 0
```

Once the cadence and trigger/quantum test pass, all low-nibble fire quanta
are cleared with `byte4 &= 0xf0` before serviceability and ammunition are
tested **[BYTES]**. Failed cannon attempts therefore still consume queued
quanta. On each accepted cannon shot **[BYTES]**:

- cannon ammunition is reduced by two;
- exactly one type-7 tracer object is spawned through constructor `004a8bee`;
  there is no second projectile object or delayed second-round path;
- tracer payload/damage is hardcoded to 3 rather than copied from template hp;
- firing position comes from the precomputed gun attachment arrays
  `DAT_004aa190/b8/e0`;
- projectile pitch is airframe pitch plus the gun elevation servo
  `DAT_00478d80[obj*4]`, and projectile yaw is airframe yaw plus the gun
  azimuth servo `DAT_00472d80[obj*4]`;
- the tracer forward impulse input is `-0xd5552` rotated through projectile
  attitude, then the launcher velocity is halved independently per axis
  (`sar 1`) and added;
- `DAT_004a6d80[obj]` is set to 4 and `DAT_004aa802[obj]` to 1. The first
  byte is decremented only on even master ticks while nonzero and therefore
  spans the 8-tick cannon cadence window; while nonzero it marks gunfire
  activity in `DAT_004aa7c6[obj]` and adds `0x18fff9c` to the computed
  detection/signature radius. It is not a delayed second-shot timer. The
  second byte is a one-shot cannon-fire event latch: the export/copy sequence
  at `004aaa1f..004aaa42` ORs it into destination byte `+0x2c` and clears the
  source. The exact output-record consumer is outside this decode;
- recoil is proportional to the live gun servos, not constant:
  `aircraft_pitch -= gun_elevation_servo sar 6` and
  `yaw_rate_channel += gun_azimuth_servo sar 0xb`. The pitch operation is a
  subtraction in the oracle.

The cannon position cache is written in the player object tick at
`004aae2c..004aaea0` **[BYTES]**. That block stores the airframe pitch, roll,
yaw, and scale in the render-transform globals, explicitly sets the active
transform depth to one, calls attachment helper `00425744` for BODY
attachment `0x0c`, adds the object position, and stores the result in
`aa190/aa1b8/aa1e0`. Consequently the cached spawn point is the gun-mount
attachment rotated by airframe attitude only. Gun elevation `DAT_00478d80`
and azimuth `DAT_00472d80` are added to projectile attitude in constructor
`004a8bee`, but they do not articulate this cached position. The attachment
record in every theater BODY model is raw `(x,y,z)=(-409,-835342,-515741)`;
the reimplementation passes the record components in raw order to
`attachment_displacement`, which maps component 0 to x, 1 to z, and 2 to
altitude - matching the oracle caller `004aae7d..004aae8b` (`d0→x`,
`d1→z`, `d2→alt`) before the signed 16.16 scale extraction
**[BYTES + asset extraction]**.

`DAT_004aa4d8[obj*4]` is the cannon serviceability counter. It is initialized
to 10 and can be reduced by collision damage **[DECOMP]**. At full/high
serviceability (>5), the outer cadence is one possible tracer every 8 ticks.
At damaged serviceability 1..5, the additional mask means valid tick residues
are only 0 and 8 modulo 64 when combined with the outer `(tick & 7)==0` gate:
pairs of opportunities 8 ticks apart separated by 56 ticks. At zero the
cannon does not fire **[BYTES + INFER]**.

## 5. Stores rail / weapon-bay mechanism

### Numeric polarity and motion

`DAT_00490d80[obj*4]` is the stores-rail position. The meaningful range is
`0..0x40000000` **[BYTES]**:

- 0 is the retracted/closed endpoint;
- `0x40000000` is the fully presented/armed endpoint;
- normal internal ordnance launch requires the rail to be at or above
  `0x40000000` before the spawn position is computed.

The endpoint numeric values and launch inequality are byte-exact; the door
labels follow from the partial-rail door rendering and the positive stealth
cost of the rail **[BYTES + INFER]**.

Control byte bit `0x04` is the stores-rail animation request/state. It is
set automatically when an internal ordnance class is fired while the rail is
not yet full. Input-count bytes `DAT_004c2441` and `DAT_004c244b` can also
set the same control bit through the input mapper; their key names are
outside this decode **[DECOMP, key binding OPEN]**.

While bit `0x04` is set, the rail moves by `±0x01000000` per simulation
tick **[BYTES]**:

```text
step = +0x01000000 if (DAT_004a3580[obj] & 0x02) == 0
step = -0x01000000 if (DAT_004a3580[obj] & 0x02) != 0

if unsigned(rail + step) < 0x40000001:
    rail += step
else:
    DAT_004a3580[obj] ^= 0x02    # reverse next travel direction
    control_byte6 &= ~0x04       # animation complete
```

The unsigned bounds test does not clamp a partial overshoot. On the first
tick whose proposed next position is outside the inclusive range, the rail is
left unchanged, the direction bit toggles, and the animation bit clears.
With aligned endpoints full travel is 64 successful increments, about 1.07 s
at the nominal 60 Hz rate, followed by one additional animation tick that
detects the would-be overshoot and clears the mechanism bit. Launch may use
the rail as soon as the exact full position is present. When animation starts
after being previously inactive, positional sound helper `0040db7e` is
invoked; the previous control-byte copy used for edge detection is
`DAT_004a6580[obj]` **[BYTES]**.

### Pending hardpoint class byte

When an internal ordnance fire quantum is processed with rail below maximum,
the fire logic **[BYTES]**:

1. writes dispatch scratch `DAT_0042e1f0` with the class in `al` (only the
   low byte is consumed by the weapon dispatch);
2. toggles hardpoint alternation bit `DAT_004a3580[obj] & 1`;
3. sets control bit `0x04` to animate the rail;
4. clears the low fire-quantity nibble;
5. stores the class in pending byte `DAT_004aa7d0[obj]` and exits.

On following ticks the nonzero pending byte supplies the class even if the
trigger quantum has been cleared. The quantum increment/decrement pair makes
the pending class retry once per tick. While the rail is still short of
maximum it is requeued; once the rail reaches maximum the same path proceeds
to the launch spawn.

Four byte locations are nominally tested as pending slots:
`DAT_004aa7d0/da/e4/ee + obj`. In reachable oracle control flow the latter
three are dead: `aa7d0` is always zero at the latch point because it was
either already empty or cleared when consumed at the top of the same tick.
Consequently only slot zero can ever be written, making the effective pending
queue depth one. Reset code clears all four **[BYTES, dead-slot conclusion
INFER from exact control flow]**.

Changing weapon selection does not overwrite a pending class; the pending
class wins while the rail is closed. It is consumed on the first open-rail
processing tick even if the ammunition test then fails, and only after that
consumption does the current selection control the next quantum
**[INFER from control flow]**.

### Hardpoint alternation and EFAMS

Every processed internal-ordnance quantum executes
`DAT_004a3580[obj] ^= 1` before attachment selection **[BYTES]**. This
includes closed-rail retry ticks and dry-fire attempts; it is not strictly a
successful-launch counter. Once the rail is already open and one launch
occurs per quantum, it alternates per launch.

The resulting low bit selects the attachment parity:

| condition | model part used | attachment index |
|---|---|---:|
| `DAT_0043621f != 0` and class 3 Hellfire | EFAMS part, type-record part slot 18 | `(alternation_bit & 1) + 0` |
| all other internal ordnance | body part, type-record part slot 0 | `(alternation_bit & 1) + 0x0f` |

Thus normal internal launches use body attachment points 15/16. EFAMS
Hellfires use attachment points 0/1 on part 18 and bypass the stores-rail
gate entirely: they can fire immediately even while the internal rail is
closed **[BYTES]**. Class 1 rockets share this same internal hardpoint and
rail path; they are not cockpit-origin or wingtip spawns **[BYTES]**.

After the rail/EFAMS gate accepts, helper `00428b71` reads the selected
attachment from the type-record part model, scales each component by object
scale `DAT_00447ae0[obj*4]` with `imul` + `shrd eax,edx,0x10`, rotates it by
the object's direct 512-entry table lookup of pitch/roll/yaw, and adds the
result to position scratch `DAT_004242b4/b8/bc` **[BYTES]**. Unlike render
attachment placement, this helper does not use the fractionally interpolated
trig helper `0045316a`; angles truncate with `shr angle,0x17` before table
lookup. Rail articulation is not part of the calculation.

The player attachment records are **[asset extraction]**:

| selection | attachment | raw `(x,y,z)` |
|---|---:|---|
| internal first index | BODY `0x0f` | `(260653,-75040,-498022)` green, `(260653,-75040,-498023)` desert/snow |
| internal second index | BODY `0x10` | `(-261295,-75040,-498022)` green, `(-261295,-75040,-498023)` desert/snow |
| EFAMS first index | EFAMS `0` | `(-451125,-75040,-498022)` green, `(-451125,-75040,-498023)` desert/snow |
| EFAMS second index | EFAMS `1` | `(448248,-75040,-498022)` green, `(448248,-75040,-498023)` desert/snow |

The reimplementation's world-vector convention negates raw 3DO `y` into the
longitudinal `z` lane, so the corresponding input vectors are `(x,+75040,z)`
before scaling. At zero attitude and player scale `0x15555`, the green-theater
scaled displacements are `(347536,100052,-664027)` for BODY `0x0f`,
`(-348393,100052,-664027)` for BODY `0x10`, `(-601498,100052,-664027)` for
EFAMS `0`, and `(597661,100052,-664027)` for EFAMS `1`, all in `(x,z,y)`
order **[BYTES + asset extraction]**.

`DAT_0043621f` is the mission/loadout EFAMS flag. The mission parser reads
the header's `Show EFAMS` numeric field into it; in the mode guarded by
`DAT_004be601 == 0`, `DAT_0040eb48 < 2`, `DAT_0040cacc == -1`, and
`DAT_0040cb44 == 0`, the parser then replaces it with the inverted sign bit
of loadout/preference dword `DAT_004bc31c` **[DECOMP]**. It is not merely a
display flag: the renderer draws EFAMS part 18 when it is nonzero and the
fire logic uses the external EFAMS attachments for Hellfire **[BYTES]**. The
exact expansion of the acronym is irrelevant to the mechanics.

Because the alternation bit is toggled before ammunition is checked, a dry
fire still changes the next side. Classes 4 and 5 branch away before this
logic and do not toggle hardpoints **[BYTES]**.

### Bay/part presentation in COMA

`PLAYER.AI` part names relevant to the mechanism are **[DECOMP + INFER]**:

| part | name | inferred role |
|---:|---|---|
| 8 | `cmah_mdr.3do` / theater variants | right missile/store door |
| 9 | `cmah_mdl.3do` / theater variants | left missile/store door |
| 15 | `cmah_wpr.3do` | right weapon rack/pylon |
| 16 | `cmah_wpl.3do` | left weapon rack/pylon |
| 18 | `cmah_fam.3do` | EFAMS external module |
| 19 | `cmah_in2.3do` | internal store/bay contents |

Byte disassembly of `COMA` (`00439530` onward) shows the rail-driven part
logic **[BYTES]**:

- If rail is nonzero, part 19 is drawn at the aircraft origin and the flag
  byte `DAT_00421cac` is set to 1. There is no threshold: any nonzero rail
  exposes it.
- For the right side, the rotation/offset scratch channels are loaded as
  `DAT_004243e0 = rail >> 4`, `DAT_00424400 = rail`, and
  `DAT_00424420 = -(rail >> 4)`. Body attachment 6 is transformed, part 8 is
  drawn, and part 15 is drawn with the same transform when rail is nonzero.
- The signs of `DAT_00424400` and `DAT_00424420` are then inverted for the
  left side while `DAT_004243e0` remains `rail >> 4`. Body attachment 7 is
  transformed, part 9 is drawn, and part 16 is drawn with the same transform
  when rail is nonzero.
- If the EFAMS flag is nonzero, part 18 is drawn unconditionally near the end
  of the player plot.

The exact axis assignment of the three scratch rotation channels is encoded
inside the attachment-transform helpers rather than named in the oracle
**[OPEN]**, but the numeric proportionality and mirrored signs above are
byte-exact.

The stores rail also contributes positively to the dynamically recomputed
detection/signature radius `DAT_00469580[obj]`: the fire/aircraft tick forms
`rail*2 + gear_rail`, optionally scales/biases it for EFAMS, shifts it right
by 6, and adds it to the signature accumulation **[DECOMP]**. Thus opening
the bay has a stealth cost in addition to enabling launch.

## 6. Projectile ordnance dispatch

After the attachment point has been selected, `DAT_0042e1f0`'s low byte is
dispatched as follows **[BYTES]**:

| class | ammunition test/decrement | spawn call | resulting ordnance |
|---:|---|---|---|
| 1 | test then `dec byte DAT_004a3d80[obj]` | `004a8df9` | rocket type 5 |
| 2 | test then `dec byte DAT_004a4d80[obj]` | `004a846d` with type parameter 1 | Stinger |
| 3 | test then `dec byte DAT_004a4580[obj]` | `004a846d` with type parameter 6 | Hellfire |
| 6 | test then `dec byte DAT_004a5d80[obj]` | `004a846d` with type parameter 6 | Hellfire-model Sidewinder |

Classes 2, 3, and 6 set `DAT_004aa80c[obj] = 1` after a successful spawn.
This is a one-shot launch-event latch: the export/copy sequence at
`004aaa19..004aaa42` ORs it into destination byte `+0x2d` and clears the
source. The exact output-record consumer is outside this decode **[BYTES;
record semantics OPEN]**. Sidewinder additionally overwrites the spawned
object's tick function with homing tick `004a96f5` **[BYTES]**.

There is no target-lock validity test in the dispatch for classes 1, 2, 3,
or 6. Guidance may use the current lock inside the spawn/tick functions, but
the fire dispatch itself permits a launch without a valid lock **[BYTES]**.

## 7. Class 4 - artillery fire support

Class 4 is intercepted before `DAT_0042e1f0`, hardpoint alternation, rail
presentation, and projectile spawning **[BYTES]**.

The fire gate is:

```text
current target/lock DAT_0048ad80[obj] >= 0
and byte artillery_count DAT_004a5580[obj] != 0
```

The count is decremented before calling `004ac9f8`. One count therefore buys
one complete fire-support controller, not one individual shell.

### Radio/voice side effect

At the start of `004ac9f8`, if global radio cooldown `DAT_004ac9f0` is zero,
copilot byte `DAT_00436222` is zero, and the 16-entry message/voice queue
does not already contain the value/pointer in `DAT_00460d40`, then **[BYTES]**:

- `DAT_004ac9f0` is set to 300 ticks (5 s at nominal rate);
- `FUN_00401642` is invoked with `eax=0x14`, `edx=0`, `cl=0x20`, `ch=0xc0`;
- if that call returns with carry clear, two additional `FUN_00401bbc` calls
  are made with `cl=0xe0`, `ch=0xc0`: first `eax=0x40b79b`, `edx=0x180`, then
  `eax=0x15`, `edx=0`.

The exact semantic labels of the voice/message ids are unresolved **[OPEN]**.
The artillery controller is spawned regardless of whether this radio/voice
block runs.

`DAT_004ac9f0` decrements once per main simulation tick in `004b3bd0`
**[DECOMP]**.

### Controller and barrage

The artillery support object created by `004ac9f8` **[BYTES]**:

- records the firing object in the new object's owner/link field
  `DAT_0049ed80`;
- copies the cached target x/y position from
  `DAT_004aa6e0` / `DAT_004aa708`, which are refreshed from the locked target
  while a valid lock exists;
- sets tick `004acae3`;
- initializes countdown `DAT_0049cd80` to `0x1e0` (480 ticks);
- initializes shell count `DAT_00484d80` to `0x32` (50);
- initializes the two fields `DAT_00445ae0` and `DAT_0043d2e0` to `0x1e0`
  for this invisible controller path. `DAT_0043d2e0` is the type-record
  pointer slot for ordinary objects; the artillery controller repurposes it,
  so consumers must not treat the controller as an ordinary typed/rendered
  object.

No projectile is fired from the aircraft. This is off-map fire support aimed
at a snapshot of the locked target position.

The controller tick `004acae3` **[BYTES]**:

1. waits for the countdown to expire;
2. decrements the remaining shell count and retires the controller when it
   reaches zero;
3. reloads the countdown with `(random & 0x3f) + 4` - 4..67 ticks;
4. generates two random signed-square displacement terms, scales the high
   product words down by 6 bits, and offsets x/y from the controller center;
5. samples terrain height at that randomized point;
6. spawns a dormant shell/effect object through `004acc1c`;
7. restores the controller center x/y.

Each shell object waits `0x82` (130) ticks in tick `004acbab`, then calls the
land/water explosion spawner `004a863a`, converts the resulting explosion
object to the blast-pulse tick `004acbce`, and deactivates itself **[BYTES]**.
The shell counter is initialized to 50 but is decremented and zero-tested
before each spawn, so the controller produces 49 shells, not 50. A single
artillery ammunition unit therefore produces a randomized 49-round area
barrage spread over time, not one instantaneous explosion **[BYTES]**.

## 8. Class 5 - wingman / team handoff

Class 5 is also intercepted before ordnance state. It neither decrements
ammunition nor spawns a projectile/controller **[BYTES]**.

The mission-header wingman count `DAT_0042e1e4` is an availability count for
selection. In single-player loading it is replaced by the number of wingman
spawn objects actually initialized; it is not a number of handoff uses
**[DECOMP]**. `DAT_0042e1cc` is the most recently initialized wingman object
slot.

The byte-exact class-5 branch is **[BYTES]**:

```text
t = current target DAT_0048ad80[obj]
if t < 0: exit
if t == DAT_004a7d80: exit          # same as previous handoff
DAT_004a7d80 = t                    # assignment happens here
if t == DAT_0042e1cc: exit          # do not target the wingman itself
if hitpoints[DAT_0042e1cc] <= 0: exit
if DAT_004ac9f0 != 0: exit
if DAT_00460d40 already appears in the 16-entry queue: exit
DAT_004ac9f0 = 0x78                 # 120 ticks, nominally 2 s
FUN_00401642 with eax=0x26, edx=0, cl=0x20, ch=0xc0
```

Important ordering consequence: `DAT_004a7d80` is updated before the
self-target, wingman-health, cooldown, and queue-duplicate rejection tests.
A rejected first attempt at a new target can therefore make that target equal
to the previous-handoff value even though no handoff message was emitted.
Locking a different target and then returning is required to satisfy the
inequality again **[BYTES]**.

The branch itself does not write the wingman's local current-target array.
The actual consumption is performed by wingman/team-mate AI code in the
orphaned region identified in `targeting-spec.md`: nonzero
`DAT_004a7d80` is copied into the consuming object's target slot, and both
global and local target state are cleared if the target loses its target-flag
bits **[BYTES]**.

## 9. Implementation checklist

A behavior-compatible implementation should preserve these non-obvious
facts:

1. Cannon ammunition is dword-wide; rockets, missiles, and artillery are
   byte-wide after load/resupply truncation.
2. Rocket decrement is one physical rocket, never a pod or salvo.
3. Odd cannon counts are effectively infinite because decrementing by two
   never reaches the zero test.
4. Cannon uses the `tick & 7` cadence and has the damaged-serviceability
   `tick & 0x31` secondary gate; other weapons have no such periodic mask.
   Cannon fire quanta are cleared before serviceability/ammunition tests, so
   failed cannon attempts do not keep retrying accumulated quanta.
5. Ordnance repetition is controlled by modulo-16 fire-event quanta, one
   consumed per tick; trigger-held bit `0x80` affects cannon only.
6. Internal ordnance cannot launch until the stores rail reaches exactly
   `0x40000000`; the first shot is delayed while the bay animates.
7. The effective pending hardpoint queue is depth one despite four dead slot
   locations in memory.
8. Hardpoint alternation toggles before launch validity and also on
   closed-rail retry ticks.
9. EFAMS Hellfires bypass the internal bay and use part-18 attachments 0/1.
10. Artillery consumes one byte per 49-shell fire-support controller and
    requires a target lock; the 300-tick artillery cooldown gates only the
    radio/voice side effect, not controller creation.
11. Wingman handoff consumes nothing, emits only the radio/handoff state
    change, and is consumed later by wingman AI.
12. `DAT_0042e1f0` must not be implemented as persistent selected-weapon
    state; use the packed control byte's low three class bits for selection
    and treat `DAT_0042e1f0` as dispatch scratch.
13. FARP service is contact/cadence gated and services only one family per
    eligible tick. It must use the mission-count dword as the cannon cap but
    only the low byte of each non-cannon cap, including the zero-cap and
    byte-wrap defects.
14. Cannon recoil subtracts `gun_elevation_servo sar 6` from aircraft pitch
    and adds `gun_azimuth_servo sar 0xb` to the yaw-rate channel; neither is
    a fixed impulse, and the pitch sign is easy to invert accidentally.
