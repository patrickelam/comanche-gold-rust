# Player helicopter flight model - specification

Target audience: implementers writing a Rust clone of the WC3.EXE
(Comanche Gold) simulation **without access to the binary**. Everything
needed to reproduce the player flight model per-tick is either given
here or explicitly flagged as an open question.

Addresses are Ghidra/image-base absolute (image base 0x400000).
File offset for the `_TEXT` section: `file_off = addr - 0x400c00`.

Evidence classes:
- **[BYTES]** - confirmed by direct byte-level disassembly of WC3.EXE.
- **[DECOMP]** - confirmed in the Ghidra decompile (reliable for data
  flow; for this flight code there is no evidence of self-modifying
  immediates, unlike the renderer, so constants are believed exact -
  but they have mostly **not** been re-verified byte-by-byte; see
  §10).
- **[INFER]** - reasoned inference; treat as a hypothesis to verify
  against golden-master output.

### Byte-level verification status

The case-1 body is partially byte-decoded (dispatch, jump table, and
function entry). The bulk of the arithmetic below is transcribed from the
Ghidra decompile, which for straight-line integer code of this kind is
normally exact. Every constant whose byte-level confirmation is still
outstanding is listed in §10 rather than silently asserted.

---

## 1. Architecture overview

`object_update_core` (0x004a7ec0, 1065 contiguous bytes, ends
0x004a82e8) is the per-tick object integrator. It begins with a
switch on the global byte `DAT_00412631` (`sim_control_state`):

```
004a7ec0  33 c0                    xor  eax, eax
004a7ec2  a0 31 26 41 00           mov  al, [0x00412631]
004a7ec7  8b 04 85 b0 7e 4a 00     mov  eax, [eax*4 + 0x004a7eb0]
004a7ece  ff e0                    jmp  eax
```
**[BYTES: exact instruction bytes above; file offset 0xa72c0]**

The jump table at **0x004a7eb0** (immediately before the function)
contains at least three dwords **[BYTES]**:

| index | target | meaning |
|---|---|---|
| 0 | 0x004aaaef | `caseD_0` - the full vehicle dynamics body (AI/shared), 7937 bytes |
| 1 | 0x004a7ed7 | **case 1 - player flight model**, contiguous inside `object_update_core` |
| 2 | 0x004aaaef | same as index 0 |

**[BYTES: table entry bytes `ef aa 4a 00` / `d? 7e 4a 00` /
`ef aa 4a 00` at file offset 0xa72b0]** - the low byte of entry 1
read as `d8` in the extraction but the case body only decodes
coherently if execution starts at 0x004a7ed7 (the byte at 0x4a7ed8
does not decode as a function entry while 0x4a7ed7 starts exactly
with `cmp byte [0x004c2434], 0`, matching the decompile); treat the
exact entry value as `0x004a7ed7` with a one-nibble verification
outstanding. Bytes 16–22 of the function are zero padding.

The first instruction of case 1 (0x004a7ed7):
```
004a7ed7  80 3d 34 24 4c 00 00     cmp  byte [0x004c2434], 0
004a7ede  74 ..                    je   <skip>
```
**[BYTES]**

**Which objects use which case - substantially resolved (see §10.1 for
the remaining default-value question).** The player object's type record
is bound from `PLAYER.AI` with move routine `PLYR`; the move-table bytes
decode `PLYR → 0x004a7ec0` (see `docs/specs/ai-behavior-spec.md` §8 and §9.3,
byte excerpt at file offset 0x362e0). The simulation loop invokes each
active object's tick vector from `DAT_0043b2e0[obj]`
(`00450958_FUN_00450958.c` lines 198–206). Therefore the player
helicopter really does enter `object_update_core` every tick; AI
helicopters are separate `HELO` move routines, not aliases for the
player body.

Inside `object_update_core`, the jump-table mapping is **1 → the small
direct-key case 1 body; 0 and 2 → caseD**. No byte evidence positively
ties this jump-table selector to the manual's Easy/Advanced menu choice.
Case 1 is a hybrid/debug-like
body: it reads some raw key bytes directly, uses only parts of the
packed control record, has no rotor/engine/overtorque model and even
uses collective byte 3 as a direct roll attitude input in one toggle
state. That does not look like the polished Easy model described in the
manual.

The control-record pipeline is player-facing, not merely AI-facing:
`player_input_mapper` (0x004acde8) packs joystick/keyboard state into
`_DAT_004acd18/_DAT_004acd1c`; `FUN_00450ce8` copies those dwords to
the lockstep input ring; and `00451298_FUN_00451298.c` lines 46–53
writes them into `DAT_0046ed80..87` for each object in the player-object
table `DAT_004a7d94`. The same mapper contains the manual-feature-like
Fantail/cyclic-range/overtorque/hover/vertical-stabilizer logic (§9.12).
This strongly suggests that the normal player helicopter - in both
user-facing flight-model presets - ticks through `caseD`, with Easy /
Advanced changing input processing and assists rather than selecting the
legacy case-1 body.

End-of-mission sequencing is part of that same control-record consumer,
not a separate autopilot: when `DAT_004b3ba0 == 2`, the caseD arm at
`LAB_004aabb4` forces the rotor rail to `0x40000000`, restores engine and
rotor health to 10, consumes one master-RNG draw, clears quanta byte
`DAT_0046ed84`, masks the object low flags byte to bits `0x00..0x1f`, and
rewrites the first packed control dword before the physics tail reads it.
The rewritten bytes are roll noise `(i8)draw >> 5`, pitch noise
`((i16)draw >> 13) - 0x10`, pedal 0, and collective `0xcc` **[DECOMP]**.
Player cyclic/collective input therefore cannot keep command of the
airframe after end-of-mission command `0x0f` is consumed; the aircraft
climbs away with small per-tick noise instead.

No direct textual write to `DAT_00412631` appears in the decompile
export. If it is a zero-initialised byte and no data-driven menu write
exists, jump-table value 0 means caseD is always live and case 1 is
dead/legacy/debug code. That is now the leading interpretation, but it
is not yet proven; see §10.1.

---

## 2. Object data layout

All object state lives in parallel arrays indexed by object slot
(stride 4 for dwords, stride 1 for bytes), except the per-object
control/input record which has **stride 8** at `DAT_0046ed80`.
Zero-based slot index in what follows is `obj` (the register Ghidra
calls `unaff_EDI`; see §10.2 for the `DAT_004a7ed0` aliasing
question).

| Address | Type | Meaning |
|---|---|---|
| `DAT_0043f2e0[obj]` | dword | position x, fixed-point world units |
| `DAT_004412e0[obj]` | dword | position z, fixed-point world units |
| `DAT_004432e0[obj]` | dword | position y (altitude), fixed-point world units |
| `DAT_00496d80[obj]` | dword | velocity x (per-tick displacement units) |
| `DAT_00498d80[obj]` | dword | velocity z |
| `DAT_0049ad80[obj]` | dword | velocity y |
| `DAT_0047ed80[obj]` | dword | **yaw** angle, 32-bit angle units (§3) |
| `DAT_00480d80[obj]` | dword | **pitch** angle |
| `DAT_00482d80[obj]` | dword | **roll** angle |
| `DAT_0046ed80[obj*8]` | byte 0 of 8 | control input: cyclic roll axis (signed) in caseD; also direct yaw trim in the hybrid Easy case |
| `DAT_0046ed80[obj*8]+1` | byte 1 | control input: cyclic pitch axis (signed) |
| `DAT_0046ed80[obj*8]+2` | byte 2 | control input: pedal/tail-rotor axis (signed) - used in caseD |
| `DAT_0046ed80[obj*8]+3` | byte 3 | control input: unsigned, 0x80 centred; collective in caseD, but in one Easy-mode toggle state it directly sets roll attitude |
| `DAT_0046ed80[obj*8]+4..7` | bytes 4–7 | trigger/weapon/select bitfields (not flight) |
| `DAT_00492d80[obj]` | dword | **gear deployment value** (0 … 0x50000000) |
| `DAT_00490d80[obj]` | dword | stores/armed-state value (0 … 0x40000000), moves ±0x1000000 |
| `DAT_0048ed80[obj]` | dword | rotor-speed-like value (0 … 0x40000000), moves ±0x200000; also drives engine sound pitch (`>>0xe`) and torque gauge |
| `DAT_00494d80[obj]` | dword | collective input accumulator written by input handling each tick |
| `DAT_004aa348[obj]` | dword | gear-derived altitude offset (negative; see §8) |
| `DAT_004a3580[obj]` | byte | direction-toggle bitfield for value movement: bit 2 = armed value, bit 8(?) = rotor, bit 4 = gear (§8) |
| `DAT_0046ed86[obj*8]` | byte | movement-enable bitfield: bit 4 → armed, bit 2 → rotor, bit 1 → gear (values 4/2/1; see §8) |
| `DAT_0046cd80[obj]` | byte | hitpoints |
| `DAT_0049cd80[obj]` | byte | death/damage timer |
| `DAT_004a2d80[obj]` | byte | zero ⇒ aircraft (non-zero suppresses the aircraft angular dynamics) |
| `DAT_0048ad80[obj]` | dword | current target object index, −1 = none |

Input-state globals (case 1 only):

| Address | Meaning |
|---|---|
| `DAT_004c23xx` | raw key/button state bytes; non-zero = pressed. Most are **decrement-on-read** autorepeat counters (each tick a byte is read non-zero it is decremented) |
| `DAT_004a7ed4` | mode toggle byte XORed by input byte `DAT_004c2435`; selects collective behaviour (§5.2, §5.6) |
| `DAT_004a7ed0` | object index of the controlled object used for position/attitude writes in case 1 (§10.2) |
| `DAT_004a7dc0` | scratch: cyclic input X this tick (±0x300) |
| `DAT_004a7dbc` | scratch: cyclic input Z this tick (±0x300/±0x1800) |
| `DAT_004a7dcc/dc4/dc8` | scratch: body-frame thrust vector (§5.4) |
| `DAT_004a7dd4` | scratch: terrain height under object |
| `DAT_004a7dd8` | global gravity/lift bias - used ×2 in vertical thrust (§5.5); initialisation site **open** |

