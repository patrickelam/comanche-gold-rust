# Collision and visibility-volume oracle decode

Confidence tags: **[BYTES]** instruction/byte verified, **[DECOMP]** visible in
Ghidra decompilation, **[FILE]** verified in shipped game data, **[INFER]**
semantic interpretation, **[OPEN]** unresolved.

World positions are signed 32-bit fixed-point object units. Terrain cells are
`0x80000` object units wide. Object index `edi` is the scan subject and `esi`
is the candidate/victim in the custom register convention used by this code.

## 1. Object neighbor scan - `0044fccd` **[BYTES]**

### 1.1 Spatial index and broad phase

`object_xsort_shellsort` (`0044fba8`) builds an ascending x-sorted array of
8-byte `{x key, object index}` entries for objects whose flags contain bit
`0x02` (the `.AI` Collidable bit). It also builds the reverse position seed
array `DAT_0044dba8` and places five guard copies around the ends of the sorted
array. `DAT_00449b70` is the entry count and `DAT_00449b74` the upper padded
scan limit.

The sort is not rebuilt every object tick. `sim_frame_step` tests the
pre-increment mission tick and calls `0044fba8` only when
`DAT_00449b18 & 0xf == 0` **[BYTES]**. The sorted x keys can therefore be up
to fifteen ticks stale. Inside object behavior calls `DAT_00449b14` is the
mission tick XORed with the current object index: `sim_frame_step` XORs the
index into that cell before the behavior call and XORs it back afterward
**[BYTES]**. Cadence tests using `DAT_00449b14` are object-phase staggered;
tests using `DAT_00449b18` are true mission-tick cadences.

`object_neighbor_collision_scan` (`0044fccd`) is not a fixed “five nearest
objects” query. The five-entry offsets visible in the code are padding/seed
adjustments. It:

1. seeds from the one-based rank `DAT_0044dba8[edi]`, preincrements it,
   and uses that raw integer as a zero-based x-key table index in the
   unsigned `subject_x >= table_x` skip loop;
2. adds four after the skip loop. Because ring cursor `c` addresses sorted
   entry `c-5`, the first forward candidate is one sorted position before
   the last key compared by the skip loop; after live-motion drift this is
   not a strict first-greater-than-subject search, and the oracle's extra
   stale lower candidate is part of first-hit order;
3. scans forward through the padded sorted array, then scans backward through
   the lower side;
4. skips the subject and candidates whose object flags lack bit `0x02`;
5. in each direction stops when the x separation exceeds `0x18fff9c`
   (`0x1900000 - 100`, i.e. just under 400.0 fixed-point world units);
6. otherwise invokes `object_collision_cylinder_test` (`0044fda0`).

The x “absolute value” is the oracle's incomplete sign-xor idiom:

```text
pseudoabs(d) = d ^ (d >> 31)       ; arithmetic sign replication
```

For negative `d` this is `-d - 1`, not exactly `-d`. The comparison is the
unsigned/branch form emitted by the original. This one-unit asymmetry is part
of byte-compatible behavior.

Because the array is x-sorted, the x test is a broad-phase window. It is much
larger than normal object radii and is not the collision radius.

### 1.2 First-hit calling convention **[BYTES]**

`0044fda0` normally returns to the scan when the candidate fails. On a hit it
executes a `pop` before `ret`, discarding the intra-scan return address and
returning directly to the caller of `0044fccd`. Therefore:

- the scan terminates on the **first hit encountered**;
- it does not find the nearest victim and does not accumulate a victim list;
- hit order is the scan's forward-then-backward sorted-neighbor order;
- carry set means a hit; carry clear means no hit after the full scan.

This resolves the blast victim-selection question: a blast pulse damages at
most one victim - the first victim returned by this scan.

Useful hit outputs in the custom convention are:

- `esi`: victim object index;
- `edx`: victim type-record pointer;
- `ebp`: subject type-record pointer;
- `ebx`: octagonal horizontal separation used by the narrow phase;
- `ecx`: vertical class - nonzero when the subject is above the victim or takes
  the aircraft top shortcut, zero for the below/side vertical-overlap path;
- `eax`: a vertical separation/intermediate whose exact meaning depends on
  which vertical path was taken.

