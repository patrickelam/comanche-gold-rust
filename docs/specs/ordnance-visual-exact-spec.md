# Ordnance visuals - byte-exact asset/render specification

Target audience: implementers writing a clean-room clone of the Comanche
Gold object renderer **without access to WC3.EXE**. This document is the
authoritative answer to "what does the oracle actually draw" for every
projectile and ordnance effect. It corrects placeholder implementations.

Addresses are Ghidra/image-base absolute (image base `0x400000`,
`file_off = addr − 0x400c00`). Angle units: full circle = `2^32`.
Positions/velocities 16.16 fixed-point world units. Model coordinates are
file integers shifted `<<7` by the 3DO loader (3do-format spec).

Evidence classes: **[BYTES]** hand-decoded from WC3.EXE with verified
instruction boundaries; **[EXTRACT]** structural extraction from PFF
assets; **[DECOMP]** Ghidra corroborated; **[INFER]** interpretation;
**[OPEN]** unresolved.

---

## 1. Does the oracle render the rocket/missile polygon model in flight?

**YES - always, at every distance.** The polygon body is rendered with
the object's full attitude (pitch + yaw + roll) on every frame, plus a
screen-space motor flare. There is no distance at which a rocket becomes
"only a flare" or "only a dot".

### 1.1 Plot verb selection - byte-verified dispatch [BYTES]

Object plot loop at `00450bf2` (high/above-cloud list) and `00450c71`
(low list), byte-decoded:

```
edx:eax = DAT_0042988a * object_depth      ; unsigned mul, scaled depth in EDX
template  = DAT_0043d2e0[obj]
if scaled_depth < template[+0x0c]:  fnptr = template[+0x08], base = template[+0x10]
elif scaled_depth < template[+0x18]:fnptr = template[+0x14], base = template[+0x1c]
else:                               fnptr = template[+0x20], base = template[+0x24]
DAT_00421da8 = template + 0x30 + base*4    ; selected LOD part-table entry
call fnptr                                 ; the .AI plot verb
```

Comparisons are unsigned (`jae`). The cutoff is the third parameter of
the `.AI` plot line; the part index is the second parameter.

`ROCKET.AI` plot lines [EXTRACT]:

```
FLR1,0,3  /  FLR1,1,999999  /  1PRT,1     parts: rock_h.3do (0), rock_l.3do (1)
```

- scaled depth < 3 (extreme close-up only): **FLR1 part 0** - `rock_h.3do`
- everything else up to scaled depth 999999: **FLR1 part 1** - `rock_l.3do`
- the far slot `1PRT,1` is unreachable in practice (cutoff 999999 covers
  all realistic depths). There is **no tracer-dot LOD for rockets**.

`STINGER.AI` and `HELLFIRE.AI` use the identical verb pattern with
`stng_h/l.3do` / `hell_h/l.3do` [EXTRACT].

### 1.2 What FLR1 does - byte-verified [BYTES]

FLR1 entry `00437585` (plot-table entry at `00436dfc`). Body through
`00437622`:

```
template  = DAT_0043d2e0[obj]
anim_reg  = template[+0xae]
DAT_00421ca8[anim_reg*2] = lowbyte(DAT_00492d80[obj])   ; flipbook frame byte
DAT_004242b4/b8/bc = object x/z/y
DAT_0042441c = yaw   DAT_0047ed80[obj]
DAT_004243fc = roll  DAT_00482d80[obj]
DAT_004243dc = pitch DAT_00480d80[obj]
DAT_00424464 = DAT_00447ae0[obj]        ; object scale (0x15555 for rockets)
DAT_00424548 = DAT_00490d80[obj]        ; lighting input
DAT_004243d8 = 1
ESI = [DAT_00421da8]                    ; the selected LOD part
call 00424600                           ; polymgr object render - FULL polygon model
call 004561a4                           ; register screen-space motor flare
```

