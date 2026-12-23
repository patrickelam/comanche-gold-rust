# Visibility, awareness, and targeting specification

Oracle analysis for WC3.EXE 3.51.11. Addresses are Ghidra/image-base
absolute addresses. Evidence classes match the rest of the project:
**[BYTES]** direct byte evidence, **[DECOMP]** decompile evidence,
**[INFER]** inference, **[OPEN]** unresolved.

This document covers target scanning, line of sight, unit awareness,
target memory, radar/HUD visibility interfaces, and the targeting boundary
with weapons. It does not cover projectile guidance or weapon firing logic.

## 1. Core state

Object arrays are indexed by object slot unless noted. The oracle supports
up to `0x800` objects.

| Address | Type | Meaning |
|---|---|---|
| `DAT_0048ad80[obj]` | dword | current target object index, `-1` = none |
| `DAT_0048cd80[obj]` | dword | previous target object index, used as a skip-list entry in rescans |
| `DAT_00469580[obj]` | dword | per-target detection/signature radius; initialized at spawn and dynamically rewritten by PLYR/caseD |
| `DAT_0046b580[obj]` | byte | mission unit code for the object; also acts as the awareness/faction key |
| `DAT_004452e0[obj]` | byte | object instance flags |
| `DAT_0043f2e0/004412e0/004432e0` | dword | object position arrays |
| `DAT_0043d2e0[obj]` | dword | object type-record pointer |
| `DAT_0047ed80[obj]` | dword | yaw angle; `>>0x17` indexes 512-entry sine/cosine tables |
| `DAT_0046cd80[obj]` | dword | hitpoints; targets with hp < 1 are dropped |
| `DAT_004a7d8c` | dword | player object slot |

Object flag bits relevant to targeting, from the type template flags:

| bit | meaning |
|---:|---|
| `0x80` | good-team object / bad-team target |
| `0x40` | bad-team object / good-team target |
| `0x20` | high-priority target |
| `0x10` | air/goal object |
| `0x08` | landable |
| `0x04` | projectile |
| `0x02` | collidable |
| `0x01` | valid/active object |

Bits `0xe0` together mean “valid target” for most targeting purposes.

**The flag byte is static template data, not per-tick visibility state.**
The byte is copied verbatim from type record `+0xad` at spawn
(`mov dl,[ebx+0xad]; mov [edi+0x4452e0],dl` at `00437191`) **[BYTES]**. The
`.AI` type loader builds `+0xad` from positional numeric fields: it starts at
1 and ORs `0x02/0x04/0x08/0x80/0x40/0x20/0x10` for successive nonzero parsed
values, with source comments labeling them Collidable, Missile/Projectile,
Landable, "Good Team - Bad Target", "Bad Team - Good Target", "High Priority
Target - Friendly Fire System", and Air **[DECOMP]**. Mission placement can
additionally OR the high two bits of placement byte 1 (bits `0xc0`) into the
flags when template bit `0x02` is set; placement byte 1 low six bits become
mission-unit code `DAT_0046b580[obj]` **[DECOMP]**. No system writes
visibility into bits `0xe0` per tick; visibility is a transient
range/aperture/LOS predicate computed at scan time. Mutations are
lifecycle-driven only: vehicle death control state clears the target-class
bits with `and byte [edi+0x4452e0],0x1f` at `004aabfe` **[BYTES]**, dead-type
replacement can install a dead template byte, and `FUN_00437d6a` ORs `0x40`
**[DECOMP]**. Scanners therefore have no independent hp test - dead objects
are excluded because their `0xe0` bits were cleared.

### Detection radius

`DAT_00469580[obj]` is computed during spawn initialization from the type
record visibility radius at `type+0xa8` **[DECOMP]**:

```text
radius = type_visibility_radius * 0x50 + 0x855534
clamp radius to [0x59953ef, 0x125bfb69]
if object flags bit 0x20 set:
    radius += 0x1b154e9
```

