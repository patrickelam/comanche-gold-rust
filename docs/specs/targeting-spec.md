# Targeting, target memory, waypoint, and wingman control specification

Oracle analysis for WC3.EXE 3.51.11. Addresses are Ghidra/image-base
absolute addresses. Evidence classes: **[BYTES]** direct byte evidence,
**[DECOMP]** Ghidra decompile evidence, **[INFER]** inference, **[OPEN]**
unresolved.

This document extends `visibility-targeting-spec.md`. Where the two disagree,
the input-path and byte-level details here are the more specific evidence.

## 1. Input pipeline and verified key bytes

The Windows keyboard callback `004c261a` extracts the scan code from bits
16–22 of the key message and increments a count byte at:

```text
DAT_004c2420[scan_code]
```

A parallel bit array at `DAT_004c23a0[scan_code]` records currently pressed
keys. This makes the targeting key bytes exact **[DECOMP]**:

| key | scan code | count byte | oracle use |
|---|---:|---:|---|
| Backspace | `0x0e` | `DAT_004c242e` | break target lock |
| Tab | `0x0f` | `DAT_004c242f` | enter TM-HOLD / memory targeting |
| Q | `0x10` | `DAT_004c2430` | toggle TM heading/priority state |
| W | `0x11` | `DAT_004c2431` | cycle waypoint |
| T | `0x14` | `DAT_004c2434` | legacy/direct target-scan input in case-1 body |
| O | `0x18` | `DAT_004c2438` | TM heading |
| P | `0x19` | `DAT_004c2439` | TM priority |
| Enter | `0x1c` | `DAT_004c243c` | queue target-cycle scan |
| N | `0x31` | `DAT_004c2451` | select team handoff, if wingmen exist |

The weapon select keys are likewise scan-code exact: Z/X/C/V/B/N map to
`DAT_004c244c` through `DAT_004c2451` and select classes 0–5 when the
corresponding loadout count is nonzero. `[`/`]` are `DAT_004c243a/b` and
cycle the seven class entries 0–6, skipping zero-count entries. Class 6 has
no documented direct key in this table.

### Packed control record

`player_input_mapper` `004acde8` packs inputs into the eight-byte control
record eventually written to `DAT_0046ed80[obj*8..7]` by `00451298`
**[DECOMP]**:

| byte | meaning for targeting |
|---:|---|
| `+4` / `DAT_0046ed84` | low nibble = queued fire count; high nibble = queued target-scan count |
| `+5` / `DAT_0046ed85` | low bits = special commands and continuous controls; bits `0xe0` = queued waypoint-cycle count |
| `+6` / `DAT_0046ed86` | miscellaneous equipment/flight command bits |
| `+7` / `DAT_0046ed87` | low 3 bits weapon class; bit `0x10` break lock; bit `0x20` one-shot memory scan; bit `0x40` memory/TM-HOLD mode; bit `0x80` priority mode |

Enter (`DAT_004c243c`) is accumulated into the high nibble of input byte
`DAT_004acd1c`; input byte `DAT_004c245a` also contributes to that nibble.
Space (`0x39`, `DAT_004c2459`) and keypad 5 (`0x4c`, `DAT_004c246c`)
contribute to the low fire nibble. The input bytes are counts, so key repeat
can queue multiple scan/fire events. The object behavior consumes at most one
target scan every four ticks **[DECOMP]**.

The direct T-key path in the case-1 body (`DAT_004c2434` at `004a7ed7`) also
calls the circular target scan, but case 1 is a legacy/hybrid body; the normal
vehicle path is caseD. Do not use the case-1 path as the canonical Enter
semantics **[DECOMP]**.

## 2. Enter target cycling - canonical caseD path

When `(mission_tick & 3) == 0` and the high nibble of
`DAT_0046ed84[obj*8]` is nonzero, caseD:

1. subtracts `0x10` from that byte, consuming exactly one queued scan;
2. sets target mask byte `DAT_0044fe60 = 0xe0`;
3. dispatches on targeting mode bits in `DAT_0046ed87[obj*8]`:

```text
if bit 0x40 set:
    target_memory_cycle(004ae1a8)
    if no memory target is produced:
        ai_target_memory_scan(004ae26e)
        target_memory_cycle(004ae1a8)
elif bit 0x80 set:
    target_scan_acquire(004500a0)       # TM priority
else:
    target_scan_next_in_fov(004503bb)   # TM heading/circular
```

Memory mode wins if bits `0x40` and `0x80` are both set **[DECOMP]**.

After a successful scan the object’s live position is copied into the
target-tracking triple `DAT_004aa6e0/708/730[obj]` and the tracking-valid byte
`DAT_004aa7bc[obj]` is set to 1 **[DECOMP]**.

## 3. Common scan geometry and validity

The scan routines share the same basic geometry, with small signed-boundary
differences visible in decompile that should be byte-preserved rather than
“cleaned up”.

### Validity mask

The canonical Enter path uses mask `0xe0`. Candidate acceptance is:

```text
(object_flags[candidate] & 0xe0) != 0
```

This is an intersection test, not a requirement that all three bits are set.
There is no explicit hitpoint test in the circular scan. Death/inactivity must
normally be represented through the object flags; do not add an independent hp
test when reimplementing the scan **[DECOMP]**.

Relevant flag bits are:

| bit | meaning |
|---:|---|
| `0x80` | good-team object / bad-team target |
| `0x40` | bad-team object / good-team target |
| `0x20` | high-priority target |

These bits are static template data copied from type record `+0xad` at spawn
(`mov dl,[ebx+0xad]; mov [edi+0x4452e0],dl` at `00437191`) **[BYTES]**, with
mission placement able to OR team bits `0xc0` for collidable objects
**[DECOMP]**. No system writes visibility into them per tick; visibility is
a transient scan-time predicate. Vehicle death control state clears bits
`0xe0` with `and byte [edi+0x4452e0],0x1f` at `004aabfe` **[BYTES]**, which
is why scanners need no independent hp test. See
`visibility-targeting-spec.md` §1 for the full bit semantics.

### Range limit

Each candidate carries its own detection radius `DAT_00469580[candidate]`,
computed at spawn from the type visibility radius:

```text
radius = type_visibility_radius * 0x50 + 0x855534
clamp radius to [0x59953ef, 0x125bfb69]
if flags & 0x20: radius += 0x1b154e9
```

The arithmetic and stored radius are unsigned 32-bit dword operations. The
spawn-time value is not recomputed when destruction replaces the type record.

A candidate must satisfy both component prechecks and the oracle octagonal
horizontal distance test **[DECOMP]**:

```text
dx = target.x - observer.x
dz = observer.z - target.z      # sign orientation as used by the scan
ax = pseudoabs32(dx); az = pseudoabs32(dz)
ax < radius
az < radius
max(ax,az) + ((min(ax,az) >> 4) * 5) < radius
```

`pseudoabs32(v) = signbits(v) XOR v` with no following subtraction - exact
`v` for nonnegative inputs and `abs(v)-1` for negative inputs. All compares
are unsigned dwords **[BYTES]**.

`line_of_sight_check` also contains a hard horizontal cutoff at
`0x1a094ed3`, but the detection-radius upper clamp `0x125bfb69` is lower, so
the hard cutoff is normally redundant for ordinary scan candidates
**[DECOMP]**.

### Aperture / FOV

The observer yaw indexes the 512-entry sine/cosine tables with `yaw >> 0x17`.
Candidate offsets are rotated into forward/lateral form using the oracle
high-dword fixed-point multiplies. In `target_scan_next_in_fov` the byte
instruction order at 0045045c–004504b6 uses `dx = target.x - observer.x`
and the reversed z difference `observer.z - target.z`; with table cosine
`c` and sine `s`, the exact signed forms are **[BYTES]**:

```text
forward = c*(observer.z-target.z) - s*(target.x-observer.x)
        = -dz*c - dx*s        where dz/dx are target-minus-observer
lateral = c*(target.x-observer.x) + s*(observer.z-target.z)
        = dx*c - dz*s
```