### 1.3 Narrow phase shape - neither sphere nor box **[BYTES]**

There are two nested tests.

#### Coarse per-object radius cube

Using the per-object radius array `DAT_00445ae0`:

```text
r = radius[esi] + radius[edi]
pass only if pseudoabs(dx) < r
           && pseudoabs(dz) < r
           && pseudoabs(dy) < r
```

All three comparisons are strict. This is an axis-aligned cube prefilter in
object units, but because it can be smaller than the refined model radius it is
part of the effective collision volume, not merely a conservative broad phase.

`DAT_00445ae0` is not the same field as type record `+0x90`. Ordinary spawned
structures/effects commonly copy type `+0xa8` into this array; several weapon
spawn paths override it with hard-coded radii.

#### Refined upright octagonal cylinder

Both type pointers must be nonzero. Let `xabs` and `zabs` be the same
sign-xor pseudoabs values. The horizontal metric is:

```text
hmetric = max(xabs, zabs) + 5 * (min(xabs, zabs) >> 4)
pass if hmetric <= type[esi]+0x90 + type[edi]+0x90   ; unsigned branch
```

This is the standard octagonal approximation to a circle. Since the test is
rotation-invariant in world x/z and the vertical interval is separate, the
refined shape is an upright cylinder with an octagonal horizontal cross-section
- not a sphere, axis-aligned box, oriented bounding box, or mesh test.

Vertical overlap uses signed vertical offsets from the type records:

- `type+0x98`: lower vertical extent, normally negative;
- `type+0x9c`: upper vertical extent, normally positive.

With `dy = y[edi] - y[esi]`:

```text
if dy >= 0:                         ; subject origin above victim origin
    if edi < 10:                    ; aircraft-slot shortcut
        hit, vertical class = 1     ; no type-extent overlap test here
    else:
        hit iff dy + subject_type+0x98 <= victim_type+0x9c
        vertical class = 1
else:                               ; subject below victim
    hit iff dy + subject_type+0x9c >= victim_type+0x98
    vertical class = 0
```

Geometrically the normal non-aircraft tests are bottom/top interval overlap:
the subject's bottom must not be above the victim's top when the subject is
higher, and the subject's top must not be below the victim's bottom when it is
lower. The aircraft shortcut is real: for aircraft slots 0–9 with `dy >= 0`,
the cylinder's vertical part is deferred to the caller. The helicopter behavior
uses this to implement landing gear and object-top contact. Dynamic object
claims scan the flags array beginning at object index 10 (`DAT_004452ea`),
so ordnance and effects do not occupy the aircraft shortcut slots.

The effective object volume is the intersection of the coarse radius cube and
the refined upright octagonal cylinder, with the aircraft vertical exception.

### 1.4 Collision response is caller-owned

The scan and narrow test only detect a hit. They apply no momentum, damage, or
positional correction themselves.

Known responses:

- **Blast pulse** (`LAB_004acbce` through `004aa0ab`): subtracts the explosion
  object's hitpoints-array value from the first victim's hitpoints. There is no
  distance falloff. The scan has no team filtering; every collidable object in
  the volume, friendly or enemy, is eligible. One victim maximum per pulse.
- **ROCK rocket impact**: transfers `rocket_velocity >> 4` per axis to the
  victim's velocity, spawns the type-`0xb` effect through `004a86dc`, then
  removes the rocket through `004aa0fd`.
- **HELL/Sidewinder object impact**: spawns five debris fragments, transfers
  `missile_velocity >> 5` per axis, spawns the effect through `004a86dc`, and
  removes the missile. The associated blast object performs the damage pulses.
- **Helicopter/object impact**: see §4.

## 2. Projectile collision **[BYTES+DECOMP]**

### 2.1 No swept volume

Projectile collision is endpoint-only. There is no segment sweep, midpoint
sample, continuous collision test, or proximity fuze in ROCK/BULL. The correct
implementation must not use the current reimplementation's endpoint-plus-
midpoint approximation.

The ordering is even more quantized than “test the new endpoint”:

1. at the start of selected ages the object scan uses the projectile's current
   stored position;
2. the tick then forms `newpos = pos + velocity` only for the terrain test and
   possible integration;
