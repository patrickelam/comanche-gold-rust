# Voxel terrain renderer - parameterized-template specification

Target audience: implementers writing a Rust clone of the WC3.EXE
(Comanche Gold) renderer **without access to the binary**. Everything
needed to reproduce the renderer bit-exactly is either given here or
explicitly flagged as an open question.

Addresses are Ghidra/image-base absolute (image base 0x400000).
File offset for the `_TEXT` section: `file_off = addr - 0x400c00`.

Evidence classes:
- **[BYTES]** - confirmed by direct byte-level disassembly of WC3.EXE.
- **[DECOMP]** - confirmed in the Ghidra decompile (reliable for data
  flow and patch writes, unreliable for immediate values because of
  self-modifying code).
- **[INFER]** - reasoned inference; treat as a hypothesis to verify
  against golden-master output.

---

## 1. Architecture overview

The frame renderer (`scene_render_compositor`, 0x00457cc1) draws the
world with two cooperating raycasters in painter order:

1. **`voxel_heightfield_render`** (0x00429a39) - the terrain heightfield
   raycaster. Per screen column it marches a fixed-point ray through a
   heightmap pyramid and fills vertical pixel columns on hits.
2. **`voxel_cloudplane_render`** (0x0042cde1) - the horizontal cloud /
   far-plane layer. Raycasts a horizontal textured plane at altitude
   `DAT_0042cc0c << 3` with translucency blending. Only runs when the
   cloud layer is active (`DAT_0042cc0c != 0`).

Both are **self-modifying**: per-frame constants (terrain pointers,
shift amounts, step rates, framebuffer base) are patched directly into
the machine code of the inner loops. In the binary the loops exist in a
"cold" state; every immediate marked as a patch slot below is rewritten
per frame or per mip level. A reimplementation should treat the loops as
parameterized templates - ordinary closures over the patched values. No
self-modification is needed.

There **is** a depth/height buffer at `DAT_00451884` (framebuffer is
`DAT_00451888`): the sky clear pass `voxel_sky_depth_clear` (0x0042de7d)
runs before all terrain/object passes and fills the viewport with
`0xffffffff` depth entries plus replicated sky/fog colour bytes computed
from `DAT_00429968`, scanline-stepping with DDA clipping. Its patch
prologue `voxel_skyfill_ptr_patch` (0x0042de60) writes the framebuffer
and depth-buffer bases into that routine's own patch sites. The depth
buffer most plausibly serves (a) the terrain column filler's occlusion
frontier and (b) z-testing of polygon objects against terrain. Exact
width/semantics of the depth entries is an open question (§10).

---

## 2. Global data layout

### Camera and orientation

| Address | Meaning |
|---|---|
| `DAT_0041be34/38/3c` | camera x / z / altitude, world units |
| `DAT_0041be40/44/48` | same **× 8** (`<<3`), the raycaster position format. Written each frame by `camera_ray_setup` (0x0042c489) |
| `DAT_0041be4c/50` | pitch/roll-ish view parameters, clamped to ±0x24000000 / ±0x22000000 |
| `DAT_0041be54` | view pitch accumulator, clamped ±0x24000000 |
| `DAT_004298ea` | camera orientation **sine** (32-bit fixed point) |
| `DAT_004298ee` | camera orientation **cosine** |
| `DAT_004298ce/d6` | per-frame ray start x/z offsets (center-of-screen correction) |
| `DAT_00429896` | per-frame ray height start |
| `DAT_0042989a` | per-row vertical ray slope step |
| `DAT_004298d2/da` | per-column horizontal ray x/z steps (rotated by orientation) |
| `DAT_004298a2` | per-column height slope step component |
| `DAT_004299bc/c0` | viewport x origin / width |
| `DAT_004299c4/b8` | viewport y origin / height-related |
| `DAT_0045188c` | framebuffer row pitch (bytes per scanline) |
| `DAT_00451888` | framebuffer base pointer |
| `DAT_004299b0` | render variant selector (quality): 1, 2, other |
| `DAT_0041ba54` | sub-variant flag within variant 1 (MMX path suspected) |

### Terrain data

| Address | Meaning |
|---|---|
| `DAT_004291c4` | heightmap base pointer - **start of an array of 15 dwords (0x4291c4..0x4291ff)**: per-mip-level heightmap pointers, indexed by mip |
| `DAT_004291cc` | colormap base pointer - likewise the head of the per-mip colormap pointer array (parallel array 8 bytes later in the same block, indexed identically: `(&DAT_004291cc)[mip]`) |
| `DAT_004291ac` | additional terrain-related pointer patched into loops (purpose open) |
| `DAT_004291b0/b4` | quality/config scalars: `DAT_004291b4 - 6` is the **starting mip level** (`DAT_004299ac`); `DAT_0042987e = DAT_0042987a << (DAT_004291b4 & 0x1f)` |
| `DAT_0041be24` | base shift constant for terrain indexing (drives the initial shift-amount patches) |

**Heightmap geometry** [BYTES+DECOMP]:
- The terrain is a 1024×1024 cell grid.
- Row stride is **0x1000 (4096) bytes = 1024 cells × 4 bytes** - each
  cell occupies a **dword** in the map.
- Cell index at mip 0: `idx = ((z >> 22) << 10) | (x >> 22)` where x/z
  are the ray position accumulators. Those accumulators are the ×8
  raycaster fixed point (`camera position << 3`, see §3), so in
  object-position units the mip-0 cell size is exactly 2^19 - see
  position-units-spec for the full byte-proven unit model.
- Byte address of the sample: `idx * 4` - consistent with
  `(zcell << 12) | (xcell << 2)` - row stride 4096, column units of
  4 bytes. **[BYTES: the sample load is `mov eax, [eax*4 + patch]`]**
- Independent confirmation from the camera-height sampler used
  elsewhere: offset `= ((x + 0x40000) >> 7 & 0x3ff000) + ((z + 0x40000) >> 0x11 & 0xffc)`; masks 0x3ff000 (bits 12–21, row) and 0xffc
  (bits 2–11, column units of 4). That sampler consumes unshifted
  object-position units and its cell extraction is exactly
  `(pos + 0x40000) >> 19` - round-to-nearest-cell at 2^19 units per
  cell (position-units-spec §2.4).
