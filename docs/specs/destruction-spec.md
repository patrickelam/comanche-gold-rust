# Destruction / wreck oracle decode

Death, debris, wreck persistence, and collapse behavior. Confidence:
**[BYTES]** instruction/byte verified, **[DECOMP]** decompile-verified,
**[INFER]** evidence-weighted inference, **[OPEN]** unresolved. Function names
per fn-db where available.

## 1. Object-phase cadence and object death state

`sim_frame_step` increments both `DAT_00449b18` (the true mission tick) and
`DAT_00449b14` to the same value, then XORs the current object index into
`DAT_00449b14` before each behavior call and XORs it back afterward
**[BYTES]**. Therefore cadence tests in move verbs that read
`DAT_00449b14` are staggered by object index. Tests that read
`DAT_00449b18` are true mission-tick tests.

`DAT_0049cd80[obj]` is a shared countdown/age cell. The central damage body
writes 1 into it whenever damage is applied, so destruction countdowns normally
start from that damage-forced value rather than from a clean zero **[BYTES]**.

`DAT_004aa348[obj]` is not a damage bitfield. The death path stores
`0xfff40003` there because that is the gear-retracted underside offset; no
damage flags are encoded in it **[BYTES]**.

## 2. caseD aircraft death transition `004aac80` **[BYTES]**

This sequence belongs to the helicopter/player behavior body. It must not be
generalized to every object family without evidence from that family's move
verb.

When hull hitpoints `DAT_0046cd80[obj]` are zero or negative:

1. Kill bookkeeping is once-only under byte `DAT_004aa820[obj]`: the per-unit
   kill count `DAT_0043a778[obj]` increments and `0043a7c8` runs; then
   `DAT_004aa820[obj]=1`.
2. The LOD byte `DAT_00466d80[obj]` and feedback byte `DAT_004aa7c6[obj]` are
   cleared, and underside offset `DAT_004aa348[obj]` is set to `0xfff40003`.
3. If byte `DAT_004a2d80[obj]` is zero, several motion/control cells are
   zeroed and death count `DAT_0049cd80[obj]` increments. Exactly at count
   `0xf` the object seed lane is randomized with `rng & 0xffffff`, six debris
   fragments are spawned in a counted loop, and effect type index `0xb` is
   passed to `004a86dc`.
4. If byte `DAT_004a2d80[obj]` is nonzero, twelve debris fragments spawn and
   `004a863a` creates the terrain-dependent land/water explosion. Then, when
   active player count `DAT_0040eb48 < 2` - the single-player/campaign case -
   the same object slot is re-templated in place into the fixed crash-wreck
   type record
   `DAT_0042f204`:
   - type record `+0x28` is copied into move-vector slot `DAT_0043b2e0[obj]`;
   - type flags byte `+0xad` is copied into `DAT_004452e0[obj]`;
   - type hitpoints `+0xa0` is copied into `DAT_0046cd80[obj]`;
   - `DAT_0043d2e0[obj]` is set to `DAT_0042f204`.
5. At active player count `DAT_0040eb48 >= 2`, the branch instead calls
   `00437eac` - the spawn/respawn initialization path - and does not perform
   that in-place wreck copy.

The two branches are intentionally named by the byte condition rather than
“airborne” or “grounded”. `DAT_004a2d80` is a state byte whose zero value
permits normal aircraft angular dynamics; it is not a simple current-contact
flag, and the destructive branch assignment above is the byte-exact statement.

`DAT_0042f204` is type index `0x10` in the 256-byte type table rooted at
`0x42e204` (`(0x42f204 - 0x42e204) / 0x100 == 0x10`) **[BYTES]**. Notes or
implementations that search for an arbitrary FALL type, choose slot `0x2c`,
or prefer some other dead-aircraft slot are not byte-compatible with this
transition.

## 3. NPC aircraft wreck conversion **[BYTES]**

NPC helicopter/fixed-wing move verbs have their own death paths; the caseD
fixed `0x10` transition is not a universal aircraft rule. In the `HELO` death
path the visible sequence includes kill bookkeeping, randomized control state,
eight debris fragments, and effect type `0xb`; exact branch ordering is partly
aircraft-state/RNG dependent. A later `CHIN`/NPC-helicopter wreck conversion
at `0045b21a` is byte-exact:

1. persistent-fire spawn `004a9cd0` with EBX `0xd`;
2. smoke/fire emitter `004a88d2`;
3. in-place retemplate to fixed type record `DAT_0042ec04` - type index
   `0x0e` - copying the replacement move vector, flags byte and hitpoints;
4. twelve debris fragments;
5. terrain-dependent explosion `004a863a`.

Thus type `0x0e` is a real fixed NPC wreck target, while type `0x10` is the
byte-exact target in the caseD player path. Implementations must select by the
oracle behavior path, not by searching the mission type list for the first
available FALL type.