3. if still airborne, `newpos` is stored;
4. if terrain is hit, the additional object scan runs before the new position
   is stored, so it still scans the old stored position.

Thus there is no test at intermediate points and normally no test exactly at
the terrain-interpolated impact point either.

### 2.2 Scan cadence and owner rule

| Projectile | Object-scan cadence | Terrain test | Owner rule |
|---|---:|---:|---|
| BULL/cannon tracer `004a8d19` | even ages (`age & 1 == 0`) | every tick | hit ignored if victim index equals owner link `DAT_0049ed80[edi]` |
| ROCK rocket `004a9ab5` | ages with `age & 3 == 0` | every tick | same owner-link exclusion |
| Stinger-family tick `004a8f0e` | ages with `age & 3 == 0` | every tick | owner-link exclusion |
| HELL `004a92eb` and Sidewinder `004a96f5` | even ages | every tick | owner-link/target-specific guards in guidance path |

The owner exclusion is an object-index equality check, not a team or alliance
check.

### 2.3 Projectile radius values

Normal in-flight projectile/object collision uses the same `0044fccd` scan and
the cylinder intersection described in §1. The projectile's coarse radius is
its `DAT_00445ae0` entry:

| Spawn path | Coarse radius | Fixed-point value |
|---|---:|---:|
| cannon tracer/BULL | `0xaaaa8` | 10.6666259765625 |
| ROCK rocket | `0xaaaa8` | 10.6666259765625 |
| generic missile spawn `004a846d` - Stinger/Hellfire/Sidewinder | `0xffffc` | 15.99993896484375 |

These are not damage radii. They feed the strict x/y/z cube prefilter. The
refined horizontal radius is the sum of the two type-record `+0x90` values,
and vertical overlap uses both types' `+0x98/+0x9c` intervals. The projectile's
model-derived type extents therefore matter as well as the hard-coded spawn
radius.

The byte-extracted first-part type geometry used by that refined test is
**[FILE]**:

| Projectile type | Model | type+0x90 horizontal radius | type+0x98 lower | type+0x9c upper |
|---|---|---:|---:|---:|
| cannon tracer/BULL | `BULLET.3DO` | 251279 | -16642 | 9902 |
| ROCK rocket, fixed type 5 | `ROCK_H.3DO` | 429706 | -21568 | 23785 |
| Stinger, dynamic type 1 | `STNG_H.3DO` | 412847 | -35078 | 35426 |
| Hellfire/Sidewinder, dynamic type 6 | `HELL_H.3DO` | 914952 | -57240 | 57715 |

The large horizontal radii are not visual body widths. They come from the
binder's rotation-invariant `max(|xmin|, xmax, |ymin|, ymax)` first-part
extent, so ordnance length participates in the upright collision cylinder.
The vertical extents remain the small signed z offsets above. Consequently a
Hellfire endpoint as much as 57240 object units above a victim's upper extent
still overlaps that victim, but the older approximation of a symmetric ±2 ft
projectile body is not byte-correct.

On a terrain impact, ROCK/BULL/Stinger repeat `0044fccd` at the old stored
position. HELL and Sidewinder instead call the expanded scan `0044fe64` before
choosing the object-impact path. The same helper is the WING move routine's
per-decision obstruction scan; only the caller response differs. Its predicate
`0044ff35` is a simpler cube:

```text
r = 3 * radius[edi] + radius[esi]
hit iff pseudoabs(dx) < r && pseudoabs(dz) < r && pseudoabs(dy) < r
```

The full scan is byte-pinned at `0044fe64`, with the x-index builder at
`0044fba8`:

- the builder walks object slots in ascending order and inserts only objects
  whose flag byte has bit `0x02` set. Each table entry is the object's raw x
  dword plus its slot index. The entries are shell-sorted by the unsigned x
  key with gap sequence `..., 40, 13, 4, 1`; equal x keys have no secondary
  object-index ordering. A second array records each slot's one-based sorted
  rank. The first five sorted entries are copied after the table. The low
  guard before the table is copied from ring cursors `count-1..count+3` -
  sorted entries `count-6..count-2` for ordinary counts - so the backward
  wrap does not revisit the five highest-x entries already covered by the
  forward pass.