- **Open question**: what the 4 bytes per cell are. Candidates:
  (a) height byte + color byte + 2 unused/other bytes,
  (b) several mip heights byte-packed per cell,
  (c) byte-per-cell data in a stride-padded layout. The renderer loads
  the whole dword and compares it against the scaled ray height, which
  suggests the height value sits in the dword's high byte(s) and the
  comparison is done without extraction - see §5. Note the renderer
  uses **separate** heightmap and colormap images (two distinct pointer
  arrays), so color is NOT in the heightmap dword; that argues for (b)
  or (c).

### Mip pyramid

- The march control state is a signed ray-mip counter, not merely a
  nonnegative pyramid index. It starts at -5 (`DAT_004291b4` is the
  invariant value 1 and the setup subtracts 6) and abandons the column
  when an increment reaches 15. There is no fixed-cell terrain far plane.
- Negative counter states are sub-cell refinement states on pyramid level
  zero. The fine step doubles on every counter increment, including the
  negative states: state -5 is 1/32 cell, state 0 is one cell, and
  positive state `m` is `2^m` cells. The initial coarse probe is 128
  unscaled fine steps (four cells). While the counter remains nonpositive
  the shrinking scale-patch byte keeps that coarse probe constant; at
  positive states it remains four current fine steps.
- `(&DAT_004291c4)[mip]` / `(&DAT_004291cc)[mip]` - per-mip height and
  color images. Non-null entries cause the loop's data pointers and
  shift amounts to be re-patched when the counter becomes positive (see §6).
  The terrain builder generates fewer planes than the fifteen control
  states; positive states above the last generated plane keep the coarsest
  previously patched plane while the step family and threshold continue
  doubling. Thus reaching control state 15, not a distance constant, is
  the horizon cutoff.
- At each counter increment the fine increments and distance threshold
  double. Positive states also double the coarse increments and, while a
  replacement pyramid pointer exists, adjust the index shift/patch bytes
  for the coarser plane.
- Cloud renderer mip table `DAT_0042cbd4` (9 dwords, indexed 0..8) and
  shift byte table at `DAT_0042cc21` are **runtime-initialized** - the
  static image holds zeros. **[BYTES: static table content is zero]**
  The pyramid is built by `voxel_mip_levels_prepare` (0x0042cccf): loops
  exactly 8 mip levels, derives descending shift bytes `DAT_0042cc22+n`
  and repeatedly calls `texture_mip_downsample` (0x0042cd7d), which
  averages each 2×2 byte group with rounding (`+2 >> 2`), adds the signed
  per-pass bias `DAT_00454d45` (`pass_index*3 >> 2`, negated when
  `DAT_00454d20` is nonzero), **clamps the result to 0x3f** and halves
  dimensions `DAT_004cdd54/58`. The 0x3f
  clamp means cloud texels live in a 64-value domain - consistent with
  pre-lit texels or the 64-level shade-table domain. `voxel_render_mode_configure`
  (0x0042cc36) records bit positions into `DAT_0042cc21` and transforms
  the `DAT_0042cbd4` entries with packed `0x3f3f3f3f` masking/XOR via
  `DAT_00454d20` - probably building the fog-tinted variants of each mip.

### Lighting tables (built by 0x00419b2d / 0x0041a5a9)

- `DAT_00417a04` - pointer to a 16 KiB allocation: the **primary** shade
  table: 64 light levels × 256 palette indices.
  - page +0x0000..+0x1fff: 32 dimming levels, blending each palette
    index toward black/grey (built via `shade_remap_build_uniform` 0x00418281,
    light levels 7, 0xf, 0x17 … 0xff step 8, descending);
  - page +0x2000..+0x3fff: 32 haze levels blending toward the sky/weather
    haze colour `DAT_00415188/89/8a` (built via 0x00418292).
  - The identity remap lives at +0x2000 boundary via 0x00418277.
- `DAT_00417a08` - pointer to the **secondary** shade table (same
  layout, but only identity + 31 tinted levels toward a second haze
  colour `DAT_0041518b/8c/8d`). Believed to serve the cloud/fog layer or
  night-vision.
- Lookup convention: `table[(level << 8) | palette_index]` → shaded
  palette index. Distance haze and slope shading are both realized by
  choosing `level` - see §7.

---

## 3. Per-frame ray setup - `camera_ray_setup` (0x0042c489) [DECOMP]

Runs once per frame before both raycasters. All arithmetic is 32-bit
fixed point using `(a * b) >> 32` style 32×32→64 multiplies; no FPU in
hot paths.

Key outputs consumed by the renderers:

1. `DAT_0041be40/44/48 = camera x/z/alt << 3`.
2. `DAT_004299ac = DAT_004291b4 - 6` - **starting mip level** for the
   terrain march.
3. `DAT_004299b4 = 2 - DAT_004299ac` - initial shift compensation
   (becomes the first `shl`/`sar` patch byte).
4. Focal/projection terms: `DAT_0042994a` (horizontal scale),
   `DAT_0042994e/52/56`, `DAT_004298f2`.
5. Ray direction vectors:
   `DAT_004298d2`/`DAT_004298da` = per-column screen-x steps in world x/z
   (rotated by yaw sin/cos `DAT_004298ea/ee`, scaled by focal length);
   `DAT_004298a2` = the height-component step per column.
   The byte instructions at 0x0042c791–0x0042c7fa make the signs exact:
   with sine `s=DAT_004298ea` and cosine `c=DAT_004298ee`, the center-ray
   horizontal bases `DAT_004298c2/c6` are proportional to `(-s,-c)`, while
   increasing screen columns step proportional to `(+c,-s)`. Yaw zero
   therefore looks along negative world z and positive world x is screen
   right. The object visibility pass at 0x00450ae3–0x00450b1c uses the
   same basis: forward depth is `c*(cam_z-obj_z)-s*(obj_x-cam_x)`
   = `-dz*c-dx*s`, and lateral displacement is
   `c*(obj_x-cam_x)+s*(cam_z-obj_z)` = `dx*c-dz*s`.
6. Vertical terms: `DAT_004298b2` = per-scanline ray parameter step;
   `DAT_004298b6 = DAT_0045188c * 0x100 - DAT_004298b2` - row step in
   the ray-parameter/screen hybrid space used for the vertical FOV clip.
7. Screen-vertical clip window: `DAT_004298e2 = DAT_004298e6 >> 8` where
   `DAT_004298e6 = |DAT_004298a6| * 0x100 + DAT_004299c0 * 0x10000`;
   `DAT_004298a6 = -(DAT_004299c4 - 1) * DAT_004298b2` - the ray
   parameter at the first scanline.