**FLR1 is exactly the 1PRT polygon-render sequence with the flare
registration appended.** The object pitch, yaw and roll are all copied
into the render setup - the rocket model is drawn at its true attitude,
including pitch. There is no velocity-vector alignment anywhere in the
plot path: the model's orientation is the attitude state, nothing else
[BYTES].

Consequences for implementation:

- If the clone draws the rocket level when it should pitch, the bug is
  in the attitude state or the render rotation, not in any oracle-side
  velocity alignment (none exists).
- The oracle rocket is a real polygon model at all times - a
  "made-up billboard/procedural shape" is never correct.

### 1.3 The rocket mesh is a real mesh [EXTRACT]

`ROCK_H.3DO` (CGOLD.PFF): 4 face records, **46 vertices, 48 triangles**,
34 normals, 1 attachment.

| face | tris | surface |
|---|---:|---|
| 0 | 16 | flat colour RGB(10,15,10) dark green, flags 0 |
| 1 | 16 | flat colour RGB(50,65,50) olive, flags 0 |
| 2 | 8 | texture `MSL01.PCX` (LZP1 32×32), key byte 0x80, flags 0x8 |
| 3 | 8 | flat black, flags 0x40 (double-sided) - nozzle/fins |

Vertex extents in file units: x ±~17000, **y −322280..−794** (the body
runs almost entirely along negative y from the origin/pivot),
z ±~17000. Length ≈ 321000 file units ≈ 2500 after the loader's `>>7`
in render scale terms; rendered with object scale `0x15555`.

`ROCK_L.3DO`: 3 faces, 12 verts, 6 triangles - a simple textured dart:
faces `MSL05.PCX`/`MSL04.PCX`/`MSL05.PCX` (16×16), same elongated
negative-y shape (y −324850..−1806).

Comparison: `HELL_H.3DO` 68 verts/60 tris, `STNG_H.3DO` 90 verts/112
tris. `rock_h` at 46/48 is proportionally a real, detailed model - if
the on-screen rocket "looks like a made-up garbage shape", the clone's
extraction, pivot, scale or attitude transform is wrong; the oracle
asset is a genuine rocket mesh.

`STNG_H.3DO` note: face 4 is texture `ROCKFIRE.PCX` (PCX 16×16, key
0x80) with 8 triangles - a static exhaust-flame card baked into the
mesh. `HELL_H.3DO` faces 4..11 are the animated exhaust flipbook
`EX01..EX08.PCX` (PCX 128×32 each), face 4 carries 8 animation frames
in register 1, flags 0xc8 - the Hellfire's tail flame animates through
the standard face-register flipbook driven by the same
`DAT_00492d80[obj]` frame byte written in the FLR1 head. Rockets have
no mesh flame at all - their exhaust visual is the FLR1 screen flare
plus the GLUE smoke ribbon.

---

## 2. Rocket aiming - exact spawn attitude [BYTES]

Rocket spawn `FUN_004a8df9` byte-decoded in full (277 bytes, linear):

```
ebx = 5; type = 0x42e204 + 5*0x100            ; rocket type record 0x42e704
esi = launcher index; call 004a7e37           ; slot claim, edi = new object
DAT_0049ed80[edi] = launcher                  ; owner link
pos x/z/y := spawn-position globals DAT_004242b4/b8/bc   ; hardpoint position
pitch DAT_00480d80[edi] := DAT_00480d80[launcher] + DAT_00476d80[launcher]
yaw   DAT_0047ed80[edi] := DAT_0047ed80[launcher]
roll  DAT_00482d80[edi] := 0
vel x/z/y := launcher velocity UNHALVED       ; DAT_00496d80/98d80/9ad80 copies
                                              ; NO forward impulse - acceleration
                                              ; comes entirely from the ROCK tick
scale DAT_00447ae0 := 0x15555;  radius DAT_00445ae0 := 0xaaaa8
tick := template+0x28; flags := template+0xad; hp := template+0xa0
age := 0; sound number 0x12, volume class 4, pitch 0x10000
launcher owner-link slot := rocket index      ; xchg back-link
```