## 4. Spawn helpers

- `004386d1` - debris fragment factory **[BYTES]**. It hard-selects type
  record `DAT_0042ee04` (index `0xc`, the CHUNK/TOSS family), claims a free
  object slot, copies parent position and owner linkage, and stores the parent
  index in `DAT_0048ad80` so the debris ignores its parent in its later object
  scan. Four RNG draws initialize yaw-rate, roll, yaw, and pitch; pitch is
  masked with `0xbfffffff`. A further transformed random vector of magnitude
  roughly `0xc000..0x1bfff` is added to the parent's velocity. Scale is
  data-dependent: `scale_extent((rng >>> 0xe) + 0x10000)` rather than a fixed
  `0xaaaa8`; `0xaaaa8` instead overrides the per-object collision radius. The
  template supplies move vector, flags and hitpoints, age starts at zero, and
  one final random bit chooses the initial frame lane.
- `004a863a` - land/water explosion selector **[BYTES]**. It samples the
  terrain attribute byte at the uncentered cell containing the object's x/z
  (no `+0x40000` half-cell bias). Attribute below `0xf0` selects template
  index 2 with packed sound `ax=0x600`; `0xf0` or above selects template
  index 3 with packed sound `ax=0x402`. Both then enter the common spawn tail.
- `004a86a0`/`004a86b6` - debris impact effect selectors **[BYTES]**. Both
  select template index 8 (`DAT_0042ea04`). Object impact uses packed sound
  `ax=0xf03`; terrain impact uses `ax=0xb03`, or `ax=0x1003` when
  `(rng_state & 3) == 0`.
- `004a86dc` - template-indexed visual-effect spawner, not the wreck itself
  **[BYTES]**. Type record is `0x42e204 + ebx*0x100`. It plays packed sound
  value `ax=0x600`, claims a free slot, copies the parent position and owner
  link, writes active flag byte 1, zeroes roll, uses scale `0x15555`, copies
  the template move vector from `+0x28`, radius from `+0xa8`, and hitpoints
  from `+0xa0`, and zeroes frame/count cells. It does not copy the template
  flags byte into the child. Call sites byte-verified here use EBX 9 or `0xb`;
  EBX `0xc` in debris loops is overwritten by `004386d1` and does not select
  the debris template.
- `004a88d2`/`004a8937` - fire emitter **[DECOMP]**. Emits flamelet children
  on a slow cadence and retires after the configured burn count.
- `004accae` - replacement-object constructor **[BYTES]**. It uses the type
  pointer supplied in EBX, copies the source x/z/altitude/yaw, ground-aligns
  the replacement, and enters common initialization. It spawns a separate
  object; it does not itself re-template the dying source.
- `004aa0ba` clears an object's active flag and performs owner-link cleanup;
  `004aa0fd` calls that kill-self path and then applies the attacker object's
  hitpoints as damage to victim `esi`. `004aa0ab` enters the same damage body
  after the kill-self prologue and is used for blast/impact damage that must
  not immediately retire the damaging object **[BYTES]**.

## 5. TOSS `00438823` - ballistic debris **[BYTES]**

TOSS reuses `DAT_0049cd80` as its age counter. Each tick:

1. Age increments. Yaw and roll both integrate the same yaw-rate/tumble lane:
   `DAT_0047ed80 += DAT_00488d80` and `DAT_00482d80 += DAT_00488d80`.
2. Only even ages run the hard age test and object scan. On an even age above
   `0x258` (600), the object's active flag byte is cleared. Odd ages can
   therefore carry the debris one tick past 600 before removal.
3. On even ages `0044fccd` scans for an object hit. A victim equal to
   `DAT_0048ad80[obj]` is ignored. On a hit the debris backs its stored
   position up by one velocity step (`pos -= velocity` on x/z/y), calls
   `004a86a0`, then tail-jumps to `004aa0fd`. Thus debris impact damages the
   victim and kills the debris; there is no momentum-reversal or bouncing
   re-template in the byte stream.
4. In the ballistic branch vertical velocity receives
   `(3 * DAT_004a7dd8) sar 2` - `-1164` when the global gravity value is
   `-1552`. Positions then integrate one step. Pitch is perturbed by
   subtracting the new vertical velocity from `DAT_00480d80`.
5. Terrain impact uses the direct center-cell terrain sample with no type
   underside offset. If terrain height is not below the new y position, the
   debris calls `004a86b6` and clears its active flag. It does not persist as
   a smaller wreck.

TOSS does not call vector-angle helper `00453c63`; there is no collision-angle
calculation in this move verb **[BYTES]**.

## 6. BUST `00438cb4` - collapsing structure **[BYTES]**

Ambient behavior while alive:

- move-parameter byte `type+0xb0` is shifted left `0x13` and accumulated in
  `DAT_00484d80[obj]` every tick;
- when `(DAT_00449b14 & 3) == 0` - the object-phase-staggered cadence - the
  low byte of the frame cell `DAT_00492d80[obj]` increments and wraps against
  frame count byte `type+0xaf`.

Once hitpoints are zero or negative, the damage countdown decrements every
tick:

- exactly at zero: spawn `0x19` (25) debris fragments and tail-jump to
  `004a86dc` with EBX 9;
- exactly at `-10`: call `004a9cd0` with EBX `0xd`, install fire with
  `004a88d2`, run kill bookkeeping `0043a7c8`, then clear the object's active
  flag byte.

There is no separate destruction plot verb. The visible crumble is BUST's
animation/countdown plus the debris burst, explosion and fire residue. Kill
credit for BUST objects occurs at the `-10` collapse-burst step, not at the
first fatal damage tick.

## 7. FALL `0045e908` - falling dead-aircraft wreck **[BYTES]**

### 7.1 Airborne fall

FALL first forms a candidate position from stored position plus velocity. It
samples terrain by the direct cell reader and compares candidate y against
`terrain_height - type+0x98`; this places the object's underside interval on
the surface rather than its origin.

If the candidate remains airborne:

- two global-RNG values are arithmetic-shifted right by 9 and added directly
  to roll `DAT_00482d80` and pitch `DAT_00480d80` (in that order);
- the candidate position is committed;
- global gravity `DAT_004a7dd8` (`-1552`) is added to vertical velocity;
- when `(DAT_00449b14 & 0xf) == 0`, the object-phase cadence, position globals
  are written and smoke/flamelet child spawn `004a8993` is tail-called.

The random stream is signed, so no artificial centre subtraction is needed.
The kicks are direct attitude kicks, not a calibrated angular-momentum
integrator.

### 7.2 Land contact

On contact, horizontal velocities first decay by their arithmetic `>>7`
fractions. If the terrain attribute byte is below `0xf0`, the contact is land:

1. x/z are committed, `ground_contact_align` `004a82f1` runs, and y is set to
   the underside-adjusted surface height.
2. If marker byte `DAT_004a2d80[obj]` is not already `0x63`, twelve debris
   fragments spawn. The y coordinate is temporarily raised by type `+0x98`,
   `004a863a` creates the crash explosion, the offset is removed, and the
   marker byte is set to `0x63`. This is the once-only impact-burst guard.
3. The sign-xor pseudoabs magnitudes of pitch and roll are summed. If the sum
   is `<= 0x18e38e20`, the move vector becomes the inert/static function
   `004386b1`, `004a9cd0` runs with EBX `0xd`, and fire emitter `004a88d2` is
   installed. This is the wreck-persistence transition: the hulk remains as
   inert scenery after the fire residue burns out.
4. If the sum is larger, FALL computes a further horizontal tumble kick from
   the negative gravity constant, pitch/roll sine-cosine table entries, yaw,
   and wind scratch, adds it to x/z velocity, and the wreck continues moving.
   The exact instruction chain uses nested raw `imul` high-dword results with
   explicit doubling; it is not a simple speed-proportional bounce.

### 7.3 Water contact

Terrain attribute bytes `0xf0` or above take the water path. The contact test
uses the same underside-adjusted surface. If candidate y is at or below
`surface - type+0x9c`, the object is made inert by writing move vector
`004508a0` and zeroing its type-pointer slot; there is no persistent water
wreck **[BYTES]**. Otherwise:

```text
vy = (3 * DAT_004a7dd8) sar 2 - 0x888
pitch -= pitch sar 7
roll -= (roll - 0x2d82d8) sar 7
```

and the position is committed. With gravity `-1552`, the velocity expression
is `-0xd14` (`-1164 - 0x888`), not merely a clamp to `-0x888`.

## 8. COLL `00439de4` - static structure collapse **[BYTES]**

While alive, COLL zeroes all three velocity lanes every tick and runs the
same ambient animation accumulator/frame cadence shape as BUST.

After fatal damage, the shared countdown decrements. Exactly at zero:

1. kill bookkeeping `0043a7c8` runs;
2. current y is stored in `DAT_00464580[obj]` as the collapse reference
   altitude;
3. EBX is advanced to the adjacent type record (`type + 0x100`) and
   `004accae` constructs a separate replacement object of that type;
4. fire emitter `004a88d2` is installed;
5. `0xf` (15) debris fragments spawn;
6. effect type index 9 is passed to `004a86dc`.

On negative countdown values the structure sinks by `0x3333` object units per
tick. Every sixteen countdown steps (`countdown & 0xf == 0`) it temporarily
randomizes x/z by two signed `rng sar 9` offsets and resets y to the stored
collapse reference altitude, creates a terrain explosion and ten debris at
that temporary location, then restores the original position. Every sinking
tick also adds two signed `rng sar 8` kicks to pitch and roll.