8. Centering: `DAT_004298ce/d6/96` - ray start offsets corrected by half
   the screen dimensions times the step vectors (classic voxel-space
   center-of-screen correction).
9. `DAT_00429988` initial = `DAT_00429984` - distance-per-mip threshold:
   `DAT_00429984 = ((DAT_0042989a * DAT_004291b0 >> 7 scaled) * DAT_004298fa) / DAT_0042987a`.

Interleave quality knob: `DAT_004299c9 = min(((DAT_004299c0>>1) + DAT_0045188c) / DAT_004299c0, 3) + 3`.

Roll dependence of the ray constants is byte-decoded in
`docs/specs/render-pipeline.md` ("Terrain raycaster roll chain"): the
per-column steps shrink with `cos(roll)` (horizontal magnification
`sec(roll)`, matching the polygon KX), the per-row ray-height slope grows
with `sec(roll)` (vertical magnification `cos(roll)`, matching KY), the
column height coupling `DAT_004298a2` is proportional to `tan(roll)·√2`,
and `DAT_004298b2` is literally shared with the polygon horizontal shear
coefficient (`<<13` vs `>>8`). Terrain and polygon objects therefore
present the same composite roll transform - shear plus reciprocal focal
scaling - whose diagonal stays uniform `cos(roll)` at every bank (no
anamorphic squash) and which is exactly the rotation matrix at 45° roll.

---

## 4. Terrain renderer outer structure - `voxel_heightfield_render` (0x00429a39) [DECOMP]

Four near-identical copies of the whole pipeline exist in the function,
selected by `DAT_004299b0` and `DAT_0041ba54`:

| Variant | Selector | Loop code region | Dispatch table | Interleave |
|---|---|---|---|---|
| A | `DAT_004299b0 == 1 && DAT_0041ba54 != 0` | 0x4295xx–0x4297xx | `PTR_DAT_00429808` | 2 columns/ray (`& 1` tail) - suspected MMX or special path |
| B | `DAT_004299b0 == 1` | 0x42a2xx | `PTR_DAT_00429204` | 2 columns/ray |
| C | `DAT_004299b0 == 2` | 0x42a7xx | `PTR_DAT_00429284` | 4 columns/ray (`& 3` tail) |
| D | default | 0x429dxx | `PTR_DAT_00429244` | 1–2 columns/ray |

All variants share the same global state block (`DAT_004299xx`).
Variants B/C/D differ from A in the height indexing: A uses a slightly
different shift arrangement (`>> 0x1e`-based with patched shifts
0x18/0x16 cold) while B/C/D use the `>> 0x16`/`shld` arrangement decoded
below. The horizontal interleave is the performance/quality tradeoff:
one ray serves 1, 2 or 4 adjacent screen columns, and the column filler
writes 1/2/4 pixels width per step (matching the cloud renderer's
word/dword pixel writes).

### Per-column outer loop (all variants)

```
DAT_0042991e = ((DAT_004298e6 + 0x8000) >> 0x10) + 1   # column count/iteration limit
DAT_0042991a = 0                                       # column counter
DAT_0042996c = ((DAT_004299bc + DAT_004299c4 - 1) * DAT_0045188c + DAT_004299b8) * 0x100
               + DAT_004298aa                          # screen-pos hybrid seed
loop:
    repatch loop constants (see §6 patch tables):
        screen step vectors      uRam+0/4/8   = DAT_004298d2/da/a2
        row base                 _DAT_+…      = DAT_004298b6
        heightmap/colormap ptrs             = DAT_004291c4 / DAT_004291cc
        shift bytes                         = f(DAT_0041be24) / 0x18/0x16 (variant A)
        mip shift scale          bRam×3       = DAT_004299b4
        DAT_00429988 (mip dist threshold)   = DAT_00429984
        step scales:
          DAT_0042999c = DAT_00429960 << (DAT_004299b4 & 0x1f)   # x step
          DAT_004299a0 = DAT_00429964 << (DAT_004299b4 & 0x1f)   # z step
          DAT_00429980 = DAT_0042989a << (DAT_004299b4 & 0x1f)   # distance step
          DAT_00429994/98/7c     = DAT_00429960/64 / DAT_0042989a unshifted copies
```

### Vertical FOV clip / ray-seeding [DECOMP]

Before marching, each column's ray parameter `uVar4 = DAT_004298a6`
(per-column, starts negative or positive depending on pitch) is advanced
in steps of `DAT_004298b2` while the screen-position hybrid `iVar5` is
stepped by `-DAT_004298b6`, until the ray is inside the vertical screen
window `0 <= uVar4 < DAT_004298e2` and below the horizon bound
`uVar4 < (DAT_004299c0 << 8)`. Rays outside the window skip the column
entirely (`goto LAB_…75e/next column`). This is the standard
voxel-space trick of seeding each ray at the first scanline where it can
appear, so the march cost scales with visible terrain, not screen
height. The ray height accumulator seeds from `DAT_00429968` adjusted
by `DAT_0042989a` per skipped step.

### Column advance / interleave [DECOMP]

After each column:
```
DAT_00429960 += 0x7fffffff   # += -1 in practice: ray x base steps by one column
DAT_00429964 += 0x7fffffff   # same for z   (Ghidra artifact: the addends are
DAT_00429968 += 0x7fffffff   # patched/signed; semantically these add the
DAT_0042991a += 1            # per-column step computed from DAT_004298d2 etc.)
DAT_0042996c += 0x100        # screen hybrid advances one column (0x100 = 1px in 8.8)
DAT_004298a6 += 0x100
```
then a skip loop advances extra columns to satisfy the interleave
(`& 1` → even columns in variant A/B, `& 3` → every 4th in C).
Column work ends when `DAT_0042991a >= DAT_0042991e`.
`FUN_00451666` (profiler marker) is called per row iteration in variants
B–D.

---

## 5. The raycast march - byte-level decode, default variant D [BYTES]

Confirmed by direct disassembly. Register assignments:
`ebx` = x accumulator, `edx` = z accumulator (both camera-format fixed
point), `esi` = ray height accumulator, `edi` = distance/mip-threshold
accumulator, `ebp` = scaled height step, `eax`/`ecx` = scratch.

### March loop body - 0x429dc5..0x429df3