The critical fact - **the `+ DAT_00476d80[launcher]` term is LIVE at
player rocket spawn**: the zeroing byte-witnessed at `0045abca`

```
xor eax,eax
mov [edi*4+0x476d80], eax     ; launcher pitch-rate channel zeroed
call 004a8df9
```

belongs to an AI gun-emplacement rocket path, not the player path. The
player rocket dispatch at `004abcb3..004abcb9` decrements rocket
ammunition and calls `004a8df9` directly with no clear of the channel.

`DAT_00476d80` is the per-aircraft vertical rocket fire-control servo:
the target solution is recomputed every tick, clamped to ±30°, and
chased with slew `0x007f6e5c` (proportional inside band `0x00b60b60`).
The horizontal solution originates at the cached cannon-mount position;
the rocket vertical solution originates at airframe altitude plus the
negative underside/gear offset, uses direct line of sight, and skips the
cannon ballistic-drop compensation. The per-tick channel exists because
launch can occur on any tick and because the rocket HUD sight projects
`pitch + DAT_00476d80`.

**The rocket's initial pitch is the launcher's pitch attitude plus this
live vertical launch offset; yaw is exactly the launcher's yaw with no
horizontal convergence channel; roll is zeroed.** With no valid target
the commanded offset returns to zero, so rockets launch along the
airframe attitude. Rockets do NOT receive the +4° offset - that offset
(`add eax, 0x02d82d80` at spawn `004a846d`) applies only to guided
missiles (Stinger/Hellfire/Sidewinder). Rockets never steer in flight:
the complete ROCK tick `004a9ab5..004a9ccf` reads no fire-control or
target-link state; after construction only cosmetic nose-drop after
burnout (strictly `age > 300`) changes attitude.

### 2.1 How vertical aiming works in flight [BYTES - ROCK tick 004a9ab5]

Thrust is attitude-directed through pitch **and** yaw every 4th tick
during the burn window (age ≤ 120):

```
T = 0xc000
acc_h −= 2*hi32(T * cos[pitch >> 0x17])     ; horizontal component
acc_v += 2*hi32(T * sin[pitch >> 0x17])     ; VERTICAL component - pitch aiming
velx  += 2*hi32(acc_h * sin[yaw >> 0x17])
velz  += 2*hi32(acc_h * cos[yaw >> 0x17])
```

So a rocket fired with the nose pitched up climbs; pitched down it
dives. The full integration is byte-verified in ai-behavior-spec §9.5c
(gravity zero during burn, `−1552*8` per application tick from age 240,
drag `v −= v>>7` on integration ticks, ttl 900).

The cosmetic nose-drop applies strictly when age > 300: if pitch is above
`−0x31c71c40` (≈ −70°), `pitch −= 0xb60b60` per integration tick. This is a
skip floor, not a clamp; the subtraction may cross the floor. It alters the
rendered model attitude (the spent rocket noses over visually) and the
still-active thrust direction is zero by then (burn ended at 120), so it is
purely visual.

**Implementation checklist for "rockets don't aim up/down":**

1. spawn must copy launcher pitch into `obj_pitch` (not zero, not yaw);
2. the thrust integration must use the pitch sin/cos decomposition
   above - a horizontal-only thrust model is wrong;
3. the render must rotate the model by the object pitch - the FLR1 head
   byte-provably feeds pitch into the polygon renderer.

---

## 3. Real explosion visuals - flipbook textures [EXTRACT]

Every explosion is **one camera-facing two-triangle quad** (4 vertices,
2 triangles, all triangles referencing face 0) whose consecutive face
records are the animation frames. The mechanism is the standard face
flipbook (render-pipeline spec): face byte `+0x1a` = animation register,
object frame byte `DAT_00492d80[obj]` × `0x1c` is added to the face
pointer; `FACE` plot copies the frame byte into register. The BOOM move
tick advances the frame every `rate` ticks and despawns at `frames`
(ordnance-effects spec §BOOM).