---

## 3. Fixed-point formats **[DECOMP+INFER]**

- **Positions** - signed 32-bit fixed point. Terrain-cell geometry
  (§7) proves 1 terrain cell = 0x80000 (2^19) position units. The
  renderer's raycaster uses a coarser format of 1 cell = 2^22 units
  and stores camera positions `<<3` relative to world units
  (voxel-renderer-spec §2), so object positions are the same world
  units, 8× finer than raycaster units. World wraps/ masks at 2^29
  in the terrain sampler (`x & 0x1fffffff`), consistent with a
  1024-cell map: 1024 × 2^19 = 2^29.
- **Velocities** - position units per tick. Integration is a plain
  32-bit add (§5.6), so velocity 0x80000 = one terrain cell per tick.
  The sim tick rate is understood to be 60 Hz **[INFER]**.
- **Angles** - unsigned 32-bit, full circle = 2^32. The sine table is
  indexed by `angle >> 0x17` (top 9 bits, 512 entries per revolution).
  No interpolation: the low 23 bits are truncated away. Pitch and roll
  are clamped to ±0x20000000 (= ±1/8 turn = ±45°) in case 1.
- **Trig multiply primitive** - all rotation math uses a 32×32→64
  signed multiply keeping the high dword, then doubling:
  `fmul31(a,b) = wrapping(hi32((int64)a * (int64)b) * 2)` **[BYTES]**.
  The low bit is therefore always zero; a fused `(a*b) >> 31`/`shrd`
  form would instead copy product bit 31 into bit 0. In the ground-align/terrain
  support code the variant without the final doubling,
  `fmul32(a,b) = hi32((int64)a * (int64)b)` = `(a*b) >> 32`, appears.
- **The sine table** - `DAT_004531b0`, signed dword entries,
  **amplitude 2^31** **[BYTES]**: `sin[0] = 0`, `sin[1] = 0x01921d20`,
  `sin[2] = 0x03242abf` (both matching `sin(i·2π/512)·2^31`),
  `sin[128] = 0x7fffffff` (+1.0 saturated), entries monotonically
  decreasing after the peak, `sin[511]` small-negative. Bytes at file
  offset `0x525b0` (= addr − 0x400c00 - the same delta as `_TEXT`
  holds here). Consequence: `fmul31(a, sinentry(θ))` computes
  `a·sin(θ)` **exactly** in `a`'s own units (no scaling residue), and
  `fmul32` computes `a·sin(θ)/2`.
- **The "cosine" table** - `DAT_004533b0` is exactly 0x200 bytes =
  **128 entries** after the sine base, i.e. cosine = sine
  phase-shifted by a quarter turn (128 of 512 entries). Since sine
  indices can reach 511, cosine lookups index up to 639. The dword at
  entry 512 reads as 0 **[BYTES]** but entries 513+ did **not** match
  a simple duplication of entries 1+ in a probe extraction - whether
  the table is declared with 640 entries (wrapped copy) or cosine
  reads past the end into unrelated data for angle indices 384–511 is
  **open** (§10.3). However, correct behaviour of the shipping game
  constrains this heavily: even with pitch/roll clamped to ±45° the
  cosine indices reach 576–639 (negative pitch/roll wrap into high
  unsigned indices), and yaw is unclamped - so entries 512–639 must
  in practice contain valid sine-continuing data, almost certainly a
  wrapped copy of entries 0–127 **[INFER]**. Treat the table as 640
  entries, `entry[i] = round-ish(sin(i·2π/512)·2^31)` for 0 ≤ i < 640
  with index arithmetic mod 512 in the wrapped region, until the
  bytes are re-verified.

---

## 4. Input byte semantics (case 1) **[DECOMP]**

Case 1 reads raw input bytes `DAT_004c23xx`. Each `if` below is
`cmp byte [addr], 0` / `je skip` in the binary (byte-verified for the
first one, pattern-visible for the rest). Written effects per tick:

| input byte | effect when non-zero |
|---|---|
| `DAT_004c2434` | decrement byte; target-scan trigger (calls `target_scan_next_in_fov` 0x004503bb); weapons targeting, not flight |
| `DAT_004c242e` | decrement byte; clears current target lock |
| `DAT_004c2435` | decrement byte; `DAT_004a7ed4 ^= 1` - toggles flight mode flag |
| `DAT_004c244e` | decrement byte; toggles which object is controlled (`DAT_004a7ed0` ↔ current target) |
| `DAT_004c23b0` | `altitude -= 0xaaa` (added directly to position!) |
| `DAT_004c23b1` | `altitude += 0xaaa` |
| `DAT_004c23da` | cyclic X `DAT_004a7dc0 = +0x300` |
| `DAT_004c23d6` | cyclic X `DAT_004a7dc0 = -0x300` |
| `DAT_004c23c9` | cyclic Z `DAT_004a7dbc = +0x300` |
| `DAT_004c23af` | cyclic Z `DAT_004a7dbc = -0x300` |
| `DAT_004c23bc` | collective `DAT_00494d80[obj] = 0x1800` |
| `DAT_004c23d9` | cyclic Z `DAT_004a7dbc = +0x1800` (overrides the ±0x300 writes if both) |

Notes **[INFER]**:
- The ±0xaaa altitude bytes look like vertical-cheat/test keys or a
  simple vertical control; they bypass the velocity integrator
  entirely. Their exact key bindings live in the keymap table (open,
  §10.4) - the mapper `player_input_mapper` (0x004acde8) integrates
  joystick axes into control bytes `DAT_004acd18–25` and is the
  producer of the per-object control bytes `DAT_0046ed80[obj*8..]`
  used by `caseD`.
- The four control bytes at `DAT_0046ed80[obj*8]+0..3` are consumed
  **signed** for axes 0–2 (`(char)` casts) and unsigned centred at
  0x80 for byte 3. In the hybrid Easy case byte 1 drives pitch and byte
  0 adds a direct yaw increment (see §5.2); in caseD byte 0 is cyclic
  roll and byte 2 is pedal.

---

## 5. Case 1 - per-tick player flight model **[DECOMP, entry BYTES]**

Pseudocode is a faithful transcription of the decompile; `x[p]` means
the sine table at `p >> 0x17`, `cos[t]` means `sin_table[(t>>0x17)+128]`.
`fmul31(a,b) = hi32((int64)a*b) * 2`.

### 5.1 Input decode

```
cycX = 0            # DAT_004a7dc0
cycZ = 0            # DAT_004a7dbc
coll = 0            # DAT_00494d80[obj]
if key[004c23b0]: alt += -0xaaa        # direct position write
if key[004c23b1]: alt += +0xaaa
if key[004c23da]: cycX = +0x300
if key[004c23d6]: cycX = -0x300
if key[004c23c9]: cycZ = +0x300
if key[004c23af]: cycZ = -0x300
if key[004c23bc]: coll = 0x1800
if key[004c23d9]: cycZ = +0x1800
```

### 5.2 Torque / angular dynamics

Attitude angles are integrated **directly** from the control bytes -
no angular velocity or inertia in case 1:

```
pitch += (int8)ctrl[1] * 0x80000        # DAT_00480d80
yaw   += (int8)ctrl[0] * -0x80000       # DAT_0047ed80
if mode_flag (DAT_004a7ed4) == 0:
    roll = ((uint8)ctrl[3] - 0x80) * 0x200000   # absolute, not integrated
# clamp pitch and roll independently:
pitch = clamp(pitch, -0x20000000, +0x20000000)  # ±45°
roll  = clamp(roll,  -0x20000000, +0x20000000)
```

(The negative clamp write in the decompile is the constant `0xe0000000`
= −0x20000000 as unsigned.) Note: when the mode flag is set, roll is
**not** written here at all - it keeps its previous value.

### 5.3 Terrain sample

```
terrain = terrain_height(x, z)   # FUN_0042caf6 via DAT_0042ca60/64, §7
```

### 5.4 Body-frame thrust vector

```
pi = pitch >> 0x17 ; ri = roll >> 0x17 ; yi = yaw >> 0x17   (table indices)
t1 = fmul31(coll, cos[pi])            # collective through pitch
# vertical/lift channel:
Fy  = fmul31(cycZ, sin[pi]) + fmul31(cycX, sin[ri])
Fy += fmul31(t1, cos[ri])
# forward channel:
Fz  = -fmul31(cycZ, cos[pi]) + fmul31(fmul31(coll, cos[ri]), sin[pi])
# lateral channel:
Fx  =  fmul31(cycX, cos[ri]) + fmul31(t1, sin[ri])
```

then rotated by yaw into the world frame and applied to velocity:

```
vx += fmul31(Fz, sin[yi])
vz += fmul31(Fz, cos[yi])
vx += fmul31(Fx, cos[yi])
vz -= fmul31(Fx, sin[yi])
```

### 5.5 Vertical thrust

```
vy += Fy                       # mode flag clear
vy += Fy + DAT_004a7dd8 * 2    # mode flag set - DAT_004a7dd8 is a global
                               # bias (gravity/ground-effect?), init open
```

**No gravity term is visible in case 1** other than possibly inside
`DAT_004a7dd8` - flag open (§10.5).

### 5.6 Drag and integration order

Exact order per tick **[DECOMP]**:

1. input decode (§5.1–5.2)
2. thrust application to velocities (§5.4–5.5)
3. **drag on all three axes**: `v -= v >> 4` - i.e. multiply by
   15/16 per tick. The shift is the x86 `sar` arithmetic shift
   (sign-extending), so for negative velocities the subtraction rounds
   toward −infinity (slight bias versus symmetric truncation).
   Order: vx, then vz, then vy.