The multiply, adds, clamps, and stored value are unsigned 32-bit dword
operations. The value is written at spawn; later dead-type replacement does
not recompute it from the replacement type's collision hull or flags. Thus
high-priority targets are detectable at longer range.

The spawn value is only the initial array entry. The PLYR/caseD object body
rewrites the player entry every tick from current signature state
**[DECOMP]**. The rewrite does not use the spawn clamps, the priority bonus,
or the spawn multiplier:

```text
if DAT_004aa2d0[obj] != 0:
    radius = 0
else:
    height_excess = DAT_004aa640[obj] - 0x21554d, or 0 when below floor
    radius = DAT_00445ae0[obj] * 0x40
    if unsigned(height_excess * 8) < 0x8555340:
        radius += height_excess * 8 + 0xf7aaacc0
    rail_term = DAT_00490d80[obj] * 2 + DAT_00492d80[obj]
    if DAT_0043621f != 0:                     // EFAMS/loadout byte
        rail_term = (rail_term >> 2) + 0xa0000000
    radius += rail_term >> 6                  // unsigned shift
    if DAT_004a6d80[obj] != 0:                // cannon-fire noise byte
        radius += 0x18fff9c
```

All arithmetic wraps in 32 bits. `DAT_004aa640` is height above terrain,
`DAT_00490d80` the stores rail, and `DAT_00492d80` the landing-gear rail.
Accepted cannon fire writes `DAT_004a6d80 = 4`; that byte decrements on even
object-phase ticks. Special command tag 5 writes `DAT_004aa2d0 = 900` inside
caseD after that tick's countdown decay; the countdown decrements every four
object-phase ticks and forces the radius to zero while nonzero. NPC HELO,
CHIN and WING move routines are separate bodies and do not contain this
rewrite, so the dynamic exception is the player/caseD object path rather than
a general rule for every aircraft or mission object.

## 2. Unit awareness state

| Address | Type | Meaning |
|---|---|---|
| `DAT_00462408` | 2048 bytes / 16384 bits | unit awareness/proximity bitmap, indexed by `(unit << 8) \| designator` |
| `DAT_004621c8` | 512 bytes / 4096 bits | relational flags, indexed by `unit*0x40 + other_unit` |
| `DAT_00462188[unit]` | byte[64] | per-unit state byte, set to 1 when a scan locks a target for that unit |
| `DAT_0045ffb0` | table | unit positions used by the awareness scan |
| `DAT_00460790` | dword/count | first mission unit population count |
| `DAT_004607ea` | dword/count | second population boundary/count for the high unit namespace |

Mission initialization zeroes the awareness bitmap, relational bits, unit
state bytes, and associated unit count tables. Awareness bits are then ORed
in and are not cleared by loss of contact. Consequently proximity/waypoint
queries using this bitmap mean “has ever been within detection range during
this mission”, not “currently visible” **[DECOMP, high confidence]**.

### Awareness scan

A scan inside the vehicle behavior body runs when:

```text
(tick & 0x31) == 0
```

For each unit in the first population, and then for units in the second
population beginning near `0x5a`, the scanning object tests range to the
unit position. If the range is below `0x42aa9a1`, the scanner sets:

```text
awareness_bit((scanner_unit << 8) | observed_unit)
```

Important properties **[DECOMP]**:

- range only; no line-of-sight test;
- no field-of-view test;
- sticky latch until mission reset;
- shared by unit because the key is the scanner object's mission unit byte,
  not its object slot.

`SEES` is byte-decoded as a one-operand condition at `004643a6`: it tests
whether byte `DAT_00462188[unit]` is nonzero - a sticky latch meaning "the
unit's target scan has locked a target at least once".

`ENCO` is byte-decoded as the relational bitfield tester at `004643b8`: it
tests bit `observer*64 + target` in `DAT_004621c8`, set when the observer's
scan locks that target.

`00463fd3` is the `WAYP` handler for the sticky waypoint-arrival latch. See
`docs/specs/trigger-verbs-spec.md` for the complete byte-verified verb table.

## 3. Target scanning

### Scan geometry