Thus yaw zero scans toward negative world z, matching the object visibility
and terrain-camera basis. **The scan routines do not share one aperture**
**[BYTES]**:

| routine | lateral compare | horizontal half-angle | vertical tolerance |
|---|---|---|---|
| circular scan `004503bb` | lateral explicitly doubled at `004504b8` | ±26.565° | `pa(dy) >> 2 <= forward` |
| nearest kernel `0045052b` | lateral undoubled | ±45° | `pa(dy) >> 2 <= forward` |
| memory scan `004ae26e` | lateral undoubled | ±45° | none |

For the circular scan the effective horizontal aperture is **[BYTES]**:

```text
forward >= 0 as signed (negative rejected; equality passes)
2*lateral <= forward
-2*lateral <= forward
```

That is approximately ±26.565° either side of the nose, a total cone of about
53.13°. The vertical tolerance for the circular and nearest scans is:

```text
pseudoabs32(target.y - observer.y) >> 2 <= forward   ; unsigned compare
```

equivalent approximately to `abs(dy) <= 4 * forward`, subject to the exact
shift/sign boundaries in the original comparisons. The memory scan has no
vertical-tolerance test; altitude affects only the terrain LOS ray
**[BYTES]**.

### Line of sight

`line_of_sight_check` `004506e7` is terrain-only. It does not test object
occlusion. Endpoint heights are adjusted by type-record vertical extent field
`type+0x9c` at both ends (observer `y + type+0x9c`, target `y + type+0x9c`).
The x/z/y deltas are repeatedly halved with `(d+1) sar 1` - count doubling
each time - until both horizontal steps are within the signed inclusive range
`[-0x63018c,+0x63018c]`; y does not participate in the stopping test.
Positions are scaled by 8, x/z are biased by `+0x200000` (cell-center sample
lattice), and exactly `2^n - 1` interior points are sampled - endpoints are
not. Each sample computes
`cell = ((z>>22)<<10) | (x>>22)` and blocks when
`(heightfield_dword[cell] & 0xffffff00) > y_scaled` signed **[BYTES]**. The
heightfield base is the runtime terrain pointer `DAT_004291c4` copied by
self-modifying patch routine `004a8aba` into the displacement at `004507e2`;
the `0x7fffffff` immediate in the decompile is the pre-patch placeholder
**[BYTES]**. See `visibility-targeting-spec.md` §5 for the full pipeline.

## 4. TM heading scan - `target_scan_next_in_fov` `004503bb`

This is the default mode when both TM mode bits `0x40` and `0x80` are clear.

Exact ordering **[DECOMP]**:

- scan object slots circularly, beginning at `current_target + 1`;
- if the current target is outside the object table, begin at slot 0;
- wrap from `0x7ff` to 0;
- stop before the original current slot - the scan does not simply reacquire
  the current target at the end of a full revolution;
- the first candidate passing mask, range, FOV, vertical-tolerance, and LOS
  tests wins;
- if none passes, current target becomes `-1`.

There is no nearest-object or priority ordering in this mode. Object-table
order is the ordering. The scan skips the observer itself but does not use
the previous-target skip list **[BYTES]**.

On a successful lock the scanner also:

```text
DAT_00462188[unit(observer)] = 1
set bit unit(target) in the 64-bit relational row
DAT_004621c8[unit(observer)]
```

These are sticky unit-awareness/engagement records, not per-frame visibility
state **[DECOMP]**.

## 5. TM priority scan - `target_scan_acquire` `004500a0`

TM priority mode uses `target_scan_nearest_in_fov` `0045052b` twice
**[DECOMP]**:

```text
if observer flags & 0x40:
    enemy_mask = 0x80
else:
    enemy_mask = 0x40

pass 1:
    mask = enemy_mask | 0x2000   # high-priority-only modifier
pass 2, only if pass 1 failed:
    mask = enemy_mask
```

