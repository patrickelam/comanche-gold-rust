# NPC aircraft behaviour and AI steering specification

Target audience: implementers writing a clean-room clone of WC3.EXE
(Comanche Gold) **without access to the binary**. This document covers the
`HELO`, `CHIN` and `WING` move routines, their weapon use, and the shared
fixed-point steering/bearing machinery.

Addresses are Ghidra/image-base absolute (image base `0x400000`). For the
`_TEXT` section:

```text
file_off = addr - 0x400c00
```

Evidence classes:

- **[BYTES]** - direct byte-level disassembly/hand decode of WC3.EXE.
- **[DECOMP]** - Ghidra decompile corroboration.
- **[INFER]** - reasoned interpretation; verify against golden-master
  behaviour before depending on it.
- **[OPEN]** - unresolved, not guessed.

Primary byte-decoded regions:

| Region | Address range | Contents |
|---|---:|---|
| `HELO` secondary + tick | `0x00459262..0x0045a0e3` | spawn hook, NPC helicopter tick, then `HELO` plot code |
| `CHIN` tick | `0x0045b14a..0x0045bd75` | Chinook variant, mostly a tuning/initialisation copy of `HELO` |
| `WING` tick | `0x0045be4f..0x0045cede` | fixed-wing/wingman variant |
| expanded object scan | `0x0044fba8..0x0044fccc`, `0x0044fe64..0x0044ff82` | x-sort builder, circular neighbor scan and cube predicate |
| steering target block | `0x004ab234..0x004ab43f` | shared aircraft steering constants and rate chase |
| bearing primitive | `0x00453c63..0x00453cfb` | fixed-point bearing plus octagonal range |

The move-table bindings are **[BYTES]** from `docs/specs/ai-behavior-spec.md`:

| Verb | Tick | Secondary |
|---|---:|---:|
| `HELO` | `0x00459288` | `0x00459262` |
| `CHIN` | `0x0045b14a` | `0x00459262` |
| `WING` | `0x0045be4f` | `0x00437c7b` |

---

## 1. State layout used by the NPC aircraft

Object slot is `obj` (`EDI` in the oracle). Position, velocity and control
state use the same parallel-array layout as the player/shared flight model:

| Address/form | Meaning |
|---|---|
| `x = DAT_0043f2e0[obj]` | world x, fixed-point position units |
| `z = DAT_004412e0[obj]` | world z |
| `y = DAT_004432e0[obj]` | vertical position/altitude |
| `vx = DAT_00496d80[obj]` | x velocity, position units per tick |
| `vz = DAT_00498d80[obj]` | z velocity |
| `vy = DAT_0049ad80[obj]` | vertical velocity |
| `yaw = DAT_0047ed80[obj]` | wrapping 32-bit angle, full circle `2^32` |
| `pitch = DAT_00480d80[obj]` | pitch attitude in the same angle units |
| `roll = DAT_00482d80[obj]` | roll attitude |
| `yaw_rate = DAT_00488d80[obj]` | yaw-rate-like state |
| `lift = DAT_00494d80[obj]` | instantaneous NPC rotor/lift magnitude |
| `rotor_rail = DAT_0048ed80[obj]` | rotor/propulsion rail, endpoints `0..0x40000000` |
| `aux_rail = DAT_00490d80[obj]` | `WING` extra rail / range-like control state; not used as a rail by `HELO`/`CHIN` |
| `gear_rail = DAT_00492d80[obj]` | gear rail, endpoints `0..0x50000000` |
| `grounded = DAT_004a2d80[obj]` | nonzero suppresses normal aircraft attitude control for that tick |
| `target = DAT_0048ad80[obj]` | current target object index, `-1` none |
| `hitpoints = DAT_0046cd80[obj]` | object hitpoints/damage state |
| `template = DAT_0043d2e0[obj]` | object type-record pointer |
| `unit = DAT_0046b580[obj]` | mission unit byte |
| `ai_flags = DAT_0046c580[obj]` | per-object AI/capability flag byte |
| `waypoint = DAT_0046bd80[obj]` | current waypoint/unit-route byte |
| `control = DAT_0046ed80 + obj*8` | eight-byte control record |

Control-byte meanings are the same byte positions as the player-facing
record **[DECOMP+BYTES]**:

| Byte | NPC use |
|---:|---|
| `control[0]` | signed cyclic roll input |
| `control[1]` | signed cyclic pitch input |
| `control[2]` | signed pedal/yaw input |
| `control[3]` | unsigned collective/lift command; neutral convention in the shared model is `0x80` |
| `control[4]` | weapon/burst countdown or trigger state |
| `control[5]` | command/feature byte |
| `control[6]` | movement-enable masks: `0x01` gear rail, `0x02` rotor rail; other bits gate fire control/features |
| `control[7]` | weapon selection/mode; NPC ordnance branches decode values 1, 2 and 3 |

Angles index the sine table by `angle >> 0x17`; cosine is the same table
advanced by 128 entries. Define:

```c
mul31(a, b) = 2 * hi32s((int64)a * (int64)b)   // wrapping 32-bit result
sar32(x, n)                                    // arithmetic x86 SAR
```

---

## 2. Spawn/secondary hooks

### 2.1 `HELO`/`CHIN` secondary - `0x00459262` **[BYTES+DECOMP]**

The complete body is small:

```c
common_object_init();          // 0x0043711d
ground_contact_align();        // 0x004a82f1
y -= template->vertical_extent_or_offset_98;
```

`common_object_init` copies the pending position and attitude into the
object arrays, zeros velocity/angular state/control records, initialises
target indices to `-1`, and gives default ammunition:

```c
stingers_or_class2_ammo  = 6;    // DAT_004a4d80[obj]
hellfires_or_class3_ammo = 10;   // DAT_004a4580[obj]
rockets_or_class1_ammo   = 32;   // DAT_004a3d80[obj]
```

The names above follow the oracle weapon-class ordering (cannon 0,
rockets 1, Stingers 2, Hellfires 3, artillery 4, wingman 5, Sidewinders 6).
The arrays are positional stores; the move routine itself only decrements
them and does not check display names.

`ground_contact_align` aligns pitch/roll to the terrain slope. The final
subtraction raises or lowers the spawn by the type-record vertical extent
at `template+0x98` according to the sign of that field.

### 2.2 `WING` secondary - `0x00437c7b` **[DECOMP]**

`WING` has a specialised single-player/wingman initialisation. When the
player-count/global mode value `DAT_0040eb48` is 1 it:

```c
common_object_init();
DAT_0043622d += 1;
ai_flags = (ai_flags & 0xf7) | 1;
DAT_00412656 = 2;
DAT_0042e1cc = obj;
DAT_004a3580[obj] ^= 4;
gear_rail = 0x50000000;              // fully deployed
template->field_98 = 0xfff1a804;
ground_contact_align();
pitch += -0x02d82d80;                // small nose-down trim, about 3.96 degrees
DAT_0042e1a8 = x;                    // initial stored destination x
DAT_0042e1ac = z;                    // initial stored destination z
y = terrain_height_at(x,z) - template->field_98;

DAT_004a4d80[obj] = 6;               // same as default
DAT_004a4580[obj] = 8;               // eight class-3 weapons
DAT_004a3d80[obj] = 0x17;            // twenty-three rockets
DAT_00486d80[obj] = 0;
```

The exact ownership/meaning of `DAT_0040eb48` outside the player-count
path is outside this document, but the branch is exact.

---

## 3. Common NPC helicopter/fixed-wing per-tick control mechanics

The three move routines differ in their decision front ends, but converge
on closely related actuator, lift, force and integration tails. The `HELO`
form below is the reference; `CHIN` is nearly byte-identical and `WING`
has fixed-wing alterations called out later.

### 3.1 Update cadence **[BYTES]**

- High-level navigation/target decision logic runs only when
  `(mission_tick & 0xf) == 0` - every 16 ticks. Other ticks jump directly
  to the per-tick control/application section.
- Weapon selection/fire bookkeeping runs when `(mission_tick & 7) == 0`
  - every 8 ticks.
- Attitude response, rails, terrain contact, force construction and
  integration run every tick.

The mission tick counter used by these masks is `DAT_00449b14`/the same
mission-step counter family documented in the flight-model spec. The exact
relationship between the two adjacent counter addresses is not material
here; the mask values are byte-visible.

### 3.2 Attitude response **[BYTES]**

If `grounded == 0`, control bytes directly drive pitch and roll every
tick:

```c
roll  -= sx8(control[0]) * 0x18000;
pitch += sx8(control[1]) * 0x18000;

roll  -= sar32(roll, 6);
pitch -= sar32(pitch, 6);
```