```
0x429dc2  shl ebp, imm8            ; PATCH BYTE at 0x429dc4 (bRam00429dc4) - cold 0x04
                                   ; scale height step; runs once before loop entry
loop:                              ; entry target 0x429dc5
0x429dc5  add edx, [0x004299a0]    ; z += zstep
0x429dcb  add ebx, [0x0042999c]    ; x += xstep
0x429dd1  mov eax, edx
0x429dd3  add esi, ebp             ; rayheight += scaled heightstep
0x429dd5  shr eax, imm8            ; PATCH BYTE at 0x429dd7 (cRam00429dd7) - cold 0x16 (22)
0x429dd8  shld eax, ebx, imm8      ; PATCH BYTE at 0x429ddb (cRam00429ddb) - cold 0x0a (10)
                                   ; eax = (z>>s1 << m) | (x >> (32-m)) top bits:
                                   ;   cell index = (zcell << m_rowbits) | xcell
0x429ddc  mov eax, [eax*4 + imm32] ; PATCH DWORD at 0x429ddf (uRam00429ddf) - cold 0x7fffffff
                                   ; sample = mapdword[cellindex]  (4 bytes per cell!)
0x429de3  cmp eax, esi             ; sample vs ray height - SAME dword scale, see below
0x429de5  jge +0x13                ; → 0x429dfa  hit processing when sample >= rayheight
0x429de7  add edi, [0x00429980]    ; distance += distance step
0x429ded  cmp edi, [0x00429988]    ; mip level threshold for this step size
0x429df3  jbe -0x30                ; → 0x429dc5  keep marching while below threshold
```

Notes on exact semantics:

- **Index math** (cold, mip such that shifts are 22/10):
  `idx = ((z >> 22) << 10) | (x >> 22)`. The `shld` count is the row
  shift `m`; the `shr` count is `32 - m`. Both are patched per mip
  level: `cRam… = DAT_0041be24 - 2` base relations,
  `DAT_00429d4b = 10 - mip`, `cRam00429d2d = 8 - mip` (cold values),
  `cRam00429d29 = 0x20 - cRam00429d2d` - i.e. the shr immediate and the
  shld immediate always sum to 32, and the row stride in bits is
  `10 - mip` relative to the 1024-wide base grid.
- **Height comparison**: `cmp eax, esi` compares the raw map dword
  against the ray height accumulator with no extraction - the height
  step scaling (`shl ebp, N` / `sar ebp, N` with patch bytes) is what
  aligns the ray height to the heightmap byte position inside the
  dword. The exact byte lane is an open question (see §10).
- The **first** hit test for a column happens before this loop with its
  own inlined copy of the same sample sequence at 0x429d27–0x429d3c
  ending with `jl` forward and the dispatch at 0x429d3d (see §5.2).
- Variant A (0x4295xx) uses shift cold bytes 0x18/0x16 patched at
  `cRam004295b1/b8/960/967` and `DAT_004295d9/e0` - same structure,
  different base bits, consistent with a different sub-sampling of the
  grid.

### Hit processing and mip-level advance - 0x429df5.. [BYTES, partial]

```
0x429df5  sar ebp, imm8            ; PATCH BYTE at 0x429df7 (bRam00429df7) - cold 0x04
          ... sub esi, ebp / sub ebx, [0x0042999c] / sub edx, [0x004299a0] ...
                                   ; fractional back-step: reconstructs the exact
                                   ; sub-step hit position (the SCARRY4 edge logic
                                   ; in the decompile)
0x429e25  jmp [mem32]              ; THE HIT DISPATCH - indirect jump through a
                                   ; pointer variable loaded from the per-mip table
                                   ; (same pattern as 0x429d3d: ff 25 <addr>)
```

When the distance accumulator `edi` exceeds the mip threshold
`DAT_00429988` **without a hit**, the march loop is exited downwards and
the mip level advances [DECOMP]:

```
DAT_004299a8 += 1                          # mip level++
if mip > 14: abandon column (ray never hit - sky)
jump-target pointer = table[mip]           # per-variant dispatch table
DAT_0042997c <<= 1 ; DAT_00429988 <<= 1    # distance threshold doubles
DAT_00429994/98 <<= 1                      # unshifted step copies double
if mip < 1:
    bRam shift-patch bytes = 2 - mip       # sub-mip-0 fractional scaling
else:
    DAT_00429980 <<= 1                     # distance step doubles
    xstep/zstep (DAT_0042999c/a0) <<= 1
    if heightmap_mip[mip] != 0:
        repatch data pointers to mip images:
            uRam… = (&DAT_004291cc)[mip]   # colormap mip
            _DAT… = (&DAT_004291c4)[mip]   # heightmap mip
        and shift bytes = f(mip) as in §5.1
```

### The dispatch indirection

`ff 25 <disp32>` - `jmp [ptr32]` where the pointer was loaded in the
outer loop from the per-variant table indexed by mip:
`_DAT_004299a4-ish = table[DAT_004299a8]`. The tables (15 dword entries
each) live in the code section at:

- `PTR_DAT_00429808` - variant A
- `PTR_DAT_00429204` - variant B (bytes at 0x429204)
- `PTR_DAT_00429244` - variant D (0x429244)
- `PTR_DAT_00429284` - variant C (0x429284)

**[BYTES] partial table dump (variant B table start):** entries 0..9 all
read `0x0042a248`; following entries read `0x00429c5e`, `0x00429c9a`,
`0x00429ccf`, `0x00429d43`, `0x0042a66e` in small runs. The heavy
duplication is partly explained by runtime reconfiguration:
**`voxel_innerloop_variant_select` (0x004299ca)** installs different
inner-loop entry addresses into the tail of each table
(`PTR_DAT_00429238/291f8/29278` - the last entries of the three variant
tables) based on a quality byte (-1/0 vs other) and sets
`DAT_004291b4 = 1`. So the tables are partially rewritten at runtime
when the detail level changes - treat the static table contents as
factory defaults only. The targets are entry points inside the loop
regions; most mip levels share one column-fill entry point, with
distinct entries only where fill width/scale differs. Some targets
landing in other variants' regions may indicate shared fill code -
**flagged uncertain, needs one verification pass** (see §10).

### Column filler - current understanding [INFER]

The filler is the jump-target code. From the decompile invariants:

- On entry, `ebx/edx` hold the hit position, `esi` the hit height,
  `edi`/`ebp` the step state, and the screen position lives in the
  hybrid `iVar5` stored to memory (`_DAT_00429d86`-class stores observed
  in the byte stream: `mov [0x004299xx], ebx` at 0x429d57 region).