- The scan starts from the subject slot's one-based rank. After the
  preincrement it uses that raw integer as a zero-based x-key table index in
  the unsigned `subject_x >= table_x` skip loop, then adds four. Ring cursor
  `c` addresses sorted entry `c-5`, so the first forward candidate is one
  sorted position before the last key compared by the skip loop - normally
  the first sorted entry after the subject, but not a strict
  first-greater-than-live-subject search after table-stale motion. It scans
  forward through cursor `count+9`, then restarts one cursor below the same
  seed and scans backward through cursor zero. The backward seed therefore
  tests the subject's own entry first and skips it by slot-index equality
  before reaching lower-x neighbors.
- Table keys are the positions captured when the index was built, but every
  candidate test rereads the object's live flag and x/z/altitude lanes. A
  candidate whose live flags no longer have bit `0x02` is skipped. There is
  no behavior-class, ordnance, effect, team, or player exclusion.
- In either direction the live victim-minus-subject x delta is folded with
  the sign-xor pseudoabs and compared as an unsigned dword against
  `0x018fff9c`; a value strictly greater than that bound terminates only
  the current scan direction.
- The hit cube is strict. Its x/z deltas are victim-minus-subject, while
  its y delta is subject-minus-victim; all use the same sign-xor pseudoabs.
  A hit returns immediately with the victim slot in `ESI` and carry set,
  so scan order is visible when several objects overlap.

It does not use type `+0x90/+0x98/+0x9c`. For a generic missile radius near
16.0 this makes the projectile's contribution to the terminal cube nearly
48.0 fixed-point units plus the victim radius. This expanded terminal check is
still endpoint/stored-position only, not a swept or proximity-fuzed volume.

## 3. Terrain collision exactness for objects **[BYTES]**

Projectile and many object/terrain contact tests use a direct cell reader, not
the bilinear terrain sampler and not the render raycaster. The exact sequence
visible in ROCK and the helicopter collision blocks is:

```text
ix = ((x + 0x40000) >> 0x11) & 0xffc
iz = ((z + 0x40000) >> 7)    & 0x3ff000
raw = heightmap_dword[ix + iz]
h   = (raw & 0xffffff00) >>> 3       ; xor al,al then logical shr eax,3
airborne iff h < y                   ; signed comparison
```

The shifts already include the dword-index scaling; the underlying terrain cell
is `0x80000` object units wide. Adding `0x40000` samples a half-cell-centered
nearest cell. The low byte of the terrain dword is discarded before scaling.
The formula is bit-exactly `(raw & 0xffffff00) >>> 3`; the often-used algebra
`(raw >> 8) * 0x20` agrees for ordinary terrain heights but is not the exact
wrapping instruction sequence for extreme dword values.

Consequences:

- the collision heightfield is piecewise constant over terrain cells;
- there is no bilinear interpolation in the impact test;
- only the object/projectile centre position is tested unless the particular
  behavior separately probes offsets or applies a type underside offset;
- fast projectiles can cross a terrain ridge between ticks because only the
  endpoint position is tested;
- terrain byte/attribute lanes can still be inspected separately by callers,
  notably the `>= 0xf0` water/unlandable checks in vehicle/player paths.

`ground_contact_align` (`004a82f1`) is different: it calls the bilinear sampler
`0042caf6` at four probe points to compute slope-aligned attitude and resting
height. That smoothing is part of the response after contact, not the primary
collision predicate.

The voxel renderer marches heightmap pyramid/mip images per screen column and
has its own scaling and patching. Therefore collision terrain is neither
render-pixel exact nor bilinear exact. Visual intersections can differ from
collision outcomes at steep slopes, mip transitions, and cell boundaries.

## 4. Helicopter/world and helicopter/object collision **[BYTES+DECOMP]**

### 4.1 Terrain contact and damage

The full player/helicopter behavior (`caseD` in `004aaaef`) samples terrain at
the centre and at probe points using the direct reader. Contact response can
align the aircraft to terrain, damp or halve horizontal velocity, generate
noise, damage systems, and kill the object.

The central landing-impact energy calculation is:

```text
impact = vy + DAT_004a7dd8 + instantaneous_lift
if impact < 0:
    vy = 0
    allowance = 0xc71c if gear channel >= 0x50000000 else 0x3333
    if impact + allowance < 0:
        hull_delta = ((impact + allowance) >> 8) - 1
        hull += hull_delta
        gear/system health += hull_delta >> 1
```

`DAT_004a7dd8` is `-1552`. Probe contact has additional cadenced damage and
system side effects; the flight-model specification contains the full force
model. The key collision fact is that ground contact is not a harmless clamp
in the full helicopter behavior.

### 4.2 Buildings are objects, not terrain

Buildings, hangars, ships and other structures participate through the object
scan. There is no polygon-level building collision and no special collision
mesh. Their effective shape is the radius-cube/octagonal-cylinder intersection
derived from the first 3DO part as described in §§1 and 6.

The helicopter-specific positive-vertical hit path computes object-top
clearance using the victim upper extent and the helicopter gear/underside
offset `DAT_004aa348[edi]`. For the aircraft-slot shortcut the scan leaves
`eax = dy`; caseD subtracts victim type `+0x9c`, stores a nonnegative value in
`DAT_004aa640[edi]`, then adds `DAT_004aa348[edi]` and takes the
pre-contact/overflight branch if the result is strictly positive **[BYTES]**.
Equivalently, contact is deferred while the gear underside is strictly above
the victim's top plane.

For a Landable victim with control byte 6 bit `0x40` active and type `+0x90`
greater than `0x3ffff`, that overflight branch also writes landing-cue state
**[BYTES]**: `DAT_004aa7b2=1`, the scan's octagonal distance into
`DAT_004aa780`, and `type+0x90-0x3ffff` into `DAT_004aa758`. The same inner
branch applies the sign-xor centreing correction to the helicopter position:

```text
xstep = ((victim_x - player_x) sar 31) xor 0x1111
zstep = ((victim_z - player_z) sar 31) xor 0x1111
player_x += xstep; player_z += zstep
```

Because the sign-xor idiom is asymmetric, a positive or zero delta steps by
`+0x1111`, while a negative delta steps by `-0x1112`.

If the underside is at or below victim type `+0x9c`, a victim marked Landable
(object flags bit `0x08`) and sufficiently inside the victim's horizontal
radius seats the helicopter. The emitted test is the scan's octagonal distance
plus `0x3ffff`, unsigned-compared inclusively against victim type `+0x90`
**[BYTES]**. There is no additional “near the deck” tolerance: once the
underside crosses the top plane, the horizontal inset test alone distinguishes
the seating branch from the side-impact branch.

The seating response is exact and narrower than a generic “copy attitude and
velocity” description **[BYTES]**:

```text
player_alt   = victim_alt + victim_type+0x9c - player_gear_offset
player_roll  = victim_roll
player_pitch = victim_pitch + 0xfd27d280     ; wrapping subtract 0x02d82d80
player_yaw  -= victim_yaw_rate               ; DAT_00488d80[victim]
player_vx    = victim_vx
player_vz    = victim_vz
```

No horizontal position copy and no vertical-velocity copy occur in this block.
Control then enters the normal landing-impact block at `004ac21d`, so vertical
velocity is recomputed/clamped by the ground-contact path.

Ordering is load-bearing **[BYTES]**: the scan and the seating writes run
inside caseD *before* the §9.9 force application and position integration.
Consequently a tick whose collective lift turns vertical velocity positive
integrates upward past the deck in that same tick, the next scan reads the
underside strictly above the victim top plane, and the seating branch no
longer fires - positive lift breaks the contact within a tick or two of
exceeding gravity. A reimplementation that applies the seating writes after
position integration must treat the altitude write as an upward-only floor
clamp rather than a hard pin: clamping reproduces the oracle end-of-tick
state (integration starts from the same entry lanes either way), while a
hard pin reseats the integrated altitude every tick and strands the
helicopter on the deck permanently.

While seated, the resupply cascade runs only when
`(DAT_00449b14 & 7) == 0`; this is the object-phase-staggered tick described
in §1.1 **[BYTES]**. The victim type-record object-class byte `+0xac` must be
6. At most one weapon family is serviced per eligible tick, in priority order:

1. cannon dword store `DAT_004a0d80`: `+10`, clamped to dword cap
   `DAT_0042e1d0`;