4. **integration**: `x += vx ; z += vz ; alt += vy`
5. **ground collision**: `if alt < terrain:` then
   `alt = terrain ; vy = 0 ; if mode_flag: ground_contact_align(obj)`

There is no velocity clamp and no position wrap logic in case 1.

---

## 6. `ground_contact_align` (0x004a82f1, 380 bytes) **[DECOMP]**

Called when the aircraft touches terrain with the mode flag set (and
at spawn). Aligns pitch/roll to the terrain slope and settles altitude:

```
yi = yaw >> 0x17
c = cos[yi] ; s = sin[yi]             # unit-circle yaw components
dx = fmul32(s, 0x260000) ; dz = fmul32(c, 0x260000)   # probe arm, §3
# probe pair 1 (fore/aft along heading):
h1 = terrain(x - dx, z - dz)
h2 = terrain(x + dx, z + dz)          # positions accumulated in-place
slope = clamp(h1 - h2, -0x355555, +0x355555)
pitch = slope << 8
# probe pair 2 (lateral, perpendicular - note swapped sin/cos signs):
h3 = terrain(x + dz', z - dx')
h4 = terrain(x - dz', z + dx')
slope2 = clamp(h3 - h4, -0x355555, +0x355555)
roll = slope2 << 8
alt = (h1 + h2 + h3 + h4) >> 2        # mean of four probes
h0 = terrain(x, z)
if alt < h0: alt = h0                 # never below the centre sample
```

Constants: probe arm 0x260000 - but note these probes use `fmul32`
(no doubling), so with the 2^31 sine amplitude the effective arm is
`0x260000·sin/2` ≈ at most 0x130000 (¼ cell) **[INFER]**; slope clamp
±0x355555 before the `<<8` into angle units (max induced attitude
0x35555500/2^32 ≈ 0.208 turn ≈ 75° **[INFER]** - steeper than the
flight clamp, presumably so the airframe can rest on steep slopes).
The slope value's numerical magnitude uses the same mission-scaled
terrain-height units resolved in §7. That scaling does not imply a
separate object-altitude unit, but the exact correctness of the `<<8`
slope-to-angle calibration remains a gameplay-tuning question rather
than a byte-format contradiction.

---

## 7. `terrain_height` sampler (0x0042caf6, 125 bytes) **[DECOMP]**

Bilinear heightfield lookup. Inputs through globals `DAT_0042ca60` (x)
and `DAT_0042ca64` (z); result is a height in position units.

```
col   = (x & 0x1fffffff) >> 0x13            # cell column, cell = 2^19 units
row   = (z & 0x1fffffff) >> 0x13
base  = row * 0x1000 + DAT_004291c4         # row stride 4096 bytes = 1024 cells × dword
fx    = (z & 0x7ffff) << 0xc                # in-cell fraction, 12+ bits
c0    = dword[base + col*4] & 0xffffff00    # heightfield fixed point, low byte discarded
c1    = dword[base + col*4 + 0x1000] >> 8   # next row; c1*0x100 likewise discards the low byte
hA    = c0 + fmul32_adjust(c0 - c1*0x100, fx)    # vertical lerp (signs as decompiled)
# same again for column (col+1) & 0x3ff, then lerp by x-fraction:
fx2   = (x & 0x7ffff) << 0xc
h     = hA + fmul32_adjust(hA - hB, fx2)
return h >> 3
```

The exact algebraic form of each 1-D lerp is now resolved from
`0042caf6_FUN_0042caf6.c` lines 15–29 **[DECOMP]**:

```
lerp(a,b,f) = a + (-2 * hi32((a - b) * f))
```

where `a`/`b` are heightfield fixed-point dword values with the low
byte discarded and `f` is the in-cell fraction shifted left 12, so
`f/2^31` is the interpolation fraction.
This is algebraically the standard `a + (b-a)*f/2^31`, but the rounding
is the signed high-dmultiply form above; do not replace it with a
truncating `(a*(1-f)+b*f)` implementation if bit-exactness matters.
The first pass interpolates between the current and next z rows for both
columns; the second pass interpolates those two results in x.

**Altitude-unit calibration [DECOMP+BYTES]:**
`terrain_height_expand` (0x00454db7) expands each source
elevation byte `H` into a dword as `H << DAT_00454d21`. The start of
that routine is byte-visible as `8a 0d 21 4d 45 00`
(`mov cl,[0x00454d21]`), and its expansion loop contains
`33 c0 8a 06 d3 e0 89 07` (`xor eax,eax; mov al,[esi]; shl eax,cl;
mov [edi],eax`) **[BYTES]**. `DAT_00454d21` is the mission-header
`Terrain Scale bits` value loaded by `00436930` lines 100–102. Plaintext
missions embedded in the shipping PFFs use 19, 20 and 21, with 20 the
common value.

Both terrain readers divide the heightfield dword by 8 when producing
object position units: the direct reader uses `(dword >> 8) * 0x20`
and the bilinear sampler ends with `>> 3`. Therefore the primary
elevation-byte step in object units is mission-dependent:

| terrain scale bits `S` | object units per elevation byte | nominal byte-255 height |
|---|---:|---:|
| 19 | `1 << 16` = 0x10000 | 16,711,680 |
| 20 | `1 << 17` = 0x20000 | 33,423,360 |
| 21 | `1 << 18` = 0x40000 | 66,846,720 |

Thus for the common scale-20 missions one terrain elevation byte is
**0x20000 object position units**, not 0x20. One terrain cell remains
0x80000 position units on a side, so an elevation byte is respectively
1/8, 1/4 or 1/2 of a horizontal cell for S=19/20/21. Attribute/type
bits below bit `S` can still contribute low-order numeric bits because
the readers use the full dword rather than masking out a separate height
lane; preserve that behaviour for bit compatibility. The dominant
altitude quantum is the scale of the actual elevation byte.

The byte×32 contribution has a distinct source.
`terrain_height_expand_hi` (0x00454e09) writes a byte at dword offset
+1, and the later occlusion/maximum pass writes byte 1 from
`uVar6 >> 0x14` in `0045585c` lines 47–55 **[DECOMP]**. A byte in lane
1 contributes `(byte << 8) / 8 = byte * 0x20` after the physics reader's
division by 8. That contribution is real low-order data, but at scale
20 it is only 1/4096 of the primary elevation-byte step (0x20 versus
0x20000). It must not be interpreted as the terrain altitude scale.
Whether every lane-1 byte is always a height/occlusion byte or sometimes
also a type flag remains open; the physics probes test values `>= 0xf0`
in that lane.

**Object altitude uses the same units as the terrain result** [DECOMP,
with integration byte-verified]. caseD subtracts the direct terrain
height from `DAT_004432e0[obj]` with no intervening shift, and the
byte-verified integrator adds `yvel` directly to that same dword. The
camera path also copies all three object-position arrays unshifted into
`DAT_0041be34/38/3c` (`004b5852_FUN_004b5852.c` lines 11–13 and
`004b4b56_FUN_004b4b56.c` lines 39–41). `FUN_0042c489` then shifts x,
z and y left by 3 uniformly for the raycaster (`0042c489_FUN_0042c489.c`
lines 35–41). There is therefore no altitude-specific render scale:
object world units are uniform, and the uniform `<<3` is only the
object-to-raycaster fixed-point conversion.

The `(col+1) & 0x3ff` wrap confirms 1024 columns. Row indexing does
**not** mask - out-of-map z reads adjacent memory **[INFER: map edges
are presumably never crossed in practice]**.

---

## 8. Gear / rotor / stores value movement (caseD shared tail) **[DECOMP]**

Located in `caseD_0` just before `LAB_004abed9` (~0x004abe80–d8, exact
entry unverified). Three parallel “slowly moving value” channels,
all driven per tick when their enable bit is set in control byte 6
(`DAT_0046ed86[obj*8]`); direction given by toggle bits in
`DAT_004a3580[obj]`; hitting the rail clears the enable bit and flips
the direction toggle:

| channel | enable bit in byte6 | direction bit in `a3580` | step | rail (unsigned compare) | target array |
|---|---|---|---|---|---|
| stores/armed | bit `4` | bit `2` | ±0x1000000 | `< 0x40000001` | `DAT_00490d80[obj]` |
| rotor | bit `2` | bit `8` | ±0x200000 | `< 0x40000001` | `DAT_0048ed80[obj]` |
| **gear** | bit `1` | bit `4` | ±0x1000000 | `< 0x50000001` | `DAT_00492d80[obj]` |

Gear specifics:
- gated by `aircraft (DAT_004a2d80[obj]==0)` **and**
  `DAT_004aa528[obj] > 0` (a system-health counter, initialised to 10);
- on movement, also writes the gear altitude offset
  `DAT_004aa348[obj] = -(int)(((uint64)gear * 0x77ffd) >> 32) - 0xbfffd`
  (note: unsigned multiply, no doubling). At full deployment
  (0x50000000) the high multiply term is exactly 0x257ff (not 0x25800:
  the correction from the low dword carries one high bit), so
  `DAT_004aa348 = -(0x257ff + 0xbfffd) = -0xe57fc`, stored as
  `0xfff1a804` **[DECOMP, exact]**. The player placement/respawn body
  writes exactly this same constant to `DAT_004aa348` and to the type
  record field at `type+0x98` (`00437d6a_FUN_00437d6a.c` lines 19–22),
  cross-confirming the arithmetic. The magnitude 944,124 is about 7.2
  scale-20 elevation-byte units (14.4 at scale 19, 3.6 at scale 21),
  which is a plausible underside/spawn clearance once the loader scale
  is accounted for. Exact interpretation (underside offset versus
  altitude target bias) open;
- the rail test is unsigned `< 0x50000001`: the value stops exactly at
  0x50000000 deploying and exactly at 0 retracting;