The signs are asymmetric and are byte-pinned in the `HELO` tick at
`0x4598cb`/`0x4598e0`: roll uses `sub [roll], eax` while pitch uses
`add [pitch], eax` after the same movsx/`lea x*3`/`shl 0xf` input expansion.
The matching `WING` tail at `0x45c817` also executes `add` for pitch. Since
positive pitch is nose-up and positive longitudinal force points aft along
`(sin yaw, cos yaw)`, the negative cruise pitch bytes `0xec`/`0xe2` therefore
pitch the airframe nose-down and accelerate it forwards along its route.

Thus NPC aircraft have first-order attitude springs with approximately
`63/64` retention per tick and direct cyclic authority. Unlike the shared
player/caseD spring documented in §8, there is no `(angle >> 8) * 5`
factor in this NPC path.

Yaw-rate update is byte-exact but asymmetric:

```c
r = rng_next();                       // 0x00450876
w = yaw_rate + sar32(r, 0x16);        // small random disturbance

d = sar32(w, 4);
if (d >= 0)
    d = sar32(d, 1);                  // positive branch effectively w>>5
w -= d;                               // negative branch uses w>>4

w += sx8(control[2]) << 0xc;
yaw_rate = w;
yaw -= yaw_rate;                      // wrapping 32-bit angle subtraction
```

The branch is controlled by the sign flag after the first arithmetic
shift. Preserve that exact shape rather than replacing it with a symmetric
coefficient.

### 3.3 Rotor and gear rails **[BYTES]**

The NPC routines use the same linear actuator-rail idea as the shared
flight model. Direction bits live in `DAT_004a3580[obj]`.

```c
if ((control[6] & 2) != 0) {          // rotor rail
    step = (rail_dir & 8) != 0 ? -0x200000 : +0x200000;
    if ((uint32)(rotor_rail + step) <= 0x40000000) {
        rotor_rail += step;
    } else {
        rail_dir ^= 8;
        control[6] &= ~2;
    }
}

if ((control[6] & 1) != 0) {          // gear rail
    step = (rail_dir & 4) != 0 ? -0x1000000 : +0x1000000;
    if ((uint32)(gear_rail + step) < 0x50000000) {
        gear_rail += step;
    } else {
        rail_dir ^= 4;
        control[6] &= ~1;
    }
}
```

A full rotor spool from zero to `0x40000000` takes 512 enabled ticks.
The endpoint comparisons above are the `HELO`/`CHIN` form; `WING` uses an
inclusive gear endpoint comparison and inserts the extra rail described in
§6.4. The helicopter decision logic sets `control[6] |= 0x02` when it has
a route or a combat target and its rotor rail is still zero. Lift scales with the rail,
so takeoff is gradual rather than instantaneous.

### 3.4 Terrain sample, collective lift and vertical state **[BYTES]**

The NPC tick samples the packed terrain height directly under the object:

```c
row_byte_off = ((z + 0x40000) >> 7)  & 0x3ff000;
col_byte_off = ((x + 0x40000) >> 17) & 0x00000ffc;
raw = *(uint32 *)(DAT_004291c4 + row_byte_off + col_byte_off);
terrain = (raw & 0xffffff00) >> 3;
clearance = y - terrain;
```

The terrain expression is algebraically the same direct reader documented
in the flight-model spec: `(raw >> 8) * 0x20`.

The lift ground/attenuation factor is:

```c
capped_clearance = clearance;
if (capped_clearance > 0x355548)
    capped_clearance = 0x355548;
ground_factor = 0x5d553e - capped_clearance;
```

The rotor/collective product is exact in multiplication order and width:

```c
descent_term = max(-vy, 0) >> 2;       // positive only while vy is negative
rotor_term = (rotor_rail >> 0x11) + descent_term;
collective_term = (uint8)control[3] + 0x4c;

t = (uint64)(uint32)ground_factor * (uint32)collective_term;
lift = (uint32)(((uint64)(uint32)t * (uint32)rotor_term) >> 32);
DAT_00494d80[obj] = lift;
```

Both multiplications are x86 unsigned `mul`; the second consumes only the
low 32 bits of the first product. In the normal positive-clearance input
range the first product usually fits in 32 bits, but a compatible
implementation should preserve the wrapping/low-word behaviour for
extreme terrain/negative-clearance inputs.

A secondary accumulated rotor/vertical-state value is also updated:

```c
excess_term = rotor_term + sar32(DAT_004a7dd8, 2);
if ((int32)excess_term >= 0)
    DAT_00484d80[obj] += excess_term << 0xd;
```

`DAT_00484d80` is consumed by aircraft plot/animation paths and is not
fed back into the force calculation in this tick **[BYTES+DECOMP]**.

### 3.5 Ground contact and landing **[BYTES]**

The move tick clears `grounded` to zero before evaluating terrain contact;
the byte is therefore recomputed each tick rather than being a sticky
landed-state latch. The contact height is terrain plus the type
underside/vertical offset:

```c
contact_y = terrain - template->field_98;
if (contact_y >= y) {
    ground_contact_align();            // slope alignment and terrain settle
    y = contact_y;
    ...
}
```

After the snap, the oracle forms sign-folding sums of pitch and roll using
its usual `x ^ (x >> 31)` idiom (one less than mathematical `abs` for
negative inputs). If the sum exceeds `0x18e38e20`, the object remains on
the airborne path rather than taking the soft-landing path **[BYTES]**.
Within the soft-attitude envelope the visible operations are:

```c
DAT_00488d80[obj] = 0x00080000;   // exact write; reuse/meaning on ground is open
vx = 0;
vz = 0;
vy += lift + DAT_004a7dd8;        // gravity/lift bias is signed
if (vy < 0)
    vy = 0;
grounded = 1;                      // unconditional in the soft-contact path
```

The soft-contact path then jumps directly to the final position
integration/drag tail, bypassing tilt-driven force construction for that
tick **[BYTES]**. A positive net vertical velocity is not clamped, so the
ensuing position integration can carry the aircraft above `contact_y`; on
the next tick the contact test fails and the normal airborne force path
resumes. Thus takeoff escape is one integration step delayed, not an
immediate same-tick branch.

There is no separate scripted “landing mode” integer in the decoded tick.
Landing is emergent from destination/collective commands, terrain contact
and rotor output. Hover is likewise emergent: the high-level logic chooses
collective and cyclic bytes, while the nonlinear ground factor and descent
term modify lift. There is no player-style HoverHold-centred-stick branch
in these NPC move routines.

### 3.6 Force-vector construction **[BYTES]**

Let:

```c
pi = (uint32)pitch >> 0x17;   // logical SHR, like the oracle
ri = (uint32)roll  >> 0x17;
yi = (uint32)yaw   >> 0x17;
L  = lift;                            // DAT_00494d80 computed above
```

The NPC body-frame force components are directly constructed from the
lift vector. There is no separate cyclic thrust term:

```c
Fvert = mul31(mul31(L, COS[pi]), COS[ri]);
Flong = mul31(mul31(L, COS[ri]), SIN[pi]);
Flat  = -mul31(mul31(L, COS[pi]), SIN[ri]);
```

Rotate the horizontal body components by yaw and add the shared wind or
environment acceleration terms:

```c
vx += mul31(Flong, SIN[yi])
    + mul31(Flat,  COS[yi])
    + DAT_00455c2c;

vz += mul31(Flong, COS[yi])
    - mul31(Flat,  SIN[yi])
    - DAT_00455c30;

vy += Fvert + DAT_004a7dd8;
```

Unlike the player/caseD path documented in the flight-model spec, the NPC
form applies the gravity/lift bias once at this point and does not add the
same random vertical turbulence slice in the integration tail.

### 3.7 Integration and drag **[BYTES]**

The final integration order is exact:

```c
x += vx;
z += vz;
y += vy;

vx -= sar32(vx, 8);
vz -= sar32(vz, 8);
vy -= sar32(vy, 8);
```

Positions are updated before velocities are damped. Drag is `255/256` of
the prior velocity per tick on all three axes. `sar` means negative
velocities round toward negative infinity in the shifted term, exactly as
on x86.

---

## 4. `HELO` behaviour - tick `0x00459288`

### 4.1 Decision structure **[BYTES+INFER]**

Every 16 ticks the helicopter performs a prioritized decision pass:

1. death/crash handling when hitpoints are nonpositive;
2. the expanded object scan `0044fe64` before target validation,
   acquisition, or navigation;
