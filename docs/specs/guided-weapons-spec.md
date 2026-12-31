# Guided missile behaviour oracle decode - HELL / STGR / Sidewinder

Target audience: implementers writing a clean-room clone of the Comanche
Gold object system **without access to WC3.EXE**.

Addresses are Ghidra/image-base absolute (image base `0x400000`,
`file_off = addr − 0x400c00`). Angle units: full circle = `2^32`
(sin/cos tables are indexed by `angle >> 0x17`, 512 entries). Positions
and velocities are 16.16 fixed-point world units unless noted.

Evidence classes:

- **[BYTES]** - hand-decoded directly from WC3.EXE bytes; instruction
  boundaries verified by jump-target landing checks.
- **[DECOMP]** - Ghidra decompile, corroborated by bytes where cited.
- **[INFER]** - reasoned interpretation.
- **[OPEN]** - unresolved.

The three guided-missile ticks (HELL `004a92eb`, STGR `004a8f0e`,
Sidewinder override `004a96f5`) plus the shared spawn `004a846d` were
byte-verified linearly; the Ghidra decompiles of these bodies are
structurally correct except where noted below.

---

## 1. Shared spawn - `004a846d` [BYTES]

Entered with `ebx` = type-table index (1 Stinger, 6 Hellfire/Sidewinder),
`edi` = launcher object index. Byte-exact decode of the register
convention that Ghidra hides:

```
shl ebx, 8 / add ebx, 0x42e204        ; type record = 0x42e204 + index*0x100
mov [0x42e1fc], ebx                    ; current type record
mov esi, edi                           ; esi = LAUNCHER index (preserved)
call 004a7e37                          ; object_slot_claim; new slot in edi
mov [edi*4 + 0x49ed80], esi            ; owner link := launcher index
mov edx, [esi*4 + 0x48ad80]            ; launcher's current target link
mov eax/ecx/ebx, [0x4242b4/b8/bc]      ; spawn position globals
mov [edi*4 + 0x43f2e0/4412e0/4432e0], pos x/z/y
mov [edi*4 + 0x48ad80], edx            ; *** target lock INHERITED ***
mov eax, [esi*4 + 0x480d80]            ; launcher pitch
mov ecx, [esi*4 + 0x47ed80]            ; launcher yaw
add eax, 0x02d82d80                    ; +4.0° exactly (2^32*4/360)
pitch/desired-pitch (0x480d80/0x47cd80) := launcher pitch + 4°
roll target (0x482d80) := 0
yaw/desired yaw (0x47ed80/0x47ad80) := launcher yaw
push esi/edi; call 00425a60 (rotation sincos load)
ecx = -0x355; call 004258d5 (rotation_vector_transform); pop
vel := launcher velocity + rotated physical-forward impulse
; input longitudinal magnitude is -0x355 because positive longitudinal is aft
DAT_00447ae0 scale := 0x15555
flags := template+0xad; tick vector := template+0x28;
payload/hp DAT_0046cd80 := template+0xa0; template ptr DAT_0043d2e0;
radius DAT_00445ae0 := 0xffffc; age/frame counters zeroed
```

Then the initial-range computation that drives the loft profile:

```
ebx = DAT_0048ad80[edi]                ; the missile's own target copy
dz = missile z − target z; dx = missile x − target x   [ebx*4 indexed]
horiz = max(|dx|,|dz|) + 5*(min(|dx|,|dz|) >> 4)       ; octagonal approx
dy = missile y − LAUNCHER y  [esi*4 indexed - NOT the target]
dist = horiz + |dy|
DAT_00474d80[edi] = dist               ; initial range
DAT_00484d80[edi] = dist >> 1          ; half initial range
bias = 0x1c71c700                      ; ≈40°
if halfdist <= 0x10aaa68 (≈265.1 wu): bias = 0xe38e380    (≈20°)
if halfdist <= 0x0855534 (≈133.3 wu): bias >>= 1          (≈10°)
DAT_00486d80[edi] = bias               ; loft bias
sound: number 0x12, volume class 4, pitch 0x10000
xchg esi, edi
mov [edi*4 + 0x49ed80], esi            ; LAUNCHER's owner-link slot := missile index
ret
```

Byte-level facts that correct or sharpen earlier documentation:

1. **The initial pitch offset is exactly +4.0°** (`0x02d82d80`).
2. **The vertical term of the initial distance is `missile y − launcher
   y`** (byte-witnessed `sub ecx, [esi*4 + 0x4432e0]` with `esi` =
   launcher). Since the missile spawns at the launcher position this
   term is ≈0, so the loft tier is effectively chosen by horizontal
   range only. Ghidra renders the subtraction as index-equal because
   both registers print as `unaff_EDI`; bytes distinguish them.
3. **If no target is locked at fire time** (`DAT_0048ad80` =
   `0xffffffff`), the distance computation indexes the position arrays
   at slot −1, reading whatever precedes them. The loft tier for an
   unguided shot is therefore data-dependent garbage in practice
   [INFER - no crash protection exists; the fire paths presumably only
   fire guided classes with a valid lock].
4. **The final `xchg` writes the missile index into the launcher's
   owner-link slot** (`DAT_0049ed80[launcher] = missile`). For aircraft
   slots this array entry is therefore repurposed as a "my in-flight
   missile" back-link and is clobbered on every launch. A byte-verified
   consumer is the Hellfire HUD renderer: `004b0800` reads
   `DAT_0049ed80[player]`, requires the linked object to be a live type-6
   missile, and uses that missile's current slant range versus initial
   launch-time range metric for the right-edge range-to-go bar. Whether the
   same back-link also inhibits
   ripple fire or enforces one guided missile at a time remains open.
5. The owner link `DAT_0049ed80[missile] = launcher` is what the impact
   code uses for launcher-protection (a collision with the launcher
   object itself is ignored) and what HELL uses for post-launch target
   tracking (§3).

---

## 2. Rect→polar helper `00453c63` [BYTES]

All guidance math goes through `00453c63`. Byte decode shows:

```
sar ecx,1 / sar eax,1          ; both inputs halved first (anti-overflow)
quadrant tracking in bl via sign masks, adc and doubling
base angle from 4-entry table at 0x453cfc indexed by quadrant
                               ; (entries include 0x3fffffff, 0, 0xc0000000, ...)
ratio division (shl 0xa / shr 0x16 / div) + interpolation/xor table at 0x453d1c
magnitude: max + 5*(min>>4) octagonal approximation in ecx
```

Contract: inputs in `eax`/`ecx` are the two vector components; output
`eax` = angle in 32-bit-circle units, `ecx` = octagonal magnitude.
Callers pass the z/north component in `eax` and the x/east component in
`ecx` consistently (velocity bearings use velz/velx, bearings-to-target
use dz/dx). Exact angle origin/rotation direction relative to world
axes [INFER - same unresolved orientation question as the flight-model
spec]; the octagonal magnitude slightly overestimates true euclidean
length, which matters for the range-tier constants below.

---

## 3. HELL tick `004a92eb` - laser/designator-guided missile [BYTES]

Per-tick structure (`edi` = object index):

```
age++                                   ; DAT_0049cd80, EVERY tick
if (age & 1) == 0:                      ; even ticks only
    if age > 0x5dc (1500): call 004aa0ba; ret        ; hard ttl
    esi = DAT_0049ed80[edi]                          ; owner (launcher)
    esi = DAT_0048ad80[esi]                          ; LAUNCHER'S CURRENT target
    if esi < 0: skip guidance -> collision scan
    if edi < 10 and byte[edi + 0x4aa7bc] == 0: skip guidance   [OPEN array]
    if age == 8 or (age & 0xf) == 0:    ; recompute solution: age 8,16,32,48...
        if target flags byte [esi + 0x4452e0] & 0xe0 == 0: skip guidance
        <guidance solution, below>
    <steering application, every even tick>
    call 0044fccd                       ; neighbour collision scan
    if hit and hit object != owner link: object-impact path
; ---- every tick ----
motor + gravity + drag integration, terrain test, position store
```

### 3.1 Post-launch targeting - the defining HELL feature [BYTES]

Byte witnesses at `004a9312`:

```
mov esi, [edi*4 + 0x49ed80]     ; owner/launcher index
mov esi, [esi*4 + 0x48ad80]     ; launcher's CURRENT target link
```

HELL does **not** use its own inherited copy of the target link at all
(the spawn-time copy into `DAT_0048ad80[missile]` is vestigial for
HELL). Instead it re-reads the launcher's target link on **every even
tick**. Consequences:

- Retargeting after launch works: if the launcher re-locks a different
  object mid-flight, the Hellfire steers to the new target on the next
  recompute tick.
- If the launcher loses lock (link −1), guidance is skipped; the missile
  continues on its last commanded attitudes, motor still burning. Because
  nothing is cleared, **guidance silently resumes if the launcher
  reacquires any lock** - there is no permanent lock-loss state for HELL.
- If the target object's flags byte loses all of bits `0xe0` (team/target
  bits - target destroyed or no longer targetable), guidance is skipped
  tick-by-tick in the same way, again without permanent state.

### 3.2 Guidance solution (recompute ticks) [BYTES]

Horizontal channel:

```
vb = polar(velz, velx)                       ; velocity bearing, eax out
vb += 0x80000000                             ; +180°, pushed
if owner < 10:                               ; aircraft launcher
    dz = missile z − DAT_004aa708[owner]     ; designator memory z
    dx = missile x − DAT_004aa6e0[owner]     ; designator memory x
else:
    dz = missile z − target z pos            ; live object position
    dx = missile x − target x pos
tb = polar(dz, dx)                           ; bearing of missile-from-target
desired_yaw (0x47ad80) = 2*tb − (vb + 0x80000000)
```

The designator arrays `DAT_004aa6e0` (x), `DAT_004aa708` (z),
`DAT_004aa730` (y) are three parallel 10-entry dword arrays (stride
`0x28` = 10 slots) indexed by aircraft object slot - the AI/targeting
system's cached target-position memory (the same arrays the AI steering
core writes per the fn-db entry for `004a7ec0.ai`). So an
aircraft-launched Hellfire steers toward the **cached/designated target
position**, while a ground-launched one (owner slot ≥ 10) steers toward
the target object's live position [INFER: this mirrors semi-active
laser guidance - the designation can even trail the target if the
aircraft memory updates slowly].

Because `tb` is the bearing of the missile *from* the target (deltas are
missile−target) and `vb+180°` flips the velocity bearing, the law is
algebraically `desired = tb + (tb − vb′)` with the sign conventions
absorbed - i.e. **pursuit guidance with the heading error doubled**
(proportional-navigation-like, navigation constant 2) [INFER on the
geometric reading; the arithmetic itself is byte-exact].

Vertical channel:

```
height_off = target template +0x94 if target template nonzero else 0
if owner < 10: dy = height_off + DAT_004aa730[owner] − missile y
else:          dy = height_off + target y pos − missile y
elev = polar(horiz_range_out, dy)            ; elevation angle, slant range in ecx
DAT_00474d80[edi] = slant range
if slant < 0x1aaaa4 (≈26.6 wu): elev −= 0x071c71c0      ; exactly 10° - steepens the terminal dive
if floor(slant*3/4) < DAT_00484d80[edi]:               ; slant ≲ 2/3 of initial range - TERMINAL PHASE
    <yaw wrap normalisation, below>
    if DAT_00486d80[edi] != 0:                         ; first terminal entry only
        DAT_00486d80[edi] = 0                          ; loft bias cancelled
        velx = 0; velz = 0                             ; horizontal velocity zeroed ONCE
else:
    elev += DAT_00486d80[edi]                          ; lofted-climb bias while cruising
desired_pitch (0x47cd80) = elev
```

This is the byte-exact mechanism behind the observed Hellfire pop-up /
loft-then-dive profile:

1. At spawn the missile is pitched up only +4° but carries a loft bias
   of ≈40°/20°/10° depending on launch range (tier thresholds at half
   initial range 265.1/133.3 world units, i.e. initial octagonal range
   ≈530/266 wu).
2. During cruise the desired pitch is elevation-to-target **plus** the
   bias, so the missile climbs well above the pure pursuit line.
3. When the slant range closes to roughly two-thirds of the initial
   range the bias is cancelled **and horizontal velocity is zeroed
   exactly once** - the missile kills its forward progress, pitches over
   onto the pure elevation line to the target (steeply downward after a
   high loft) and the still-burning motor re-accelerates it along the
   dive. Inside ≈26.6 wu the commanded elevation steepens a further 10°.
