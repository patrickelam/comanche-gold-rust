# Attachment/articulation plot verbs - TIRE, TANK, HELO, SOCK, PUMP

Oracle evidence from byte disassembly of WC3.EXE:

- `TIRE` plot `0x004378be..0x00437a17`
- `TANK` plot `0x00437394..0x004374e6`
- `HELO` plot `0x00459ea1..0x00459fd8`
- `SOCK` plot `0x0043805d..0x004381f6`, SOCK tick `0x004381f7..0x00438263`, SOCK spawn hook `0x00437345..0x00437393`
- `PUMP` plot `0x00438410..0x00438668`
- attachment helpers `0x00425744` and `0x00428b71`
- object-render transform setup inside `0x00425200`, matrix init/rotation `0x0042580b/0x00425859`, vector rotation `0x004258d5`, vertex transform `0x00428c50`

Confidence is byte-level unless marked [INFER] or [OPEN].

## 1. Shared object/render state

Object arrays are indexed by object slot `obj`. The arrays in this table are dword arrays (`obj*4` in the byte code); byte arrays such as `DAT_004a6d80` are byte indexed (`obj` without scaling):

| array | meaning used here |
|---|---|
| `DAT_0043f2e0/4412e0/4432e0[obj]` | world position x,z,y |
| `DAT_0047ed80[obj]` | object yaw |
| `DAT_00480d80[obj]` | object pitch |
| `DAT_00482d80[obj]` | object roll |
| `DAT_00447ae0[obj]` | object scale |
| `DAT_00490d80[obj]` | object-dependent lighting-adjust value copied to `DAT_00424548` |
| `DAT_00484d80/486d80/488d80[obj]` | articulation angles; exact meaning is verb-specific |
| `DAT_00474d80[obj]` | ground-vehicle steering angle/state |

`DAT_00421da8` points at the type-record part-pointer slot for the selected LOD base part. Thus in the pseudocode below `part[n]` means the direct 3DO pointer at `[DAT_00421da8 + n*4]`, already offset by the `.AI` plot-line base parameter.

The plot body writes these render globals:

```
DAT_004242b4/b8/bc = object world x,z,y        ; translation input
DAT_00424464       = object scale              ; uniform scale seed
DAT_00424548       = DAT_00490d80[obj]         ; specular/environment term
```

## 2. Transform-stack model

Articulation is controlled by a small stack of Euler-angle triples. Entry `i` is stored in three parallel arrays:

```
pitch[i] = DAT_004243dc + i*4
roll[i]  = DAT_004243fc + i*4
yaw[i]   = DAT_0042441c + i*4
```

`DAT_004243d8` is the active entry count `d`. Entry 0 is normally the object attitude. Entries 1.. are local joint rotations. The count is deliberately changed between attachment lookup and child rendering:

1. attachment of the parent is transformed with the parent's smaller depth;
2. the count is incremented;
3. the child is rendered with the additional joint rotation.

This is the central idiom in every attachment verb.

Angles are wrapping uint32 full-circle units: `0x40000000` is a quarter turn and `0x80000000` is a half turn. Table indexing uses `angle >>> 0x17` (512 positions). The sine table base is `DAT_004531b0`; `DAT_004533b0` is the quarter-cycle-shifted cosine view of that table.

`0045316a` is an interpolating lookup, not a bare table load. For angle `a`:

```
i       = a >>> 0x17
frac    = (a & 0x7fffff) << 8             ; low 23 bits rescaled by SHL 9/SHR 1
delta32(v0,v1):
    prod64 = int64(v0-v1) * int64(frac)
    return high32_bits(uint64(prod64) << 1)

sin = S[i]     - delta32(S[i],     S[i+1])
cos = S[i+128] - delta32(S[i+128], S[i+129])
```

The doubling is the oracle's exact `ADD EAX,EAX` / `ADC EDX,EDX` operation on the 64-bit product; the resulting EDX is subtracted from `v0`. The interpolation wraps at the table end because table memory is contiguous and the quarter-cycle cosine view overlaps the sine series. `0045316a` returns cosine in ESI and sine in EDI, amplitude approximately `2^31`.

## 3. Exact fixed-point rotation chain