- The filler must: convert ray height to a screen Y span, look up the
  color for the hit cell from the **colormap** (patched `uRam` colormap
  pointer - present in every variant), apply the shade table, and draw
  the vertical column downward filling 1/2/4 pixels width until the
  previously-filled frontier (classic voxel-space front-to-back fill).
- The filler then **resumes the march** - rays continue through terrain
  for additional hits. The table entry points double as march
  continuation points, which is why table targets (e.g. 0x429d43) land
  on `mov eax, edx / shr …` sample code. At 0x429d43 the sequence
  `mov eax,edx / shr eax,0x16 / shld eax,ebx,0xa / mov eax,[eax*4+dsp]
  / cmp eax,esi / jl -0x58 → 0x429cff` is confirmed [BYTES] - a second,
  copy of the sample test whose backward jump re-enters the stepper.
- The exact fill loop (span count computation, shade application,
  write pattern) is **not yet byte-decoded** - the single largest
  remaining gap; see §10.

---

## 6. Terrain renderer - complete patch-site tables [DECOMP+BYTES]

Naming: `iRam/uRam` = dword patch write, `cRam/bRam` = byte patch write,
`_DAT`/`DAT` = treated as data but in code section. "Cold" values are
what the static binary carries; they are overwritten per frame/per mip.

### Variant D (default, loop region 0x429cxx–0x429fxx)

| Patch address | Width | Source written | Meaning |
|---|---|---|---|
| 0x429d29 | byte | `0x20 - cRam00429d2d` | shr count (index, z) - cold 0x16 |
| 0x429d2d | byte | `DAT_0041be24 - 2`, per mip `8 - mip` | base shift for index math |
| 0x429d31 | dword | `(&DAT_004291cc)[mip]` (init `DAT_004291cc`) | colormap sample base |
| 0x429d47 | byte | `0x1e - cRam00429d2d` | shr count second sampler |
| 0x429d4b | byte | `DAT_0041be24`, per mip `10 - mip` | shld count (row bits) - cold 0x0a |
| 0x429d4f | dword | `(&DAT_004291c4)[mip]` (init `DAT_004291c4`) | heightmap sample base |
| 0x429d74 | dword | `DAT_004298b6` | screen row step (fov-clip march) |
| 0x429dc4 | byte | `DAT_004299b4`, per mip `2 - mip` (mip<1) | `shl ebp,N` height-step scale - cold 0x04 |
| 0x429dd7 | byte | `= cRam00429d29` | shr count in march loop |
| 0x429ddb | byte | `= cRam00429d2d` | shld count in march loop |
| 0x429ddf | dword | `= uRam00429d31` | colormap/heightmap sample base in march loop |
| 0x429df7 | byte | `= bRam00429dc4` | `sar ebp,N` hit-undo scale |
| 0x429e0a | byte | `= bRam00429dc4` | third scale patch |
| 0x429e39 | dword | `DAT_004291ac` | auxiliary terrain pointer |
| 0x429efa/f04/f0e | dword | `DAT_004298d2/da/a2` | per-column ray x/z/h step vectors |
| jumptable dispatches | - | - | 0x429d3d (entry hit), 0x429e25 (march hit) |

### Variant B (region 0x42a2xx) - analogous

0x42a22e/232/236/24c/250/254 (index shifts + map pointers),
0x42a2d9/30c/31f (scale bytes), 0x42a2ec/2f0/2f4 (copies in march),
0x42a349 (aux ptr), 0x42a40d/417/421 (step vectors), dispatches
0x42a242/0x42a33a. Initial shift relations: `cRam…232 = DAT_0041be24 - 2`,
`cRam…22e = 0x20 - that`, `…24c = 0x1e - base`, per mip `8 - mip` /
`10 - mip`.

### Variant C (region 0x42a7xx) - analogous

0x42a739/73d/741/757/75b/75f, 0x42a804/837/84a, 0x42a817/81b/81f,
0x42a879, 0x42a93a/944/94e; dispatches 0x42a74d/0x42a865.

### Variant A (region 0x4295xx) - shift arrangement differs

0x4295b1/b8 (byte, init 0x18 - index shift), 0x4295d9/e0 (byte, init
0x16), 0x4295c1/4295ea (colormap/heightmap), 0x429660/667/673,
0x429656/68b/695 (scale bytes), 0x4296bb = `DAT_004291ac`,
0x429764/76e/778 = step vectors; dispatches 0x4295cd/0x4296a7.
Per-mip shift update: `cVar2 + 0x18` / `cVar2 + 0x16` - i.e. shifts
**increase** with mip here, opposite sign arrangement from B/C/D.

### Shared semantics

Every variant patches, per column-strip iteration:

1. three dword step vectors `DAT_004298d2/da/a2` - rotation/focal
   dependent, constant per frame;
2. `DAT_004298b6` row seed step;
3. both terrain data pointers (re-patched per mip);
4. all shift bytes (re-patched per mip);
5. height-step scale byte (re-patched per mip).

In a Rust clone: make these struct fields
(`xstep, zstep, hstep, rowstep, heightmap, colormap, shift_z, shift_row,
hscale`) and parameterize the inner loop over them.

---

## 7. Cloud plane renderer - `voxel_cloudplane_render` (0x0042cde1)

### Outer structure [DECOMP]

Active only when `DAT_0042cc0c != 0` (cloud layer altitude, world
units). `DAT_0042cc10 = DAT_0042cc0c << 3` - plane height in raycaster
units; `DAT_0041be48` (camera alt × 8) compared against it selects the
over-plane vs under-plane path:

- camera **below** plane (`DAT_0041be48 <= DAT_0042cc10`): two paths by
  `DAT_0042cc20` (2 → 2-pixel writes at 0x42d2xx, otherwise 4-pixel writes
  at 0x42d7xx);
- camera **above** plane: falls through to the third loop at 0x42dcxx
  (2-pixel writes, reversed vertical traversal - the plane is viewed
  from above).

Per scanline the renderer intersects the view rays with the horizontal
plane analytically (`uVar11 = (planeheight - camheight) / DAT_00429968`
- ray slope divide), then walks the intersection line across the row
with fixed-point x/z accumulators `DAT_0042cbfc/cc00` stepped by
`DAT_0042cbac/cbb0` (pre-multiplied ×4). Scanline clipping uses
`DAT_0042cb8c/90` (row end/start byte offsets in the framebuffer) and an
error term `DAT_0042cb98`/`cba4` with carry-propagation
(`if carry: screenptr += DAT_0042cba0`) - a Bresenham-style subpixel
correction distributing the plane slope across scanlines.