The `0x2000` mask modifier makes `target_scan_nearest_in_fov` reject candidates
whose object flags lack bit `0x20` **[DECOMP]**.

The nearest scan iterates object slots 0–`0x7ff` upward and keeps the best
passing candidate. The ordering metric is the forward projected distance.
Before computing the projection the kernel rejects a candidate whose unsigned
octagonal horizontal range exceeds the current best forward key; because a
valid forward projection is bounded by the horizontal range in normal
geometry this is a pruning optimization rather than a separate semantic
filter **[BYTES+INFER]**. There is no explicit tie comparison after LOS: a
later passing candidate can overwrite the stored best when exact boundary/tie
arithmetic permits it **[BYTES+OPEN for rare fixed-point tie cases]**.
Implementation should preserve the original comparisons rather than
substituting Euclidean distance.

This scan skips:

- the observer itself;
- the observer’s current target;
- the observer’s previous target `DAT_0048cd80[observer]`.

`target_scan_acquire` saves the old current target before scanning and copies
it to the previous-target slot after a successful acquisition. If both passes
fail, both current and previous targets are cleared to `-1` **[DECOMP]**.
Consequently repeated priority cycling avoids immediate A/B oscillation where
possible.

## 6. TM mode keys Q/O/P

The persistent TM state is held in bits `0xc0` of input/control byte
`DAT_004acd21`, copied to `DAT_0046ed87[obj*8]`. The key logic in
`player_input_mapper` is exact **[DECOMP]**:

| key | effect on state bits |
|---|---|
| O (`0x18`) | clear both `0x40` and `0x80` - TM heading/circular scan |
| P (`0x19`) | set `0x80`, clear `0x40` - TM priority scan |
| Q (`0x10`) | if `0x40` is clear, toggle `0x80`; then clear `0x40` |
| Tab (`0x0f`) | set `0x40`; without Ctrl/Alt also set one-shot bit `0x20` |

Let state bits be written `(memory,priority)`. Q has these transitions:

```text
(0,0) -> (0,1)    heading -> priority
(0,1) -> (0,0)    priority -> heading
(1,0) -> (0,0)    memory-only -> heading
(1,1) -> (0,1)    memory+priority -> priority
```

Tab does not clear an already-set priority bit; it merely sets the memory bit,
and memory mode takes precedence while both are set. Thus Q is not a clean
three-state cycle in implementation, even if described that way in player
documentation **[DECOMP]**.

## 7. TM-HOLD / memory mode - Tab

Plain Tab sets persistent bit `0x40`. If neither Ctrl nor Alt is pressed, it
also sets one-shot bit `0x20` in the same control byte **[DECOMP]**.

At the end of the object-targeting update, bit `0x20` is consumed:

```text
clear bit 0x20
ai_target_memory_scan(004ae26e)
target_memory_cycle(004ae1a8)
```

Thus plain Tab both enters memory mode and immediately rebuilds/cycles target
memory. Ctrl/Alt-modified Tab still sets the persistent memory bit but does
not request the immediate rebuild through bit `0x20` **[DECOMP]**.

While bit `0x40` remains set:

- target-memory maintenance runs on the every-16-tick cadence;
- target steering/HUD tracking uses the active memory slot’s memorized
  position rather than unconditionally using the live object position;
- Enter cycles memory slots rather than performing a fresh world scan;
- the HUD weapon/status display exposes the valid-memory count.

## 8. Target memory - exact slot structure

The fn-db wording implying twelve memory slots is wrong. There are **six
memory slots per memory-capable object**. The apparent twelve initialized
entries are six parallel object-id entries plus six parallel sort-weight
entries **[DECOMP]**.

Only object slots 0–9 are intended owners. Tables are interleaved with a
ten-owner stride. For owner `o` and memory slot `s` (`0..5`), the logical index
is:

```text
m = o + 10*s
```

Important arrays **[DECOMP]**:

| address family | meaning |
|---|---|
| `DAT_004adf8c + m*4` | memorized target object id, `-1` empty |
| `DAT_004ae07c + m*4` | insertion-sort weighted distance |
| `DAT_004adbcc/004adcbc/004addac + m*4` | memorized x/z/y position triple |
| `DAT_004ade9c + m*4` family | memorized target type pointer copy |
| `DAT_004ae16c + m` family | per-slot validity byte; stride 10 bytes |
| `DAT_004adb14 + o*4` | valid memory count |
| `DAT_004adb7c + o*4` | cycle cursor |
| `DAT_004adba4 + o*4` | active memory-table index |
| `DAT_004adb40 + o*4` | small countdown used by memory/HUD presentation, not target retention |

### Initial memory scan - `004ae26e`

`ai_target_memory_scan` clears all six ids and weights, scans all object slots
0–`0x7ff`, and considers only candidates with:

```text
flags & 0x40 != 0
```

This bit is hard-coded; it is not symmetrically recomputed from the observer’s
team in the memory scan **[BYTES]**.

Candidates must pass the per-candidate radius test, the undoubled ±45°
forward cone (no vertical-tolerance test), and terrain LOS **[BYTES]**. The
sort key is the forward projected distance. If the candidate lacks
high-priority bit `0x20`, the scan adds unsigned penalty `0xa6aa810` to that
key **[BYTES]**.

The scan insertion-sorts at most six targets by ascending unsigned weighted
forward key; empty weight slots initialize to `0xffffffff` because `-1` is
stored in them **[BYTES]**. After scanning, live object positions and type
pointers are copied once into the memory arrays for every nonempty slot and
`DAT_004adb14` counts non-empty slots. The memory scan also sets the scanning
unit’s state byte and relational awareness bits.

### Memory update - `004ae622`

Memory maintenance runs when the object has memory mode/capability bit `0x40`
and the effective cadence reaches every 16 ticks. For each occupied slot
**[DECOMP]**:

1. if hitpoints `< 1`, drop the slot;
2. if `(flags & 0xe0) == 0`, drop the slot;
3. otherwise rerun terrain LOS;
4. if LOS is clear, refresh the memorized x/z/y position and set that slot’s
   validity byte to 1;
5. if LOS is blocked, set the validity byte to 0 but retain the object id and
   old position.

There is no age-based decay and no timeout that erases stale memories. A
target invisible for an arbitrary length of time remains memorized until it
dies or its target-validity bits clear **[DECOMP]**.

`DAT_004adb40` is initialized to 6 and decremented to zero by the update. It
is consulted by HUD memory-label drawing, but it is not a memory-retention
or decay timer **[DECOMP]**.

### Memory cycling - `004ae1a8`

The cursor starts at logical index `owner`, advances by 10 for each slot, and
wraps to `owner` after passing index `0x3b`. Up to six probes are made
**[DECOMP]**.

- Empty slots (`id < 0`) are skipped.
- The first non-empty slot becomes the active slot and its object id becomes
  current target.
- The cursor is advanced past that slot for the next cycle.
- The per-slot visibility byte is not part of the skip test; a stale memory
  can be selected.
- If all six slots are empty, current target becomes `-1`.

## 9. Break target lock - Backspace

Backspace (`DAT_004c242e`) sets one-shot bit `0x10` in the packed target byte.
CaseD consumes it as follows **[DECOMP]**:

```text
clear bit 0x10
if current target exists:
    if memory mode bit 0x40 is set and active memory slot is occupied:
        active memory slot id = -1
        valid memory count -= 1
    current target = -1
```

The canonical path does not clear the target object’s flags and does not clear
previous-target slot `DAT_0048cd80`.

The legacy case-1 body has a separate direct Backspace path that writes zero
to the target object’s flags before clearing the current target. That write is
real in that body but is not the canonical packed-control semantics and should
not be copied into the normal implementation **[DECOMP]**.

## 10. Waypoint positions, capture, and trigger visibility

### Waypoint data

`mission_parse_waypoints` `00460946` stores x/z positions in parallel arrays
`DAT_0045ffb0` and `DAT_00460330`. Script coordinates are shifted left by
`0x13`, so one script/terrain-cell unit is `0x80000` object-position units
**[DECOMP]**.