The vector register order is **x,z,y**, matching the object position arrays:

```
EBX = x
ECX = z
EBP = y
```

Define the signed high-word multiply used by the rotator:

```
mul31(a,b) = high32_signed( int64(int32(2*a)) * int64(b) )
```

There is no rounding. Doubling before the multiply compensates for the amplitude-`2^31` trig tables, so conceptually `mul31(x,cos) ≈ x*cos(angle)` in the original fixed-point scale.

`004258d5` applies roll, then pitch, then yaw. Let `cR/sR`, `cP/sP`, `cY/sY` be the cosine/sine pairs at `00424444/48`, `0042443c/40`, and `0042444c/50` respectively. Exact sign structure:

```
; roll, x/y plane
x1 = mul31(x,cR) - mul31(y,sR)
y1 = mul31(y,cR) + mul31(x,sR)

; pitch, z/y plane
z1 = mul31(z,cP) + mul31(y1,sP)
y2 = mul31(y1,cP) - mul31(z,sP)

; yaw, x/z plane
x2 = mul31(x1,cY) + mul31(z1,sY)
z2 = mul31(z1,cY) - mul31(x1,sY)

result = (x2,z2,y2)
```

A trig pair value of `0x7fffffff` in the cosine slot skips that plane rotation entirely; this is the identity sentinel.

For one stack entry the effective rotation is therefore `R_entry = Ryaw * Rpitch * Rroll` in conventional column-vector notation. Render setup and attachment lookup both iterate entries from deepest child entry down to entry 0. For active depth `d` the total orientation is:

```
R_total = R(entry0) * R(entry1) * ... * R(entry d-1)
```

Entry 0, normally object attitude, is therefore outermost; later entries are child-local inner rotations.

## 4. Exact attachment lookup

3DO attachment records are three signed dwords at the relocated attachment array `[esi+0x54]`, stride `0x0c`. Index 0 is attachment A, 1 is B, 2 is C. The input index is truncated to AL/uint8 by `movzx eax,al`. The bounds check is `index < [esi+0x3c]`; failure patches the `POLYMGR: Attachment point A not found` error.

`00425744` first copies uniform scale `DAT_00424464` into the three scale slots `00424468/6c/70`. Each attachment coordinate is scaled by this exact bit operation:

```
prod = int64(attachment_component) * int64(scale_component)
scaled = low32((uint64)prod >> 16)     ; SHRD EAX,EDX,16 result
```

In fixed-point terms this is a signed 16.16-scale multiply truncated by bit extraction, not a rounded division.

The scaled vector `(x,z,y)` is then rotated through the active transform-stack entries in deepest-to-root order by the chain in §3. The helper returns:

```
EAX = x displacement
EBX = z displacement
ECX = y displacement
```

Callers add these directly to `DAT_004242b4/b8/bc`. Thus, conceptually:

```
child_pos = parent_pos + R_total(depth) * scale16(attachment_xyz)
```

with wrapping 32-bit integer addition.

`00428b71` is the instance variant: it takes scale and yaw/pitch/roll directly from the current object arrays rather than the explicit stack, performs the same scale multiplication, builds the three trig pairs by direct non-interpolated `angle >>> 0x17` table lookup, rotates once through roll/pitch/yaw, and returns the same x,z,y register ordering. It is not the main chained-plot helper.

## 5. Matrix use inside the renderer

Every `00424600` render call re-runs `00425200`. That body:

1. converts `DAT_004242b4/b8/bc` to camera-relative translation;
2. initializes the 3x3 matrix at `004242cc..ec` from scale values shifted left by 9;
3. rotates all three matrix columns through the active transform stack, deepest entry first;
4. derives lighting vectors through the inverse rotation chain;
5. leaves the primary translation at `004243cc/d0/d4` and alternate translation at `004243c0/c4/c8`.

Matrix storage is grouped by input-coordinate columns. With input `(x,z,y)` the scalar vertex transform is exactly:

```
outx = hi32s(x*M[4242cc]) + hi32s(z*M[4242d0]) + hi32s(y*M[4242d4]) + T[4243cc]
outz = hi32s(x*M[4242d8]) + hi32s(z*M[4242dc]) + hi32s(y*M[4242e0]) + T[4243d0]
outy = hi32s(x*M[4242e4]) + hi32s(z*M[4242e8]) + hi32s(y*M[4242ec]) + T[4243d4]
```