3. validation of the current target object and line of sight;
4. combat steering/fire-control if the target is usable;
5. otherwise route following or patrol/fallback control;
6. the terrain-probe chain unless the obstruction response bypassed it.

The obstruction call at `004593e1` returns a victim slot and victim
altitude. If the unsigned subject altitude is below that victim altitude,
the branch at `004593f6..0045940d` writes `control[3] = 0x87` and enters
the terrain chain at `00459756`; target validation, acquisition, and
navigation remain skipped. If the subject altitude is greater than or
equal to the victim altitude, the branch writes `control[3] = 0xff` and
jumps directly to the physics tail at `004598af`, bypassing even the
terrain chain and therefore consuming no terrain-escape RNG draw. The scan
helper's circular x-sort order, live-lane rereads, strict cube predicate,
and unsigned x-window termination are transcribed in `collision-spec.md`.

Target validation requires:

```c
target >= 0;
(object_flags[target] & 0xe0) != 0;
line_of_sight_check() succeeds;
```

The target flags byte is indexed by the target object register in the
oracle instruction bytes **[BYTES]**; the target index/LOS/range pipeline
is therefore exact at that level.

When a valid target exists and the rotor rail is zero, the routine sets
`control[6] |= 2`, starting rotor spool-up. The same rotor-start operation
appears in the route branch.

### 4.2 Target steering **[BYTES]**

For a valid target the routine computes horizontal bearing and range with
`fixed_atan2_bearing` using position deltas in the oracle's custom order:

```c
bearing, range = fixed_atan2_bearing(z_self - z_target,
                                     x_self - x_target);
yaw_err = wrap32(bearing - yaw);
DAT_0047ad80[obj] = yaw_err;       // raw error; no clamp in the HELO tick
```

The ECX range result is exact octagonal range as specified in §8. It is
also stored in the object state slot at `DAT_00490d80[obj]` in this path.

A time-of-flight/vertical correction is then estimated from horizontal
range **[BYTES]**. The operation is multiplication by the gravity/lift
bias, not division:

```c
q = u32(range) / 0x000d5552;         // unsigned division; 10 distance units
drop = ((q*q + q) >> 1);
drop = low32(drop * DAT_004a7dd8);   // signed IMUL; low dword participates
drop = -drop;
drop = u32(drop * 3) >> 3;           // LEA *3 then logical SHR
```

That correction is added into the desired vertical/elevation difference
before a second bearing call. Target vertical centre offset comes from the
target type record (`target_template+0x94`) and the firing object's own
geometry also enters the expression. The byte-exact ordering is **[BYTES]**;
treat its physical interpretation as ballistic/lead compensation rather
than a simple altitude-hold.

The elevation error clamp in the `HELO` tick is symmetric and is **not**
the shared steering-core pair:

```c
elev_err = wrap32(elevation_bearing - pitch);
elev_err = clamp_signed(elev_err, -0x11c71c60, +0x11c71c60);
DAT_0047cd80[obj] = elev_err;
```

No write to `DAT_00474d80[obj]` appears in this `HELO` target branch.
Some later fire-control paths copy `DAT_0047ad80/47cd80` into the shared
rate slots `DAT_00472d80/478d80/476d80` as decision state; the NPC move
routine still does not execute the shared rate-chase integrator **[BYTES]**.
The asymmetric shared-core clamp documented in §8.2 therefore must not be
retrojected into the helicopter move tick.

### 4.3 Waypoint route following **[BYTES+INFER]**

`waypoint` indexes the mission waypoint tables documented in the mission
specification:

```c
wx = DAT_0045ffb0[waypoint];
wz = DAT_00460330[waypoint];
bearing, range = fixed_atan2_bearing(z - wz, x - wx);
```

The capture/proximity threshold is:

```c
range <= 0x029aaa04
```

On reaching that threshold the helicopter first sets one bit in the
squad/unit awareness bitmap `[BYTES]`:

```c
bit_index = (unit << 8) + waypoint;        // integer add; low 8 bits do not overlap in practice
DAT_00462408[bit_index >> 3] |= 1 << (bit_index & 7);
```

It then advances or remaps the waypoint. The byte-exact logic is **[BYTES]**:

```c
old = waypoint;
remap = DAT_004606b0[old];
next = old + 1;
if (remap != 0xff)
    next = remap;
waypoint = next;
```

Thus `0xff` means “use the numerically next waypoint”, while any other
value is an explicit jump/target index. There is no terminal-sentinel
preservation in this sequence; wrapping or mission-table termination must
be supplied by the waypoint data itself.

For lateral steering the bearing error is quantised with a small rounding
bias and turned directly into control bytes **[BYTES]**:

```c
q = sar32(wrap32(bearing - yaw) + 0x00800000, 0x18);
n = wrapping_neg_i32(q);
control[2] = low8(n);
control[0] = low8(sar32(n, 3));
```

The pseudoabs arithmetic visible in the instruction stream is dead in this
route branch; the byte stores use signed `-q`. This is not the player-style
desired-rate chase. It is direct quantized proportional control refreshed
at the 16-tick decision cadence.

### 4.4 Cruise, hover and terrain avoidance constants **[BYTES]**

The `HELO` decision code contains these exact control-byte writes in its
non-engaged/route fallback paths:

```text
control[1] = 0xf1       // -15 cyclic pitch
control[0] = 0
control[2] = 0xfb       // -5 pedal/yaw bias
control[3] = 0xcd       // 205 collective command
control[4] = 0
```

In the target-engagement branch the helicopter writes collective command
`0x91` (145). Terrain avoidance uses `0x87` (135) in the very-clear descent
case and `0xff` (255) for active escape. The branch ordering is byte-exact
**[BYTES]**:

1. probe `position + velocity` with altitude margin `0x0013fffb`;
   if terrain plus margin has reached the aircraft, jump directly to the
   avoidance writer;
2. otherwise, when that one-tick clearance is at least `0x0092aa86`, write
   `control[3] = 0x87`;
3. probe `position + (velocity << 5)` with margin `0x000ffffc`; proximity
   enters the same avoidance writer;
4. probe `position + (velocity << 6)` with margin `0x000ffffc`; if this
   probe is clear, skip avoidance, otherwise enter the writer.

Probe points are biased by `0x00100000` and sampled through the coarser
heightfield pointer `DAT_004291cc` with x/z shifts `0x13`/`0x0b`, not
through the direct ground-contact sampler `DAT_004291c4`. Proximity tests
are the oracle's unsigned borrow tests after subtracting altitude.

The shared avoidance writer adds `(uint32)excess >> 6` to vertical velocity,
selects pitch-noise bias `0x0f` when the excess is at least `0x000aaaa8` or
`0x04` otherwise, consumes one master RNG value, then writes:

```text
control[3] = 0xff
control[0] = signed_low_rng_byte >> 5
control[1] = (signed_rng_bits8_15 >> 5) + bias
```

The two arithmetic shifts are byte-sized signed operations on `AL` and `AH`
from the same RNG value. This closes the former branch-ordering gap.

No evidence of multi-helicopter formation logic exists in `HELO`. There is
no leader offset, station-keeping table or neighbour-following term in the
tick. Its formation behaviour is limited to shared squad awareness bits
and waypoint-route coordination.

### 4.5 Death/crash path **[BYTES]**

When hitpoints are nonpositive the tick does not continue normal flight.
The visible sequence:

- clears the render/LOD byte at `DAT_00466d80[obj]`;
- uses `0x7c` as a death/crash timer or state value in
  `DAT_00464580[obj]`;
- invokes kill bookkeeping `0x0043a7c8`;
- randomises the control dword;
- spawns eight debris objects in a loop through `0x004386d1`;
- invokes wreck/fire spawn `0x004a86dc` with type index `0xb`;
- depending on an RNG low bit and the aircraft/ground state, either falls
  through to the common integration tail or re-templates the object around
  type index `0xe` and spawns additional debris/fire.

This path is included for completeness; exact crash-template semantics are
part of the object-destruction system rather than aircraft steering.

---

## 5. `CHIN` behaviour - tick `0x0045b14a`

### 5.1 Relationship to `HELO` **[BYTES]**

`CHIN` uses the same secondary hook as `HELO` and is a byte-for-byte copy
of the `HELO` control/decision/physics skeleton with a unique prologue and
a small set of tuning constants. It is not a separate unarmed transport
brain: the same target validation, route logic, weapons-selection branches
and rocket/Stinger/Hellfire spawn calls are present.

The unique prologue, executed before the common body every tick, is:

```c
ai_flags |= 8;
DAT_00486d80[obj] += 0x01000000;
```