- trigger `GEAR_DEPLOYED` (0x004642ae) reads true when
  `gear > 0x3fffffff` - i.e. ≥ 80% deployment, matching the trigger
  spec;
- **landing damage** (same body, further down): impact allowance is
  `0xc71c` when gear fully deployed vs `0x3333` otherwise - damage
  `(impact + allowance) >> 8` applied only when negative, so deployed
  gear roughly quadruples the tolerated vertical impact **[DECOMP]**.
  The exact impact-velocity sign conventions are in the caseD ground
  collision block (~0x004ac100–400) and are not yet byte-verified.

The rotor value `DAT_0048ed80` additionally feeds engine sound
(`>>0xe` + 1 pitch, `10 - (v>>0x1b)` clamped ≥ 4 rate) and the cockpit
torque gauge. The lift model uses it as the rotor-speed term in the
collective lift computation - see §9.

---

## 9. caseD advanced flight model **[DECOMP, partially byte-verified]**

This section covers the middle of `004aaaef_caseD_0.c`, not merely
the final lift block. Unless stated otherwise every expression is per
tick, object subscript `obj` is the current object index, and arithmetic
is the wrapping 32-bit arithmetic emitted by Ghidra. The C-like text
below makes shift/add parentheses explicit.

Helper notation:

- `sx8(x)` - sign-extend the low byte of `x` to a signed integer.
- `hi32s(a,b)` - high 32 bits of the signed 64-bit product `a*b`.
- `hi32u32(a,b)` - high 32 bits of the unsigned 64-bit product of the
  zero-extended 32-bit operands.
- `mul31(a,b) = 2*hi32s(a,b)` - the fixed-point multiply used with the
  amplitude-2^31 sine table. CaseD byte verification shows the high dword
  of each `imul` doubled with `add edx,edx` or materialized with
  `lea eax,[edx*2]`; it is not a fused `shrd`/`>>31` form **[BYTES]**.
- Control bytes are at `DAT_0046ed80 + obj*8`: byte 0 cyclic roll,
  byte 1 cyclic pitch, byte 2 pedal/tail-rotor input, byte 3 collective,
  byte 4 weapons/misc, byte 5 command selector, byte 6 movement/feature
  flags, byte 7 additional command flags. Bytes 0–2 are treated directly
  as signed bytes (`(char)control[n]`), so their neutral value is 0.
  Collective byte 3 is instead compared around 0x80 and is converted to
  signed form where needed as `sx8(byte + 0x80)`; its neutral value is
  0x80. Do not apply the collective offset to the cyclic/pedal bytes.

### 9.1 Principal state arrays

| state | meaning established from use |
|---|---|
| `DAT_0043f2e0`, `DAT_004432e0`, `DAT_004412e0` | world x, vertical, z positions |
| `DAT_00496d80`, `DAT_0049ad80`, `DAT_00498d80` | world x, vertical, z velocities |
| `DAT_0047ed80` | yaw angle, full-circle fixed-point angular units |
| `DAT_00480d80` | pitch attitude state, full-circle fixed-point angular units |
| `DAT_00482d80` | roll attitude state, full-circle fixed-point angular units |
| `DAT_00488d80` | yaw-rate state |
| `DAT_004aa3c0` | horizontal airspeed-like magnitude left in ECX by `FUN_00453c63`; helper internals suggest a cheap max-component magnitude rather than Euclidean length |
| `DAT_004aa3e8` | horizontal velocity direction minus yaw, i.e. the sideslip/weathervane angle |
| `DAT_0048ed80` | rotor movement channel (rail value, §8) |
| `DAT_00492d80` | gear movement channel (rail value, §8) |
| `DAT_004aa398` | effective rotor output: the rotor rail `aa8ed80`, health-scaled and latched every 8 ticks |
| `DAT_004aa410` | computed engine/rotor torque metric used for overtorque stress and cockpit indication |
| `DAT_004aa370` | effective collective command, 0..255 |
| `DAT_004aa640` | terrain-clearance parameter used by the collective controller |
| `DAT_004aa668` | previous tick's `aa640` |
| `DAT_004aa6b8` | internal altitude/clearance target for stabilised collective |
| `DAT_004aa690` | externally commanded target copied in through control command 0xd |
| `DAT_00484d80` | accumulated lift-excess value written by caseD but not read back inside caseD; externally used for cockpit/display scaling and reused as generic scratch by other object types |
| `DAT_004a7dcc` | vertical force component for this tick |
| `DAT_004a7dc4`, `DAT_004a7dc8` | body-frame longitudinal/lateral force scratch values |
| `DAT_00494d80` | instantaneous collective/lift value used especially in impact energy |
| `DAT_00486d80` | sink-rate/ground-cushion accumulator |
| `DAT_004aa438` | overtorque stress integrator; initial value 10 |

Angle table indices are consistently formed with `angle >> 0x17` (the
top 9 bits of a full-circle 32-bit angle), matching the 512-entry sine
table. `DAT_004533b0` is the same table advanced by 128 entries and is
therefore the cosine-phase alias of `DAT_004531b0`.

### 9.2 rotor output, torque and overtorque damage

The slow rotor rail `DAT_0048ed80` from §8 is the actual rotor spool
state. Once every 8 ticks (`(_DAT_00449b14 & 7) == 0`) lines 145–173
latch and health-scale it:

```c
rotor = aa8ed80;
if (mainrotor_health /* aa488 */ < 6) {
    rotor = (rotor * 3) >> 2;       /* 75% output */
    if (mainrotor_health < 1)
        rotor = (rotor * 3) >> 2;   /* 56.25% output when destroyed */
}
aa398 = rotor;
```

The torque metric is then exactly:

```c
aa410 = hi32s((aa370 + 0x33) * (rotor >> 16), 0x1919100);
torque = (aa410 + 0x7f) >> 8;
```

The first multiplication is emitted as a 32-bit integer product before
the final high multiply; in the normal input range it does not overflow.
At full rotor (`rotor >> 16 == 0x4000`), the scaling is approximately
`torque = (collective + 0x33) * 0.392`. Neutral collective 0x80 gives
about 70; torque exceeds the damaging threshold 105 at roughly
collective 217. The overtorque assist cap 0xcc = 204 gives torque about
100, exactly the boundary of the fast-cooling region. This strongly
confirms both the physical interpretation and the manual's “limit
collective to avoid overtorque” Advanced-model option.

Stress integration is exact and asymmetric:

```c
new_stress = aa438 - 2;
if (torque < 100) {
    new_stress = aa438 - 0x20;
} else if (torque != 105 && torque > 104) {
    new_stress += torque - 105;
    if (new_stress > 899)
        mainrotor_health -= 1;
}
if (new_stress >= 0)
    aa438 = new_stress;
```

Thus torque below 100 cools quickly (32 per 8-tick update, averaging
4/tick), torque 100–105 cools slowly (2 per update), and torque above
105 accumulates stress in proportion to the excess. Crossing stress 899
costs one main-rotor health point. When `aa438 > 0x1c1` the collective
ceiling is reduced from 0xff to 0xcc in the collective controller. The
input mapper can impose the same cap earlier when the assist is enabled.
Overtorque therefore damages the rotor but does **not** directly scale
the turbulence noise.

The subsystem health dwords `aa460` through `aa618` are initialised to
10 by `004aa82a_FUN_004aa82a.c` lines 8–20. `aa488` is the main-rotor
health used above; the exact mapping of the other health slots is not
needed for the basic lift equation and must not be inferred from their
initialisation order alone.

### 9.3 effective collective, vertical stabiliser and altitude target

Lines 102–144 are the effective collective controller. They use the
current terrain-clearance value from the previous tick (`aa640`), the
value one tick older (`aa668`), and the signed collective byte. The
ordering is important because `aa640` is recomputed only later in the
tick.

```c
prev2 = aa668;
prev1 = aa640;
raw_collective = control[3];
aa668 = prev1;

if ((control[6] & 0x10) != 0) {
    aa6b8 = aa690;          /* externally supplied target */
    goto stabilised;
}

if ((control[6] & 0x20) != 0 &&
    (uint8_t)(raw_collective - 0x40) < 0x81) {
    /* Only a ±0x40 band around centre.  The second test is a
       dead-zone test on roughly ±0x10. */
    if ((uint8_t)(raw_collective + 0x90) > 0x1f) {
        aa6b8 += sx8(raw_collective + 0x80) * 0xf2;
        aa6b8 = clamp_signed(aa6b8, 0, 0x29aaa04);
    }
    goto stabilised;
}

/* unstabilised/manual mode: track the current clearance so later
   engagement is bumpless; non-aircraft force it to zero.  There is no
   jump to the controller in this path. */
target = prev1;
if (non_aircraft) target = 0;
aa6b8 = target;
effective = raw_collective;
goto store;

stabilised:
effective = (-(prev1 - aa6b8) >> 12) +
            ((prev2 - prev1) >> 6) +
            0x80;
effective = clamp_signed(effective, 0, 0xff);
if (aa438 > 0x1c1 && effective > 0xcc) effective = 0xcc;

store:
aa370 = effective;
```

This control-flow distinction is essential. Manual mode uses the raw
collective byte directly. Stabilised mode is entered only when control
bit 0x20 is enabled and the raw collective is inside the accepted
±0x40 band, or when bit 0x10 selects the externally supplied target.
When stabilised mode is not engaged, `aa6b8` continuously tracks current
clearance so later engagement is bumpless.

Byte verification of the two highest-risk constants:

- At 0x4aaf00 the target integration contains
  `ba f2 00 00 00 0f be c0 f7 ea 03 04 bd b8 a6 4a 00`:
  `mov edx,0xf2; movsx eax,al; imul edx;
  add eax,[edi*4+0x004aa6b8]` **[BYTES]**. The gain is exactly 0xf2,
  and there is no shift on either the product or the accumulated target
  before the clamp/store path.