where `hi32s` is EDX after signed `imul` and `T` is the camera-space translation. Matrix entries are not normalized after multiplication; all addition is wrapping 32-bit integer addition.

Vertices are loaded shifted left by 7. After that shift, bit `0x80` is the original coordinate low bit and is used as a tag. The bit is not masked out before multiplication; it remains part of the numeric coordinate as well:

- x-tagged vertex: use the alternate matrix at `004242f0..310`, but primary translation;
- z-tagged vertex: use the primary matrix, but alternate translation;
- otherwise: primary matrix and primary translation.

Helper `004245e0` copies the current primary 3x3 matrix to the alternate matrix. SOCK uses this after every link render so specially tagged vertices in the next link can inherit the parent link's orientation. TIRE, TANK, HELO and PUMP do not perform this copy.

## 6. TIRE - steerable front wheels, not rotating wheels

Stock data evidence:

- `HUMVEE.AI`: high LOD `tire,0,5`; parts `hua_h1` body, `hua_h2` flat shadow/ground card, `hua_h3` wheel.
- `M35R.AI`: high LOD `tire,0,10`; same structure with `m35r*_h1/h2/h3`.

### Transform entries

```
entry0 = object pitch/roll/yaw
entry1 pitch = 0
entry1 roll  = 0
entry1 yaw   = -DAT_00474d80[obj]       ; current steering angle
```

`DAT_00474d80` is the steering state also used by the TRCK/TANK movement code. It is not a wheel-spin angle.

### Exact render sequence

```
render part[1] at depth 1               ; flat ground/shadow card
render part[0] at depth 1               ; vehicle body, including fixed wheels

save object position
pos += attach(part[0], A, depth=1)
render part[2] at depth=2               ; steered wheel, first side
restore object position

entry1 yaw += 0x80000000                ; half-turn flip for opposite side
pos += attach(part[0], B, depth=1)
render part[2] at depth=2               ; same wheel mesh, mirrored by flip
```

The attachment lookup deliberately uses depth 1, so the attachment point follows only the body orientation. The wheel render uses depth 2, adding steering yaw to the wheel mesh.

### Semantic consequence

TIRE is front-wheel steering articulation. It does **not** rotate tires around their axles and does not consume vehicle speed as a rolling angle. Rear/fixed wheels are part of the body model; `part[2]` is the steerable wheel pair member reused on both sides. The second side is the same geometry flipped by a half turn, not a separate left/right mesh.

## 7. TANK - hull, yawing turret, elevating gun

Stock data evidence: `M3.AI` uses `tank,0,10` / `tank,4,30` / `1prt,8`. High parts are `h1` hull, `h2` turret, `h3` gun/barrel, `h4` flat shadow/ground card. The same layout is used by other tank-type objects.

### Frame-register copies

Before geometry setup TANK copies:

```
DAT_00421caa = byte DAT_004a6d80[obj]   ; animation frame register 1
DAT_00421cac = byte DAT_004a7580[obj]   ; animation frame register 2
```

These are exact byte copies into the 3DO face-animation register table. Their per-model meaning depends on which faces use registers 1/2; candidate uses include moving-track/muzzle/flipbook details and must be read from each 3DO. [OPEN exact per-model face assignment]

### Transform entries

```
entry0 = object pitch/roll/yaw          ; hull attitude
entry1 pitch = 0, roll = 0
entry1 yaw   = DAT_00484d80[obj]        ; turret yaw relative to hull
entry2 pitch = DAT_00486d80[obj]        ; gun elevation relative to turret
entry2 roll  = 0, yaw = 0
```

Both articulation angles are zeroed by the common ground-vehicle spawn hook `0045e419`; turret/gun aiming routines update them thereafter.

### Exact render sequence

```
render part[3] at depth 1               ; flat blob-shadow/ground-card part
render part[0] at depth 1               ; hull

pos += attach(part[0], A, depth=1)
render part[1] at depth=2               ; turret, yawed relative to hull

pos += attach(part[1], A, depth=2)
render part[2] at depth=3               ; gun/barrel, elevated relative to turret
```