Mip selection per scanline [DECOMP]:
```
level = rayslope_index >> (DAT_0042cc21 + 4)   (or +3 in the 4px/under paths)
clamp level to 8
if texptr[level] != current:
    repatch: cRam shift bytes = shiftbytes[level], 0x20 - shiftbytes[level]
    iRam texbase = texptr[level]   (DAT_0042cbd4 table)
```
i.e. cloud texture mip is chosen by distance/grazing angle per scanline.

### Inner loop - byte-level decode, 2-pixel variant at 0x42d286 [BYTES]

Registers: `edi` = framebuffer cursor, `edx`/`ebx`-class accumulators
hold plane x/z×4, `ecx` = composite shade index, `esi` = error term.

```
0x42d286  cmp edi, imm32      ; PATCH DWORD 0x42d288 = row end (DAT_0042cb8c)
0x42d28c  jg  +0x5f           ; → 0x42d2ed exit row if past end
0x42d28e  cmp edi, imm32      ; PATCH DWORD 0x42d290 = row start (DAT_0042cb90)
0x42d294  jl  +0x57           ; → 0x42d2ed exit if before start
0x42d296  mov eax, edx
0x42d298  shr eax, imm8       ; PATCH BYTE 0x42d29a - cold 0x18; = 0x20 - m
0x42d29b  shld eax, ebx, imm8 ; PATCH BYTE 0x42d29e - cold 0x08; = m (mip tex bits)
                              ; texel index = (z>>(32-m) << m) | (x>>(32-m))
0x42d29f  mov ch, [eax + imm32] ; PATCH DWORD 0x42d2a1 = mip texture base
                              ; texel byte → ch
0x42d2a5  cmp ch, 0x20        ; transparent texel key = 0x20
0x42d2a8  je  +0x11           ; → 0x42d2bb skip plot
0x42d2aa  mov cl, [edi + imm32] ; PATCH DWORD 0x42d2ac = framebuffer base + 1
                              ; reads existing framebuffer pixel → cl
0x42d2b0  mov al, [ecx]       ; translucent blend: al = table[(texel<<8)|fbbyte]
0x42d2b2  mov ah, al          ; duplicate for 2-pixel write
0x42d2b4  mov word [edi + imm32], ax ; PATCH DWORD 0x42d2b7 = framebuffer base
                              ; plot 2 pixels
0x42d2bb  add edx, imm32      ; PATCH DWORD 0x42d2bd = plane z step ×4
0x42d2c1  add ebx, imm32      ; PATCH DWORD 0x42d2c3 = plane x step ×4
          ... error term += PATCH DWORD 0x42d2cf (DAT_0042cba4); on carry
              screenptr += PATCH DWORD 0x42d2e1 (DAT_0042cba0);
              edi += PATCH DWORD 0x42d2c9 (DAT_0042cb9c) per pixel step;
              loop while pixel count (DAT_0042cba8) nonzero
```

Key semantics:

- **`ecx` indexing trick**: `ch` receives the texel, `cl` the existing
  framebuffer byte, and the upper 16 bits of `ecx` are preloaded outside
  the loop with the high bytes of the blend-table base. The table base
  is therefore **64 KiB-aligned** and the blend table is a full
  **256×256 byte table** (64 KiB): `blend[cloudtexel][framebuffer]`.
  This is true per-pixel translucency for the cloud layer. Which table
  allocation backs it (primary/secondary shade tables are only 16 KiB)
  is an open question - cloud translucency may use its own table or the
  upper bits select a sub-region; verify at runtime. The `+1` offset on
  the framebuffer *read* is intentional and confirmed (patch write
  `iRam0042d2ac = fb + 1`) - the blend reads the pixel one byte ahead of
  the write cursor, consistent with the even/odd 2-pixel write
  alignment. The 4-pixel variant reads `fb + 2` (patch 0x42d7d2).
- Framebuffer base patches are written once per frame by
  `voxel_innerloop_screenptr_patch` (0x0042cd57): `0x42d2b7/0x42d7e4/
  0x42dcf6 = fb`, `0x42d2ac/0x42dceb = fb+1`, `0x42d7d2 = fb+2`.
- 4-pixel variant at 0x42d7ac is identical except `mov dword [edi+dsp], eax`
  with a second copy instruction building eax = 4 duplicated bytes, and
  shift base `+3` instead of `+4` in mip selection; the under-plane loop
  at 0x42dcca is the same as the 2-pixel one without the transparency
  test in the fallthrough path (writes unconditionally - the far side of
  the plane is opaque-ish haze) [INFER from decompile structure].

### Row stepping [DECOMP]

```
per scanline:
    DAT_00429960/64 += DAT_0042cbc0/cbc4   # ray row step rotated by sin/cos
    rowptr -= DAT_0045188c                 # next scanline up/down
    DAT_00429968 += DAT_0042cbd0           # ray slope correction (perspective)
    loop until scanline count DAT_0042cc14 hits 0
```

---

## 8. Compositor - `scene_render_compositor` (0x00457cc1) [DECOMP]

```
FUN_004560b0()                       # pre-frame setup
if DAT_00457cbc != 0:                # camera shake active
    shake camera x/z:  DAT_0041be34/38 += shake * 0x71c7 fixed-point products
    shake view:        DAT_0041be4c += (shake * 0x2000000 * sintable[yaw]) >> 32
                       DAT_0041be54 -= (shake * 0x1000000 * costable[yaw]) / sintable[yaw]
    where yaw index = DAT_0041be50 >> 0x17 into 512-entry tables
    DAT_004531b0 (cos) / DAT_004533b0 (sin)
    (originals restored after the frame - shake is render-only)
FUN_0042c489()                       # camera ray setup (§3)
DAT_00429932 = 0xfffd0000 ; FUN_0042de7d() ; DAT_00429932 = 0
                                     # sky/depth clear with mode byte
FUN_004585fa / FUN_00458009          # horizon/sky and HUD-adjacent passes
FUN_00450a71()                       # object visibility collect (§9)

if camera_alt - cloud_plane < 0:     # camera BELOW clouds
    object_plot_pass_high()          # far/above-cloud objects  (00450bf2)
    voxel_cloudplane_render()        # cloud plane              (0042cde1)
    voxel_heightfield_render()       # terrain                  (00429a39)
    FUN_00457eee()                   # overlay pass (profiler-wrapped)
    object_plot_pass_low()           # near/below-cloud objects (00450c70)
else:                                # camera ABOVE clouds
    voxel_heightfield_render()
    object_plot_pass_low()
    voxel_cloudplane_render()
    FUN_00457eee()
    object_plot_pass_high()
FUN_00457895()                       # post pass
restore camera registers
```