The player route occupies the first population, indexed from 0, with count in
`DAT_00460790`. NPC waypoint groups use ten-position blocks. Up to ten points
per group are accepted.

`DAT_004606b0[index]` is a next-waypoint link byte, initialized to `-1`. At
the end of parsing, the final populated waypoint in each ten-point group is
linked back to the first index of that group. Intermediate entries remain
`-1` **[DECOMP]**.

### Exact capture test

Waypoint progression is a side effect of the shared awareness scan in the
vehicle behavior body. When the scan compares the object with waypoint index
`i`, it computes horizontal octagonal distance through helper `00453c63` and
tests **[DECOMP+BYTES]**:

```text
octagonal_horizontal_distance < 0x42aa9a1
```

No altitude test, FOV test, line-of-sight test, or object-validity test is
part of waypoint capture.

The byte-level tail of `00453c63` forms the magnitude as:

```text
ecx = 2 * (max(abs(dx)/2, abs(dz)/2)
           + 5 * (min(abs(dx)/2, abs(dz)/2) >> 4))
```

which is the oracle’s octagonal approximation, effectively
`max + 5/16*min` in unhalved object-position units with integer-shift
rounding **[BYTES]**.

The raw capture radius is:

```text
0x42aa9a1 = 69,904,801 object-position units
           ≈ 133.333 terrain cells of 0x80000 units
```

No conversion to feet is byte-established. Reimplementation should compare in
object-position units or exact terrain-cell units **[BYTES]**.

### Progression rule

If the object’s current waypoint index `DAT_004aa320[obj]` equals the scanned
index `i` and the range test passes, then **[DECOMP]**:

```text
if link[i] != -1:
    current_waypoint = link[i]
else:
    current_waypoint = i + 1
```

The scan is inside the every-8-tick targeting block and further requires
`(tick & 0x31) == 0`. Combined with the outer `(tick & 7) == 0`, the effective
condition is:

```text
(tick & 0x37) == 0
```

Within a 64-tick period this occurs at ticks 0 and 8 - alternating intervals
of 8 and 56 ticks **[DECOMP]**.

The scan proceeds in ascending waypoint-index order. If advancing causes the
new current waypoint to be an index encountered later in the same pass, that
later waypoint can also be captured in the same scan. This is the mechanism by
which multiple waypoints can advance in one scan; it is not an unconditional
while-loop over the route **[DECOMP]**.

The cursor is object-indexed lane state, not part of the clean player-loadout
snapshot. Multiplayer respawn initializer `00437d6a` rewrites control,
loadout, spawn attitude/altitude, and type state but contains no write to
`DAT_004aa320`; a respawned object keeps its pre-death route cursor
while that object index remains bound to the same player lane **[BYTES]**.

### WAYP trigger relationship

The `WAYP` trigger operand pair is compiled as a unit index plus a position
index. Handler `00463fd3` tests the sticky awareness bit indexed by:

```text
(unit_operand << 8) | position_operand
```

The same awareness scan that performs capture sets that bit when the object
bearing the unit code comes within `0x42aa9a1` of the indexed position. Thus
`WAYP` means “this unit has at some time been within the octagonal capture
radius of this position”, not “this is the currently selected waypoint” and
not “currently within radius”. The bit is sticky until mission reset
**[DECOMP]**.

This is the same bit array family used by `SEES`; positions and units share
the position-index namespace described in the trigger-system document.

## 11. W waypoint cycling

W (`DAT_004c2431`) is not a direct one-scan-per-keypress path. The input
mapper consumes at most three queued W counts per input frame and adds
`count * 0x20` into packed byte `DAT_004acd1d`. These are accumulated in bits
`0xe0` of control byte `DAT_0046ed85[obj*8]` **[DECOMP]**.

When `(tick & 3) == 0`, caseD consumes one `0x20` quantum and performs:

```text
current_waypoint += 1
if current_waypoint >= player_waypoint_count:
    current_waypoint = 0
```

There is no backward direction and no immediate modulo constraint other than
the player waypoint count. Manual cycling can select a waypoint out of the
route’s linked order; subsequent capture progression continues from that
manually selected index **[DECOMP]**.

## 12. Wingman availability and team handoff

### Wingman count in the loadout

The mission object loader treats spawn records whose type handler is
`00437c7b` as wingman records. In single-player (`DAT_0040eb48 == 1`) the
handler **[DECOMP]**:

- increments wingman count `DAT_0043622d`;
- stores the spawned object slot in `DAT_0042e1cc`;
- initializes the wingman on terrain with gear deployed;
- gives fixed stores: `0x17` rockets, 6 Stingers, 8 Hellfires;
- records formation/anchor state.

At the end of mission object loading:

```text
DAT_0042e1e4 = DAT_0043622d
```

`DAT_0042e1e4` is the class-5 loadout count tested by weapon selection.
Therefore the wingman count means **the number of wingman spawn objects
initialized for the mission**, not a number of handoff uses. Issuing a
handoff does not decrement it **[DECOMP]**.

Wingman initialization is skipped in multiplayer player-count modes
(`DAT_0040eb48 >= 2`) by the loader’s handler gate. If multiple wingman
records are present, `DAT_0042e1cc` is overwritten by each initialization;
whether the design intends a single operative wingman or multiple concurrent
wingmen remains **[OPEN]**.

### N selection

N is scan code `0x31`, count byte `DAT_004c2451`. The input mapper selects
weapon/class 5 only when `DAT_0042e1e4 != 0`. Cyclic weapon selection uses the
same count table, so a mission without wingmen skips class 5 **[DECOMP]**.

### Team handoff trigger

When the fire count is consumed while class 5 is selected, caseD executes the
team-handoff branch rather than spawning ordnance **[DECOMP]**:

```text
t = current_target
if t >= 0
and t != DAT_004a7d80             # not same as previous handed-off target
and t != DAT_0042e1cc             # not the wingman object
and hitpoints[DAT_0042e1cc] > 0
and DAT_004ac9f0 == 0:
    DAT_004a7d80 = t
    if trigger/radio voice DAT_00460d40 is inactive:
        DAT_004ac9f0 = 0x78
        sound_play(index 0x20, volume parameter 0xc000)
```

Important exact details **[DECOMP]**:

- no wingman count is decremented;
- no projectile or invisible command object is spawned;
- `DAT_004a7d80` is the handed-off target object slot;
- repeating the same target is suppressed by the `t != DAT_004a7d80` test;
- ordering a handoff against the wingman itself is rejected;
- the handoff target assignment occurs even if the radio voice is busy; only
  the acknowledgement sound/cooldown is gated by the trigger-voice scan;
- the direct decompile view shows no write to the wingman’s current target in
  this branch because that consumption occurs in orphaned code absent from the
  original decompile export.

### Orphaned wingman target consumption

Byte scanning reveals references to `DAT_004a7d80` in the unexported code
region `0045c040–0045c520`. The relevant handoff logic begins at `0045c0d4`
and is byte-evident even though Ghidra did not partition it as a function
**[BYTES]**:

```text
esi = DAT_004a7d80
if esi >= 0:
    if esi != current_ai_object:
        current_target[current_ai_object] = esi
    if (object_flags[esi] & 0xe0) == 0:
        DAT_004a7d80 = -1
        current_target[current_ai_object] = -1
```

Thus team handoff is real target control: the wingman/team-mate AI copies the
global handed-off target into its own current-target slot. If the handed-off
object loses all target bits `0xe0`, both the global handoff and local target
are cleared **[BYTES]**.

The remainder of that orphaned region performs LOS checks, steering toward
the current target, threat-selection reactions, and weapon-control state
changes. Its exact type-table binding and complete state machine remain
**[OPEN]** because the region has not yet been resurrected as named Ghidra
functions.

### Wingman order/event channel