Exact frame inventory - all in CGOLD.PFF, look up case-insensitively:

| effect | model | faces/frames | rate/animation-register/frames (.AI) | textures | format + dims | quad extent (file units) |
|---|---|---|---|---|---|---|
| AIRBOOM | `airboom.3do` | 19 | 5,1,19 | `3EX_0000.PCX`..`3EX_0018.PCX` | plain PCX 64×64, trailing palette | x/z ±983040 |
| DIRTBOOM | `dirtboom.3do` | 23 | 4,2,23 | `EXP01.PCX`..`EXP23.PCX` | plain PCX 64×64 | x/z ±983040-ish |
| DUSTBOOM | `dust.3do` | 30 | 4,1,30 | `DST_0000.PCX`..`DST_0029.PCX` | **LZP1** 128×128 | x −1638400..983040, z −458752..2162688 |
| WETBOOM | `wetu.3do` | 16 | 7,1,16 | `WET01.PCX`..`WET16.PCX` | plain PCX **32×64** (tall column) | x/z span ≈ 2097152, y −327406 |
| NUKEBOOM | `nuke2.3do` | 48 | 3,6,48 | `NUKE2_01.PCX`..`NUKE2_48.PCX` | plain PCX 128×128 | span ≈ 5.66M file units |
| DIRTHIT | `sparks.3do` | 7 | 5,1,7 | `SPARK01.PCX`..`SPARK07.PCX` | **LZP1** 16×16 | span ≈ 130674 |
| FIRE (persistent) | `flames.3do` | 4 looping | 4,1,4 | `FIRE00.PCX`..`FIRE03.PCX` | **LZP1** 128×128 | non-centered card, z 42..916400 |
| SMOKE plume | `smoke.3do` | 32 | 5,7,32 | `X000001.PCX`..`X000032.PCX` | plain PCX 32×32 | x/z ±32768 |

The middle triple value is the animation register used by the face records,
not a timing modifier [BYTES+EXTRACT]. BOOM countdowns are initialized to
zero at construction, so the first tick advances frame 0→1 immediately; use
the exact decrement/reload/increment recurrence in ordnance-effects-spec
rather than treating `rate×frames` as an exact update lifetime [BYTES].

Exact flag progressions matter - the blend class escalates through the
airburst sequence [EXTRACT]:

- AIRBOOM faces 0..11 flags `0x0808`; faces 12..14 `0x0a08` (+0x200);
  faces 15..16 `0x0c08` (+0x400); faces 17..18 `0x0e08` (0x600
  combined). All key bytes 0x80. The explosion literally fades through
  the deferred blend classes 0x200/0x400/0x600 as it dissipates -
  implementing the frames as opaque billboards is wrong.
- NUKE2 face records are all double-sided (0x40) with the same
  escalating 0x200/0x400/0x600 mixture (26 records with 0x200, 16 with
  0x400 across the sequence).
- WETU faces all flags 0x88 (hi-color 0x80 + 0x8).
- SMOKE faces all flags `0x2888` (hi-color 0x80, z-mode 0x800, bit
  0x2000, 0x8), 32 frames in register 7.
- DIRTBOOM/EXP faces carry 0x200 on 13 records and 0x400 on 11 (per
  asset-extraction census).

Bit reference (render-pipeline/3do-format specs): `0x8` textured-poly
class bit present on most effect frames; `0x40` double-sided; `0x80`
hi-color texture ingest; `0x200/0x400/0x600` deferred blend classes
(far-to-near sorted, filtered writes); `0x800` depth key =
min(camz)×3 instead of sum; key byte `+0x0f = 0x80` = emissive/unlit.

### 3.1 Extraction path

The textures are ordinary PFF entries named exactly as the face records
spell them (including the `.PCX` suffix). Three container formats exist
under the `.PCX` name - detect by magic, not extension
(compression-spec):