- At `LAB_004aaf29` the controller bytes include `c1 fd 06`
  (`sar ebp,6`), `f7 da` (`neg edx`) and `c1 fa 0c`
  (`sar edx,0xc`) **[BYTES]**. The velocity-damping shift is exactly 6
  and the negated position-error shift is exactly 12.

Interpretation supported by the constants: `aa6b8` is a target clearance
or altitude in position units. The first controller term is proportional
position error (`error/4096`); the second is vertical velocity damping
(one-tick clearance delta divided by 64); 0x80 is neutral collective.
Control bit 0x20 is very probably Vertical Stabilizer. Bit 0x10 instead
consumes the externally written `aa690` target. `aa690` is initialised
from `DAT_00436224` in the object reset routine and can be written by
control command nibble 0xd (lines 586–596). With the scale-20
terrain calibration, the target clamp 0x29aaa04 is about 333.3
elevation-byte units (43,690,500 object units), comfortably spanning the
nominal 0..255 elevation range rather than being an absurdly small cap.

### 9.4 rotor spool path

There is no separate rotor-speed integrator in the middle of caseD. The
spool is the linear rail already documented in §8:

```c
if ((control[6] & 2) != 0) {
    step = (aa3580_direction_bit_8_set) ? -0x200000 : +0x200000;
    if ((uint32_t)(aa8ed80 + step) < 0x40000001)
        aa8ed80 += step;
    else {
        aa3580 ^= 8;             /* reverse direction at rail */
        control[6] &= ~2;        /* movement complete */
    }
}
```

Player placement sets control bit 2 (`00437d6a_FUN_00437d6a.c` line 12),
so the player rotor begins moving along this rail after spawn. Every 8
ticks the rail is copied into `aa398` with the main-rotor health scaling
described in §9.2. Consequently rotor spool-up is piecewise linear, not
exponential: full travel from 0 to 0x40000000 takes exactly
`0x40000000 / 0x200000 = 512` enabled ticks if the direction is not
reversed at intermediate rails.

`DAT_004aa2f8` is **not** the rotor-speed target and `DAT_004aa320` is
**not** engine torque. In this body `aa320` participates in target /
autopilot bookkeeping, while `aa2f8` is adjusted by control-byte-5 bits
in an unrelated command path.

### 9.5 terrain contact sensing and terrain-clearance parameter

Lines 861–870 sample the centre terrain height using the direct reader,
and lines 916–1010 sample probe points around the object. The direct
reader is:

```c
row = (z + 0x40000 >> 7) & 0x3ff000;
col = (x + 0x40000 >> 0x11) & 0xffc;
terrain_height = (terrain_dword[row + col] >> 8) * 0x20;
```

The centre height is compared directly with object vertical position
near the end of the tick (lines 861–870). The stored clearance is
ordinary positive altitude above the sampled terrain:

```c
terrain_minus_y = terrain_height - object_y;
aa640 = -terrain_minus_y;              /* object_y - terrain_height */
agl = aa640;
if (aa640 > 0x42aa9a && terrain_minus_y != -0x42aa9a)
    agl = 0x42aa9a;
```

The odd second condition preserves the exact sentinel/wrap behaviour of
the original comparison. This `aa640` does **not** include the gear
offset. The gear offset `aa348` is used separately when deciding ground
contact and when spawn placement computes
`object_y = terrain_height - aa348`. Because spawned `aa348` is negative
(`0xfff1a804`), the player is placed above the terrain by the
gear/underside offset.

The same block samples forward/back/left/right probe points. Probe
results whose terrain byte is `>= 0xf0` suppress normal slope/contact
handling, consistent with a special water/unlandable encoding.

The centre-contact water arm is byte-oriented. Centre contact means
`object_y <= terrain_height - aa348`, evaluated before position
integration. The height probe rounds x/z to the nearest cell with the
half-cell offset, but the character-byte test reads lane 1 at the
truncating cell coordinate with no half-cell offset. When that terrain
byte is `>= 0xf0`, the oracle does not call the slope-alignment helper
and never writes the gear-offset floor back to `object_y`; there is no
positional clamp at the water surface. Instead it evaluates full
submersion with the type record's upper vertical extent (`type+0x9c`):

```c
submerged_y = terrain_height - type_upper_extent;
if (object_y <= submerged_y) {
    hull = 0;
    aa2d80_contact_latch = 1;
    return;                         /* before forces and integration */
}
```

If the contact is above that terminal depth, every master tick whose low
nibble is zero subtracts one hitpoint. A crossing to zero or below sets
the same contact latch and writes the object itself as the kill source.
The water arm then damps the velocity and attitude lanes in place, using
signed dword arithmetic:

```c
decay = yvel >> 4;
if (decay >= 0)
    decay = yvel >> 6;              /* exact oracle selector */
yvel -= decay;
xvel -= xvel >> 4;
zvel -= zvel >> 4;
P -= P >> 7;
R -= (R - 0x2d82d8) >> 7;
```

There is no yaw write, terrain snap, splash-only early return, or
separate damage helper. Nonfatal partial submersion leaves the contact
latch clear for the next tick, so the attitude producer gate remains in
the airborne regime. The water arm falls through into the ordinary
force-construction and position-integration tail after these writes;
only the terminal full-submersion branch returns early.

### 9.6 attitude and rate dynamics

Lines 392–497 are the aircraft-only attitude block. The state is **not**
a packed attitude dword. The principal states are separate 32-bit
fixed-point angles: pitch `P = aa80d80`, roll `R = aa82d80`, yaw
`Y = aa7ed80`, and yaw rate `W = aa88d80`. Full circle is 2^32; table
indices are `angle >> 23`.

The core ordering is:

```c
/* cyclic roll and pitch control; control bytes 0/1 are signed chars */
R += (int8_t)control[0] * -0x18000;
R += (R >> 8) * -5;             /* signed C shift as emitted */

pitch_in = (int8_t)control[1];
P += pitch_in * 0x18000;

/* pitch input couples into yaw through roll attitude */
W -= (int)((int64_t)SIN[R >> 23] *
           (int64_t)(pitch_in * 0x30000) >> 0x26);

P += (P >> 8) * -5;
```

The horizontal velocity helper `FUN_00453c63` returns an angle in EAX
and leaves the horizontal-speed magnitude in ECX. Byte inspection of the
helper shows that it first halves both input components, applies the
carryless absolute-value idiom, and evaluates
`2*(max + 5*(min >> 4))`; for a pure axial input this is exactly the
unhalved input magnitude. The angle uses the octant base table at
`00453cfc` (`+90°, 0, -90°, 0, +90°, 180°, -90°, -180°`) plus the ratio
table at `00453d1c`. In caseD's input order `(vx,vz)` the resulting angle
is in the oracle positive-longitudinal basis: `+z` is angle zero, `+x` is
`+90°`, and physical-forward `-z` is the half-circle. Thus straight
forward flight at yaw zero stores `aa3e8 = 0x80000000`, not zero. The
lateral-drag, speed/pitch lift-coupling, and weathervane signs below all
depend on that positive-longitudinal angular domain; converting aa3e8 to
physical-forward bearing mirror-inverts those feedback signs. caseD stores
the results as:

```c
velocity_angle = FUN_00453c63(...x/z velocity...);  /* positive-longitudinal basis */
aa3c0 = horizontal_speed;       /* ECX result */
aa3e8 = velocity_angle - Y;     /* sideslip/weathervane angle */
```

The weathervane torque is zero unless the lateral airflow is strong
enough. The threshold uses an abs-without-carry idiom
`(x ^ (x >> 31))` on the cosine at `aa3e8 >> 23`, multiplied by airspeed:

```c
c = COS[side_i];
if (hi32u32(c ^ (c >> 31), airspeed) > 0x2ff8) {
    wrapped = aa3e8 + 0x40000000;
    if ((uint32_t)wrapped > 0x80000000)
        wrapped = aa3e8 + 0xc0000000;
    weathervane = hi32s(wrapped + 0xc0000000, airspeed * -0x14);
} else {
    weathervane = 0;
}
```

All additions are wrapping 32-bit adds. This normalises sideslip into a
signed angular error before multiplying by `-20 * airspeed`; it is not
ordinary floating-point `atan2` logic.

Pedal input and yaw damping then update yaw rate:

```c
pedal = (int8_t)control[2];
if (engine_health /* aa460 */ < 6) {
    pedal >>= 1;
    if (engine_health < 1)
        pedal -= 0x14;
}
W = (weathervane + W) - ((weathervane + W) >> 5) + pedal * 0xe00;
Y -= W;
```

Finally the yaw increment rotates the pitch/roll attitude pair. With
`idx = ((-W) + 0x400000) >> 23` exactly as emitted:

```c
new_P = (hi32s(P, COS[idx]) - hi32s(R, SIN[idx])) * 2;
new_P = clamp(new_P, -0x22000000, 0x22000000);

new_R = (hi32s(R, COS[idx]) + hi32s(P, SIN[idx])) * 2;
new_R = clamp(new_R, -0x24000000, 0x24000000);

P = new_P;
R = new_R;
```

The original evaluates both expressions from temporaries captured before
either assignment (`iVar9 = P`, `iVar16 = R` at lines 438–439). Preserve
those temporaries when implementing; do not use the already-updated
pitch in the roll expression.

Turbulence/instability is airspeed- and health-dependent. The byte
branch at `004ab619..004ab6e1` is exact:

- at low airspeed (`aa3c0 < 0x355d8`), `aa500` values 5–8 add random
  `>>9` perturbations to roll/pitch, while values `<= 4` fall through to
  the shared stronger `>>8` noise path;
- at high airspeed the bias is `0x5b05b0`, strengthening to `0x16c16c0`
  when `aa3c0 > 0x39900`; the positive bias is subtracted from pitch
  `aa80d80` and half of it is added to roll `aa82d80`, followed by the
  shared random `>>8` roll/pitch perturbations;