`DAT_00486d80` is consumed by the `CHIN` plot routine `0x0045af2f` as a
phase angle through the sine table for articulated tandem-rotor/part
motion **[DECOMP]**. The increment is `1/256` of a full angle turn per
tick (256 ticks per revolution in angle space). This prologue is therefore
primarily animation/articulation state, not evidence of a distinct flight
model.

### 5.2 Tuning differences **[BYTES]**

At corresponding control-decision locations, `CHIN` differs from `HELO`
as follows:

| Context | `HELO` | `CHIN` |
|---|---:|---:|
| target-engagement collective write | `0x91` | `0xfa` |
| fallback/cruise collective write | `0xcd` | `0xfa` |
| first terrain/clearance comparison | `0x0092aa86` | `0x010aaa68` |
| later terrain-probe altitude bias | `0x000ffffc` | `0x0042aa9a` |
| terrain-avoidance obstacle threshold | `0x000aaaa8` | `0x001aaaa4` |
| first terrain-avoidance shift/count select | `0x0f` | `0x0c` |
| second terrain-avoidance shift/count select | `0x04` | `0x02` |

The target-approach distance tests themselves are not retuned: both
helicopters use `0x010aaa68` and `0x05baa93c` in the corresponding branch
**[BYTES]**. Interpretation **[INFER]**: the Chinook is tuned as a
heavier/liftier helicopter. It commands much higher collective bytes and
uses altered terrain-clearance/avoidance thresholds, but its manoeuvre
decision tree is otherwise the helicopter one. There is still no separate cargo-drop,
troops or formation brain in the decoded tick.

---

## 6. `WING` behaviour - tick `0x0045be4f`

### 6.1 Command mailbox **[BYTES+DECOMP]**

`WING` has a front-end absent from both helicopter routines. It consumes
the global command mailbox `DAT_00449b3c` every 16-tick decision pass:

```c
cmd = DAT_00449b3c;
DAT_00449b3c = 0;
if (cmd != 0) {
    DAT_0042e1b8 = cmd;   // last command/state
    DAT_0042e1bc = cmd;   // wingman event id consumed by WINGMAN trigger
    ...
}
```

The shared object-control command nibble `0xc` in the player/caseD body is
a writer of `DAT_00449b3c` **[DECOMP]**. This establishes the communication
path: control records can post one dword to the fixed-wing/wingman brain,
and trigger condition `WINGMAN` observes the event through `DAT_0042e1bc`.

Decoded command values are numeric, not ASCII. Their player-facing names
are not proven by the executable bytes. The observed behaviours are:

| Value | Byte-decoded effect |
|---:|---|
| `5` | compute a leader-forward formation destination ahead of the leader object and store it in `DAT_0042e1b0/b4` |
| `7` | store the aircraft's own current x/z in `DAT_0042e1b0/b4`, producing a hold/station destination |
| `8` | steer using the stored destination `DAT_0042e1a8/ac` |
| `9` | write zero to the aircraft hitpoints/state dword, triggering the death path |
| `4` or `6` | scan the cached top-three threat/leader candidates `DAT_00449b48/4c/50` and copy a valid object index into the target slot when team/target bits allow |
| `2` or `3` | interact with target/object validation and air-flag branches; exact semantic names remain **[OPEN]** |

Values 4/6 are attack/target-handling modes rather than formation modes
**[INFER]**, because their visible work is target-index selection from the
scan candidate slots.

### 6.2 Formation behaviour **[BYTES]**

Command 5 is genuine formation-following logic. It uses the first entry in
the player-slot-to-object mapping table as the leader:

```c
leader = DAT_004a7d94[0];
back_index = (yaw[leader] + 0x80000000) >> 0x17;  // opposite heading

goal_x = x[leader] + hi32s(0x0e9551b0 * SIN[back_index]);
goal_z = z[leader] + hi32s(0x0e9551b0 * COS[back_index]);

DAT_0042e1b0 = goal_x;
DAT_0042e1b4 = goal_z;
```

The multiply is signed high-32 with no final doubling, not `mul31`. Thus
the effective standoff is half the nominal magnitude constant at full
sine/cosine amplitude. Physical forward is `(-sin yaw, -cos yaw)`; adding
the sine/cosine vector at `yaw + pi` therefore places the point ahead of
the leader, not behind it. This is a single leader-forward offset; no
evidence of multi-ship echelon offsets, lateral wing positions or a
formation table exists in the tick.

Another navigation branch computes a leader-relative reference with the
smaller constant `0x021554d0` using the same high-multiply pattern. That
branch is used for command values other than 5/7/8 in the steering switch
**[BYTES]**, but its tactical meaning is not yet pinned down **[OPEN]**.

### 6.3 Startup gate and obstruction response **[BYTES]**

Before target validation or navigation, the decision pass handles rotor
startup and then calls the expanded object scan every time:

```text
if rotor_rail[obj] == 0 and (
    player_handoff_slot >= 0
    or master_tick >= 0x4b0
    or packed_control_byte3[leader] != 0
):
    control[6] |= 0x02
```

This is `0045c061..0045c0a0`. The leader test is the raw packed
control-record byte at `[leader*8 + 0x46ed83]`; it is not the processed
effective-collective lane. Consequently a zero prerecording/startup byte
holds the wingman rotor off even though a neutral flight control is `0x80`
once input is flowing. Targetless navigation never writes rotor bit `0x02`.
The only other WING startup write is in the valid-target engagement branch
at `0045c146`, again without aux-rail bit `0x04`.

At `0045c0a1` the pass unconditionally calls scan helper `0044fe64`; the
helper's circular x-sort order, live-lane rereads and strict cube predicate
are transcribed in `collision-spec.md`. On a hit it receives the victim
slot and victim altitude and writes only collective:

- if the unsigned subject altitude is greater than or equal to the victim
  altitude, control byte 3 is `0xff` and control jumps directly to the
  physics tail at `0045c7f4`;
- if the subject is below the victim, control byte 3 is `0x87` and control
  jumps into the terrain-probe chain at `0045c69b`, bypassing handoff,
  target validation, acquisition and navigation;
- neither branch writes cyclic/yaw bytes, performs lateral avoidance,
  invokes a damage path, or treats the player specially.

Thus a static-object hit can make the wingman climb in place but cannot
steer it around the object. This collective-only response is the complete
oracle WING obstruction behavior.

### 6.4 Fixed-wing steering differences **[BYTES+INFER]**

The middle of `WING` is recognisably derived from `HELO`: it still uses
`fixed_atan2_bearing`, target/waypoint range tests, the same control-byte
positions, similar rails, the same simplified force-vector skeleton and
the same final `v -= v >> 8` integration. It is not the full player/caseD
integrator.

Important decoded differences:

- the command mailbox/formation front-end described above;
- the terrain/collision logic tests additional command states before
  committing to target tracking;
- target selection can use `DAT_00449b48/4c/50`, the top-three weighted
  scan candidates maintained by the shared target scanner;
- control mask `0x04` drives an additional rail in `DAT_00490d80[obj]`,
  interpreted as fixed-wing propulsion/throttle **[INFER]**: step
  `0x01000000`, endpoint `0x40000000`, direction bit `0x02` in
  `DAT_004a3580[obj]`; when the rail is below the endpoint
  the flight logic sets control mask `0x04` to spool it;
- speed/range threshold selection uses two constant pairs:
  - `near=0x010aaa68`, `far=0x05baa93c` when object flag bit `0x20` is set;
  - `near=0x00855534`, `far=0x042aa9a0` when that bit is clear;
- a terrain-probe comparison uses `0x006aaa90`, lower than the helicopter
  values;
- the weapon-fire path has the wingman-specific homing override described in
  §7;
- after the rail updates, the gear position is fed through
  `template->field_98 = -(hi32u(0x00077ffd * gear_rail) + 0x000bfffd)`
  with wrapping 32-bit arithmetic. This mutates the type-record vertical
  offset used by the terrain-contact test, coupling contact height to gear
  state **[BYTES]**; because the type record is shared, the cross-instance
  consequences need golden verification **[OPEN]**.

`WING` should therefore be implemented as a command-driven wingman
fixed-wing derivative of the NPC aircraft template, not as a helicopter
with a different model. Hover is not a meaningful `WING` mode in the decoded
logic: navigation continually steers toward command/leader/destination
points and its speed/terrain envelope differs from `HELO` **[INFER]**.

### 6.5 Decision-pass structure **[BYTES+DECOMP]**

The full `wing_move_tick` decompile establishes the 16-tick decision pass:

1. The mailbox side effects for commands 5/7/9 run at consumption. Commands
   1/2/3/4/6/8 have no accept-time side effect; their behavior lives
   entirely in the per-pass scan/steering tree below.
2. Once airborne with the gear rail at least `0x10000000`, the pass writes
   gear-control bit `control[6] |= 0x01` (`0045c040..0045c060`).
3. The unspooled-rotor startup gate and the unconditional expanded object
   scan of §6.3 run next. An obstruction hit bypasses all target and
   navigation logic for the pass.
4. A nonnegative player handoff slot is then consumed before ordinary
   retention. A slot distinct from the WING object whose victim flags have
   any `0xe0` bit set is copied directly into the target lane and enters
   engagement without the 512-tick/line-of-sight conjunction. Equality with
   the WING object or a victim with all `0xe0` bits clear invalidates both
   the handoff slot and the current target (`0045c0d2..0045c102`).
5. Ordinary target validation is a strict conjunction: target object flags
   masked by `0xe0` nonzero, object-phased `(phase & 0x1ff) != 0`, and a
   carry-clear line-of-sight result. A valid target enters the engagement
   branch directly.
6. A targetless pass **always scans**, regardless of the last command -
   including command zero and the hold/scout/base orders. Only the scan
   entry point differs. The scan epilogue writes the best candidate into
   the target slot directly; a scan pass that retains a target then ends
   without writing navigation or fire-control bytes, so the previous
   control bytes persist until the next pass validates the fresh target.
7. Post-scan retention filters at `0045c448..0045c516`:
   - command 2 clears the scan result unless target flags bit `0x10` is
     set; command 3 clears it when bit `0x10` is set;
   - command 4 never retains - follow-and-evade is weapons-hold;
   - command 6 ignores the scan ordering and instead walks the top-three
     candidate slots `DAT_00449b48/4c/50`, retaining the first candidate
     whose own target link is the leader object `DAT_004a7d94` and whose
     flags carry bit `0x20` - cover-me intercepts the player's attackers.
8. Targetless navigation destinations, in priority order:
   - commands 2/3/4/6 with scan candidates present steer the **intercept
     branch**: the bearing to the best candidate, averaged with the second
     candidate's bearing via arithmetic-shift halving
     `bearing1 + ((bearing2 - bearing1) >> 1)` when both exist, always at
     the fast speed word `0xe6d5` - control byte 1 `= 0xd5`, control byte 3
     `= 0xe6`. This is the wingman's visible pave/intercept behavior;
   - command 8 steers toward the stored base `DAT_0042e1a8/ac`;
   - commands 5/7 steer toward the stored command goal `DAT_0042e1b0/b4`;
   - every other command steers toward the continuously recomputed leader
     reference: `(yaw[leader] + 0x50000000) >> 0x17` indexing the trig
     tables, scaled by `0x021554d0` with the plain high-32 product - a
     close forward-right echelon relative to the leader, much closer than
     the order-5 leader-forward offset. **The WING tick contains no compiled
     mission route steering at all.**
9. Destination steering bytes at `0045c60f..0045c69a`: when the octagonal
   range to the destination is below `0x00c7ffcf` the wingman loiters -
   control byte 0 `(rng >> 5)`, control byte 1 `(rng >> 13)` sign extended,
   control byte 2 zero, consuming one RNG draw per decision pass. Outside
   loiter range the speed word is `0xc3eb`, or `0xe6d5` when range exceeds
   `0x042aa99f`; the low byte goes to control byte 1, the high byte to
   control byte 3. The steering byte is
   `-(((bearing - yaw) + 0x16c16c0) >> 0x18)` truncated to a byte, and
   control byte 0 is that value arithmetic-shifted right by 3.

### 6.6 Scan entry points `004502ec/004502d6/00450302` **[BYTES]**

The three scan entries preload the bias cells `DAT_00449b68/00449b6c`
before entering the shared scanner tail at `0045030e`:

| Entry | `DAT_00449b68` | `DAT_00449b6c` | Used by |
|---|---:|---:|---|
| `004502ec` | `0` | `0x14d55020` | WING command 2 |
| `004502d6` | `0x14d55020` | `0` | WING command 3 |
| `00450302` | `0` | `0` | all other WING commands, GUN1-family rescan |

The tail stores the current target in `DAT_00449b44`, computes the enemy
team mask `(flags & 0xc0) ^ 0xc0` (forced to `0xc0` when zero) into
`DAT_0044fe60`, and calls scanner `FUN_00450127`. In the scanner the
octagonal approximated range `max + 5/16·min` is the base weight;
candidates with flag bit `0x20` clear add `0x1a0aa428`, bit-`0x20`-set and
bit-`0x10`-clear candidates add `DAT_00449b6c`, both-set candidates add
`DAT_00449b68`. Lowest weight ranks first; the top three object/weight
pairs land in `DAT_00449b48/58`, `4c/5c`, `50/60`. Candidates behind the
scanner's forward hemisphere are rejected unless control bit `0x01` is
set, and line of sight is evaluated only for candidates surviving the
third-place weight cutoff. When the best candidate equals the previous
target the scanner hands off to the second candidate when one exists.
Acquisition writes the per-unit awareness byte `DAT_00462188[unit] = 1`,
sets the unit-pair relational bit in the `DAT_004621c8` matrix indexed by
`(scanner_unit << 6) | target_unit`, and writes `DAT_00460d34 = 0x1a4`
when the acquired target index is below 10 (the player object slots).
Control bit `0x08` still exits through the clear-both-targets branch after
awareness writes - passive placements see but do not retain.

### 6.7 Engagement-branch corrections **[BYTES+DECOMP]**

The fire cone and steering byte quantize the **horizontal bearing error**,
not the elevation error: byte `((yaw_err + 0x800000) >> 0x18)` sign-folded
through the oracle pseudoabs. The fire gate differs per verb **[BYTES]**:
WING uses `cmp dl,0x0c; jbe` at `0045c22b` (magnitude `<= 0x0c`) while the
HELO verb uses `cmp dl,0x0f; jbe` at `00459533` (magnitude `<= 0x0f`), so
the wingman's fire window is narrower than an ordinary helicopter's. The
steering cone boundary is `0x1e` in both. Inside the fire gate, WING
fire is suppressed while the leader object `DAT_004a7d94` is closer than
`0x00355548` horizontal units - a friendly-fire safing at
`0045c24d..0045c292`. A second clause then subtracts the leader bearing
from `[obj*4 + 0x41be4c]`, folds it through the oracle pseudoabs, and
suppresses fire when the result is below `0x02d82d80`. That address is
not a meaningful per-object angle array. The flat dword at `0x41be4c`
is the renderer camera-yaw/scratch cell; the neighboring scratch cells
end at `0x41be68`, active renderer code begins at `0x41be6c`, and mission
objects are allocated from dynamic slot 10 upward. A real WING placement
therefore reads renderer instructions and self-modifying patch bytes, not
a wingman bearing. In C6M6, for example, the WINGMAN placement follows
190 preceding placements, putting it at expected dynamic slot 200 when
all prior constructors succeed; its indexed dword overlaps the renderer
instructions at `0x41c16c`. This second clause is an oracle memory-overlap
defect, not a reliable line-of-fire safety check **[BYTES]**.

A second fire-time gate sits inside both weapon-class branches
**[BYTES]**: at `0045c2ce..0045c2e1` (mode 0) and `0045c337..0045c346`
(ordnance) the oracle compares the target slot against the player
handoff slot `DAT_004a7d80`, and when they are equal it calls the shared
line-of-sight helper `004506e7` and suppresses the shot on failure. The
handoff entry at `0045c0d2` copies the slot into the target lane without
the validation conjunction's LOS test, so this fire-time recheck is the
only sight gate a handoff engagement ever receives; ordinary
scan-validated targets skip it because validation already ran the same
helper.

Weapon-class selection: the mode-0 gun branch is taken when the
target's flags bit `0x20` is clear **or** `(phase & 0x80) == 0`;
otherwise ordnance requires `(phase & 0x70) == 0` (or `0x170` with
control bit `0x10`) and selects mode 2 for bit-`0x10`-set targets,
mode 3 for bit-`0x10`-clear targets, or mode 1 when control bit `0x40`
is set. The mode-0 fire request also commits the gun-servo lanes from
the desired fire-control lanes in the same instant
(`472d80 <- 47ad80`, `478d80/476d80 <- 47cd80` at `0045c2e1..0045c304`),
so the type-7 constructor builds the round exactly on the target bearing
with the time-of-flight elevation correction rather than along the nose;
the HELO verb performs the identical commit at `00459576..00459592`.
The time-of-flight drop correction is the triangular number
`(q*q + q) >> 1` with `q = range / 0xd5552`, scaled by gravity times `-3`
and shifted right by 3 in wrapping 32-bit arithmetic. The randomized
weave roll is `((rng >> 5) + 6)` as a signed byte, negated when control
bit `0x04` is set; the roll byte is the high half of the control word and
survives the close (`pitch = 0x14`) and far (`pitch = 0xe7`) range-class
writes, which overwrite only the pitch low byte. There is no
player-target range halving; the range classes are exactly the two
constant pairs of §6.4.

