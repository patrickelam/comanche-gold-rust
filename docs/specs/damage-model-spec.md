# Damage Model Specification

Evidence tags:

- **[BYTES]** - directly verified machine-code bytes in `WC3.EXE`
- **[DECOMP]** - fn-db / decompiler evidence
- **[INFER]** - interpretation supported by evidence but not proven by a symbol or string
- **[OPEN]** - unresolved; do not treat as fact

## 1. Executive summary

Comanche Gold does not use a packed damage bitfield. Its damage model is a
small set of integer health values:

1. one hull hitpoint dword per object;
2. six subsystem-health dwords per aircraft;
3. six shadow copies of those subsystem values used to detect changes;
4. one main-rotor overtorque/stress accumulator.

Weapon damage subtracts the projectile, blast or impact payload directly
from hull hitpoints. Surviving aircraft in low object slots can then receive
direction-dependent subsystem damage; a separate one-in-eight random branch
damages the stability/flight-control channel by quarter payload. There is no
armour thickness, facing armour multiplier, distance falloff in explosion
damage or team filter in the blast pipeline.

Subsystem health starts at 10. Values of 6–10 are generally healthy, 1–5
degraded and zero or negative failed, except the stability/flight-control
channel `DAT_004aa500`, whose display and noise thresholds are higher.
Subsystem damage affects the flight model directly: main-rotor damage
reduces rotor output, engine damage degrades pedal authority and stability
damage injects attitude noise and eventually causes catastrophic hull loss.
Landing damage and overtorque are separate damage sources.

## 2. `DAT_004aa348` underside/altitude offset

`DAT_004aa348` is the gear-derived underside/altitude offset, not a damage
bitfield. Its gear formula is:

```c
DAT_004aa348[obj] =
    -(int)((uint64_t)gear * 0x77ffd >> 32) - 0xbfffd;
```

With the gear fully retracted (`gear == 0`) this is exactly:

```c
-0xbfffd == 0xfff40003
```

The byte-confirmed death-path sequence at `0x004aac9f..0x004aacb9` loads
`edx = 0xfff40003` and stores it to `DAT_004aa348[obj]` **[BYTES]**. This
is therefore just the gear-retracted underside offset, not packed damage
flags. No damage bits should be decoded from it.

## 3. Damage-state layout

The arrays below are indexed by object slot. In machine code the dword
arrays appear as `[obj*4 + base]`; byte-wide flag arrays are often accessed
through the same scaled object register, so the byte entries are spaced by
four bytes in memory.

### 3.1 Hull hitpoints

| Address | Type | Meaning |
|---|---:|---|
| `DAT_0046cd80` | dword per object | hull hitpoints; for projectile/blast objects the same field is reused as damage payload |

The hitpoints field is a dword, not a byte. Byte evidence repeatedly uses
dword compares, copies, decrements and subtractions at `[obj*4 +
0x46cd80]` **[BYTES]**. `.AI` hitpoints bind to template record field
`+0xa0` as a dword **[DECOMP]**. The player aircraft template hitpoints
are 20.

Death occurs when the payload is greater than or equal to the victim's
remaining hitpoints. There is no separate probability roll at zero and no
armour subtraction before the payload is applied.

### 3.2 Aircraft subsystem health

| Current health | Shadow copy | Best-supported meaning | Evidence strength |
|---|---|---|---|
| `DAT_004aa460` | `DAT_004aa550` | engine / rear-aircraft system | strong behavioural, name inferred |
| `DAT_004aa488` | `DAT_004aa578` | main rotor | strong |
| `DAT_004aa4b0` | `DAT_004aa5a0` | forward/nose avionics or sensor system | directional evidence, exact name open |
| `DAT_004aa4d8` | `DAT_004aa5c8` | armament/fire-control related | weak/moderate inference |
| `DAT_004aa500` | `DAT_004aa5f0` | stability, hydraulics or flight-control system | strong behavioural, exact name open |
| `DAT_004aa528` | `DAT_004aa618` | landing gear | strong |

The exact user-facing system names are not proven by embedded labels. The
nose/avionics and armament labels in particular must be treated as
**[INFER]**, not as established fact. The behavioural effects in section 6
are stronger evidence than the names.

### 3.3 Initial values, shadows and repair