- the post-yaw attitude clamps are not repeated after these forcing and
  noise writes;
- if `aa500 <= 0` in the high-speed branch the code decrements hull
  health and flags the object for death.

Pitch `aa80d80` is positive nose-up in the oracle object-attitude frame,
so the subtractive high-speed bias is nose-down in the byte stream. This
is not directly scaled by `aa438`; the earlier note saying so was
incorrect. Overtorque stress affects the model through rotor health and
the collective cap instead.

### 9.7 descent accumulator, translational/ground effect and instantaneous lift

Lines 891–929 begin the final force/lift computation. Vertical velocity
is `vy = aa9ad80`. Before the descent accumulator consumes it, the
caseD prologue applies altitude-excess vertical damping only to upward
velocity:

```c
if (object_y >= 0x5e00000 && (int)vy >= 0)
    vy -= (object_y - 0x5e00000) >> 0xe;
aa9ad80 = vy;
```

Then the descent/lift sequence continues:

```c
if ((int)vy < 0)
    descent = aa86d80 + ((-vy) >> 7) - 0x1ea;
else
    descent = aa86d80 - 0x1ea;
if (descent < 0) descent = 0;
descent -= descent >> 8;
aa86d80 = descent;

translational = aa3c0 >> 6;       /* horizontal airspeed contribution */
if (translational > 0x708) translational = 0x708;

lift_factor = (aa398 >> 17) + descent + translational;
torque_factor = (aa370*3 + 0xa0) >> 1;

ground_factor = 0x4aaa98 - (agl >> 1);   /* positive because agl is capped */

aa94d80 = (uint32_t)((uint32_t)ground_factor * torque_factor)
          * lift_factor >> 32;   /* final multiply is 64-bit */
```

The last multiplication is written exactly as emitted: the first product
is a 32-bit unsigned product and is zero-extended before multiplication
by `lift_factor`. In the normal input range the first product does not
overflow, so mathematically this is usually
`ground_factor * torque_factor * lift_factor / 2^32`.

Physical interpretation:

- `aa398 >> 17` is rotor output;
- the capped `aa3c0 >> 6` term is **translational lift** from horizontal
  airspeed, not ground proximity;
- `aa86d80` is an additional sink-rate/ground-cushion accumulator;
- `ground_factor` is the actual height-above-ground attenuation. It is
  largest low down (`0x4aaa98` at AGL 0) and decreases linearly with AGL
  until the capped minimum `0x29554b` at high altitude.

A separate accumulated lift-excess value is then updated with the
gravity bias:

```c
excess = lift_factor + (DAT_004a7dd8 >> 3);
if (excess >= 0)
    aa84d80 += excess * 0x2000;
```

`aa84d80` is **not read anywhere else inside caseD**. It is therefore
not part of the force feedback loop. It is externally read for cockpit
or display scaling (`004b0800_FUN_004b0800.c` lines 133–138) and is
reused as generic scratch state by unrelated object types. The actual
aerodynamic force applied to the helicopter is the
instantaneous `aa94d80` value after the translational/attitude coupling
in §9.8.

### 9.8 force-vector construction

Force construction is at lines 1199–1242. There is no direct cyclic
thrust term: cyclic inputs affect attitude in §9.6, and attitude then
tilts the rotor-lift vector here.

Indices and initial lateral airflow drag:

```c
side_i = aa3e8 >> 23;       /* sideslip angle */
pitch_i = aa80d80 >> 23;
roll_i = aa82d80 >> 23;
yaw_i = aa7ed80 >> 23;
airspeed = aa3c0;

drag_shift = ((control[7] & 8) != 0) ? 7 : 5;
a7dc4 = 0;
a7dcc = 0;
a7dc8 = neg_after_sar(hi32s(SIN[side_i], airspeed), drag_shift);
```

Thus sideways airflow creates a lateral force/drag term proportional to
`sine(sideslip) * airspeed`, with shift 7 (weaker term) when control byte
7 bit 8 is set and shift 5 otherwise. Byte verification at
`004ac7d3..004ac80f` shows signed `imul`, use of high32 only, `sar edx,cl`
before `neg edx`, and the shift selection `mov cl,7; test bit8; jne skip;
sub cl,2`. The signed multiply is essential: treating it as unsigned turns
negative sideslip into a same-direction positive-feedback force rather
than drag. There is no doubling in this drag primitive.

Forward-speed/roll coupling is folded into the instantaneous collective
lift before vector decomposition:

```c
coupling = hi32s(hi32s((-COS[side_i]) >> 4, SIN[pitch_i]), airspeed);
total_lift = coupling + aa94d80;
if (total_lift < 0) total_lift = 0;
aa94d80 = total_lift;
half_lift = total_lift >> 1;
```

The three force components are then exactly the nested fixed-point
products emitted at lines 1225–1242:

```c
a7dcc += (uint32_t)(((uint32_t)hi32u32(COS[roll_i], COS[pitch_i]) * 4)
                    * (uint64_t)half_lift >> 32);

a7dc4 += mul31(mul31(half_lift, COS[roll_i]), SIN[pitch_i]);
a7dc8 -= mul31(mul31(half_lift, COS[pitch_i]), SIN[roll_i]);
```

The first line is intentionally written schematically because Ghidra's
integer-width inference is awkward: it is a high unsigned product of the
two positive cosine table entries, multiplication by 4 in wrapping
32-bit arithmetic, then a high multiplication by `half_lift`. Since
pitch/roll are clamped near ±45° in normal flight the cosines are
positive, but a compatible implementation should preserve the exact
wrapping sequence. `a7dc4` is the body longitudinal/pitch-tilt
component; `a7dc8` is the body lateral component after the initial
sideslip drag; `a7dcc` is the vertical component.

### 9.9 force application and integration

Lines 1243–1295 rotate/apply the body forces and integrate state. The
embedded copy of the same bytes in `004a7ec0_FUN_004a7ec0.c` lines
1409–1425 resolves a decompiler ambiguity in the standalone dump: this
is the conventional sine/cosine rotation, not four base-sine lookups.

```c
xvel += mul31(a7dc4, SIN[yaw_i]);
zvel += mul31(a7dc4, COS[yaw_i]);

xvel += mul31(a7dc8, COS[yaw_i]) + DAT_00455c2c;
zvel -= mul31(a7dc8, SIN[yaw_i]) + DAT_00455c30;
```

Thus positive longitudinal force `a7dc4` points along the oracle positive
longitudinal/aft axis `(sin yaw, cos yaw)` - opposite physical forward -
and lateral force `a7dc8` along the sideways axis, with the sign
conventions shown. `DAT_00455c2c/30` are global wind/environmental acceleration
terms computed by `FUN_00455d09` and zeroed by its init routine when
inactive.

Vertical acceleration is direct - there is no extra cosine multiply at
the point of application, because `a7dcc` is already the vertical force
component:

```c
r = FUN_00450876();
yvel += ((r >> 23) + DAT_004a7dd8 >> 1) + a7dcc;
/* C precedence: (((r >> 23) + DAT_004a7dd8) >> 1) + a7dcc */
```

Integration and damping order:

```c
vertical_shift = ((control[7] & 8) != 0) ? 10 : 9;
object_y += yvel;
yvel -= (yvel * 3) >> vertical_shift;

hshift = vertical_shift - 1;
if (aa3c0 < 0x2ff8 && (control[6] & 0x40) != 0) {
    /* Hover-hold-style centred-stick enhancement.  The decompile
       reuses uVar7 here; preserve the exact branch when implementing. */
    packed = control_dword;
    magnitude = abs-ish signed byte0 + abs-ish signed byte1;
    if (magnitude < 5)
        hshift >>= 1;
}
if (uVar7 > 0x1b950) hshift += 1;
if (uVar7 > 0x3510c) hshift -= 1;

object_x += xvel;
object_z += zvel;
xvel -= xvel >> (hshift & 31);
zvel -= zvel >> (hshift & 31);
```

The exact hover-hold byte-magnitude expression is lines 1274–1282. Note
that the emitted code reuses `uVar7`: if the hover branch is entered,
the two subsequent airspeed threshold tests observe the packed control
dword rather than the original `aa3c0`. This may be an original-game
bug, but it is part of byte-compatible behaviour.

Byte verification of the vertical application and integrator:

- At 0x4ac917 the random/gravity sequence is
  `c1 f8 17 03 05 d8 7d 4a 00 d1 f8 03 05 cc 7d 4a 00
  01 04 bd 80 ad 49 00`:
  `sar eax,0x17; add eax,[0x004a7dd8]; sar eax,1;
  add eax,[0x004a7dcc]; add [edi*4+0x0049ad80],eax` **[BYTES]**.
  The random slice is exactly an arithmetic `r >> 23`, then the sum with
  the gravity bias is arithmetically shifted by 1. It is not a smaller
  random slice and there is no extra scale factor.
- At 0x4ac947 the vertical damping path starts
  `b1 0a` (`mov cl,10`), tests control byte 7 bit 8 and conditionally
  executes `80 e9 01` (`sub cl,1`), giving shifts 10/9 exactly as
  decompiled. The integration sequence contains
  `8d 2c 52` (`lea ebp,[edx+edx*2]`) for `yvel*3`,
  `01 14 bd e0 32 44 00` (`add [edi*4+0x004432e0],edx`) for the
  unscaled `object_y += yvel`, then `d3 fd` (`sar ebp,cl`) and
  subtraction from the original velocity **[BYTES]**.
- The horizontal tail loads x/z velocities, adds them unscaled to
  `DAT_0043f2e0`/`DAT_004412e0`, copies them to ebp/esi and executes
  `d3 fd`/`d3 fe` (`sar` by the same dynamic `cl`) before subtracting
  each shifted value from its original velocity **[BYTES]**. Thus the
  horizontal form really is `v -= v >> hshift`, not a multiplication or
  a concealed fixed-point rescaling.