---

## 7. `AIRP` behaviour - tick `0x0045cedf`

`AIRP` is the generic fixed-wing AI move verb (stock movers include the
WARTHOG, SU25 and AC130 `.AI` records with `airp` as the move
routine). It lives in the unpartitioned instruction region that fn-db
mislabels: no decompile exists, so this section is a byte-level
transcription **[BYTES]**. The body runs `0x0045cedf..0x0045d914` with
EDI = object slot. All lane accesses use the shared per-object parallel
arrays (`DAT_0043f2e0` x, `DAT_004412e0` z, `DAT_004432e0` alt,
`DAT_0047ed80` yaw, `DAT_00480d80` pitch, `DAT_00482d80` roll,
`DAT_00496d80` vx, `DAT_00498d80` vz, `DAT_0049ad80` vy,
`DAT_0046ed80..87` packed controls, `DAT_0046bd80` route byte,
`DAT_0046c580` capability byte, `DAT_0046cd80` hit-points lane,
`DAT_004a2d80` ground-contact byte, `DAT_00449b14` cadence cell).

### 7.1 Death gate - `0x0045cedf` **[BYTES]**

`if (hit_points_lane <= 0)`: when the contact byte is clear, increment
the `DAT_0049cd80` death counter; at count 2, one master-RNG draw
(`0x45cf0e`) seeds all four control bytes via `& 0x8f8f8f`, then 12 TOSS
chunks (`004386d1`, EBX=0xc) and the AIRBOOM effect (`004a86dc`,
EBX=0xb). When the contact byte is set, the object is retemplated in
place: `type += 0x100`, flags/hp re-read from the new record
(`004a9cd0(0xd)` fire, `004a88d2` smoke, `0043a7c8` classify, 0xc TOSS
chunks), then tail-jumps `004a863a` (terrain explosion).

### 7.2 Live path and cadence - `0x0045cfbd` **[BYTES]**

`DAT_00484d80 += DAT_0048ed80 >> 3` every tick (auxiliary rail into the
angle lane). Every 4 ticks (`DAT_00449b14 & 3 == 0`) the
`DAT_004a6d80` counter cycles 0→1→2→0. The decision block is gated on
`DAT_00449b14 & 0xf == 0`; everything between `0x45cffe` and the probe
convergence at `0x45d317` runs only on that 16-tick cadence. When the
gate fails the verb jumps straight to the jitter/terrain tail at
`0x45d45f`.

Inside the decision block:

- if `DAT_0046bd80 != 0` and `DAT_0048ed80 == 0`, set control bit
  `control[6] |= 2`;
- `call 0044fe64` - the shared expanded-object obstruction scan. On a
  hit, compare own alt to victim alt: at/above → `control[3]=0xff`,
  `control[1]=0x0a`, jump to jitter tail; below → `control[3]=0xc3`,
  `control[1]=0xf6`, jump to the terrain-probe chain;
- target lane `DAT_0048ad80`: if negative, or target `flags & 0xe0 == 0`,
  or `(DAT_00449b14 & 0x1ff) == 0`, or LOS check `004506e7` fails →
  jump to the no-target path `0x45d20e`;
- otherwise (valid visible target): `control[3]=0xe1`; bearing to
  target via `00453c63`, `DAT_0047ad80 = bearing − yaw`,
  `DAT_00490d80 = horizontal range`; lob/drop correction
  `q = range / 0xd5552`, `drop = ((q*q + q) >> 1) * gravity` negated,
  `*3 >> 3`; then pitch error via `00453c63` on the drop-adjusted
  target centre into `DAT_0047cd80`;
- control pick at `0x45d159`: quantize `(yaw_err + 0x800000) >> 0x18`
  sign-folded. `dl <= 6` → near-cone at `0x45d19d` (unless capability
  `& 0x10` and `DAT_00449b14 & 0x60`: copy `47ad80`→`472d80`,
  `47cd80`→`478d80`/`476d80`, `control[7]=0`, `control[4]=1` - the
  fire-request write); `dl <= 0x10` → steering write; else if range
  `>= 0x74aa8d8` → fixed-rate turn `al = 0x2d` (`0x50` when capability
  `& 0x02`), else jump to jitter tail;
- steering write `0x45d1e5`: `control[0] = -quantized`,
  `control[1] = 0`, `control[2] = (-quantized) - ((-quantized) >> 2)`.

### 7.3 No-target path - `0x0045d20e` **[BYTES]**

`DAT_0047cd80 = DAT_0047ad80 = 0`, then `call 00450302` - the unbiased
threat-scan entry. Carry set (no candidate) → probe chain. Otherwise
`control[4] = 0`, then route following: if `DAT_0046bd80 != 0` write
`control[1]=0`, `control[3]=0xeb` and steer toward the compiled
waypoint lane (`[route*4 + 0x45ffb0]`/`[route*4 + 0x460330]`); on
capture (`range <= 0x29aaa04`) latch the visited bit in the
`0x462408` awareness bitmap and advance `DAT_0046bd80` through the
`0x4606b0` chain (0xff means sequential next). While uncaptured, the
steering write is `control[0] = fold(bearing − yaw)` and
`control[2] = fold − (fold >> 3)`. With `DAT_0046bd80 == 0` the
aircraft cruises: `control[0]=0xe7`, `control[1]=0`, `control[2]=0xee`,
`control[3]=0xc3`, `control[4]=0`.

### 7.4 Terrain lookahead and escape - `0x0045d317` **[BYTES]**

Three packed-cell terrain probes with the shared
`+0x100000`/`shr 0x13`/`shr 0xb`/table-`0x4291cc` addressing: near
(position + v·1, bias `0x1aaaa4`), mid (v·32), far (v·64). A probe
whose level is at/above altitude escapes: `call 00450876` (draw site
`0x45d439`), `control[3]=0xff`, `control[0]=al>>4`, `control[1]=0x0a`,
`control[2]=al>>1`. The near-probe fail path also writes
`control[3]=0xc8` when clearance exceeds `0x14d5502`.

### 7.5 Jitter tail - `0x0045d45f` **[BYTES]**

Shared with HELO/CHIN/WING: apply the packed control bytes
(`482d80 -= sx(c0)*3<<0xf`, `480d80 += sx(c1)*3<<0xf`, decay both by
`>>6`), then gated on `DAT_004a2d80 == 0` a master-RNG draw (site
`0x45d4be`) - `>>0x16` into `DAT_00488d80` and `DAT_0047ed80` minus the
same. The every-4-tick `DAT_004a7580` decrement and the every-8-tick
weapon block follow: when `control[7] == 0` and (`control[4] != 0` or
`control[6] & 0x80`), fire: clear `control[4]`, write the spawn globals
(`0x4243dc`/`0x4243fc`/`0x42441c` attitude, `0x4242b4/b8/bc` position,
`0x424464` scale, `0x4243d8` flag), displace the mount via `00425744`
on the type record, set `DAT_004a7580 = 4`, `call 004a9e65` (weapon
spawn).

### 7.6 Actuator rails - `0x0045d5de` **[BYTES]**

`control[6] & 2` drives `DAT_0048ed80` by `±0x200000` (direction latch
`DAT_004a3580` bit 0x08, endpoint `0x40000000`, toggle clears the
request). `control[6] & 1` drives `DAT_00492d80` by `±0x1000000`
(direction latch bit 0x04, endpoint `0x50000000`) and reports
`AX=0x805` through `0040db7e` on the rising edge.

### 7.7 Altitude guard, detection signature, turn inertia - `0x0045d682` **[BYTES]**

`alt > 0x6000000` and `vy < 0` halves `DAT_0049ad80`. The coarse
level-1 cell probe (`+0x40000`/`shr 0x11`/`shr 7`/table-`0x4291c4`)
yields `ebp` = terrain; the clearance `terrain − alt` is clamped into
`[-0x92aa86, 0)`; the detection-signature write at `0x45d717` combines
`(clearance << 3) − 0x42aa9a0` with `(yaw_rate lane >> 6)` adjusted by
sign into `DAT_00469580`. `DAT_00494d80 = control[3] * (DAT_0048ed80
>> 0x10)` (collective-modulated turn inertia lane).