2. rocket byte store `DAT_004a3d80`: `+2`, byte-wrapped then clamped to the
   low byte of `DAT_0042e1d4`;
3. Stinger byte store `DAT_004a4d80`: `+1` when below the low byte of
   `DAT_0042e1d8`;
4. Hellfire byte store `DAT_004a4580`: `+1` when below the low byte of
   `DAT_0042e1dc`;
5. Sidewinder byte store `DAT_004a5d80`: `+1` when below the low byte of
   `DAT_0042e1e8`.

Artillery and wingmen are not serviced. A service that accepts one of those
families plays packed sound value `ax=0xe05`; if all are full no sound occurs
**[BYTES]**.

If the victim is not Landable, or the contact is outside that horizontal top
region, the collision follows the crash/side-impact path. Since the type flags
come from `.AI` data, “landable building” is data-dependent rather than a
building category rule.

`PAD.AI` and `HELOPAD.AI` - the FARP deck pieces - both specify Collidable
`1` and Landable `1` **[FILE]**, as do the `BLDG1/3/4`, `GITMO1`–`GITMO5`,
`DOCKEND`, `DOCKPIEC`, `FLATCAR`/`FLATCAR0`, `RIG2`, and `C5M3-1/2` types.

Shipped hangar data answers the practical question: `HANGAR_D.AI`,
`HANGAR_G.AI`, `HANGAR2.AI`, `HANGAR2G.AI`, and `HANGAR2S.AI` all specify
Collidable `1` and Landable `0` **[FILE]**. The helicopter can therefore crash
into the hangar; it is not automatically a safe landing surface. Some other
structures, for example `BLDG3.AI`, do specify Landable `1` **[FILE]**.

### 4.3 Player damage and momentum from object impact

After the scan hit, the helicopter path calls the byte-exact vector-angle
helper `00453c63`; it does not use a separate binary-search atan2. The input
order is **[BYTES]**:

```text
eax = z[player] - z[victim]
ecx = x[player] - x[victim]
call 00453c63
; eax = collision bearing, ecx = cheap horizontal magnitude
```

`00453c63` first arithmetic-halves both inputs. In its ordinary non-overflow
path the magnitude left in `ecx` is:

```text
minor/major = pseudoabs magnitudes of the halved x/z inputs
magnitude = 2 * (major + 5 * (minor >> 4))
```

This is close to, but not bit-identical with, the scan's unhalved octagonal
metric because the inputs lose their low bit before the approximation. The
contact is rejected when `radius[victim] + radius[player] - magnitude` borrows;
equality is accepted. On acceptance:

```text
pen = radius[victim] + radius[player] - magnitude
table_index = bearing >>> 0x17
```

The penetration is **not** unconditionally doubled. Doubling occurs only
inside a damage pulse. The exact impulse tail is **[BYTES]**:

```text
if pen >= radius[victim] >>> 1 && (DAT_00449b18 & 3) == 0:
    ; damage pulse, see below
    pen *= 2

impulse = pen >>> 10                      ; logical shr eax,0xa
vx[player] += hi32s(impulse * sin_table[table_index])
vz[player] += hi32s(impulse * cos_table[table_index])
```

The multiplies are raw `imul` high-dword uses. They are not the doubled
`fmul31` primitive used elsewhere in the flight model, so the effective push
is half of an implementation that applies `fmul31` here. There is no vertical
impulse in this block.

The damage pulse itself is fixed and cadenced **[BYTES]**:

- shallow contacts (`pen < radius[victim] >>> 1`) still receive the undoubled
  impulse but skip damage;
- damage requires true mission tick `(DAT_00449b18 & 3) == 0`, not the
  object-XORed `DAT_00449b14` phase value;
- packed sound value `ax=0x2703` is played;
- `DAT_004aa500[player]` is reduced by the scan's vertical class (the
  preserved `ecx` value, 0 or 1), not by distance;
- `DAT_0049cd80[player] = 1`, byte `DAT_004aa816[player] = 1`, and yaw-rate
  slot `DAT_00488d80[player] = 0x1000000` are written;
- player hull is reduced by exactly 2; if the resulting hull is zero or
  negative, `DAT_0049ed80[player]` is set to the player slot itself;