- The hover-damping branch bytes at `004ac98d..004ac9b6` are exactly
  `mov eax,[control dword]; mov ebx,eax; sar al,7; sar ah,7;
  xor eax,ebx; add al,ah; cmp al,4`, followed by threshold comparisons
  against EAX **[BYTES]**. The packed-dword reuse is therefore real,
  including the preservation of the pedal/collective upper half in the
  threshold operand.

Important implementation note: visible gravity is `DAT_004a7dd8/2` in
the final velocity update, while the lift-vector construction uses
`total_lift/2`. Therefore `DAT_004a7dd8` is best interpreted as twice
the per-tick gravity acceleration in these units, not as the final
acceleration itself.

### 9.10 ground collision and landing damage

When the centre/probe terrain tests indicate contact, lines 1030–1100
compute impact energy using current vertical velocity, the gravity bias
and the instantaneous lift `aa94d80`:

```c
impact = yvel + DAT_004a7dd8 + aa94d80;
if (impact < 0) {
    new_yvel = 0;
    allowance = (gear_channel >= 0x50000000) ? 0xc71c : 0x3333;
    if (impact + allowance < 0) {
        hull_delta = ((impact + allowance) >> 8) - 1;
        hull += hull_delta;       /* negative delta damages the hull */
        gear_health /* aa528 */ += hull_delta >> 1;
    }
}
```

The damage path is direct hull arithmetic in this block, not a call to a
separate damage helper: if the hull byte/dword crosses zero the object
is marked for death through `aa9ed80`, and the gear/system health dword
`aa528` receives half the hull delta. The negative sign is the original
vertical-axis/impact convention. This block also zeroes or damps
velocities, aligns the object with terrain slope, adds noise and can set
system damage bytes. Any compatible implementation must reproduce this
ordering because ground contact alters the same velocities before the
final integration at the end of the tick.

### 9.11 gravity-bias calibration and vertical-unit reconciliation

`DAT_004a7dd8` is byte-proven. File offset `0xa71d8`
(= `0x004a7dd8 - 0x400c00`) contains `f0 f9 ff ff` in both the retail
executable and the same-size Win7-fix executable **[BYTES]**. As a
little-endian signed dword:

```text
DAT_004a7dd8 = 0xfffff9f0 = -0x610 = -1552
```

The visible zero-noise gravity acceleration is `-0x610 / 2 = -776`
object units per tick squared. Because the random term uses arithmetic
`sar eax,0x17` before the addition, a full-range signed 32-bit random
result would contribute a signed slice of about -256..255 before the
final halving; treat that distribution as dependent on the exact random
generator output, not as a separate constant.

With the mission-dependent calibration in §7, the common scale-20
elevation-byte unit is 0x20000 object units. The gear/spawn offset
magnitude 944,124 is then about 7.2 elevation-byte units. The
vertical-stabilizer target clamp 0x29aaa04 is about 333 elevation-byte
units, and the nominal terrain maximum is 255 elevation-byte units or
33,423,360 object units. These are mutually consistent scales.

As a sanity check, unforced zero-noise vertical terminal velocity with
the normal damping coefficient `3/512` is:

```text
776 * 512 / 3 = 132,437 object units/tick
               = 7,946,220 object units/sec at 60 Hz
               ~= 1.01 scale-20 elevation-byte units/tick
               ~= 60.6 scale-20 elevation-byte units/sec
```

That is fast, but it is small relative to the actual vertical world:
the nominal terrain height range is tens of millions of object units
because the elevation loader shifts source bytes by the mission
terrain-scale bits. For scale 19/21 the same terminal
speed is about 121/30 elevation-byte units per second respectively.

At high altitude the clearance cap gives
`ground_factor = 0x4aaa98 - (0x42aa9a >> 1) = 0x29554b`. With full
undamaged rotor output (0x2000 after the shift) and neutral collective
0x80 (`torque_factor = 0x110`), instantaneous lift is approximately
1405 before the force-construction halving, or about 702 after it. This
is close to but below the zero-noise gravity magnitude 776. The random
vertical perturbation, descent accumulator, translational lift and the
stabilised collective controller therefore matter even in nominally
neutral full-rotor flight; exact neutral-collective hover should not be
assumed.

### 9.12 player control packing and flight-model assists

`004acde8_FUN_004acde8.c` closes the loop between raw input and the
caseD control bytes:

- joystick/cyclic axes are converted through signed 10-bit-style input
  state with `(value + 4) >> 3` and optional centre detent adjustment;
  bytes 0–2 therefore have signed centre 0 (`004acde8` lines 493–507);
- collective byte 3 is the low signed byte of throttle input
  `(DAT_0040d590 >> 2)`, with neutral 0x80; keyboard collective full
  down/up writes 0 or 0xff (lines 506–528);
- if configuration bit `DAT_0041263c & 1` is set, the pitch/cyclic byte
  is mixed with the pedal byte and clamped to ±0x7f (lines 531–540),
  consistent with the manual's Fantail/cyclic mixing option;
- depending on `DAT_0041263c & 2` and a key override, cyclic bytes are
  scaled by `3/8` (lines 541–547), consistent with Limit Cyclic Range;
- if `(DAT_00412634 == 0 || (DAT_0041263c & 8) != 0)` and the player
  stress `aa438 > 399`, collective input is clamped at 0xcc
  (lines 549–553), consistent with Limit Collective to Avoid Overtorque;
- configuration bit `DAT_0041263c & 0x10` sets control byte 6 bit 0x40
  (lines 157–159), the same bit used by the centred-stick hover-damping
  branch in §9.9. This is very probably HoverHold;
- configuration bit `DAT_0041263c & 0x20` sets control byte 6 bit 0x20
  (lines 160–162), the same bit that enables collective-target
  integration in §9.3. This is very probably Vertical Stabilizer;
- key `DAT_004c2444` toggles configuration bit 0x10 (line 170), matching
  a keyboard-toggleable HoverHold option.

Taken together, bits 1, 2, 8, 0x10 and 0x20 of `DAT_0041263c` line up
one-to-one with the five manual-documented Easy/Advanced options:
Fantail mixing, Limit Cyclic Range, Limit Collective, HoverHold and
Vertical Stabilizer. This is strong evidence that the flight-model
preset is an input/control-bit layer over the shared caseD physics, not
a switch to the legacy case-1 integrator.

The lockstep copy in `00451298_FUN_00451298.c` lines 46–53 is also
important for implementation: control bytes 0–3 are copied as one dword;
bytes 4 and 5 are **added** to the existing bytes; byte 6 is ORed into
only the upper bits after preserving local low bits `& 7`; byte 7 is
copied directly. Thus gear/rotor/stores movement-enable bits 0–2 are
local actuator state, while the feature bits 0x10/0x20/0x40 arrive from
the input/config stream.

The precise user-facing names remain inference because they come from
manual text plus bit positions, not from embedded strings. The bit flow
itself is direct decompile evidence.

---

## 10. Open items

1. **`DAT_00412631` writer/default** - leading interpretation: the
   normal player always uses caseD; case 1 is legacy/debug/direct-key
   code and the user-facing Easy/Advanced distinction is implemented in
   the input mapper/assists. Proof still required: find the reset-time
   byte and any data-driven write to `DAT_00412631`. No direct write
   appears in the decompile export. If it is zero-initialised and never
   written, dispatch value 0 selects caseD unconditionally.
2. **`obj` vs `DAT_004a7ed0` indexing in Easy case** - position/attitude
   arrays are indexed by the controlled object `DAT_004a7ed0` while some
   velocity/control-byte arrays use the updating object register.
   Whether these can differ is unverified. It does not affect caseD,
   where the current object index is used consistently.
3. **Sine table length / cosine overrun** - resolved **[BYTES]**. The
   128 dword entries immediately following the 512-entry sine table
   (file offsets `0x52db0..0x52faf`) duplicate entries 0–127 bit for
   bit. Cosine indices 384–511 therefore read the same values as the
   wrapped quarter-circle rotation; entries beyond that are unrelated
   code bytes and are unreachable through the `angle >> 23` index.
   CaseD `fmul31` is also resolved as literal `hi32×2`: the force
   construction/application bytes use `add edx,edx` or
   `lea eax,[edx*2]`, never a fused `shrd`/`>>31` result.
4. **Physical key names** - the input mapper bit flow is now understood
   structurally, but physical key/scancode names for each
   `DAT_004c23xx` byte remain unmapped.
5. **Gravity in Easy case** - no gravity term has been found in case 1
   other than the shared `DAT_004a7dd8` bias. This may be intentional
   arcade behaviour, but final judgement waits on the exact constant and
   a byte-level transcription of the whole Easy body.
6. **Terrain sampler fractional rounding and packed low bits** - the
   primary altitude scale is resolved and mission-dependent: one source
   elevation byte is `1 << (terrain_scale_bits - 3)` object position
   units in both readers (§7). Remaining open: exact signed/rounding
   behaviour of the bilinear sampler's intermediate shifts and the exact
   semantic/land-type use of low packed bits below the elevation-byte
   lane. The byte×32 contribution is low-order lane data written by the
   occlusion pass, not the primary altitude scale; the loader's
   `H << DAT_00454d21` expansion dominates the packed dword.
7. **Byte-level verification of §5 arithmetic** - the Easy thrust/drag/
   integration block is transcribed from decompile. Verified regions are
   the dispatch, jump table, case entry, and first input compare. The
   repeating pattern `cmp byte [004c23xx],0 / je` is visible at the
   expected cadence, but individual immediates are not all confirmed.
8. **`DAT_004a7dd8`** - resolved **[BYTES]**. Both the CD executable
   and the same-size Win7-Fix executable contain `f0 f9 ff ff` at file
   offset `0xa71d8`, so the static signed value is `0xfffff9f0` =
   -0x610 (-1552). No alternate calibration should be used.