- `0a 05 01 08` - standard 8-bit paletted PCX, trailing 769-byte
  palette. Used by 3EX/EXP/WET/NUKE2/X0000xx/ROCKFIRE/AIM06/MSL03/MSL05.
- `4c 5a 50 31` `"LZP1"` - palette + 13-bit LZW pixel stream, width/height
  at +4/+8. Used by STRAIL, LF, MSL01/02/04, AIM05, FIRE0x, DST_00xx,
  SPARK.
- `4b 4c 43 31` `"KLC1"` - 4×4-block compressed (not present in the
  ordnance set).

This is the identical path the cg-asset texture pipeline already uses
for mission object textures - no new container code is needed, only the
effect models' face records must be honoured (the current placeholder
billboards must be deleted, not textured over).

### 3.2 How the quad is drawn [DECOMP - FACE verb]

FACE plot: attitude yaw := camera yaw `DAT_0041be4c`, pitch := 0, object
roll preserved; scale `DAT_00447ae0[obj]` (0x15555 for effects). The
quad is a cylindrical billboard: it rotates about the vertical axis to
face the camera but does not tilt. Frame byte := low byte of
`DAT_00492d80[obj]` into the flipbook register. The texture art itself
carries the expansion - there is no scale growth in the BOOM move
(except the separate smoke-plume child tick, ordnance-effects spec §fire
smoke). Depth keying per the face flags above; texel zero is
punch-through except in the 0x100-class modes (render-pipeline spec).

Persistent FIRE and smoke-child objects require constructor-role dispatch,
not object-lane inference: their constructors leave the angular-spin and
velocity lanes as previous-slot residue. The visual frame is only
`DAT_00492d80[obj]`; the spin lane is neither the role nor the frame, and the
velocity lanes are not animation storage.

---

## 4. Smoke visuals - two distinct systems

### 4.1 In-flight rocket/missile smoke trail - GLUE ribbon [BYTES+EXTRACT]

NOT sprites, NOT particles. Spawned by `004a87d8` from the ROCK/STGR
ticks (rocket: every 4th tick ages 12–120; Stinger: ages 12–720;
Hellfire: never). Each puff is a stationary object of type TRAIL
(template `0x42f104`): position inherited, stored velocity = rocket
velocity ×4, scale 0x15555.

`TRA_H.3DO` [EXTRACT]: 11 face records, 12 vertices, 6 triangles -
**three independent two-triangle ribbon quads**. Tail vertices (indices
2,3,6,7,10,11) have odd packed y low bits; head vertices even - the GLUE
tagging. Texture frames `STRAIL01.PCX`..`STRAIL05.PCX` (**LZP1 128×64**
each) distributed across the 11 face records: 01×1, 02×2, 03×2, 04×3,
05×3. Face 0 carries 11 frames in register 3, all faces flags 0xc8
(hi-color + double-sided + 0x8) key 0x80.

Render mechanism (ordnance-effects spec §GLUE): head vertices at the
object position, tail vertices at position − stored velocity; since
velocity = rocket vel ×4 the tail reaches the puff position of ~4 ticks
earlier, joining adjacent puffs into a continuous ribbon. The .AI move
triple 4,3,8 governs despawn even though the model carries 11 face records:
rate 4, animation register 3, frame count 8. Because construction zeroes the
countdown, the first tick advances immediately; the exact lifetime is the
BOOM recurrence, not simply the rounded product 8×4.

Implementation: build the ribbon strip per living TRAIL object as three
quads sharing the head/tail endpoints, textured with the STRAIL frame
for the object's current flipbook frame, hi-color ingest, double-sided.

### 4.2 Post-impact smoke plume - FACE billboards [DECOMP+EXTRACT]