The scan routines use the observer yaw to rotate candidate offsets into a
forward/lateral frame. The trig tables have 512 entries per revolution and
are indexed by `yaw >> 0x17`. The scan doubles the x/z dword deltas before
signed 32×32 multiplication and keeps the high dword. With
`dx = target.x - observer.x`, `dz = target.z - observer.z`, table cosine `c`,
and table sine `s`, the exact signs are **[BYTES]**:

```text
forward = -dz*c - dx*s     (high32 of each doubled product, in normalized fixed point)
lateral =  dx*c - dz*s
```

Yaw zero therefore scans toward negative world z **[BYTES]**.

Distance is the oracle's octagonal approximation. Note the oracle does not
use true `abs`: it uses `pseudoabs32(v) = signbits(v) XOR v` with no
following subtraction, which equals `v` for nonnegative inputs and
`abs(v)-1` for negative inputs; all range comparisons are unsigned **[BYTES]**:

```text
dist = max(pa(dx), pa(dz)) + (min(pa(dx), pa(dz)) >> 4) * 5
```

**The scan routines do not share one aperture** **[BYTES]**:

| routine | lateral compare | horizontal half-angle | vertical tolerance |
|---|---|---|---|
| circular scan `004503bb` | `2*lateral` (explicitly doubled at `004504b8`) | ±26.565° | `pa(dy) >> 2 <= forward` |
| nearest kernel `0045052b` | `lateral` undoubled | ±45° | `pa(dy) >> 2 <= forward` |
| memory scan `004ae26e` | `lateral` undoubled | ±45° | none |
| threat scan `00450127` | front-hemisphere `forward >= 0` only (or omnidirectional with control bit 1) | hemisphere | none |

In all cases forward must be nonnegative as signed (negative behind-plane
candidates rejected; equality passes since rejection uses strict unsigned
`ja`-style branches) **[BYTES]**. The candidate must also pass line of sight.

### `target_scan_nearest_in_fov` - `0045052b` **[BYTES]**

Register-input scanning object index. Scans the fixed object slots 0–`0x7ff`
upward and keeps the nearest passing candidate by forward projected
distance.

Candidates are rejected when they:

- do not match the target mask byte in `DAT_0044fe60` (intersection test
  against candidate flags);
- fail the high-priority-only pass when mask bit `0x2000` is present
  (candidates lacking flag bit `0x20` rejected);
- are the observer itself;
- are the observer's current or previous target, in scan modes using the
  skip list;
- are outside their own detection radius in x/z or octagonal distance;
- are behind the observer or outside the ±45° cone/vertical tolerance;
- fail line of sight.

Before computing the projection the kernel rejects a candidate whose
unsigned octagonal horizontal range exceeds the current best forward key;
because a valid forward projection is bounded by the horizontal range in
normal geometry this is a pruning optimization rather than a separate
semantic filter **[BYTES+INFER]**. There is no explicit tie comparison after
LOS: a later passing candidate can overwrite the stored best when exact
boundary/tie arithmetic permits it **[BYTES+OPEN for rare fixed-point tie
cases]**.

The winning object index is written to `DAT_0048ad80[observer]`, or `-1`
when no target passes.

### `target_scan_next_in_fov` - `004503bb` **[BYTES]**

Circular variant used for “next target”, with the narrower ±26.565°
aperture (lateral term explicitly doubled before compare). Scanning starts
at `current_target + 1`, scans object slots upward, wraps from `0x7ff` to 0
only when the original current target is a valid table slot, and stops
before the original current slot. With no valid current slot it scans slots
0–`0x7ff`. The first passing candidate wins. It skips the observer but does
not use the previous-target skip list **[BYTES]**.

On a successful lock it also:

```text
DAT_00462188[unit(observer)] = 1
set relational bit unit(observer)*64 + unit(target) in DAT_004621c8
```

Failure writes current target `-1` and returns carry set; success writes the
object index and returns carry clear **[BYTES]**.

### `target_scan_acquire` - `004500a0` **[DECOMP]**