- the victim is damaged through `004aa0ab` after temporarily writing 2 into
  the player's hitpoints field; the player's original hitpoints are restored
  afterward.

Thus object collision damage is fixed and cadence/threshold based, not a
continuous function of closing speed. Speed enters indirectly only through how
deeply the aircraft penetrates before the next scanned tick.

## 5. Line-of-sight check - `004506e7` **[BYTES]**

### 5.1 Range precheck `00450690`

The LOS helper first performs a horizontal range check using the target-side
radius in `DAT_00469580[esi]`:

```text
dx = pseudoabs(x[esi] - x[edi])
dz = pseudoabs(z[esi] - z[edi])
oct = max(dx,dz) + 5 * (min(dx,dz) >> 4)
fail if dx >= radius || dz >= radius || oct >= radius
fail if oct >= 0x1a094ed3
```

Carry set means out of range/blocked; carry clear allows the ray march.

### 5.2 Endpoint heights

Let observer be `edi` and target `esi`. Both endpoints are raised by their
type-record upper vertical extent `+0x9c` when the type pointer is nonzero:

```text
observer_endpoint_y = y[edi] + type[edi]+0x9c
target_endpoint_y   = y[esi] + type[esi]+0x9c
```

Object occlusion is never tested. LOS is terrain-only.

### 5.3 Adaptive ray steps

The initial deltas are target minus observer, including the endpoint-height
correction. The halving loop is exact:

```text
count = 1
repeat:
    dx = (dx + 1) sar 1
    dz = (dz + 1) sar 1
    dy = (dy + 1) sar 1
    count *= 2
while dx > 0x63018c || dz > 0x63018c
       || dx < -0x63018c || dz < -0x63018c
count -= 1
```

At least one halving always occurs. If `n` halvings are needed, `count` is
`2^n - 1`. Vertical size does not affect the stopping criterion; only x/z do.
The threshold is about 99.006 fixed-point world units, roughly 12.38 terrain
cells, so this is a coarse terrain occlusion march rather than a per-cell
scanline exact intersection.

Positions and step deltas are then multiplied by 8. The x/z origin is biased
by `0x200000`, exactly half of a terrain cell after that scaling:

```text
stepx = dx << 3; stepz = dz << 3; stepy = dy << 3
px = x[edi] * 8 + 0x200000
pz = z[edi] * 8 + 0x200000
py = observer_endpoint_y * 8
```

For exactly `count` iterations it advances first and then samples:

```text
px += stepx; pz += stepz; py += stepy
index = ((pz >>> 22) << 10) | (px >>> 22)
terrain = heightmap[index] & 0xffffff00
if terrain > py (signed): blocked
```

The observer endpoint and final target endpoint are not themselves sampled;
the samples are the `2^n - 1` interior points. The heightmap base pointer in
the instruction immediate is self-modified: `heightmap_ptr_patch` (`004a8aba`)
copies `DAT_004291c4` into the immediate at code location `004507e2`. The
`0x7fffffff` visible in static bytes/decompilation is a placeholder artifact,
not the runtime base.

Successful completion clears carry. Blocked or out-of-range completion sets
carry. If the target object slot is below 10 and is the observer's current
target, success also writes byte `3` to `DAT_004aa7a8[target]`, the short
“being painted” timer.

## 6. 3DO bounding extents and their real use **[BYTES+FILE]**

### 6.1 Header semantics

The seven little-endian signed dwords at 3DO header `+0x10..+0x2b` are cached
model bounds. Comparison with shipped models shows the axis layout:

| Offset | Meaning in model coordinates |
|---:|---|
| `+0x10` | positive longitudinal/aft y extent (`ymax`) |
| `+0x14` | lower vertical/z extent (`zmin`, normally negative) |
| `+0x18` | upper vertical/z extent (`zmax`, normally positive) |
| `+0x1c` | negated positive-longitudinal/aft extent (`-ymax`) |
| `+0x20` | negated negative-longitudinal/forward extent (`-ymin`) |
| `+0x24` | minimum lateral/x extent (`xmin`, normally negative) |
| `+0x28` | maximum lateral/x extent (`xmax`) |