4. The yaw wrap normalisation inside the terminal branch: if
   `(desired_yaw − yaw) + 0x40000000` is negative, both desired and
   current yaw are offset by `0x80000000` (180°) - a continuity fix
   across the angle wrap [INFER exact geometric rationale].

### 3.3 Steering application (every even tick) [BYTES]

Identical structure for pitch (`0x480d80`) then yaw (`0x47ed80`):

```
err = angle − desired
if |err| < 0x02d82d80 (4.0°):  angle −= err >> 1        ; proportional half-step
elif err >= +4°:               angle −= 0x027d27d0      ; saturated −3.5° per even tick
elif err <= −4°:               angle += 0x027d27d0      ; saturated +3.5°
```

Note the HELL saturation rate `0x027d27d0` ≈ 3.5° is *less* than the
proportional-band edge of 4°, so the correction rate actually drops
slightly at the saturation boundary [BYTES - the discontinuity is real].

### 3.4 Motor, gravity, drag - continuous burn [BYTES]

Every tick (no burn window - the motor never shuts off):

```
if age > 0x4b0 (1200) and pitch > -0x31c71c40 (≈ −70°):
    pitch −= 0x02222220 (≈3.0° per tick)      ; cosmetic nose-drop skip floor −70°
                                               ; the subtraction is not clamped and may cross the floor
T = 0x7800 (30720)
acc_h −= 2*hi32(T * costab[pitch >> 0x17])    ; signs per byte decode
acc_v += 2*hi32(T * sintab[pitch >> 0x17])
velx += 2*hi32(acc_h * sintab[yaw >> 0x17])
velz += 2*hi32(acc_h * costab[yaw >> 0x17])
vely += (gravity DAT_004a7dd8 >> 1) + acc_v   ; half gravity, continuous
v −= v sar 4  on velx, velz, vely             ; drag 1/16 per tick per axis
pos += vel  all three axes
terrain height sampled exactly as ROCK ((h>>8)<<5 via al-zero + shr 3)
if airborne: altitude cap 0x7ffffff; store; ret
```

Since thrust is constant and drag is proportional, the missile
asymptotes to a terminal velocity rather than coasting; the cruise is
effectively constant-speed [INFER].

### 3.5 Impact exactness [BYTES]

- Object collision scan `0044fccd` runs only on even ticks in mid-flight;
  hits on the owner-link object are ignored for the tick.
- On terrain contact the missile first calls `0044fe64` - an expanded
  endpoint-proximity scan over the same x-sorted object index. Unlike strict
  scan `0044fccd`, it uses `missile_radius*3 + victim_radius` as a simple
  cube half-width in x/z/y and performs no type-record dimension check
  [BYTES]. If it carries (object within reach), control jumps directly into
  the object-impact path - a near-miss terminal dive onto the target still
  counts as a target hit. If not, the terrain-impact path runs.
- Object impact: 5 debris spawns (`004386d1` loop with counter global
  `0x42e1f0`), victim velocity += missile velocity `sar 5` (1/32) per
  axis, effect spawn `004a86dc` with **`ebx = 9`** (effect type index 9,
  byte-exact), then `mov [esi*4 + 0x43b2e0], 0x004acbce` installs the
  blast-damage pulse tick on the freshly spawned explosion object, then
  `jmp 004aa0fd` kills the missile.
- Terrain impact: same `ebx = 9` effect spawn + blast-pulse tick install,
  then `call 004aa0ba`.
- The tick-vector write provably targets the **explosion object**, not
  the victim: `004a86dc` returns the spawned object index in `esi`
  (in the terrain path `esi` held a position-value copy before the call,
  so any other reading is memory corruption), and the victim index is
  preserved across the call by push/pop for the velocity transfer that
  precedes it. This byte-confirms the mechanism §9.4 of the
  ai-behavior spec inferred.
- `004aa0fd` is the object-impact exit: it calls kill-self-only `004aa0ba`
  and then falls through into the victim-damage routine at `004aa102`, which
  subtracts the projectile payload `DAT_0046cd80[edi]` from victim hp once.
  `004aa0ba` alone is used for pure terrain impacts. Thus direct-hit damage
  does not depend on the visual effect or on blast-pulse installation
  [BYTES].