Two-pass enemy acquisition:

```text
if observer has good/bad team bit 0x40:
    enemy_mask = 0x80
else:
    enemy_mask = 0x40

pass 1: high-priority enemy targets only (mask includes 0x2000)
pass 2: all enemy targets if pass 1 found nothing
```

On total failure both current and previous target indices are cleared to
`-1`. On success the same unit state and relational-bit writes as the
circular scan are performed.

### `target_scan_threat_weighted` - `00450127` **[BYTES]**

Periodic AI threat assessment. This scans the full object table, weights
candidates by unsigned octagonal horizontal range (not forward distance)
plus class/priority bonuses, and keeps the top three results in
`DAT_00449b48/4c/50` with their weights in `DAT_00449b58/5c/60`, insertion
sorted in ascending unsigned weight order. LOS is tested only after the
weighted key is not above the current third-place key (`0xffffffff`
initially) **[BYTES]**. The scanner itself writes the best object index to
`DAT_0048ad80[observer]`; the shared wrapper preserves the old target,
chooses the second threat when the best threat is unchanged and a second
exists, latches awareness/relational bits, and uses control bit `0x08` as a
passive/hold-fire branch **[BYTES]**.

The candidate weight is **[BYTES]**:

```text
weight = octagonal_horizontal_range
if flags & 0x20 == 0: weight += 0x1a0aa428
elif flags & 0x10 != 0: weight += air_bonus DAT_00449b68
else: weight += ground_bonus DAT_00449b6c
```

Entry points at `004502d6`, `004502ec`, and `00450302` preload the two class
bonuses respectively as `(air=0x14d55020, ground=0)`, `(air=0,
ground=0x14d55020)`, and `(0,0)` before the shared wrapper **[BYTES]**. The
scan mask is derived from the observer's own flags as `(flags & 0xc0) ^ 0xc0`
(or `0xc0` if zero) **[BYTES]**.

When object control bit `DAT_0046c580[obj] & 1` is clear, candidates are
limited to the front hemisphere. When it is set, the scan is omnidirectional.
This threat scanner has no vertical-tolerance term: candidate altitude
affects only the later terrain line-of-sight ray. Candidates outside their
detection radius in either horizontal component or in octagonal horizontal
range are rejected before line of sight.

In aircraft AI behavior the scan runs when `(tick & 0xff) == 0`, inside the
every-4-tick steering block, giving an effective interval of 256 ticks.
Ground weapon helpers have their own invocation cadence documented in
`ai-vehicles-spec.md`: targetless/invalidated guns rescan on 16-tick aiming
quanta and healthy targets are reconsidered at 512-tick-aligned quanta. If
the selected threat has high-priority bit `0x20`, `DAT_00460d38` is set to
300; this acts as a player/threat warning timer.

## 4. Target memory

Only object slots 0–9 have target memory. These slots are the player,
wingmen, and other special aircraft. Each has six memory slots. The memory
tables use an interleaved stride of 10 objects.

Important state:

| Address | Meaning |
|---|---|
| `DAT_004adf8c` and parallel slots | memorized target object ids |
| `DAT_004adbcc/004adcbc/004addac` | memorized target position triples |
| `DAT_004ae16c..004ae19e` | per-slot validity bytes |
| `DAT_004adb7c` | memory cursor |
| `DAT_004adba4` | active memory slot |
| `DAT_004adb14` | valid memory count |

For owner `o` and slot `s` (0–5) the interleaved logical index is
`m = o + 10*s`, giving arrays **[BYTES]**:

```text
id       DAT_004adf8c + m*4
weight   DAT_004ae07c + m*4
x        DAT_004adbcc + m*4
z        DAT_004adcbc + m*4
y        DAT_004addac + m*4
type     DAT_004ade9c + m*4
valid    DAT_004ae16c + m       ; byte, stride 10
```

### `ai_target_memory_scan` - `004ae26e` **[BYTES]**