There is no position restore because this is a single linear chain. The second attachment lookup uses depth 2 so the turret attachment point is already carried by turret yaw; adding gun pitch only at depth 3 makes the barrel rotate about the turret joint.

TANK is therefore unambiguously an articulation verb: hull + turret yaw + gun elevation. It is not merely a tank-specific static-model plot.

## 8. HELO - body plus selective blurred main/tail rotors

Stock data evidence: `SCOBRA.AI` uses `helo,0,15` / `helo,5,35` / `1prt,10`. Part order is explicit in the file:

```
0 body
1 main rotor slow/non-blur state (bl1)
2 main rotor fast/blur state  (bl2)
3 tail rotor slow/non-blur state (rt1)
4 tail rotor fast/blur state     (rt2)
```

### Rotor state

```
rotor_state = (uint32)DAT_00494d80[obj] >>> 9
if rotor_state >= 1: rotor_state = 1
```

Thus the value is booleanized to 0/1. `DAT_00494d80` is maintained by HELO movement as a lift/rotor-power-related magnitude; the plot uses it only as the slow/fast blur selector. `DAT_004a6d80[obj]` low byte is copied to `DAT_00421cb2`, animation frame register 5.

### Main rotor

Initial transform entries:

```
entry0 = object pitch/roll/yaw
entry1 pitch = 0, roll = 0
entry1 yaw   = DAT_00484d80[obj]       ; main-rotor angle
```

Sequence:

```
render part[0] at depth 1                         ; body
render part[1 + rotor_state] at depth 2           ; main rotor
```

The main rotor is not attachment-translated. Its mesh origin is the rotor-mast origin in object space; only the yawing rotor rotation is applied.

HELO movement code maintains `DAT_00484d80` as the rotor angular-position accumulator. The plot does not advance time; it only consumes the current angle. The exact speed law belongs to the HELO movement specification.

### Tail rotor

Before the tail-rotor draw the verb rewrites entry 1:

```
entry1 pitch = bitwise_not(DAT_00484d80[obj])     ; ~angle == -angle-1 mod 2^32
entry1 roll  = 0
entry1 yaw   = 0
```

Then:

```
pos += attach(part[0], C, depth=1)                ; body attachment index 2
render part[3 + rotor_state] at depth=2           ; tail rotor
```

The attachment lookup uses depth 1 so the tailboom attachment follows only the body attitude. The render uses depth 2 so the tail rotor spins in pitch/roll-plane orientation appropriate to the tail rotor axis. The bitwise-not form is exact; visually it is the opposite-direction rotor spin.

HELO is therefore an articulation verb for rotor animation and rotor blur selection, not a static helicopter plot.

## 8.1 WOLF - body plus selective blurred coaxial/center rotors

Stock data evidence: `WEREWOLF.AI` uses `wolf,0,15` / `wolf,5,35` /
`1prt,10`. Its five-part groups have the same ordering as the HELO groups:
body, slow/fast first-rotor parts, then slow/fast second-rotor parts.

The WOLF plot at `00459fd9` shares the HELO prologue and first-rotor draw:
part 0 renders at depth 1, then part `1 + rotor_state` renders at depth 2
with `entry1.yaw = DAT_00484d80[obj]`. For the second rotor pair WOLF does
not perform the HELO tail-attachment lookup or translation. It rewrites the
local entry as:

```
entry1 pitch = 0
entry1 roll  = 0
entry1 yaw   = bitwise_not(DAT_00484d80[obj])
```

and renders part `3 + rotor_state` at depth 2 at the same object-centered
origin. The bitwise-not form is exact. WOLF is therefore an articulation
verb for a coaxial/center-mounted contra-rotating rotor pair, not a rigid
base-part fallback.

## 9. SOCK - segmented windsock, not network/socket object

`SOCK.AI` is present in RESOURCE.PFF and its display name is `WIND SOCK`. Its parts are:

```
0 sock_pol.3do    pole/base
1 sock_1.3do      first sock segment
2 sock_2.3do      second sock segment
3 sock_3.3do      third sock segment
```

All three plot lines use `sock,0`; the cutoffs are `999999,0` and absent, so the segmented plot is effectively always selected.