`004aa82a` initialises the twelve parallel dword arrays from
`DAT_004aa460` through `DAT_004aa618`, stride `0x28`, to 10 **[DECOMP]**.
Counting inclusively at that stride gives twelve entries: six current
health values and six shadow values. Notes saying there are fourteen such
arrays are numerically inconsistent with the address range.

Byte fragments around `0x004aac3f..0x004aac6f` load `eax = 10` and rewrite
the first six health slots, apparently a repair/reset path **[BYTES]**.
The string `Cheat - Fix Damage!` exists at `0x004c1de4`; its exact call
relationship to that repair fragment remains **[OPEN]**.

The shadow arrays sit exactly six slots after the current arrays:

```text
aa550 mirrors aa460
aa578 mirrors aa488
aa5a0 mirrors aa4b0
aa5c8 mirrors aa4d8
aa5f0 mirrors aa500
aa618 mirrors aa528
```

Byte sequences around `0x004b3ef8..0x004b41ab` and the related cascade in
the `0x004b4dxx` region compare a current health dword with its shadow.
When different, they copy the current value into the shadow and then run
threshold/colour logic **[BYTES]**. This is damage-change detection, most
probably for the damage display and/or warning annunciation. The precise
outer trigger remains **[OPEN]**.

### 3.4 Other damage-related state

| Address | Type | Meaning |
|---|---:|---|
| `DAT_004aa438` | dword per aircraft | main-rotor overtorque stress accumulator |
| `DAT_004aa398` | dword per aircraft | rotor output copied from the spool rail after health scaling |
| `DAT_004aa2a8` | dword per aircraft | bearing of the last weapon impact, in the aircraft's wrapping angular units |
| `DAT_004aa7f8` | byte-like flag | set to 1 by the surviving-aircraft hit feedback/damage routine |
| `DAT_0049ed80` | dword per object | owner/killer attribution slot |
| `DAT_0049cd80` | dword per object | shared countdown/damage-event timer; damage forces it to 1 |
| `DAT_004a7d88` | dword | temporary attacker/owner used by blast damage |
| `DAT_004a7d8c` | dword | local player object id used for kill credit |
| `DAT_00462c19` | byte | set when the local player is credited with a kill |

## 4. Weapon and blast damage

### 4.1 Direct hitpoint subtraction

The damage-application body at `0x004aa0fd` is the central hull-damage
routine **[BYTES]**. Its important operations are:

```c
payload = DAT_0046cd80[projectile_or_blast];
hull = DAT_0046cd80[victim];
if (hull > 0) {
    hull -= payload;
    DAT_0049cd80[victim] = 1;  // force victim countdown/event processing
    DAT_0046cd80[victim] = hull;

    if (payload >= original_hull) {
        DAT_0049ed80[victim] = attacker_owner;
        if (attacker_owner == player_object)
            DAT_00462c19 = 1;
    } else if (victim_slot < 10) {
        aircraft_hit_feedback_and_subsystem_damage();
    }
}
```

This is a simplification of control flow, not a literal register dump. The
important byte-confirmed facts are:

- the entire damage body is gated on the victim's hitpoint cell being
  positive: a victim whose hitpoints are already zero or negative is fully
  inert - no hull subtraction, no owner-lane overwrite, and crucially no
  `DAT_0049cd80` countdown reload. Ordnance and blast pulses absorbed by an
  already-dead victim (a collapsing structure corpse remains scan-collidable
  through its sinking removal) therefore cannot restart its destruction
  countdown or retrigger zero-count explosion/debris bursts;
- subtraction is direct;
- the kill test is the carry/zero result of victim hitpoints minus payload,
  so payload greater than or equal to the remaining hull kills;
- there is no hitpoint clamp before death processing;
- a surviving victim in a low object slot calls `004aaa49`;
- kill attribution is copied from the attacking object's owner slot;
- a per-class event byte at `DAT_004623c8 + victim_flags` is set outside the
  hitpoint-positive gate;
- the AI threat/aggro link `DAT_0048ad80` can be updated when team-target
  flag bits match.

There is no armour table lookup, facing armour multiplier or random hull
damage spread in this body **[BYTES]**.

### 4.2 Directional subsystem damage after a survivable hit

`004aaa49` is called for surviving victims in low object slots
(`victim_slot < 10`) **[BYTES]**. It both emits feedback and applies
subsystem damage.

The routine:

1. invokes the positional-sound helper with packed `ax = 0x1102`;
2. sets `DAT_004aa7f8[victim] = 1`;
3. calls the global random helper `00450876` and tests `al & 7`;
4. when those low three bits are zero - a 1/8 outcome - branches to a separate
   stability-damage block rather than skipping damage;