Initial memory population. It scans objects with flag bit `0x40` - the bit
is hard-coded, not mirrored from the observer's team. The aperture is the
undoubled ±45° cone, and there is no vertical-tolerance test; altitude
affects only the terrain LOS ray **[BYTES]**. It applies the candidate-radius
range test, computes the forward projected distance, and adds unsigned
penalty `0xa6aa810` to the forward key when the target lacks bit `0x20`
**[BYTES]**. It insertion-sorts up to six entries by ascending unsigned
weighted forward key; empty weight slots initialize to `0xffffffff` because
`-1` is stored in them **[BYTES]**. Live target positions and type pointers
are copied once after the scan for every nonempty slot, and the valid memory
count counts nonempty slots. It also performs the unit-state and
relational-bit writes used by target scans.

### `ai_target_memory_update` - `004ae622` **[BYTES]**

Maintains each memory slot:

- decrement the small `DAT_004adb40` countdown toward zero - HUD
  presentation state, not retention decay **[DECOMP]**;
- drop targets with hp < 1;
- drop targets whose valid-target bits `(flags & 0xe0)` are clear;
- clear the slot valid byte and re-run line of sight;
- if visible, refresh the memorized position and set the valid byte to 1;
- if blocked, retain id, weight, type, and stale position with valid byte 0.

Memorized positions are not updated while line of sight is lost. They are
therefore genuinely stale memory rather than a live tracking feed. There is
no timeout or age-based erasure **[BYTES]**.

### `target_memory_cycle` - `004ae1a8` **[BYTES]**

Round-robin target selection over the six memory slots. For each probe it
first writes the active logical table index, advances the provisional cursor
by 10 wrapping to the owner after index `0x3b`, and skips empty ids. The
first nonempty slot wins even when its valid byte is zero; current target
becomes that id and the cursor remains the advanced next slot. Failure
writes current target `-1`. Carry polarity: carry clear = found, carry set =
empty **[BYTES]**.

## 5. Line of sight

### `range_check_helper` - `00450690` **[DECOMP]**

Performs an octagonal horizontal range pre-check using the target detection
radius. There is also a hard cutoff near `0x1a094ed3` position units.

### `line_of_sight_check` - `004506e7` **[BYTES]**

The LOS ray is marched through the terrain heightfield. Object occlusion is
not considered.

Exact algorithm **[BYTES]**:

1. Form signed dword endpoint deltas `target - observer` for x, z, y.
2. If the target type pointer is nonzero, add `target_type+0x9c` to the y
   delta; if the observer type pointer is nonzero, subtract
   `observer_type+0x9c`. Equivalently the endpoints are observer
   `y + observer_type+0x9c` and target `y + target_type+0x9c`.
3. Initialize `count = 1`. Repeatedly apply `(delta + 1) sar 1` independently
   to x/z/y and double `count`. Stop when both horizontal x/z steps are in
   the signed inclusive range `[-0x63018c,+0x63018c]`; the y magnitude does
   not participate in the stopping test.
4. Scale the observer endpoint and step vector by 8. Add `0x200000` to the
   scaled x and z positions, placing the sample lattice at cell centers of
   the `0x80000`-unit terrain cells.
5. Take `count -= 1`; advance first, then sample. Because `count` was `2^n`
   after `n` halvings, exactly `2^n - 1` interior points are tested. The
   observer endpoint and final target endpoint are not directly sampled.
6. At each interior point:

```text
cell_index = ((z_scaled >> 22) << 10) | (x_scaled >> 22)
terrain_raw = dword[heightfield_base + cell_index*4]
terrain_height_scaled = terrain_raw & 0xffffff00
if terrain_height_scaled > y_scaled (signed): blocked
```

The carry polarity is exact: carry set = blocked/out of range; carry clear =
visible **[BYTES]**.

The heightfield base is not the `0x7fffffff` immediate visible in the
decompile - that is a self-modifying-code placeholder. Patch routine
`004a8aba` copies `DAT_004291c4` into the instruction displacement at
`004507e2` (`mov eax,[004291c4]; mov [004507e2],eax`) **[BYTES]**.
`DAT_004291c4` is the runtime expanded-terrain data pointer used by the
direct terrain readers; the terrain loader allocates/fills it through the
`004552a9` path **[DECOMP]**.