### 7.8 Contact and ballistic integration - `0x0045d73a` **[BYTES]**

Contact byte cleared, then `ebp − type+0x98 >= alt` selects the
contact branch: `call 004a82f1` (four-probe align), `alt = ebp`, zero
`DAT_00496d80`/`DAT_00498d80`, `DAT_0049ad80 += (DAT_004a7dd8 >> 1) +
DAT_00494d80` clamped `>= 0`, set contact byte, skip to the final
integrate. Airborne branch: wind-advected ballistic transform -
`DAT_0049dcc`/`c4`/`c8` globals accumulate `vy*tab[ebp]` terms through
the `0x4531b0`/`0x4533b0` trig tables (pitch/roll decomposition),
`vx += f(pitch,roll) + wind x`, `vz`, `vy += gravity/2 + turn`. Final
integrate `0x45d8bf`: `x += vx`, `z += vz`, `alt += vy`; then
`vx -= vx >> 7`, `vz -= vz >> 7`, `vy -= 2*(vy >> 7)` - the ~1.5%
drag model.

---

## 8. AI aircraft weapon engagement

### 8.1 Fire-control gate **[BYTES+INFER]**

All three aircraft ticks contain the same ordnance branch shape. Weapon
release is gated by:

1. a valid/visible target selected by the decision logic;
2. angular-error tests computed from bearing error before the branch;
3. weapon/burst control bytes in `control[4]`/`control[7]`;
4. for rocket/Stinger/Hellfire modes, finite-ammunition accounting bit
   `ai_flags & 0x20`: when the bit is clear the ammunition check is bypassed;
   when it is set the relevant positional ammunition byte must be nonzero and
   is decremented;
5. for mode 0, the byte-visible burst/trigger gate documented in §7.2.

The exact angular gate is quantised through the same
`(+0x00800000) >> 0x18` bearing-error conversion used in steering. `HELO`
compares the low byte of the sign-folded pseudoabs magnitude against `0x0f`
and `0x1e`; the corresponding `WING` sequence uses `0x0c` and `0x1e`. In
units of 1/256 circle, the `HELO` thresholds are approximately ±21 degrees
for the direct-fire cone and ±42 degrees for the steering-only cone, subject
to the oracle pseudoabs negative-input off-by-one **[BYTES]**.

### 7.2 Ordnance classes actually spawned **[BYTES+DECOMP]**

`control[7]` selects among four weapon modes. The branches are common to
`HELO`, `CHIN` and `WING` unless noted:

| `control[7]` | Gate/ammo byte | Spawn path | Hard-coded type index |
|---:|---|---|---:|
| 0 | burst byte `control[4]` nonzero, or trigger mask `control[6] & 0x80` when it is zero; no positional ammunition decrement is visible | type-7 projectile spawner `0x004a8ac5` in `HELO`/`CHIN` (callers `0x00459a28`, `0x0045a43b`); the `WING` mode-0 tail at `0x0045c97f` instead calls the sibling constructor `0x004a8bee` | 7 - gun/cannon projectile template **[INFER: class-0 gun]** |
| 1 | `DAT_004a3d80[obj]` decremented | `0x004a8df9` | 5 - rocket projectile template |
| 2 | `DAT_004a4d80[obj]` decremented | `0x004a846d`, `EBX=1` | 1 - Stinger-family template |
| 3 | `DAT_004a4580[obj]` decremented | `0x004a846d`, `EBX=6` | 6 - Hellfire-family template |

The type indexes are established by the type-table stride and call-site
immediates documented in `ai-behavior-spec.md` §9.5. Firing checks and
ordnance-count decrements happen before the spawn call when accounting is
enabled. `ai_flags & 0x20` is not a permission bit in the
rocket/Stinger/Hellfire branches: clear bypasses the ammunition byte test
and decrement (infinite ammunition), while set requires a nonzero byte and
decrements it. The mode-0 branch does not perform that bit test in its
byte-visible gate; its gate is the burst byte/trigger-mask combination above
**[BYTES]**.

In `HELO`/`CHIN`, the mode-0 path uses hard-coded model-part index 7 for
its muzzle offset and the nonzero ordnance modes alternate model-part
indices 5 and 6 using `DAT_004a3580[obj]` bit 1. The `WING` variant uses
part index `0x0c` for mode 0 and alternates ordnance parts `0x0f`/`0x10`.
After applying the mode-0 muzzle offset, the WING path invokes positional
one-shot helper `0040db7e` at `0045c973` with `AX=0x0c02` - sound number 12
(`CANNON.WAV`), range class 2 - and then writes noise byte 4 at `0045c978`
**[BYTES]**. All variants set `DAT_004a6d80[obj] = 4` in mode 0 before
invoking the type-7 projectile spawner. Hardpoint part alternation is
consistent with left/right weapon stations **[INFER]**.

`WING` adds a decisive homing override after the class-3 spawn:

```c
spawned_obj = ESI_result_of_spawn;
obj_tick_fn[spawned_obj] = 0x004a96f5;
```

`0x004a96f5` is the fully homing/fire-and-forget missile tick documented
in `ai-behavior-spec.md` §9.5. Thus the wingman brain turns the spawned
type-6 round into a homing missile even when the same template without
the override would use the ordinary Hellfire behaviour. `HELO` and `CHIN`
do not execute this override in their decoded branches **[BYTES]**.

### 7.3 Salvo/burst timing **[BYTES+INFER]**

Before spawning, the routines copy the firing aircraft position and
orientation into the projectile-spawn globals and derive a model-part
muzzle offset. For modes 1–3, `control[4]` is a burst count: the weapon
branch requires it to be nonzero, decrements it once per 8-tick weapon
update, and fires one round on each such update until the count reaches
zero. The mode-0 gun path resets `control[4]` to zero when it fires and
instead uses the `control[6] & 0x80` trigger mask as its recurring gate.
`DAT_004a6d80[obj] = 4` is byte-visible in the mode-0 path; no equivalent
direct write is visible in the mode 1–3 path before their projectile
spawn calls. Weapon logic runs on the 8-tick cadence, so a mode-0 value
of 4 is approximately a 32-tick nominal cooldown if that byte is the
recoil/fire timer consumed by the common display/fire systems **[INFER]**.

### 7.4 Type-7 tracer constructor composition **[BYTES]**

Both mode-0 constructors share one body shape (`0x004a8ac5` at
`0x004a8b16..0x004a8b47`, `0x004a8bee` at `0x004a8c36..0x004a8c67`):

1. The round's attitude lanes are copied from the launcher attitude lanes
   `0x480d80`/`0x482d80`/`0x47ed80`; the pitch lane additionally sums
   servo lane `0x478d80` (gun elevation) and the yaw lane sums servo lane
   `0x472d80` (gun azimuth). The roll lane passes unmodified.
2. The impulse `(0, -0xd5552, 0)` rotates through that servo-adjusted
   new-object attitude.
3. Launcher velocity inheritance differs by constructor: `0x004a8ac5`
   (rotorcraft) adds the full velocity lanes `0x496d80`/`0x498d80`/
   `0x49ad80`; `0x004a8bee` (`WING`) halves each lane with `sar 1` first.

Because the servo lanes are summed, the round flies on the committed gun
solution rather than the raw nose direction whenever the fire control
writes them. The `WING` mode-0 fire branch performs that commit in the
same instant as the fire request (`0x0045c2e1..0x0045c314`):
`472d80 <- 47ad80` (desired azimuth), `478d80 <- 47cd80` and
`476d80 <- 47cd80` (desired elevation with the triangular time-of-flight
drop bias), then weapon byte 0 and fire-request byte 1. Net effect: the
wingman's cannon rounds leave on the exact target bearing with
drop-corrected elevation even though the ±0x0c-cone nose gate is what
opened fire. Whether the `HELO`/`CHIN` fire control performs an
equivalent servo-lane commit is not yet byte-verified; their constructor
consumption of the lanes is the same regardless **[OPEN]**.

The aircraft weapon dispatch itself is cadence-gated before any of the
mode branches: `(tick & 7) != 0` skips the entire dispatch
(`0x00459988..0x00459992` in the `HELO` tail), and the recoil byte
`DAT_004a6d80` decrements on even ticks only while nonzero - it is a
flash/animation timer, not the fire-rate gate.

---

## 8. Shared steering core - implementation-ready transcription

This section transcribes the target steering and rotational dynamics in
the shared aircraft/caseD body. It is related to but **not identical** to
the simpler `HELO/CHIN/WING` move-tick dynamics above. The same bearing
primitive appears in both families, while their elevation/yaw clamp
constants differ.