Additional byte evidence shows a separate wingman order pipeline **[BYTES +
DECOMP]**:

1. Numeric menu/input handler `004b19ed` accepts digit keys 1–8 and stores
   the digit in `DAT_00449b38` and `DAT_00412636`.
2. `player_input_mapper` converts nonzero `DAT_00449b38` into special control
   command `0xc`, carrying the value in the first control dword.
3. caseD special command `0xc` stores that value in `DAT_00449b3c`.
4. The orphaned wingman/team-mate region consumes `DAT_00449b3c` when
   `(mission_tick & 0xf) == 0`, zeroes it, and writes the value to both:
   - `DAT_0042e1b8` - persistent wingman order/state;
   - `DAT_0042e1bc` - one-shot wingman event id.
5. Trigger `WING` handler `00464001` compares its operand byte with
   `DAT_0042e1bc`; on equality it clears `DAT_0042e1bc` and returns true.
   The event is therefore consume-once.

Mission initialization sets `DAT_0042e1b8 = 1` and `DAT_0042e1bc = 0`
**[DECOMP]**.

The command consumer contains special cases for values 5, 7, and 9 and state
branches for 2, 3, 4, and 6 **[BYTES]**:

- value 5 computes an anchor position relative to the player object using the
  player yaw and sine/cosine tables, storing x/z in `DAT_0042e1b0/b4` -
  formation/rejoin-type anchor behavior;
- value 7 copies the wingman’s current x/z position into `DAT_0042e1b0/b4` -
  hold-current-position anchor behavior;
- value 9 writes zero to the executing object’s hitpoints - a kill-wingman
  path consistent with the embedded “die wingman” cheat strings;
- states 2 and 3 enter different LOS/target-class acceptance branches;
- states 4 and 6 select from the top-three threat-scan result slots
  `DAT_00449b48/4c/50` under priority/validity conditions.

The player-facing names of the numeric orders and the complete rules-of-
engagement meaning of states 1–8 are still **[OPEN]**. The mechanically exact
facts are the numeric channel, persistence in `DAT_0042e1b8`, trigger event
mirror in `DAT_0042e1bc`, and the special/state branches above.

### Team-handoff HUD state

Class-5 weapon-status drawing branches on:

```text
DAT_0043622d < 1
DAT_004a7d80 < 0
otherwise
```

These are the three link states exposed as text by the HUD. The exact mapping
of those branches to the manual’s `Link Ready`, `Link Active`, and
`Not Responding` strings is not byte-resolved because the text pointers are
indirect in the decompile **[DECOMP, label mapping OPEN]**.

## 13. Implementation priorities

A clean-room implementation should reproduce these behaviors in this order:

1. scan-code count bytes and the packed control record, especially Enter as a
   queued high-nibble scan rather than a direct instantaneous scan;
2. the three caseD scan dispatch modes and the exact circular/priority/memory
   differences;
3. six-slot interleaved target memory, stale-memory retention, and Backspace
   memory-slot invalidation;
4. waypoint capture using raw radius `0x42aa9a1` in object-position units,
   linked progression, and the `(tick & 0x37) == 0` cadence;
5. W cycling as a queued bits-`0xe0` command drained one step every four
   ticks;
6. team handoff through global target slot `DAT_004a7d80`, including no use
   count decrement;
7. wingman numeric orders as a separate persistent order/event channel.

## 14. Open items

1. Byte-exact tie/boundary behavior in `target_scan_nearest_in_fov`.
2. Positive type-table binding and full decomposition of orphaned wingman
   region `0045bf90–0045c520`.
3. Player-facing names and complete semantics of wingman order states 1–8.
4. Exact HUD text-pointer mapping for the three team-handoff link states.
5. Multi-wingman semantics when more than one `00437c7b` spawn record exists.
6. Real-world conversion of object-position units to feet; the exact oracle
   capture radius is currently known only in object units/terrain cells.
7. Whether input byte `DAT_004c245a` is intended as Caps Lock directly or as
   a joystick/remapped event in normal installations.