Final removal occurs when current y reaches or falls below
`DAT_00464580[obj] - type+0x9c`: `004a9cd0` runs with EBX `0xd` and the active
flag byte is cleared. Nothing permanent remains of the original COLL object;
any persistence belongs to the separate replacement object constructed at the
zero-count event.

## 9. TOWR `00438b07` - tower topple **[BYTES]**

TOWR uses the same animation prologue as the other structure verbs. Living
objects also manage the sound/activity byte through template sound-volume
state. After fatal damage the shared countdown decrements:

- exactly at zero: four debris fragments spawn and effect type `0xb` is
  passed to `004a86dc`;
- negative countdown: pitch increases by `0x00b60b60` per tick until the
  unsigned cap test against `0x3c71c6e0`;
- at the cap: ten additional debris spawn, `004a863a` creates the
  terrain-dependent replacement/explosion, kill bookkeeping `0043a7c8` runs,
  and the original object's active flag clears.

The bytes do not call `ground_contact_align` directly after `004a863a`; any
terrain alignment belongs to the replacement object's own construction path.

SOCK objects with nonpositive hitpoints jump into the TOWR death body, so a
dead windsock uses the same topple/removal machinery **[BYTES]**.

## 10. TIPS `00439f90` - tipping structure **[BYTES]**

TIPS zeroes all velocities and runs the common animation prologue. At the
death-count zero event it computes `next_template = current_template + 0x100`
and calls replacement constructor `004accae`, then spawns four debris and
effect type `0xb`. The original object is not re-templated in place.

During the negative-count phase pitch increases by `0x00b60b60` per tick until
the `0x3c71c6e0` cap. At the cap ten debris spawn, another effect type `0xb`
is spawned, kill bookkeeping runs, and the original object's active flag
clears. The replacement object created at the zero event persists
independently.

## 11. FUNS `0043a59f` - in-place destructible section **[BYTES]**

FUNS halves velocities every tick and runs the common animation prologue. At
the death-count zero event it:

1. runs kill bookkeeping immediately;
2. advances the object's type pointer by `0x100` and copies the new template
   flags byte;
3. spawns 25 debris;
4. tail-spawns effect type 9.

Exactly at countdown `-0x1e` (-30), it copies the current template hitpoints
into the object and the current template tick vector into the behavior-vector
slot. The object does not despawn; this is a delayed activation of the adjacent
dead type. The type pointer advances at the zero event, while hitpoints and
behavior become live thirty ticks later.

## 12. NULL `004386b1` - inert wreck verb **[BYTES]**

NULL zeroes x/z/y velocity and `DAT_00488d80`, then returns. It performs no
hitpoint test, animation, integration, death transition, or RNG consumption.
A FALL wreck whose attitude sum settles below the persistence threshold uses
this verb as its terminal inert state.

## 13. Type template geography

Type records are 256 bytes at `0x42e204 + index*0x100`. Fixed low slots
established by decode or decompilation include:

- 1 Stinger;
- 2/3 land/water explosion;
- 4 smoke/flamelet;
- 5 rocket;
- 6 Hellfire;
- 8 re-template target `DAT_0042ea04`;
- 9 and `0xb` explosion-effect family entries used by the destruction paths;
- `0xc` CHUNK/TOSS debris (`DAT_0042ee04`);
- `0xe` fixed NPC-helicopter wreck record `DAT_0042ec04` used at `0045b21a`;
- `0x10` fixed caseD aircraft-crash wreck record `DAT_0042f204`.

Adjacent live/dead type replacement (`type += 0x100`) is real in COLL and in
additional family-specific destruction paths, but the full vehicle/tower
transition map remains **[OPEN]** until those move verbs are byte-decoded.
Do not use the adjacent-entry rule to override the fixed `0x10` aircraft-crash
transition in §2.

## 14. Trigger observation of deaths

Kill bookkeeping runs once per object under `DAT_004aa820` in the caseD
aircraft death path **[BYTES]**. BUST runs `0043a7c8` at countdown `-10`, and
COLL runs it exactly at countdown zero **[BYTES]**. `trig_cond_DAMAGE` reads
hitpoints directly regardless of wreck state **[DECOMP]**.

## 15. Open items

1. Vehicle-family death decode - the adjacent dead-template activation timing
   and exact debris/effect counts require move-verb byte evidence.
2. Exact `.AI` names/data for effect type slots 9 and `0xb` and the precise
   side effects of `004a9cd0` and `00437eac`.
3. Oracle random-stream ordering across simultaneous falling wrecks and other
   RNG consumers; the per-object instruction order inside each verb is known,
   but global interleaving is scheduler-dependent.