No proximity fuze anywhere: collision detection is endpoint-only, and on
odd ticks no object scan runs at all - a fast crossing can tunnel
through the ±5-entry x-window between even ticks [INFER].

---

## 4. STGR tick `004a8f0e` - fire-and-forget IR missile [BYTES]

Same skeleton, different brain. Cadence: guidance branch every 4th tick
(`age & 3`); recompute on `age == 8` or `(age & 0xf) == 0`; ttl `0x3fc`
(1020) checked only on recompute ticks.

### 4.1 Lock semantics - how it differs from HELL [BYTES]

```
mov esi, [edi*4 + 0x48ad80]     ; the missile's OWN target link - byte witness
```

- No owner indirection, ever. The link is fixed at spawn (inherited copy
  from the launcher) and the missile is truly fire-and-forget.
- No designator-memory branch: bearings always use the target object's
  **live** positions.
- **Lock is permanently broken** in two situations, both writing
  `DAT_0048ad80[edi] = 0xffffffff` (`xor eax,eax / dec eax / store` at
  `004a9027`):
  1. target flags lose bits `0xe0` (target destroyed/untargetable) -
     checked on recompute ticks;
  2. the steering error required in **either** channel exceeds
     `±0x6aaaaa40` (±150°) - i.e. the target is effectively behind the
     missile and cannot be reacquired within the steering envelope.
- After lock loss the missile skips guidance forever. Desired attitudes
  freeze at their last computed values; the motor keeps burning and the
  missile flies a stable, gently steering-then-ballistic trajectory
  until terrain impact or ttl. There is **no reacquisition logic** - the
  link is never rewritten except to −1.

### 4.2 Guidance solution [BYTES]

```
vb = polar(velz, velx) + 0x80000000
tb = polar(missile z − target z, missile x − target x)
desired_yaw = 3*tb − 2*(vb_flipped)        ; bytes: sub ebx,eax / add ebx,ebx / sub eax,ebx
desired_pitch = polar elevation to (target y + template+0x94 − missile y)
```

The yaw law is the same PN-like family as HELL but with **navigation
constant 3** instead of 2 - a more aggressive lead-pursuit [same INFER
caveat on geometric reading]. No loft bias, no terminal-phase dive
logic, no close-range 10° steepening: the vertical channel is pure
elevated pursuit at the target's centre-height all the way in.

### 4.3 Steering application [BYTES]

Same proportional/saturated structure as HELL but different constants
and the lock-break escape:

```
max rate   0x02222220  (exactly ≈3.0°) per application tick
prop band  ±0x02222220 - half-error correction inside ±3°
lock break |err| > 0x6aaaaa40 (±150°) in either channel -> link := −1
```

The 150° test is applied to the error *before* clamping, so any target
passing behind the missile breaks lock immediately even though the
steering could never slew that far [INFER purpose: models seeker
gimbal/track limits].

### 4.4 Altitude-band vertical damping - unique to STGR [BYTES]

Every guidance (4th) tick, before the solution:

```
dy = (target y + template+0x94 height) − missile y
if |dy| <= 0x55554 (≈5.33 wu):               ; passing through target altitude band
    edx = vely
    if owner < 10 or dy <= 0:                ; aircraft-launched, or already level/below
        vely −= edx >> 1                      ; strong: halve vertical velocity
    else:                                     ; ground-launched still climbing to target
        vely −= edx >> 4                      ; weak: 1/16 correction
```

Byte structure: `sar edx,3` executes only when owner ≥ 10 **and** `dy`
positive (target still above), followed by an unconditional `sar edx,1`
- total `>>4` in that case, `>>1` otherwise. Effect: aircraft-launched
Stingers level off hard as they reach target altitude (they then
cruise horizontally into the target), while ground-launched ones keep
most of their climb [INFER intent].

### 4.5 Motor and drag [BYTES]

```
T = 0x3c00 (half the Hellfire thrust), continuous burn - no burn window
acc horizontal/vertical same sin/cos structure as HELL
vely += acc_v * 8                            ; lea eax,[eax*8] - byte-exact,
                                             ; vertical thrust component amplified 8x
NO gravity term at all
velx/velz drag: v −= v sar 5                 ; 1/32
vely drag:     v −= v sar 3                  ; 1/8  (cl bias sub cl,2 byte-witnessed)
nose-drop strictly after age 0x1e0 (480): pitch −= 0x016c16c0 (≈2.0°) per integration tick
when pitch is above −0x31c71c40 (≈ −70°); this is a skip floor, not a clamp -
the full subtraction may cross the floor, cosmetic only
smoke puffs 004a87d8 every guidance tick while 12 <= age <= 720 - sustained trail
```