5. otherwise computes the horizontal bearing from victim to the damaging
   object with the byte-exact vector-angle helper `00453c63` using
   `eax = z[attacker] - z[victim]`, `ecx = x[attacker] - x[victim]`;
6. subtracts victim yaw `DAT_0047ed80`, producing a wrapping relative hit
   bearing in the helper's positive-longitudinal basis;
7. stores that bearing in `DAT_004aa2a8[victim]`;
8. scales the damage payload as `(payload + 3) >>> 1`, which is
   `ceil(payload/2) + 1` for ordinary nonnegative integer payloads;
9. subtracts that scaled payload from one of three subsystem slots chosen
   by hit direction.

The angular comparisons are unsigned 32-bit wraparound angles. The decoded
sector map is **[BYTES]**:

| Relative hit bearing | subsystem reduced |
|---|---|
| `< 0x18e38e20` (about 35°) | `DAT_004aa4b0` |
| `0x18e38e20 .. 0x5fffff9f` (about 35°–135°) | `DAT_004aa488` |
| `0x5fffffa0 .. 0x9fffff5f` (about 135°–225°) | `DAT_004aa460` |
| `0x9fffff60 .. 0xe71c70df` (about 225°–325°) | `DAT_004aa488` |
| `>= 0xe71c70e0` (about 325°–360°) | `DAT_004aa4b0` |

Thus front-sector hits reduce `aa4b0`, either side sector reduces main
rotor health `aa488`, and rear-sector hits reduce engine/rear-system health
`aa460` under the usual yaw-direction interpretation. This positional evidence
is the basis for the nose/avionics, engine and rotor interpretations
**[INFER]**. Implementations seeking byte equality must preserve the exact
`00453c63` angular basis and quantized table output rather than substituting a
more accurate atan2 or a physical-forward bearing.

The 1/8 branch at `004aaabb` is byte-confirmed **[BYTES]**. It does not call
`00453c63`, does not update the stored hit bearing through the normal angular
path, and subtracts:

```text
(payload + 4) >>> 2
```

which is `floor(payload/4) + 1` for ordinary nonnegative integer payloads,
from `DAT_004aa500`, the stability/flight-control health slot. Projectile and
blast hits can therefore damage `aa500` even when no directional sector damage
occurs. The older “no subsystem damage” interpretation is wrong.

Subsystem health is subtracted without an immediate clamp in both paths, so
values can become negative.

### 4.3 Blast damage

`LAB_004acbce` is the active damage phase of land/water explosion objects
**[BYTES]**:

- a countdown in `DAT_0049cd80` expires;
- `object_neighbor_collision_scan` performs a hard x-window broad phase;
- `object_collision_cylinder_test` accepts victims inside the collision
  cylinder;
- `004aa0ab` stores the explosion owner in `DAT_004a7d88` and jumps into
  the common damage body at `004aa102`, after the kill-self prologue used by
  the `004aa0fd` entry;
- the countdown reloads from template move parameter `+0xb0` (`rate`);
- the pulse count is compared with template move parameter `+0xaf`
  (`frames`);
- the object retires after the configured number of pulses.

Consequences:

- damage is binary in/out of the collision cylinder;
- there is no distance falloff;
- there is no team filtering beyond the generic collidable-object test;
- each pulse subtracts the explosion object's hitpoints-array value as the
  payload;
- repeated pulses can therefore apply repeated damage over the blast
  lifetime.

Blast victim selection is the shared `0044fccd` narrow phase of
collision-spec §1.3 **[BYTES]**, with the explosion as scan subject:

- the strict pseudoabs coarse cube sums the per-object radii
  (`DAT_00445ae0`), which the common effect spawn tail `004a8775` copies
  verbatim from type `+0xa8` - no weapon-spawn radius override applies to
  explosions;
- the refined octagonal horizontal test sums victim and explosion type
  `+0x90` radii, so a blast reaching any part of a large victim's hull
  still damages it - the victim radius participates fully;
- the vertical interval test is the directional one-sided type-extent
  overlap, including the low-slot (`< 10`) aircraft shortcut when the
  victim sits at or above the explosion origin.