When the target is one of slots 0–9 and is the observer's current target,
a successful visibility evaluation sets `DAT_004aa7a8[target] = 3` **[BYTES]**.
This is a short “being painted” timer decremented by each object behavior
every 8 ticks while nonzero **[DECOMP]**.

### Current-target visibility refresh

Every 8 ticks inside the object behavior body (`004aaaef` caseD)
**[DECOMP]**:

```text
if memory mode clear:
    target = current_target[object]
    if target >= 0 and (flags[target] & 0xe0) != 0
       and line_of_sight(object, target) clear:
        tracking_position = live target position
        tracking_valid = 1
    otherwise:
        steering target angles = 0
        current_target[object] = -1
if memory mode set:
    use active memory slot's memorized position and per-slot valid byte;
    stale memory remains selectable even when valid == 0
```

Ordinary/direct target lock is therefore dropped on the every-8-tick
refresh when the target becomes flag-invalid or terrain LOS is blocked.
TM-HOLD memory mode is the exception: its memorized position persists while
LOS is blocked **[DECOMP+BYTES]**.

## 6. Update cadence and mode selection

Targeting work is driven from object behavior using the mission tick counter:

| Tick mask | Effective cadence | Work |
|---|---:|---|
| `& 3 == 0` | every 4 ticks | AI steering and scan-command countdown |
| `& 0xff == 0` inside the above | every 256 ticks | threat-weighted scan |
| `& 7 == 0` | every 8 ticks | current-target visibility refresh and paint timer maintenance |
| `& 0xf == 0` inside the above | every 16 ticks | target-memory update |
| `& 0x31 == 0` | sparse bit-pattern cadence | squad awareness scan |
| `& 0x7f == 0` | every 128 ticks | cached TAIR/TGND trigger predicates |

Target-scan mode is selected by capability/control bits in the per-object
control bytes:

- bit `0x40` set: memory-based targeting;
- bit `0x40` clear and bit `0x80` set: two-pass priority acquisition;
- both clear: circular next-in-FOV scan.

Memory scan/update runs only for objects with the memory capability bit.
Target-memory maintenance must occur in the same object-loop ordering as the
oracle because both AI steering and HUD drawing consume the memory positions.

## 7. Player targeting inputs

Known player-facing input actions **[DECOMP, some details open]**:

- `DAT_004c2434`: next-target scan using `target_scan_next_in_fov`;
- `DAT_004c242e`: clear target lock;
- `DAT_004c244e`: toggle controlled object / current target association.

The next-target scan mask appears unusually broad and requires byte-level
verification **[OPEN]**. The clear-lock path contains a suspicious write to
the target object's flags in decompile and also requires byte verification
before implementation **[OPEN]**.

## 8. HUD and radar interfaces

### HUD target box

`004b0c4c` draws the target box. For object slots below 10 the box uses the
memorized position triple, not necessarily the live target position. For
ordinary objects it uses live positions. Template half-extents influence the
screen-size computation.

Visibility state selects box style. `DAT_004aedc4` is a target-lock-age
down-counter maintained by HUD update `004b3bd0` **[DECOMP]**: reset to
`0x16` when there is no target or the target changes, decremented toward
zero while the same target is held. The enemy high-priority diagonal cue
requires target flags `(0x80 set, 0x40 clear, 0x20 set)` and
`DAT_004aedc4 == 0` - it is lock-aging feedback, not visibility state
**[DECOMP]**. Mission-tracked units recorded in `DAT_00460b34` receive
distinct highlighting; `DAT_00460b34[unit]` is a per-unit tracked/objective
remaining count seeded by mission objective verbs (`DEST`-family as `-1`,
`KILL`-family with a count operand), resolved against the per-unit census
`DAT_00461f88` after object load, and decremented by death bookkeeping
`0043a7c8` **[DECOMP]**.