Painter order flips exactly on `DAT_0041be3c - DAT_0042cc0c` sign -
objects/terrain below the cloud plane are always drawn before the plane
and objects above it after it, from the camera's point of view.
`FUN_00451666` wrapping each stage is a profiler marker, not rendering.

`object_render_collect` (0x00450a71) buckets up to 0x244 visible objects
into two lists split by object height vs the cloud layer
`DAT_0042cc0c`: `DAT_004276dc` (upper, count `DAT_004276d8`) and
`DAT_0042643c` (lower, count `DAT_00426438`). `object_plot_pass_high/low`
(0x00450bf2/0x00450c70) walk one list each, pick one of three LOD
plot-routine pointers at object `+8/+0x14/+0x20` by comparing scaled
depth (`DAT_0042988a * dist >> 32`) against LOD thresholds at `+0xc/+0x18`,
and invoke it. The high pass additionally calls `FUN_00451666` per object.
Depth ordering comes from shell-sort passes 0x00428900/0x00427660.

---

## 9. Reimplementation guidance

For a Rust clone, structure the terrain column renderer as:

```rust
struct MarchParams {
    heightmap: *const u32,  // per-mip, repatched
    colormap:  *const u32,
    shift_z: u8,            // shr count, cold 0x16, = 32 - rowbits
    shift_row: u8,          // shld count, cold 0x0a, = rowbits (10 - mip)
    xstep: i32, zstep: i32, // doubled per mip
    hstep_scaled: i32,      // ebp after shl/sar scaling
    dist_step: i32,         // doubled per mip
    mip_threshold: i32,     // doubled per mip
}

fn march_column(...) {
    loop {
        z = z.wrapping_add(zstep);
        x = x.wrapping_add(xstep);
        rayh = rayh.wrapping_add(hstep_scaled);
        let idx = ((z >> shift_z) << shift_row) | (x >> shift_z);
        let sample = heightmap[idx];           // dword, 4 bytes per cell
        if sample >= rayh { hit_fill_column(); }   // signed cmp, jge
        dist = dist.wrapping_add(dist_step);
        if dist > mip_threshold { advance_mip(); }
    }
}
```

wrapping arithmetic is mandatory - the original relies on 32-bit
wraparound everywhere, and the patch-slot immediates must be treated as
live variables. All comparisons are signed except where noted (`jbe`
for the mip threshold is unsigned).

## 9b. Column-fill loop - byte-decoded `[BYTES]`

Decoded from raw bytes after force-creating the orphaned variant functions
(0x429c5e/9c9a/9ccf/429d43 - unreachable to auto-analysis because dispatch
is through the runtime-patched jump at `[0x4299a4]`).

### Fill loop body (0x429d57–0x429d92)

```text
429d57  MOV [0x429970],EBX        save ray x position
loop:
429d5d  MOV EBX,ECX
429d5f  SHR EBX,0x8               row = rowpos >> 8   (rowpos is 8.8 fixed point)
429d62  ROR EDI,0xa               rotate distance: high bits into DI
429d65  MOV [EBX*2 + PATCH],DI    depth write: one word per row
429d6d  ROL EDI,0xa               restore distance
429d70  ADD ESI,EDI               ray-height accumulator rises per row
429d72  SUB ECX,PATCH             rowpos -= row_step (patched per frame)
429d78  ADD EBP,[0x42997c]        height-step growth per row
429d7e  MOV [EBX + PATCH],AL      PIXEL WRITE: color = LOW BYTE of terrain dword
429d84  CMP ECX,PATCH             row limit (patched)
429d8a  JLE next_column
429d90  CMP EAX,ESI               terrain sample vs ray height
429d92  JGE loop                  while this sample still occludes, keep filling
fallthrough (0x429d94): restore x, resume the forward march
```

### Structural consequences

- **Color is the low byte of the terrain dword sample** `[BYTES]` - `AL` is
  written to the framebuffer directly with no shading lookup in the terrain
  path. Terrain shading is therefore baked into the colormap/mip data or
  applied elsewhere, NOT per-pixel in the fill loop. Answers open question 2
  partially: the dword packs height in upper bytes (the raw `cmp eax, esi`
  height compare works because color in the low byte only affects ties)
  and color in bits 0-7.
- **Occlusion discipline is implicit and within-column** `[BYTES]` - each
  screen column is marched front-to-back independently; the fill writes
  contiguous rows upward (`rowpos` decreases monotonically), so nearer
  terrain is always written below farther terrain and no y-buffer/frontier
  array is needed. The column ends when `rowpos` reaches the patched limit
  (top of screen) or the sample stops occluding.
- **Span height is emergent** `[BYTES]` - the fill loop re-compares the SAME
  sample (`EAX` unchanged across iterations) against a per-row-rising ray
  height (`ESI += EDI`); the span extends upward until the ray height
  surpasses the terrain height, then the march resumes. There is no explicit
  span computation.
- **Per-row depth write** `[BYTES]` - one 16-bit write per row at
  `[row*2 + patched_base]`, the value being the march distance rotated so
  its high bits occupy `DI`. This is the depth buffer `DAT_00451884` -
  consistent with the sky clear filling it with `0xffffffff`. The patch
  displacement makes the base per-column, so the depth buffer is
  per-pixel with column-strided layout.
- **The variant blocks at 0x429c61/9c9a/9ccf are mip-specific SAMPLING
  variants, not fill variants** `[BYTES]` - they form the cell index by
  rotating x/z (ROL 0xe/0xc/0b) and masking to fewer bits (0x3f/0xf/0x7)
  as the mip coarsens, and include a cell-unchanged test (XOR/ROR trick)
  that jumps to the 0x42ab50/0x42bd70/0x42c2b0 far paths when crossing
  into a new cache block - confirming these connect to the 0x42bdxx
  cache-block layer.

### Active runtime MMX fill loop - 0x4295f2..0x429633 `[BYTES]`

The active runtime selection uses the variant-A/MMX loop in the
0x4294d8..0x42975e region. A captured runtime column had
`[0x4299a4]=0x4295d3`, signed ray-mip state `[0x4299a8]=-5`, live scaled
distance step `[0x42997c]=0x198`, and mip-threshold copies
`[0x429984]=[0x429988]=0x1187f`. Most variant-A dispatch entries are the
shared filler entry `0x4295d3`.