The blast tick vector `0x4acbce` is not automatic for `boom` effects: it is
explicitly installed into the effect object's `DAT_0043b2e0` lane at
exactly five sites **[BYTES]** - `004a9560` (HELL object impact),
`004a96c1` (HELL terminal-dive object hit), `004a9920`/`004a9a88`
(Sidewinder paths), and `004acbba` (artillery inbound-round chain). The
Stinger object-impact path `004a90fc`..`004a9169` spawns type `0xb`
AIRBOOM and jumps straight to `004aa0fd` with no install, so air-burst
explosions are visual-only even though the AIRBOOM template carries
hitpoints 50. HELL/Sidewinder object hits spawn type 9 NUKEBOOM
(`mov ebx,9; call 004a86dc` at `004a9554`), payload 3 per pulse at rate 3
for 48 pulses.

Byte-extracted explosion collision geometry (first-part 3DO header bounds
through the binder's signed `×0x15555 >> 16` conversion, collision-spec
§6.2) **[FILE]**:

| Effect | Model | +0x90 horizontal | +0x98 lower | +0x9c upper | +0xa8 coarse |
|---|---|---:|---:|---:|---:|
| NUKEBOOM | `nuke2.3do` | 3783474 | -59862 | 7487900 | 6086475 |
| AIRBOOM | `airboom.3do` | 1310715 | -1310715 | 1310715 | 1582173 |
| DIRTBOOM | `dirtboom.3do` | 1747620 | 0 | 2796192 | 2522511 |
| DUSTBOOM | `dust.3do` | 2184525 | -611667 | 2883573 | 2901070 |
| WETBOOM | `wetu.3do` | 1485477 | -699048 | 2097144 | 2046120 |

### 4.4 Weapon-specific modifications

Two weapon facts modify the otherwise simple subtraction model:

- the Stinger victim special case changes hitpoints/damage to `0x1e`
  before effect spawn when victim flags bit `0x10` is set **[DECOMP]**;
- rocket impact transfers the rocket's velocity, shifted right by 4 per
  axis, to the victim **[DECOMP]**.

These effects are documented in the ordnance specifications. They do not
introduce armour or falloff; they alter payload/effect setup or victim
motion around the same central damage model.

### 4.5 Clean-room player-ground weapon payload split

Player ground vehicles are original roster content rather than oracle player
behavior, so their weapon entries carry explicit `GroundWeaponDamage` values
with separate direct-hit payloads for airborne and ground victims. The
projectile still exposes the anti-ground payload in its hitpoint lane for
spawn/debug consistency, while a generation-keyed metadata lane preserves
both halves until impact. The direct-hit path selects the airborne half when
the victim carries the oracle airborne-target bit and the ground half
otherwise; stock ordnance without metadata keeps the byte-decoded payload
rules above, including the Stinger anti-air overwrite.

This split is lethality data only. It does not add armour, penetration,
facing modifiers, splash falloff, or a new damage pipeline. It exists so
roster weapons can be balanced as heavy direct-fire guns, medium
autocannons, weak high-capacity coaxial/machine guns, light intermediate
guns such as the BRDM's, or heavy ATGMs independently of the projectile
constructor family they reuse.

### 4.6 Helicopter/object-impact damage

The helicopter object-contact response at `004ac67a` is byte-confirmed
**[BYTES]**. After the vector-angle range validation, a damage pulse occurs
only when penetration is at least half the victim's coarse radius and true
mission tick `DAT_00449b18` has `(tick & 3) == 0`. The pulse:

- plays packed sound value `ax=0x2703`;
- subtracts the collision scan's vertical class (0 or 1) from
  `DAT_004aa500[player]`;
- writes `DAT_0049cd80[player]=1`, `DAT_004aa816[player]=1`, and yaw-rate
  `DAT_00488d80[player]=0x1000000`;
- subtracts exactly 2 from player hull, with self-attribution in
  `DAT_0049ed80[player]` when the result is zero or negative;
- invokes `004aa0ab` against the victim with the player's hitpoints field
  temporarily set to 2, then restores the player's original hitpoints.

This is fixed cadenced collision damage, not speed-proportional damage. The
associated momentum impulse is documented in the collision specification.

## 5. Non-weapon damage sources

### 5.1 Overtorque damage to the main rotor

The torque metric is:

```c
aa410 = hi32s((aa370 + 0x33) * (rotor >> 16), 0x1919100);
torque = (aa410 + 0x7f) >> 8;
```

Stress integration is asymmetric **[DECOMP]**:

```c
new_stress = aa438 - 2;
if (torque < 100) {
    new_stress = aa438 - 0x20;
} else if (torque > 105) {
    new_stress += torque - 105;
    if (new_stress > 899)
        aa488 -= 1;              // main-rotor health
}
if (new_stress >= 0)
    aa438 = new_stress;
```

Torque below 100 cools quickly, torque 100–105 cools slowly, and torque
above 105 accumulates stress in proportion to the excess. Crossing stress
899 costs one main-rotor health point. Bytes around
`0x004ab038..0x004ab053` include the direct `sub dword [aa488], 1` form
**[BYTES]**.

When `aa438 > 0x1c1`, the effective collective ceiling is reduced from
`0xff` to `0xcc` **[DECOMP]**. The input mapper can impose the same cap
when the overtorque assist is enabled.

### 5.2 Landing and ground-impact damage

The landing-impact block at `0x004ac21d..0x004ac298` is byte-confirmed
**[BYTES]**. Its exact arithmetic is:

```text
impact = vy + DAT_004a7dd8 + instantaneous_lift
if impact >= 0:
    vy = impact
else:
    excess = impact
    allowance = 0xc71c if gear_channel >= 0x50000000 else 0x3333
    if excess + allowance >= 0:
        vy = 0
    else:
        damage = (excess + allowance) sar 8 - 1   ; negative
        DAT_0049cd80[obj] = 1
        hull += damage
        if hull <= 0:
            DAT_0049ed80[obj] = obj
        DAT_004aa528[obj] += damage sar 1
        vy = 0
state byte DAT_004a2d80[obj] = 1
```

`DAT_004a7dd8` is `-1552`. The block deliberately keeps `damage` negative and
adds it to hull and half of it to gear health. Implementations should
reproduce the arithmetic, not replace it with a simplified positive magnitude
without checking edge cases. The byte write to `DAT_004a2d80` occurs at the
tail even when no damage is applied. That byte is an aircraft/grounded-state
lane used by the flight model, not a damage flag.

Other contact fragments subtract impact-derived amounts from `aa460`,
`aa4d8` and `aa500` **[BYTES]**. Their complete cause/effect matrix is
still **[OPEN]**; what is established is that terrain/object collision
processing can damage subsystems independently of weapon hits.

## 6. Flight effects of subsystem damage

### 6.1 Main rotor - `DAT_004aa488`

Every 8 ticks the rotor spool rail is copied toward `DAT_004aa398`, but
main-rotor health scales the result **[BYTES]**:

```c
rotor = spool_rail;
if (aa488 <= 5)
    rotor = rotor * 3 / 4;
if (aa488 <= 0)
    rotor = rotor * 3 / 4;
aa398 = rotor;
```

Therefore:

| `aa488` | rotor output |
|---:|---:|
| 6 or more | 100% |
| 1–5 | 75% |
| 0 or negative | 56.25% |

This is multiplicative output degradation, not a change to the spool rail
itself. Overtorque damage reduces `aa488`; weapon side-sector hits can
also reduce it.

### 6.2 Engine/rear system - `DAT_004aa460`

Pedal input is degraded by this channel **[BYTES]**:

```c
pedal = sx8(control[2]);
if (aa460 <= 5)
    pedal >>= 1;              // signed arithmetic shift
if (aa460 <= 0)
    pedal -= 0x14;
```

The shifted pedal then enters yaw-rate integration. At degraded health the
pedal command is halved; at failed health an additional fixed bias of
`-0x14` is applied before scaling. The byte evidence supports the pedal
effect directly. Calling the channel “engine” is consistent with rear-hit
directional damage, but the exact user-facing name remains inference.

No byte evidence has been found that this channel directly reduces main
rotor power. Do not model it as total engine power loss without further
evidence.

### 6.3 Stability / flight-control system - `DAT_004aa500`

This channel drives airspeed-dependent attitude noise and catastrophic
loss of control **[DECOMP/BYTES]**.

At low horizontal airspeed (`aa3c0 < 0x355d8`), damaged `aa500` values
5–8 add random pitch/roll perturbations shifted right by 9, while values
`<= 4` use the shared stronger `>>8` noise path. At higher airspeed the
branch subtracts attitude bias `0x5b05b0` - or `0x16c16c0` when
`aa3c0 > 0x39900` - from positive-nose-up pitch, adds half that bias to
roll, and applies random perturbations shifted right by 8. If `aa500 <= 0`
in the high-speed branch, the code decrements hull hitpoints and writes
death/killer-related state.