### SOCK plot transform entries

```
entry0 pitch = object pitch
entry0 roll  = object roll
entry0 yaw   = 0                         ; pole is yaw-independent

entry1 pitch = DAT_00484d80[obj]         ; first sock joint bend
entry1 roll  = 0
entry1 yaw   = object yaw                ; wind-direction yaw

entry2 pitch = DAT_00486d80[obj]         ; second joint bend
entry2 roll  = 0
entry2 yaw   = 0

entry3 pitch = DAT_00488d80[obj]         ; third joint bend
entry3 roll  = 0
entry3 yaw   = 0
```

The pole is rendered with depth 1 and therefore receives object pitch/roll but no yaw. This is appropriate for a rotationally symmetric pole; wind yaw starts at entry 1 for the fabric sock.

### Exact chain

```
render part[0] at depth 1
copy primary matrix -> alternate matrix

pos += attach(part[0], A, depth=1)
render part[1] at depth 2
copy primary matrix -> alternate matrix

pos += attach(part[1], A, depth=2)
render part[2] at depth 3
copy primary matrix -> alternate matrix

pos += attach(part[2], A, depth=3)
render part[3] at depth 4
```

Position is cumulative down the chain. Every link is positioned from attachment A of the preceding link. The matrix copy after each render is significant: x-tagged vertices in the following link use the previous link matrix, allowing join geometry to remain continuous across the articulated seam [INFER for visual purpose; the matrix dataflow itself is exact].

### SOCK spawn initialization

The SOCK secondary/spawn hook `00437345` initializes orientation directly from wind state:

```
G = DAT_00455c38 << 24                   ; gust/strength value in angle units
D = DAT_00455c34                         ; wind direction angle
Q = 0x40000000

object yaw = D

t = G - Q
if t >= 0: t = 0                         ; machine-level signed branch result
joint1 = t

a = abs(G - Q)
c = Q - a
c = sar(c,2)
c = -c
if c >= 0: c = sar(c,2)                  ; exact branch-dependent second shift
joint2 = joint3 = c
```

### SOCK per-tick behavior

The SOCK tick first exits the normal path into the common death behavior when hitpoints are non-positive. For a live object it does:

```
yaw_error = DAT_00455c34 - object_yaw
object_yaw += sar(yaw_error,6)           ; 1/64 angular chase per tick
```

The first joint is spring-chased:

```
target1 = (DAT_00455c38 << 24) - 0x40000000
if target1 >= 0: target1 = 0
joint1 += sar(target1 - joint1,5)        ; 1/32 error correction per tick
```

The second and third joints are directly assigned the same machine-exact gust function as spawn:

```
d = abs((DAT_00455c38 << 24) - 0x40000000)
c = 0x40000000 - d
c = sar(c,2)
c = -c
if c >= 0: c = sar(c,2)
joint2 = c
joint3 = c
```

`DAT_00455c34` is wind direction and `DAT_00455c38` is the random-walk gust strength maintained by the mission wind updater `00455d09`. Therefore SOCK is a windsock that yaw-chases wind direction while its three chained fabric segments bend downstream according to gust strength. It has no relation to networking sockets.

## 10. PUMP - oil pumpjack linkage

`PUMP.AI` parts and plot lines:

```
0 pumpb_h/m/l   base/tower
1 pumpt_h/m/l   top/walking beam
2 pumpw_h/m/l   crank/wheel
3 pumpf_h/m/l   front/horsehead linkage
4 pumpc_h/m/l   cable/rod

pump,0,5 / pump,5,15 / pump,10
```

The move verb is ordinary `fuel`, but the FUEL tick increments `DAT_00484d80[obj]` by `rate << 0x13` every tick. `PUMP.AI` supplies rate 20, so:

```
theta += 20 << 19 = 0x00a00000 per simulation tick
```

modulo `2^32`. At 60 Hz this is one crank revolution every 409.6 ticks, approximately 6.83 seconds.

### Initial linkage angles

Let `theta = DAT_00484d80[obj]`, and let `sin512[i]` be the amplitude-`2^31` table entry:

```
idx = theta >>> 0x17
s0  = sin512[idx]
a   = 0x038e38e0 + sar(s0,3)
```