The persistent rising smoke (fire-smoke emitter type 4 children) uses
`smoke.3do` FACE billboards: 32 frames `X000001..X000032.PCX` (plain
PCX 32×32), cylindrical billboard, child scale grows +0xaaa/tick, rise
+0x5555/tick, frame advance every 16 global ticks, retire at frame
count. Full detail in ordnance-effects spec §fire smoke.

---

## 5. Motor flare - exact visual [BYTES]

Asset: `FLARE.3DO` - 8 face records, 4 vertices, 2 triangles: a flat
square in the x/z plane, corners ±32768 file units. Faces 0..7 =
`LF00.PCX`..`LF07.PCX` (**LZP1 64×64**), face 0 = 8 frames in register
1, all flags 0xc8 key 0x80.

### 5.1 Registration (per plotted rocket/missile) - `004561a4` [BYTES]

```
if byte DAT_004560ac == 0: return             ; flare gate - see below
if flare count DAT_00455e50 >= 0x32 (50): return
copy object x/z/y globals -> projection scratch; call projection 0042ca86
if behind camera (CF): return
flare x-array DAT_00455e54[count] = screen x (8.8 fixed)
flare y-array DAT_00455f1c[count] = screen y
bounds-test against viewport DAT_0041e380..38c (both edges, ±1 adjustments)
depth key = high32((proj_depth*3) * DAT_0042995a) into DAT_00455fe4[count]
count++
```

### 5.2 Drawing - `004560b9` [BYTES]

Per registered flare, in the effects pass:

```
half-size scale ebx = 0x18000 div (max(depth_key − 10, 0) + 0x30)
    ; exact: ebp = depth_key−10 clamped ≥ 0 (also stored to depth-key
    ; global DAT_004242a8 before the +0x30); eax = 0x18000; ebp += 0x30;
    ; xor edx,edx; div ebp - unsigned division
render RNG DAT_0045900 stepped (rol 9 / sign-conditional add 0x1abb09)
    jittering the flare position proportional to scale      ; per frame!
rotation coefficients formed from camera-roll globals DAT_00424454 /
    DAT_004298fa -> DAT_00424464 scale/rotation input
model ESI = cached FLARE.3DO pointer DAT_00457f8c
```

Then the occlusion-driven frame selection - **this is the animation
mechanism, byte-exact**:

```
ebp = 0
four calls to visibility predicate 0045857b at the flare centre
    (x/y with ±1 pixel adjustments; predicate increments ebp when the
    u16 depth at that pixel >= flare depth key)
ebp *= 2                                            ; add ebp,ebp
al = 8 − ebp
if al > 7: skip drawing entirely                    ; zero corners visible
DAT_00421caa = al                                   ; flipbook register 1 frame byte
call 00437685 with ESI = FLARE.3DO                  ; the 1PRT polymgr render tail
```

So the flare's texture frame = `8 − 2 × visible_corner_count`:
fully visible → frame 0 (`LF00`, brightest), partial occlusion steps
through frames 2/4/6, fully occluded → not drawn. The flare dims and
shrinks visually as terrain/objects occlude it. The flare is drawn
through the ordinary textured-polygon pipeline as the FLARE.3DO quad,
scaled by the depth-dependent factor above and rotated by camera roll -
not as a procedural diamond/fan. The LF textures themselves are the
lens-flare art.

Gate: `DAT_004560ac` must be nonzero or no flares register at all.
Existing evidence says it is set only when the theater name begins
`GREN` [BYTES - surprising; desert/snow theaters may disable missile
flares in the oracle; needs runtime confirmation - do not "fix" this
without verification].

---

## 6. Cannon tracer - exact visual [BYTES+EXTRACT]

`TRACER.AI`: `bullet.3do`, plots `1PRT,0,4 / NDOT,0,12 / FDOT,0`.

- scaled depth < 4 (near): **the polygon model** - `BULLET.3DO` is a
  real elongated tetrahedron: 1 face record, 4 vertices, 4 triangles,
  flat colour **RGB(216,193,104) = 0xd8,0xc1,0x68** - byte-identical to
  the tracer dot colour triple. Key byte 0x80 (emissive), no texture.
  Y extent −188460..−604 file units - a long thin yellow bolt oriented
  along the flight attitude.