Register roles in this variant are:

- `mm0` - packed x/z position dwords;
- `mm1` - detailed x/z step, copied from DAT_00429960/64;
- `mm2` - coarse fast-forward x/z step, shifted by the state-dependent
  cache-block scale;
- `edi` - total S-unit distance accumulator;
- `esi` - ray-height accumulator;
- `ebp` - current vertical ray-height step;
- `ecx` - packed linear framebuffer position in 8.8 row units.

The fill loop is:

```text
hit entry 0x4295d3:
    sample already in eax, ray state already live
fill row loop 0x4295f2..0x429633:
    depthword = edi >> 10
    write depthword to two horizontally adjacent depth positions
    write ax to the corresponding two-byte framebuffer word
        (the visible terrain color is the low byte of the terrain dword)
    ebp += [0x42997c]       live scaled distance step
    esi += edi              ray height rises by TOTAL distance, not step
    ecx -= width << 8       advance one scanline upward in packed 8.8 space
    if ecx <= -0x200: end column at the top guard
    if terrain sample signed-compares >= esi: continue filling
after fill:
    edi += [0x42997c]
    esi += ebp
    if signed ray-height overflow: end column
    if edi > [0x429988] unsigned: transition ray mip
    mm0 += mm1
    resume detailed sampling
```

The depth write is therefore `distance >> 10` in the active variant, and
both color and depth are horizontally replicated as a pair. The row-rise
operations are deliberately in this order: the next row's vertical step
first grows by the live distance step (`ebp`), then the ray height rises
by the total accumulated forward distance (`edi`). There is no explicit
vertical span computation and no separate y-frontier.

After the fill exits, exactly one detailed forward step is taken before
sampling again. Treating the post-fill scan as a hit interval or applying
the coarse fast-forward step there creates isolated high-row samples and
vertical seams.

### Active runtime fast-forward scan - 0x429654..0x429696 `[BYTES]`

The block after the detailed miss/hit test is a conservative acceleration
scan, not another terrain-writing loop. At negative signed ray-mip state
`m` it scales `ebp` left by `2-m`, advances by the coarse `mm2` x/z step
and a correspondingly scaled distance increment while the coarse cache
sample cannot hit, backtracks one coarse increment when a potential hit
first appears, restores `ebp`, and re-enters the detailed sampler. It may
skip empty space but must not alter the detailed positions or sample
sequence. Positive ray-mip states use mip-pyramid sampling directly.

### Active runtime ray-mip transition - 0x4296ad `[BYTES]`

Each threshold crossing increments the signed ray-mip state and doubles
`ebp`, the threshold copy DAT_00429988, the detailed step `mm1`, and the
live distance step DAT_0042997c. Positive states also double the coarse
scan step in DAT_00429980/`mm2` and repatch the pyramid sample shift
bytes; nonpositive states instead adjust the cache-block scale byte. The
active runtime variant abandons the column when the signed state reaches
7. The variant-D static control-table path retains the larger table bound
of 15, so the table length is not the active MMX horizon.

### Remaining fill-adjacent unknowns

- What the per-column advance patches at 0x429ef4–0x429f22 add to the
  row/column pointer bases - the `0x100` increments suggest fixed-point
  column stepping; framebuffer stride/layout not yet pinned `[INFER]`
- The exact cache-block expansion performed by 0x0042ab70/0x0042bd90/
  0x0042c2d0 for negative ray-mip states `[INFER]`

## 10. Open questions / confidence notes

1. ~~The column-fill loop is not yet byte-decoded~~ RESOLVED - see §9b,
   including the active MMX horizontal pair writes and row-rise order.
   Remaining sub-items: the exact per-column pointer advance and the
   0x42ab70/0x42bd90/0x42c2d0 cache-block layer used by negative signed
   ray-mip states.
2. **Heightmap dword layout** - partially resolved: color in bits 0-7,
   height in upper bytes (`cmp eax, esi` is the height compare). Exact
   lane width of the height value still open (bits 8-23 vs 8-31).
3. **Jump-table target distribution** - duplication in entries is real
   but a few targets appearing to land in other variants' regions need
   one verification pass; possible interleaving misread on two entries
   or genuinely shared fill code.
4. **Cloud translucency table** - 64 KiB 256×256 blend table inferred
   from the `ecx` indexing trick; backing allocation unidentified
   (primary/secondary shade tables are 16 KiB each). Alternative: the
   upper-16-bit preload may select a 16 KiB-aligned window making it a
   64-level shade lookup with the framebuffer byte as a coincidence of
   pipeline overlap - unlikely given the `mov al, [ecx]` with no other
   index math, but verify.
5. **Variant A** (0x4295xx) inverse-shift arrangement and its
   `PTR_DAT_00429808` table not yet byte-verified; suspected MMX or
   low-quality path.
6. **The terrain cache/block-builder layer** - `voxel_renderer_cache_init_patch`
   (0x0042a98f) clears cache buffers `DAT_004291b8`/`DAT_004291c0` to
   0xffffffff, patches heightmap and cache pointers into renderer code
   at `iRam0042bdda/be0e/bded` and invokes block builder `0042bd90`
   sixty-four times, then `voxel_renderer_cache_ptr_patch` (0x00429830)
   writes cache pointers `DAT_004291b8`, `+0x40000`, `DAT_004291bc/c0`
   into code at 0x429506/294f9/2953d/29579 (variant A region!). This
   suggests an incremental cache of pre-shaded or pre-expanded terrain
   column blocks - possibly the real role of variant A. Uninvestigated;
   the 0x42bdxx region is completely undecoded.
7. `FUN_00457eee` = `viewport_edge_fixup`: per-row edge-column pixel
   duplication for interleave modes 1/2 - cosmetic cleanup of the
   horizontal-scaling seam, runs mid-compositing. Not part of the core
   pipeline.
8. `DAT_004291ac` auxiliary terrain pointer - purpose unknown (possibly
   the "shading/slope" attribute map for terrain lighting).
9. Exact fixed-point formats of the projection constants in
   `camera_ray_setup` - the decompile is faithful but the bit-width
   conventions (which bits are integer vs fraction in `DAT_0042994a`,
   `DAT_004298b2` etc.) should be pinned with runtime inspection before
   bit-exact verification.
10. Camera-shake constant 0x71c7 - fixed-point amplitude factor applied
   to x/z; exact fractional interpretation open.