The broad interpretation is progressive control instability followed by a
fatal departure at high speed. The exact user-facing name (“hydraulics”,
“flight controls”, “stability”) remains **[OPEN]**.

### 6.4 Forward/nose system - `DAT_004aa4b0`

Front-sector weapon hits reduce this health slot **[BYTES]**. Additional
health-dependent logic exists in the target/track bookkeeping region, but
its exact behavioural consequence is not yet byte-decoded **[OPEN]**.

The safest implementation position is:

- store and display the slot;
- apply directional projectile damage exactly;
- do not invent a flight-control or sensor error magnitude yet.

### 6.5 Armament-related system - `DAT_004aa4d8`

This slot participates in low-health logic around
`0x004aba20..0x004aba65`, including comparisons against 0 and 5, a random
bitmask `0x31` and subsystem counters **[BYTES]**. Nearby code also feeds a
per-object weapon/recharge-like counter. This supports an armament or
fire-control interpretation **[INFER]**, but neither the exact user-facing
system nor the full failure behaviour is proven **[OPEN]**.

### 6.6 Landing gear - `DAT_004aa528`

Gear health is reduced by hard landing damage **[BYTES]**. A nearby
warning region at `0x004abe50..0x004abe90` tests `aa528 <= 0` and can call
toward the positional-sound helper after loading packed `ax` values such
as `0x0805` or `0x0905` **[BYTES]**. The exact mapping of those packed
values to sound indices, volume and panning remains **[OPEN]**.

Gear health affects warning/display state. Whether damaged gear changes
the gear deployment allowance before a landing, or only reports failure,
is **[OPEN]**.

## 7. Player feedback

### 7.1 System-damage page renderer

The orphan-region body at `0x004b6600..0x004b67bf` is almost certainly the
central helper for the system-damage display **[BYTES/INFER]**. It:

- gates on a player/special object slot below 10;
- reads hull and all six subsystem health dwords;
- chooses among three colour bytes:
  - `DAT_004181b9` - normal/healthy;
  - `DAT_004181bc` - damaged/degraded;
  - `DAT_004181b6` - destroyed/inactive;
- calls a local row/graph helper with system and row/bar indices.

For most systems the colour thresholds are:

```text
> 5       healthy
1 .. 5    damaged
<= 0      destroyed
```

`DAT_004aa500` is special:

```text
> 8       healthy
5 .. 8    damaged
<= 4      destroyed
```

The helper indices observed in the byte decode are **[BYTES]**:

| state | helper indices |
|---|---|
| hull | 0, 6 and sometimes 9 |
| `aa4b0` | 1, 7 |
| `aa460` | 2, 8 |
| `aa528` | 3 |
| `aa4d8` | 4, 0xa |
| `aa500` | 5, 0xb |
| `aa488` | 0xc |

The exact meaning of the indices and the helper/table at `0x004b5dac`
remain **[OPEN]**. They may encode row positions, bar ids or paired
text/graph elements; they should not be assumed to be system numbers in
display order.

### 7.2 Damage-change detection

The compare/copy cascades around `0x004b3ef8..0x004b41ab` and
`0x004b4dxx` compare current health against the shadow slots described in
section 3 **[BYTES]**. When a value differs, the shadow is updated and the
following logic selects colours/thresholds. This is the strongest evidence
for event-driven damage-page or warning updates.

Manual behaviour says the left MFD switches to the system-damage display
when damage is taken and returns to TADS on the next targeting action.
That manual fact is consistent with the shadow-change machinery, but the
exact write that forces the MFD page switch remains **[OPEN]**.

`004af141` contains the same kind of health/status comparisons. Its exact
role remains unresolved: it may be a damage/status routine or a multifunction
HUD routine **[OPEN]**.

### 7.3 Audio feedback

`004aaa49` invokes the positional-sound helper with packed `ax = 0x1102`
when an aircraft survives a hit **[BYTES]**. Since `sound_play` treats
small EAX values as indices into the sound table and `hitbymis.wav` is in
the preload set, this is very probably the “hit by missile/aircraft hit”
cue **[INFER]**. The exact packing of channel/index/volume/pan in the
16-bit `ax` values remains **[OPEN]**.

Additional retained facts:

- `alert.wav` appears as string data at `0x004be903`;
- `warntorq.wav`, `warnlock.wav` and `hitbymis.wav` are present in the
  preload area;