- scaled depth 4..12 (mid): NDOT - exactly one opaque centre pixel in the
  tracer colour plus exactly four orthogonal neighbour pixels (`±1` x and
  `±1` scan row), each blended once through the 64K translucency table as
  `table[colour<<8 | old_pixel]`. Projection helper 00438264 z-tests only
  the centre; the four neighbour writes are not independent depth tests.
- far: FDOT - exactly one blended centre pixel.
- MDOT (00438321) is exactly one opaque centre pixel. It is present in the
  engine plot table but is not used by shipped TRACER.AI.

The dot primitives have no resolution-thickening or perspective-sized
square/quad footprint: their writes are single framebuffer pixel operations
at every render resolution. The plot cutoff input is the visibility-pass
forward depth plus the BULL radius `0xaaaa8`, multiplied unsigned by
per-frame `DAT_0042988a` and compared in the high dword. At the normal
cockpit scale `0x800`, one cutoff unit is `0x200000` world units, so the
raw centre-depth transitions are 7,689,560 and 24,466,776 world units
(about 88 and 280 feet), not fixed 40/240-foot or resolution-scaled
thresholds.

The tracer colour global `DAT_0045878c` is the nearest master-palette
index to byte triple (0xd8,0xc1,0x68). Spawn detail is in ordnance-effects
spec §cannon: one object per accepted `(tick&7)==0` two-round quantum,
payload 3, halved inherited velocity + physical-forward impulse magnitude
0xd5552, and attitude equal to airframe pitch/yaw plus the live gun
elevation/azimuth servos [BYTES].

---

## 7. Implementation guidance - what the clone must change

1. **Rockets/Stingers/Hellfires in flight are polygon models**: render
   `rock_h/rock_l`, `stng_h/stng_l`, `hell_h/hell_l` through the standard
   poly pipeline at the object attitude (pitch+yaw+roll state, roll
   zeroed at spawn). LOD select: scaled depth < 3 → `_h` part, else
   `_l` part. Delete any procedural rocket shape.
2. **Rocket attitude**: copy launcher pitch plus the live
   `DAT_00476d80` vertical fire-control offset and launcher yaw at
   spawn. Thrust integrates through pitch sin/cos - rockets aim
   up/down with the fire-control solution. Nose-drop pitch drift after
   burnout (strictly age > 300) is visual-only.
3. **Explosions are textured flipbook quads**: extract the exact PCX/LZP1
   frames in §3 through the existing cg-asset pipeline, render as
   cylindrical billboards with the face flags' blend-class escalation.
   Delete procedural explosion billboards.
4. **Smoke trail is the GLUE ribbon** with STRAIL01–05 textures, not
   particles or sprites.
5. **Motor flare** is FLARE.3DO + LF00–07, frame = 8 − 2×visible
   corners, scale 0x18000/(depth−10+0x30), RNG jitter, camera-roll
   rotation - only when DAT_004560ac gate permits.
6. **Cannon round** is the tiny yellow bullet.3do tetrahedron near,
   NDOT/FDOT dots beyond.

## Open items

- Exact per-pixel blend equations of the 0x200/0x400/0x600 fillers
  remain in the undecoded span templates (render-pipeline spec) - until
  decoded, approximate weights ≈ 3/4, 1/2, 1/4 source respectively.
- `DAT_004560ac` theater gating needs runtime confirmation for non-GREN
  theaters.
- Bit 0x2000 in SMOKE face flags 0x2888 - unassigned in the flags table.
- The extra post-plot call `00451668` executed only in the high-list
  plot loop (00450bf2 path) - purpose undecoded; not ordnance-critical.
- RNG jitter exact sequence for flares documented structurally; exact
  replays of `DAT_0045900` stepping only needed for bit-exact golden
  output.