9. **caseD byte-level verification** - the vertical-stabilizer gain,
   PD shifts, gravity application, vertical drag/integration and final
   horizontal drag/integration are byte-verified in §9.3 and §9.9.
   The sideways-regime force chain is also byte-verified: sideslip-drag
   shift/negation ordering, the unsigned cosine-product width and ×4 in
   vertical force construction, literal doubled-high `imul` use in the
   nested force multiplies and outer application, the packed-dword reuse
   in the hover/drag branch, and the `FUN_00453c63` magnitude tail
   `shr ecx,4; lea ecx,[ecx+ecx*4]; add ecx,ebp; add ecx,ecx` -
   exactly `2*(max + 5*(min >> 4))` **[BYTES]**. Most control/setup
   expressions remain **[DECOMP]**, not bytes; the highest-risk
   remaining force-chain detail is wrapped-angle normalisation in the
   weathervane.
10. **Ground-contact block transcription** - §9.10 is orientation-level.
    The centre water arm is transcribed in §9.5; the remaining probe
    order, slope alignment, peripheral-probe handling and land-contact
    damage side effects need exact transcription before implementation.
11. **Tick rate** - 60 Hz assumed from drag per-tick constants and
    sound counters; not byte-verified.

## Input system (keyboard/joystick → control frame) [DECOMP]

Recovered from decode of `player_input_mapper` 004acde8 and the
keyboard/joystick handlers. The held-time transfer, key map, collective
presets, release behavior, and opposing-key structure are byte-verified in
the subsection below; joystick normalization and command-bit production
remain open.

### Pipeline architecture

1. Windows keyboard messages update three parallel 128-byte scancode arrays.
   Extraction shifts `lParam` right by 16; bit 8 (the extended-key flag) is
   tested before the low seven bits are stored. Extended navigation scans
   0x47..0x53 are translated upward by 0x29 into virtual slots 0x70..0x7c,
   so extended arrows are distinct from same-numbered numpad keys. Extended
   scans 0x37/0x35/0x45 map to virtual slots 0x5a/0x7d/0x59; scan 0x2a is
   normalized to right-shift slot 0x36 [BYTES].
2. WinMM joystick axes polled separately; joystick buttons and POV hat
   directions convert to virtual scancode presses entering the same arrays.
3. `player_input_mapper` 004acde8 converts states/counters into the 8-byte
   control frame.
4. Frame copied via lockstep ring into `DAT_0046ed80+obj*8` consumed by the
   airframe dynamics.

### The three key arrays

```text
state bytes:        004c23a0 + scan   bit0 physical key, bit1 joystick-virtual
press counters:     004c2420 + scan   increment on press
held-time counters: 004c24a0 + scan   accumulate while either state bit active
```

Held-time bytes are masked to seven bits. **This is the slew/duty
mechanism**: keyboard cyclic deflection is a function of key-held time
rather than an instant binary deflection. The CTRL-key input-freeze
reported by period users corroborates that the integrator latches state in
edge cases.

### Byte-decoded held-time transfer [BYTES]

The periodic keyboard updater at 0x004dbc90 walks the 128-entry state and
held-time arrays as 32 dword groups. For each key it computes
`((state | (state << 1)) & 2)`, adds that value to the held-time byte, and
masks the byte with 0x7f. Thus an active key adds 2 per updater invocation.
The mask is byte-exactly a seven-bit wraparound mask, not a saturating
clamp; values only remain at 0x7f in practice when consumption happens
before wraparound.

The physical-key handlers at 0x004c2601/0x004c261b clear or set state bit
0. They contain no held-time reset, decay, or centering write. Release
therefore stops further accumulation; the residual count is consumed by
the next mapper pass and the axis then returns to zero. There is no
exponential or slew-limited return-to-center in the keyboard mapper.

In `player_input_mapper` (0x004ad249 onward), a timebase difference in
`DAT_004e85a0` units smaller than 4 skips consumption. Otherwise relevant
held-time bytes are read with `xchg` and simultaneously zeroed. Direction
sources are OR-combined, shifted left by 10, unsigned-divided by the
elapsed timebase units, and clamped to ±0x3fc (1020):

```text
positive axis = min((OR(positive key counters) << 10) / elapsed, +0x3fc)
negative axis = max(-((OR(negative key counters) << 10) / elapsed), -0x3fc)
```

For lateral cyclic, positive/right sources are numpad6, numpad9/PgUp,
numpad3/PgDn, and the translated extended-Right virtual scan; negative/left
sources are numpad4, numpad7/Home, numpad1/End, and translated
extended-Left. For longitudinal cyclic, positive/aft sources are
numpad2, numpad3/PgDn, numpad1/End, and translated extended-Down;
negative/forward sources are numpad8, numpad9/PgUp, numpad7/Home, and
translated extended-Up. Diagonal counters are loaded once and reused in
both axes. Positive lateral is measured first; when it is nonzero the
negative lateral measurement is skipped, so positive dominates opposing
input rather than cancelling it. The longitudinal pair uses the same
positive-dominant structure. Because the suppressed direction's physical
held-time bytes are not consumed on that pass, opposing-key release
transients depend on the raw counters rather than on a semantic cancel
model.

Fantail uses scan 0x1f (`S`) plus numpad-Delete/scan 0x53 as the positive
nose-right direction and scan 0x1e (`A`) plus numpad-Insert/scan 0x52 as
the negative nose-left direction, feeding the same counter-ratio machinery
with additional timestamp state whose exact purpose remains undecoded.

Digit collective presets are read from press counters at scans 0x02..0x0a
for `1`..`9`, followed by scan 0x0b for `0` and scan 0x29 for backquote.
The persistent preset values are exactly:

| key | internal collective |
|---|---:|
| backquote | 0x000 |
| `1` | 0x066 |
| `2` | 0x0cc |
| `3` | 0x132 |
| `4` | 0x199 |
| `5` | 0x1ff |
| `6` | 0x265 |
| `7` | 0x2cc |
| `8` | 0x332 |
| `9` | 0x398 |
| `0` | 0x3ff |

Momentary collective-down sources are main `-`/scan 0x0c and keypad
`-`/scan 0x4a; either forces the collective output byte to 0 and dominates
the increase branch. Momentary collective-up sources are main `=`/scan
0x0d and keypad `+`/scan 0x4e; either forces the collective output byte to
0xff when no down source is active.

The read-clear division above is byte-exact. Its user-visible ramp rate
depends on the relative scheduling of the periodic updater and mapper,
which the byte range alone does not establish. Consequently the older
simplified inference `axis = heldtime × 8` is not a byte-verified oracle
transfer function; it is a useful 60 Hz reconstruction assumption only
where the updater is treated as one step per simulation tick.

### Keyboard flight map [BYTES]

```text
cyclic lateral +right:    numpad6 0x4d, numpad9/PgUp 0x49,
                          numpad3/PgDn 0x51, extended-Right virtual 0x76
cyclic lateral −left:     numpad4 0x4b, numpad7/Home 0x47,
                          numpad1/End 0x4f, extended-Left virtual 0x74
cyclic longit +forward:   numpad2 0x50, numpad3/PgDn 0x51,
                          numpad1/End 0x4f, extended-Down virtual 0x79
cyclic longit −back:      numpad8 0x48, numpad9/PgUp 0x49,
                          numpad7/Home 0x47, extended-Up virtual 0x71
```

Diagonal keys (PgUp/PgDn/Home/End) feed BOTH lateral and longitudinal axes -
diagonal cyclic on the numpad. Right Shift (0x36) is the held Limit-Cyclic-
Range override consumed in the mapper, not just a modifier. Number keys are
persistent absolute collective presets; `-`/`=`/keypad `-`/`+` are momentary
overrides. `B` is a weapon-priority key. `A`/`S` fantail per manual.

### POV hat virtual keys

Default (config bit DAT_0041263c & 4 CLEAR): POV up→F2, right→F4, down→F1,
left→F3 - view switching. Bit 0x04 SET: POV controls collective/fantail -
up→keypad+ (collective increase), down→keypad−, right→Delete (fantail
right), left→Insert (fantail left). Config bit 0x04 is hatswitch-mode
(corrects the mfd-spec note).

### Control frame corrections [DECOMP, high confidence]

Output frame is exactly two dwords DAT_004acd18/1c. `DAT_004acd25` is NOT an
output byte - it is the previous-frame collective shadow for detecting large
changes; `DAT_004acd24` is a pending injected-command slot.

Byte order: **0 lateral cyclic signed +right; 1 longitudinal cyclic signed
+forward/down; 2 fantail signed +nose-right; 3 collective unsigned 0..255**.
No cyclic byte is unsigned-centered - treating roll as unsigned-centered
0x80 is wrong for the dynamics frame. Byte 4: fire/action count nibbles;
byte 5: command/weapon/misc; byte 6: flight auxiliary; byte 7:
weapon/target/mode. Byte 6 bit 0x10 is altitude lock - DISTINCT from
HoverHold bit 0x40 (the §9.12 mapping of config bit 0x10 → byte6 0x40 needs
re-verification).

### Feel-impact assessment

Instant ±1024 keyboard cyclic application is not oracle-shaped input: the
oracle measures held-key time through its counter arrays before producing
the ±1020-clamped internal axis and the `(value+4)>>3` control byte. The
byte-exact mapper is a read-clear elapsed-time ratio rather than a linear
`heldtime×8` transfer. A 60 Hz reimplementation that
advances the seven-bit counters by 2 per tick and resets them on release is
a marked reconstruction, not a byte-proven schedule. Remaining recovery
targets, in priority order: periodic-updater/mapper relative scheduling;
exact fantail timestamp semantics; byte-4 nibble production; joystick
normalization in FUN_0040d7f1; joystick-button/POV use of the virtual scan
slots.