The names x/y/z here are the model-space axes implied by the collision use:
x/y form the horizontal model plane and z is vertical. File values can differ
by a few units from exact vertex min/max because they are authoring/cache
values, but shipped models match this layout closely.

`obj3do_load` shifts vertex coordinates left by 7 but does **not** shift these
seven header fields. The `.AI` binder reads the raw cached header dwords.

### 6.2 Type-record derivation in `ai_objects_load_bind` **[BYTES]**

If type part slot 0 exists, the binder uses only that first part's header
extents. It does not scan vertices and does not combine multiple parts.

The emitted scaling operation is a signed multiply by `0x15555` followed by
`shrd eax,edx,0x10`:

```text
scale_extent(v) = low32((int64(v) * 0x15555) >> 16)
```

`0x15555 / 65536` is approximately `1.333328` (4/3), not `1/12`.

Exact derived fields:

```text
r3do = max(-min(header+0x24, header+0x1c), header+0x20, header+0x28)
type+0x90 = scale_extent(r3do)                         ; horizontal radius
type+0x98 = scale_extent(header+0x14)                  ; lower z offset
type+0x9c = scale_extent(header+0x18)                  ; upper z offset
type+0x94 = (type+0x9c + type+0x98) sar 1              ; signed midpoint
type+0xa4 = type+0x90 - (type+0x90 >>> 3)              ; 7/8 radius
type+0xa8 = (scale_extent(header+0x10) + type+0x90) >>> 1
```

In symmetric normal models `r3do` is effectively
`max(|xmin|, xmax, |ymin|, ymax)`. The vertical fields are not radii; they are
signed bottom/top offsets relative to the object origin.

### 6.3 Collision and culling consequences

The raw 3DO header extents are not consulted during per-frame collision or
rendering. They matter indirectly through the type fields:

- `+0x90` is the refined octagonal-cylinder horizontal radius;
- `+0x98/+0x9c` are the collision vertical interval and terrain/spawn
  underside/top offsets;
- `+0x9c` is also the LOS endpoint raise;
- `+0x94` is the vertical centre used by target/camera aiming, missile aim
  points, HUD target boxes and cloud/high-low object sorting;
- `+0xa8` is copied into `DAT_00445ae0` by ordinary structure/effect spawn
  paths and therefore becomes the coarse collision/culling radius;
- weapon spawn paths often override `DAT_00445ae0` with hard-coded values.

`object_visibility_collect` (`00450a71`) uses `DAT_00445ae0` in its object
visibility/frustum rejection arithmetic, including an initial radius times
`0x50` window and additional radius terms in view-plane tests. Thus bounding
extents indirectly affect render culling for objects whose per-object radius
came from `+0xa8`. Hard-coded projectile radii affect projectile culling in
the same way. There is no mesh-accurate render culling: LOD selection remains
the `.AI` plot cutoff mechanism, and visibility culling is radius/frustum
based.

## 7. Implementation-critical corrections

1. Implement scan hit propagation as first-hit-in-scan-order, not nearest-hit
   or all-victims.
2. Use the exact pseudoabs sign-xor arithmetic where byte compatibility
   matters.
3. Implement object collision as the intersection of the radius cube and the
   upright octagonal cylinder; do not use Euclidean spheres or behavior-based
   hard-coded radii.
4. Preserve the aircraft positive-vertical shortcut and the helicopter caller's
   separate gear/top-contact logic.
5. Use `00453c63` for object-impact bearing and magnitude; do not substitute a
   binary-search bearing or the unhalved scan metric. Preserve the conditional
   penetration doubling and raw high-dword trig multiply in the impulse tail.
6. Remove midpoint/swept projectile tests. Match the scan cadence and the
   stored-position ordering.
7. Terrain impact height is the direct cell sample `(raw & 0xffffff00) >>> 3`,
   not the bilinear sampler or renderer raycaster result.
8. LOS uses raised endpoints, coarse adaptive interior samples, terrain only,
   and the patched heightmap immediate.
9. The 3DO header extents are authoritative cached bounds for type derivation;
   the scale factor is approximately 4/3, not 1/12.
10. Reproduce the sixteen-tick x-sort rebuild cadence and the object-index XOR
    phase in `DAT_00449b14` when byte-exact cadence ordering matters.