### 4.6 STGR impact [BYTES]

- Mid-flight scan cadence every 4th tick; owner-link protection same.
- Terrain-impact-time object test uses **`0044fccd`** (not `0044fe64` -
  differs from HELL).
- Object impact: 5 debris, 1/32 velocity transfer, then:
  `if victim flags & 0x10` (the Air/Goal bit) the missile's payload slot
  `DAT_0046cd80[edi]` is set to `0x1e` (30) **before** the effect spawn
  - anti-air warhead damage of 30 against air targets. This payload is used
  by the direct-hit damage fallthrough at `004aa0fd`; it is not inherited by
  the visual effect, because `004a86dc` never copies source payload and
  installs template hp directly [BYTES].
- Effect spawn with **`ebx = 0xb`** (AIRBOOM, different effect type from
  HELL's 9), and the blast-pulse tick install `mov [esi*4+0x43b2e0],
  0x004acbce` is **absent** in the STGR object-impact path [BYTES]. Type-0xb
  uses its ordinary template tick, so there is no repeated area blast for
  STGR; the victim still takes the one direct payload subtraction through
  `004aa0fd`.
- Pure terrain impact: `004a863a` land/water explosion (terrain-byte
  dependent), then `004aa0ba` - same as unguided rockets.

---

## 5. Sidewinder - tick override `004a96f5` [BYTES]

Weapon class 6 spawns exactly like a Hellfire (type index 6, shared
spawn `004a846d`, HELLFIRE template visuals) and then has its tick
vector overwritten to `004a96f5`. Byte-verified differences from HELL:

1. **Own-link fire-and-forget**: `mov esi, [edi*4 + 0x48ad80]` - uses
   the missile's own inherited target link, never the launcher's. No
   post-launch retargeting.
2. **No designator memory**: the owner<10 branches are absent - position
   deltas always index the live target object arrays.
3. **No low-slot byte gate**: the `cmp edi, 0xa` / `DAT_004aa7bc` check
   does not exist.
4. **Steering saturation `0x02d82d80`** (exactly 4.0°) - the same value
   as the proportional band edge, so the correction is continuous at the
   boundary (unlike HELL's 3.5°/4° step).
5. Same PN-2 horizontal law, same loft-bias/terminal-dive machinery
   (`0x071c71c0` close-range steepening, `*3/4` vs half-initial-range
   trigger, one-time horizontal-velocity zeroing, yaw wrap normalisation)
   - the lofted cruise/dive profile is therefore shared with HELL even
   though the IR fire-and-forget concept differs [BYTES - surprising but
   the instructions are identical; presumably code sharing in the
   original].
6. Target-invalid handling matches HELL: skip guidance per-tick with no
   permanent clear - but since the link is its own, nothing ever
   restores it once the target dies, so the practical effect equals
   STGR's ballistic loss [INFER].
7. Same ttl 1500, motor 0x7800 continuous, drag 1/16, half gravity,
   impact behaviour with `ebx = 9` effect and blast-pulse install.

---

## 6. Consolidated truth tables

### 6.1 Per-weapon feature matrix [BYTES]

| Feature | HELL `004a92eb` | STGR `004a8f0e` | Sidewinder `004a96f5` |
|---|---|---|---|
| target source | launcher's live link | own spawn-inherited link | own spawn-inherited link |
| position reference | designator memory if owner<10, else live | always live object | always live object |
| post-launch retargeting | yes, follows launcher lock | no | no |
| lock-loss behaviour | per-tick skip, auto-resume | permanent clear → ballistic | per-tick skip, effectively permanent |
| horizontal law | PN-ish gain 2 | PN-ish gain 3 | PN-ish gain 2 |
| loft bias / terminal dive | yes | no | yes |
| close-range −10° steepening (<26.6 wu) | yes | no | yes |
| altitude-band level-off | no | yes | no |
| steering saturation | 3.5° (`0x27d27d0`) | 3.0° (`0x2222220`) | 4.0° (`0x2d82d80`) |
| lock-break cone | none | ±150° (`0x6aaaaa40`) | none |
| guidance cadence | 2nd tick, solution 16th | 4th tick, solution 16th | 2nd tick, solution 16th |
| thrust | `0x7800` continuous | `0x3c00` continuous | `0x7800` continuous |
| gravity | half global | none | half global |
| drag x/z/y | 1/16 each | 1/32, 1/32, 1/8 | 1/16 each |
| ttl | 1500 | 1020 | 1500 |
| smoke trail | none | ages 12–720 | none |
| mid-flight scan cadence | even ticks | 4th ticks | even ticks |
| terminal object test | `0044fe64` | `0044fccd` | `0044fe64` |
| object-hit effect type | 9 | 0xb | 9 |
| blast-pulse tick install | yes | no | yes |
| anti-air payload override | no | 30 vs bit-0x10 victims | no |
| nose-drop drift | after 1200, 3.0°/tick | after 480, 2.0°/tick | after 1200, 3.0°/tick |
| velocity transfer on hit | 1/32 per axis | 1/32 per axis | 1/32 per axis |
| debris count | 5 | 5 | 5 |

### 6.2 Exact constants [BYTES]

```
angle units            2^32 = 360°, trig index = angle >> 0x17 (512 entries)
+0x02d82d80            exactly 4.0° - spawn pitch offset, SW saturation, prop-band edge
+0x027d27d0            ≈3.5°  - HELL steering saturation
+0x02222220            ≈3.0°  - STGR saturation, HELL/SW nose-drop step
+0x016c16c0            ≈2.0°  - STGR nose-drop step
+0x6aaaaa40            ≈150°  - STGR lock-break half-cone
+0x071c71c0            exactly 10° - terminal dive steepening
+0x1c71c700/0xe38e380  ≈40°/20°(/10° after second halving) - loft bias tiers
+0x1aaaa4              ≈26.6 wu - steepen range
+0x10aaa68/0x0855534   ≈265.1/133.3 wu - half-range loft tier thresholds
+0x55554               ≈5.33 wu - STGR altitude-band half-width
gravity                DAT_004a7dd8 global (HELL/SW use >>1, STGR none)
thrust                 0x7800 HELL/SW, 0x3c00 STGR, continuous burn
impulse at spawn       −0x355 rotated through launcher attitude
ttl                    0x5dc (1500) HELL/SW, 0x3fc (1020) STGR
altitude cap           0x7ffffff (positions), nose-down floor −0x31c71c40 (≈−70°)
```

---

## 7. Clean-room beam-riding ATGM extension

The beam-riding ATGM is an original gameplay extension, not oracle behavior.
It reuses the HELL object class and impact/damage plumbing but replaces the
target-tracking guidance source. Havoc, Hind, and Werewolf use this behavior
for their missile class; stock Hellfire aircraft keep the oracle guidance
above, and the enhanced-Hellfire option never applies to beam riders.
Player ground vehicles use the same beam-riding missile behavior through
`GroundDischargeKind::Atgm`. The `WeaponSlot::Hellfires` label on those
vehicles is an ammunition-lane compatibility name only: the round is a
SACLOS ATGM rather than the helicopter's laser-guided Hellfire.

### 7.1 Control and target-assist model

The missile never owns or re-reads a target object. It rides a virtual beam
defined by the launcher's live attitude plus two positional designator-servo
lanes. With no assistance those lanes are zero, so the beam is the raw
airframe boresight and maneuvers with the launcher.

A live direct target lock supplies magnetism in two tiers, both measured as
the target's angular error from the raw boresight against octagonal
apertures. Inside the outer ±7.0° magnetism cone the desired designator
offset is one quarter of the residual yaw/pitch error: the beam visibly leans
toward the target as a pre-lock cue, but the player still owns almost all of
the correction. Inside the inner ±5.0° snap cone the offset is the full
residual error, so the designator sits exactly on the target for as long as
the player keeps the boresight inside the aperture. There is no predictive
lead, no target memory, and no assistance in target-memory mode. If the
target leaves the outer aperture or the lock is lost, the desired offset
returns to zero and the servos slew the beam back toward boresight.

Ground vehicles maintain the same positional designator lanes, but their
source direction is the composed hull-plus-turret barrel sightline rather
than an airframe boresight. The player scan turn continually writes the
barrel-minus-hull yaw and pitch offsets into the launcher object, so manual
turret traverse, lock-on baseline tracking, trim, and recentering all steer
the beam. Launch attitude zeroes those relative lanes for the initial spawn
because the firing solution already composes hull and turret angles; the
live lanes resume ownership on the in-flight beam updates.

The same two-tier magnetism applies on ground, measured from the barrel
direction rather than the hull: inside the outer ±7.0° cone the beam leans
toward the locked target at quarter strength, and inside the inner ±5.0°
cone it sits exactly on target even while the barrel itself is slightly
off - servo slew lag, deliberate trim, or a maneuvering target. The
correction rides on top of the barrel lanes through its own servo chase,
so the beam sweeps rather than teleports when the snap engages or
releases. The player breaks the exact lock by trimming the barrel out of
the aperture: stick input always wins, and outside the cone the lanes are
the bare sightline again. Because the aperture is measured from the barrel
and the HUD boresight reference projects along the barrel on ground
platforms, the dotted octagon, the V pipper, and the tiered apex cue read
exactly as they do in the helicopters.

The beam origin follows the same platform split. For aircraft the launcher
object origin already sits with the airframe, so the beam starts there. A
ground vehicle's object origin is the hull terrain-contact point, while the
physical designator seats with the gun several feet above it; a beam started
at the contact point lies in the dirt, and a missile converging onto it
ploughs the ground short of any target. The capture therefore re-runs the
muzzle attachment chain for player ground launchers and seats the beam at
the barrel. The barrel tip is displaced along the beam direction itself, so
the line is the sightline and only the vertical seating matters.

### 7.2 Missile guidance and flight profile

Beam riders do not require a target lock at fire time. The launch attitude is
the current beam attitude rather than the stock +4.0° Hellfire pitch bias,
and the initial loft/range lanes are zeroed so no lofted cruise or terminal
dive phase exists.

Age ticks before 8 are an unguided boost/capture phase. From age 8 the
missile recomputes its beam solution every even tick. The solution projects
the missile displacement onto the beam, adds a fixed 400 ft look-ahead along
that beam, and pursues the resulting point. Because the aim point lies on the
beam rather than merely copying launcher attitude, both directional error and
lateral displacement are corrected.

Steering is deliberately limited: a 1.5° proportional band with a 0.5°
per-solution saturation. Because thrust acts along the nose while gravity
acts on the velocity vector, the pitch command carries angle-of-attack
feedforward - the current nose-to-flight-path lag angle is added to the beam
solution, so the flight path rather than the nose converges on the beam.
Without that compensation the round settles into a parallel equilibrium
several feet below the beam at the fixed look-ahead distance, which digs
ground-target shots into the dirt short of the aim point. The round uses a
continuous 38,400 thrust lane,
125% of the stock HELL motor, while retaining the HELL drag and half-gravity
integration. Mid-flight collision scans run every tick rather than only on
even ticks so the faster round cannot tunnel through small vehicles.

Terrain line of sight is tested from the launcher designator endpoint to the
missile body. While that line is interrupted, the guidance solution is not
updated; the missile continues under power along its last attitude rather
than steering through terrain. Losing the launcher object has the same
coasting effect. The shared HELL TTL, impact, blast, and object-hit behavior
otherwise remain unchanged.

---

## 8. Open items, honestly stated

1. `DAT_004aa7bc` - per-object byte array gating HELL guidance when the
   missile occupies a low object slot (<10). Writer and meaning unknown.
2. Exact angle zero/rotation direction of `00453c63` relative to world
   axes, and hence the geometric reading of the PN gain-2/gain-3 laws -
   the arithmetic is byte-exact, the compass interpretation is inference.
3. How the launcher-side lock (the thing HELL follows) is itself
   maintained/broken - that is the targeting-system side
   (`DAT_0048ad80` writers in the aircraft/AI core), outside the missile
   bodies decoded here.
4. Whether the launcher-side back-link `DAT_0049ed80[launcher] = missile`
   also participates in tube occupancy, ripple-fire inhibition, or
   one-guided-missile-at-a-time bookkeeping; its HUD consumer is decoded,
   but fire-control consumers have not been found.