- gear-failure warning logic near `0x004abe50` uses packed `ax` values
  `0x0805` and `0x0905`;
- the music-state code uses the player's hitpoint/damage fraction when
  selecting intensity.

## 8. Rotor visual state and rotor blur

The player aircraft part mapping is:

| part | normal family | meaning |
|---:|---|---|
| 1 | `cmah_bl1.3do` | main-rotor visual variant |
| 2 | `cmah_bl2.3do` | main-rotor visual variant |
| 3 | `cmah_rtr.3do` | separate rotor mesh, probably tail rotor |
| low-detail | `coma_l.3do` | low-detail ownship substitution |

Desert and snow families substitute the corresponding `cmbh_*` or
`cmch_*` models **[DECOMP]**.

The COMA plot body does use real mesh substitution rather than only a
texture-transparency trick **[BYTES]**. Near the end of the rotor drawing
sequence it loads the part-table pointer, computes a small state value in
`DAT_0042e1ec`, and selects:

```c
rotor_part = parts[1 + DAT_0042e1ec];
```

Thus state 0 selects part 1 (`cmah_bl1`) and state 1 selects part 2
(`cmah_bl2`). Part 3 (`cmah_rtr`) is drawn separately with a rotating
transform channel; it is not one of the two states selected by this final
indexed load.

The state computation begins with `DAT_00494d80` (the instantaneous lift
value), multiplies by 5, shifts right by 11, increments the low byte,
subtracts the byte-wide `DAT_004a2d80` state and clamps positive values to
1 **[BYTES]**:

```c
state = (uint32_t)(aa94d80 * 5) >> 11;
state = (state & 0xffffff00) |
        (uint8_t)((uint8_t)state + 1 - aa2d80_byte);
if (state != 0)                  // unsigned cmp/jb against 1
    state = 1;
```

The byte operations really are byte operations: the increment and
subtraction modify only `al`, while the subsequent comparison uses the
whole dword. The exact gameplay meaning of this switch is still **[OPEN]**
because the meaning of byte `aa2d80` in this expression is not fully
resolved and the edge cases are sensitive to that mixed-width arithmetic.
Consequently the exact rotor-speed or lift threshold for blade/blur
substitution is not yet established. What is established is:

- `cmah_bl1` and `cmah_bl2` are distinct 3DO meshes;
- the renderer chooses between them by index;
- rotor health does not directly appear in the selection expression;
- any indirect dependence through rotor output/lift is secondary.

No evidence has been found that main-rotor damage swaps in a separate
broken-rotor mesh. Rotor damage primarily degrades rotor output.

The cockpit configuration bit `DAT_00412644 & 0x10` controls ownship
visibility in cockpit views and very probably governs whether the own
rotor blur/blades can be seen from inside **[INFER]**. This specific
connection is not yet byte-proven.

### 6.6a COMA landing-gear plot **[BYTES]**

The gear half of the COMA plot (`004397a3`–`00439960`) works as follows:

- Face-animation register 3 (`DAT_00421cae`) is the byte `gear != 0`. Gear
  leg/door 3DO faces carry consecutive flipbook records on register 3, so
  any nonzero gear rail selects the deployed texture frame; a zero rail
  selects the retracted frame. Rendering these meshes with a zeroed
  register file leaves deployed gear on the retracted texture frame.
- Register 2 (`DAT_00421cac`) is the same nonzero byte for the stores rail,
  and register 5 (`DAT_00421cb2`) is `4 - aa6d80_byte`.
- Gear doors (parts 10/11/12 at body attachments 8/9/10) render only when
  the rail exceeds `0x28000000`; their joint uses the residue
  `gear - 0x28000000` for pitch/roll/yaw on the right door, negated
  roll/yaw on the left, pitch only on the center door.
- The `jbe` at `004397bd` skips only the door branch. The gear legs
  themselves are drawn unconditionally - at zero rail their rotation is
  zero and they sit in the stowed position inside the fuselage.
- The leg drive reloads the raw rail (`004398e7`): below or equal to
  `0x40000000` the drive IS the raw rail, not the door residue. Above
  `0x40000000` the drive is `neg(gear)*2 + 0xc0000000` with wrapping
  arithmetic, reaching exactly `0x20000000` at full deployment
  (`0x50000000`). Side-leg pitch is `drive >> 3` by logical shift
  (`00439904`); the center/keel pitch derives from the mirrored roll by
  `-(sar(mirrored_roll, 4))`.