`0x038e38e0` is approximately +5°. Since the sine amplitude after `sar 3` is `2^28` = 22.5°, `a` oscillates over approximately `-17.5°..+27.5°`.

Initial stack entries after object attitude are:

```
entry1 pitch = +a
entry2 pitch = -a
```

The byte code also leaves the small table index `idx` in the roll/yaw slots of entries 1 and 2. Since `idx <= 511` full-circle units this is numerically negligible and has the character of a hand-written-assembly artifact, but it is byte-exact behavior.

### Exact render/linkage sequence

```
render part[0] at depth 1                         ; base/tower

pos += attach(part[0], A, depth=1)
render part[1] at depth 2                         ; walking beam pivots by +a
push beam_position

pos += attach(part[1], B, depth=2)
render part[4] at depth 3                         ; cable/rod
pop beam_position

entry2 pitch += sar(sin512[(theta + 0x271c71a0) >>> 0x17],4)
```

`0x271c71a0` is approximately +55° in oracle angle units. The added term has amplitude `2^27` = 11.25°.

```
pos = beam_position + attach(part[1], A, depth=2)
render part[3] at depth 3                         ; front/horsehead linkage
restore beam_position
```

Because entries 1 and 2 have opposing base angles, parts rendered at depth 3 have their base beam pitch largely cancelled. This keeps the long cable/rod close to its structural orientation while still positioning it at the moving beam end. The additional 55°-phase sine term gives the front/horsehead linkage its smaller secondary motion. [INFER for the mechanical intention; the angle arithmetic is exact]

Finally the crank/wheel is drawn independently:

```
entry1 pitch = theta                               ; direct crank rotation
entry1 roll/yaw = render-leftover/effectively zero [OPEN exact residual]
pos = original_object_pos + attach(part[0], B, depth=1)
render part[2] at depth 2                         ; crank/wheel
```

The crank position uses base attachment B with object orientation only; the crank render adds `theta` as a direct rotation. Unlike the beam, it is not sine-shaped - it continuously wraps through a full revolution.

### Mechanical interpretation

The parts form a pumpjack:

- `pumpb`: fixed tower/base;
- `pumpt`: walking beam pivoted at base attachment A;
- `pumpw`: continuously rotating crank wheel at base attachment B;
- `pumpf`: front/horsehead or front linkage at one beam attachment;
- `pumpc`: long cable/rod at the other beam attachment.

Names and geometry support this assignment, but the exact human names of `f` and `c` are inference rather than engine data.

## 11. Implementation requirements

A compatible implementation must preserve these non-obvious properties:

1. Plot calls are stateful. `DAT_004242b4/b8/bc` accumulates attachment offsets across a chain; do not treat each part as independently centred on the object.
2. Attachment lookup depth is intentionally one less than child render depth.
3. The transform stack composes child-local rotations inside object attitude, not the reverse.
4. All trig multiplies are integer high-word operations with no rounding.
5. Angle arithmetic wraps modulo `2^32`; in particular the TIRE opposite-side flip is exactly `+= 0x80000000`.
6. Face animation registers are global bytes at `DAT_00421ca8 + register*2`; TANK writes registers 1/2 and HELO writes register 5 before rendering.
7. SOCK requires the parent-matrix copy `004245e0` after every link if tagged joint vertices are to match oracle output.
8. TIRE does not implement rolling rotation. Adding wheel-spin animation would diverge from oracle behavior.
9. PUMP animation comes from the generic FUEL move tick's `rate << 0x13` angle increment, not from the plot verb advancing time itself.

## 12. Remaining open items

- Exact per-model meaning of TANK frame-register bytes `DAT_004a6d80/4a7580`; inspect all face records of each tank hull/turret/barrel before assigning track versus muzzle/flipbook semantics.
- Exact residual values written to PUMP entry roll/yaw slots before the crank render. Successful render paths appear to leave zero/effectively-zero values, but this should be byte-confirmed through the end of `00424600` if bit-exact pathological cases matter.
- The visual purpose of x-tagged SOCK vertices is inferred from the parent-matrix copy; per-vertex tags in `sock_1/2/3.3do` should be extracted to confirm which seam vertices use it.