### 8.1 `fixed_atan2_bearing` - `0x00453c63` **[BYTES]**

Inputs are custom-register:

```text
EAX = first delta  (z delta in aircraft callers)
ECX = second delta (x delta in aircraft callers)
```

Outputs:

```text
EAX = fixed-point bearing angle, full circle 2^32
ECX = exact octagonal horizontal range in original position units
```

Byte-exact normal-path pseudocode:

```c
uint32 atan_tab[1025];     // oracle table at 0x00453d1c, indices 0..1024
uint32 quadrant_base[8];   // oracle table at 0x00453cfc

uint32 halfmag(int32 v) {
    int32 h = sar32(v, 1);
    return (uint32)(h ^ sar32(h, 31));   // no +1 for negative input
}

uint32 fixed_atan2_bearing(int32 zdelta, int32 xdelta, uint32 *range_out) {
    uint32 zm = halfmag(zdelta);
    uint32 xm = halfmag(xdelta);

    // Sign bits are taken after the initial halving; because SAR fills the
    // top two bits, the oracle obtains them through its carry trick. The
    // result is equivalent to the original input sign for all int32 input.
    uint32 q = 4 * (zdelta < 0) + 2 * (xdelta < 0);

    uint32 minv, maxv;
    if (xm <= zm) {
        q += 1;
        minv = xm;
        maxv = zm;
    } else {
        minv = zm;
        maxv = xm;
    }

    uint32 angle = quadrant_base[q];
    if (maxv != 0) {
        // The numerator is the 64-bit value minv << 10. The oracle emits
        // high = minv >> 22, low = minv << 10 and unsigned DIV maxv.
        uint32 index = (uint32)(((uint64)minv << 10) / maxv);
        angle ^= atan_tab[index];       // index is necessarily 0..1024
    }

    *range_out = 2 * (maxv + 5 * (minv >> 4));   // wrapping uint32
    return angle;
}
```

The quadrant base table values are **[BYTES]**:

```text
[0] 0x3fffffff   [1] 0x00000000   [2] 0xc0000000   [3] 0xffffffff
[4] 0x40000000   [5] 0x7fffffff   [6] 0xbfffffff   [7] 0x80000000
```

The atan table begins at `0x00453d1c` and contains 1025 dwords. It
approximates `atan(i/1024)` in full-circle `2^32` angle units. Examples
**[BYTES]**:

```text
atan_tab[0]    = 0x00000000
atan_tab[1]    = 0x000a2f97
atan_tab[2]    = 0x00145f2e
atan_tab[1024] = 0x1fffffc8
```

A mathematically generated table using `atan(i/1024) * 2^32 / (2*pi)` is
close, but the oracle's endpoint is `0x38` below ideal one-eighth turn and
individual entries reflect the original finite-precision generation.
Bit-exact reproduction therefore requires either a clean independently
derived fixed-point atan implementation tuned to those semantics or a
project-legality decision about table transcription **[OPEN]**. Do not
assume ideal floating-point `atan2` output.

The binary also contains an alternate path using multiplier
`0xb5040000`, sums/differences of scaled extrema, and an additional
`^ 0x1fffffff` correction. Under the byte-established half-magnitude input
domain (`minv <= 0x3fffffff`) the guard `u32(minv*3) < minv` cannot be
true, so that path is unreachable for 32-bit inputs **[BYTES+INFER]**.
It should be treated as dead generality/defensive code unless a caller is
found that violates the input-domain reasoning.

### 8.2 Desired-rate calculation in the shared steering block **[BYTES+DECOMP]**

Given horizontal bearing error and elevation error in wrapping angle
units:

```c
yaw_err = wrap32(target_bearing - yaw);
yaw_err = clamp_signed(yaw_err, -0x2aaaaa80, +0x2aaaaa80);
DAT_0047ad80[obj] = yaw_err;

elev_err = wrap32(target_elevation - pitch);
rate_a = clamp_signed(elev_err, -0x238e38c0, +0x0fa4fa40);
rate_b = clamp_signed(elev_err, -0x15555540, +0x15555540);
DAT_0047cd80[obj] = rate_a;
DAT_00474d80[obj] = rate_b;
```

All comparisons are signed 32-bit comparisons after wrapping subtraction.
The yaw clamp corresponds to `0x2aaaaa80`; the two elevation channels have
different limits. The asymmetric first elevation clamp is intentional byte
behaviour, not a transcription error.

When no usable target/destination exists the shared block writes zero to
all three desired-rate slots and stores `-1` in the target slot.

### 8.3 Rate chase / rotational dynamics **[BYTES+DECOMP]**

The shared body uses a critically damped rate chase. Define:

```c
int32 chase(int32 rate, int32 desired, int32 small_limit, int32 max_step) {
    int32 d = rate - desired;
    if (d < 0) {
        if (d <= -small_limit)
            rate += max_step;
        else
            rate -= sar32(d, 1);       // negative small residual halves upward
    } else {
        if (d >= small_limit)
            rate -= max_step;
        else
            rate -= sar32(d, 1);       // positive small residual halves downward
    }
    return rate;
}
```

Boundary comparisons in the oracle are signed and are equivalent to the
above for nonzero residuals; preserve strictness if bit-exact boundary
behaviour matters. The three channels are:

```c
DAT_00478d80[obj] = chase(DAT_00478d80[obj], DAT_0047cd80[obj],
                          0x016c16c0, 0x00fedcb9);

DAT_00476d80[obj] = chase(DAT_00476d80[obj], DAT_00474d80[obj],
                          0x00b60b60, 0x007f6e5c);

DAT_00472d80[obj] = chase(DAT_00472d80[obj], DAT_0047ad80[obj],
                          0x016c16c0, 0x007f6e5c);
```

These are desired-rate chases, not direct angle writes. The physical axis
mapping is not byte-proven; treat the array identities above as primary
**[OPEN]**.

### 8.4 Shared attitude spring **[DECOMP, constants corroborated by steering bytes]**

The player/shared aircraft body applies cyclic inputs and a restoring
spring before its yaw/weathervane coupling:

```c
roll += sx8(control[0]) * -0x18000;
roll += sar32(roll, 8) * -5;       // equivalent roll -= (roll>>8)*5

pitch_input = sx8(control[1]);
pitch += pitch_input * 0x18000;

yaw_rate -= (int32)(((int64)SIN[roll >> 0x17] *
                     (int64)(pitch_input * 0x30000)) >> 0x26);

pitch += sar32(pitch, 8) * -5;     // pitch -= (pitch>>8)*5
```

The spring coefficient is exactly five times the arithmetic `>>8` slice,
not a floating-point damping ratio. Do not confuse this shared spring with
the stronger NPC move-routine damping `angle -= angle >> 6` in §3.2.

---

## 9. Implementation architecture recommendation

A clean-room implementation can reproduce the system with these separate
services:

```text
BearingService
    fixed_atan2_bearing(zdelta, xdelta) -> (angle, octagonal_range)

NpcAircraftMotion
    control-byte attitude response
    rotor/gear rails
    terrain sample + lift calculation
    soft terrain contact / takeoff escape
    lift-vector decomposition
    position integration + 1/256 drag

HeloBrain
    16-tick target/route decision pass
    waypoint advance + awareness latch
    direct quantized control-byte steering
    weapon mode selection

ChinBrain
    HeloBrain with exact CHIN tuning table and animation-phase prologue

WingBrain
    command mailbox decode
    leader-forward formation destination
    cached target-candidate handoff
    fixed-wing threshold/tuning differences
    homing missile tick override

SharedSteering
    desired-rate clamps
    critically damped rate chase
    attitude spring and yaw coupling
```

Keep the NPC move-tick dynamics and shared caseD dynamics separate. They
share the bearing helper and some numerical constants but are not the same
integrator.

---

## 10. Open items

1. Exact branch ordering and sign interpretation of all forward terrain
   probe outcomes in `HELO`/`CHIN`/`WING`.
2. Physical axis mapping of the three shared rate arrays
   `DAT_00478d80/76d80/72d80`; array-level dynamics are exact, names are
   not fully proven.
3. Player-facing names and complete rules-of-engagement meaning of
   wingman commands 1–8; byte effects are known but command labels are not.
   Value 9 is a kill-wingman path rather than a normal digit-order state.
4. Bit-exact independent regeneration of the 1025-entry atan table.
5. Whether any stock mission uses the transport-like aspects of `CHIN`;
   the tick itself contains no cargo/troop state machine.