### Radar scope

`hud_radar_scope_draw` at `004b137e` iterates objects and draws radar blips
through `radar_object_symbol_draw` at `004b2322`.

Blips may be hidden when terrain-masking mode flag `DAT_0043621e` is active
and line of sight is blocked. Blip styling encodes projectile state, team,
high-priority state, special aircraft slots, self, mission-tracked units,
and some object classes. Radar rendering is gated by the same capability bit
associated with memory/targeting equipment.

## 9. Weapons boundary

Projectile spawn initialization copies or derives the launcher target into
the projectile's target slot. Surrounding missile initialization computes an
initial heading toward the target, stores an octagonal range, and selects
proximity/intercept parameters from range thresholds.

Weapon fire modes in caseD are gated by control-mode nibbles and generally
require a valid current target for guided weapon modes. Detailed projectile
guidance belongs to the weapons/projectiles specification, not here.

## 10. Constants

| Constant | Meaning |
|---:|---|
| `0x42aa9a1` | squad awareness detection range |
| `0x1a094ed3` | LOS maximum range cutoff |
| `0x63018c` | LOS step-bisection threshold |
| `0x855534` | base detection-radius additive term |
| `0x59953ef` | detection-radius lower clamp |
| `0x125bfb69` | detection-radius upper clamp |
| `0x1b154e9` | high-priority detection-radius bonus |
| `0x21554d` | caseD altitude-signature floor |
| `0x8555340` | caseD altitude-term acceptance limit |
| `0xf7aaacc0` | caseD low-altitude wrapping additive term |
| `0x18fff9c` | caseD cannon-fire signature bonus |
| `atan(1/2)` | circular-scan horizontal half-angle, approximately ±26.565° |
| `atan(1)` | nearest/priority/memory-scan horizontal half-angle, ±45° |
| `0x1a0aa428` | threat-scan non-priority weight penalty |
| `0xa6aa810` | memory-scan non-priority weight penalty |
| `0x14d55020` | threat-scan air/ground class bonus preload |
| `max + (min>>4)*5` | octagonal distance approximation |

## 11. Independent implementation shape

A clean-room implementation should expose two services inside `cg-core`:

```text
VisibilityService
    octagonal_distance(dx, dz)
    detection_radius(object_type, object_flags)
    in_scan_fov(observer, target)
    line_of_sight(observer, target, terrain)
    scan_nearest(observer, mask)
    scan_circular(observer, mask)
    scan_threat_weighted(observer, mask)

AwarenessService
    awareness bitmaps and relational bits
    unit state bytes
    target memory for slots 0..9
    paint timers
    tick-driven scan/update cadence
    trigger-facing SEES/ENCO queries
```

Bit-exactness requirements include signed multiply-high behavior, exact
octagonal distance arithmetic, the LOS halving/marching sequence, skip-list
rules, sticky awareness semantics, and cadence masks.

## 12. Open items

1. Exact writer and semantics of `DAT_0046b580` unit codes during spawn -
   partially resolved: the loader keeps placement byte 1 low six bits as the
   unit code and ORs its high two bits into flags for collidable objects;
   asset-level census confirmation remains.
2. Player next-target mask breadth.
3. Clear-target path's suspicious target-flag write.
4. Writer of wingman event id `DAT_0042e1bc`.
5. Empirical calibration of the trigger distance unit `0x15555` against
   targeting radii.
6. Exact population structure and writers for the unit-position table.
7. Semantics of radar LOS-gating flag `DAT_0043621e`.
8. Whether the unit-bearing helper's returned range uses exactly the same
   fixed-point scale as object positions.
9. Rare nearest-scan tie/boundary behavior under fixed-point projection and
   unsigned pruning.
10. Whether target-memory mode can ever be set for owner slots >= 10 in stock
    missions; the interleaved table layout only supports owners 0–9 without
    aliasing.
11. The HUD update invocation rate for `DAT_004aedc4`; treating `0x16` as
    exactly 22 simulation ticks requires probe confirmation.