## 9. Implementation pseudocode

The following is the minimum compatible core. It deliberately omits open
noise details rather than inventing them.

```c
constexpr int SYSTEM_COUNT = 6;

int hull_hp[MAX_OBJECTS];
int system_hp[MAX_OBJECTS][SYSTEM_COUNT];
int system_shadow[MAX_OBJECTS][SYSTEM_COUNT];
int rotor_stress[MAX_OBJECTS];

enum {
    SYS_ENGINE_REAR = 0,   // aa460; exact display name open
    SYS_MAIN_ROTOR  = 1,   // aa488
    SYS_NOSE_FRONT  = 2,   // aa4b0; exact display name open
    SYS_ARMAMENT    = 3,   // aa4d8; inferred
    SYS_STABILITY   = 4,   // aa500; exact display name open
    SYS_GEAR        = 5,   // aa528
};

void reset_aircraft_damage(int obj) {
    for (int i = 0; i < SYSTEM_COUNT; i++) {
        system_hp[obj][i] = 10;
        system_shadow[obj][i] = 10;
    }
    rotor_stress[obj] = 0;
}

bool apply_hull_damage(int victim, int attacker_owner, int payload) {
    int old_hp = hull_hp[victim];
    hull_hp[victim] = old_hp - payload;
    damage_timer[victim] = 1;

    if (payload >= old_hp) {
        killer[victim] = attacker_owner;
        return true;           // victim dies
    }

    if (victim_is_low_aircraft_slot(victim))
        aircraft_hit_feedback_and_subsystem_damage(victim);
    return false;
}

void aircraft_hit_feedback_and_subsystem_damage(int victim) {
    play_packed_positional_sound(0x1102);
    hit_event_flag[victim] = 1;

    if ((random_low_bits() & 7) == 0)
        return;

    uint32_t bearing = relative_horizontal_bearing_to_impact(victim);
    last_hit_bearing[victim] = bearing;

    int scaled = (payload + 3) >> 1;
    if (bearing < 0x18e38e20 || bearing >= 0xe71c70e0)
        system_hp[victim][SYS_NOSE_FRONT] -= scaled;
    else if (bearing < 0x5fffffa0 || bearing >= 0x9fffff60)
        system_hp[victim][SYS_MAIN_ROTOR] -= scaled;
    else
        system_hp[victim][SYS_ENGINE_REAR] -= scaled;
}
```

The actual implementation must preserve:

- dword hitpoints;
- unsigned/carry-style kill behaviour for `payload >= old_hp`;
- no armour or falloff;
- unclamped negative subsystem values;
- random 1/8 no-subsystem-damage outcome;
- repeated binary blast pulses;
- main-rotor output degradation;
- pedal degradation;
- overtorque stress accumulation and cooling;
- separate landing/gear allowances.

## 10. What is not yet proven

The following must not be treated as decoded facts:

1. exact user-facing names for `aa4b0`, `aa4d8` and `aa500`;
2. the complete behavioural effect of `aa4b0` damage;
3. the complete behavioural effect and exact identity of `aa4d8` damage;
4. the exact pitch/roll sign and branch structure of every `aa500` noise
   case;
5. whether the quarter-payload `aa500` subtraction block adjacent to
   `004aaa49` is reachable as a separate entry point;
6. the exact semantic mapping of packed positional-sound `ax` values;
7. which exact write forces the left MFD to the damage page;
8. the exact helper/table semantics at `0x004b5dac`;
9. the exact blade-versus-blur switching threshold and the role of byte
   `aa2d80` in that arithmetic;
10. whether gear damage alters future landing tolerance or only warning
    and display state;
11. the complete terrain/object collision-to-subsystem damage matrix.

## 11. Compatibility warnings

- Do not resurrect a bitfield model from `0xfff40003`; that value is the
  retracted-gear underside offset.
- Do not implement hull hitpoints as bytes.
- Do not add armour, facing armour or blast falloff. Direction matters only
  for selecting which aircraft subsystem receives secondary damage after a
  survivable hit.
- Do not clamp subsystem health to zero unless a specific byte-verified
  path does so; negative values are meaningful at least as “<= 0” failure
  states.
- Do not treat the six shadow slots as additional systems. They are
  previous-value copies used for change detection.
- Do not conflate overtorque stress with instability noise. Overtorque
  damages the main rotor and caps collective; `aa500` is the instability
  channel.
