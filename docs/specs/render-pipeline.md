# Render pipeline architecture (WC3.EXE 3.51.11)

Confidence varies per element - see fn-db for per-symbol
evidence. This document is the structural map; the fn-db has the evidence.

## Frame structure

```
menu_shell (004be4e8)                      - orchestrator, token state machine
  └─ per-frame inner loop:
       sim_frame_step (00450958)           - tick counter++, object table walk
       camera_render_dispatch (004b4538)   - view mode + render sequencing
       [audio flip, input, timing]
```

Frame pacing: elapsed-time based, fixed-point × 0x400 (menu_shell tail at
LAB_004bf9e1). Mission logic ticks at nominal 60/sec (DAT_00449b18; trigger
TIME operands are seconds×60).

## Camera / view system

camera_render_dispatch (004b4538):
1. Samples terrain height below camera/player for altitude-aware logic
   (heightmap indexed by fixed-point world x,z - see below)
2. Dispatches camera mode DAT_00412641 through camera_mode_table (0x4b438c):
   24 entries, 8 bytes each: +0 handler ptr, +4 aux flag bytes (bit0, bit8
   observed). Handlers live at 004b46f5-004b6d00. Modes 0xc/0x10/4 seen in
   cockpit/transition logic. Handler identities: see batch/menu-ui.jsonl.
3. Runs the draw sequence:
   object_cull_draw_pass (004b2978) → 004aa970 → 004b829c → 0040e7d6 →
   004b1850 → 004b8300 (exact roles in fn-db as decoded)

## Terrain and atmosphere rendering

`voxel_heightfield_render` (00429a39) is the core terrain raycaster.
`voxel_cloudplane_render` (0042cde1) is the separate horizontal cloud/far
plane renderer. See `docs/specs/voxel-renderer-spec.md` for the byte-level
parameterized-template specification.

Shared renderer characteristics:

- fixed-point (32×32→64 mul, >>32) arithmetic throughout; no FPU in hot paths
- DDA ray stepping with per-screen-row setup
- distance mip selection, shift-clamped by depth
- camera globals: pos DAT_0041be40/44/48 (x/z/alt fixed point),
  orientation sin/cos DAT_004298ea/ee
- **self-modifying inner loops**: per-frame constants patched into code
  (visible as iRam/cRam/uRam writes in decompile). The inner loops are
  therefore TEMPLATES - static analysis cannot recover them directly.
  Recovery strategy: read the patch sites to determine which bytes are
  variable, treat the loop body as parameterized. In the Rust
  reimplementation this becomes an ordinary closure/struct-parametrized
  loop - no self-modification needed.

Terrain data layout is specified in `docs/specs/voxel-renderer-spec.md`; the
per-mip heightmap/colormap pointer arrays begin at DAT_004291c4 and
DAT_004291cc respectively. Do not rely on older single-pointer summaries:
the renderer indexes parallel mip-level pointer arrays.

## Object rendering

`object_visibility_collect` (00450a71) is the polygon-object visibility
pass. It iterates up to 2048 objects and rejects objects outside an
octagonal horizontal window: each axis must be below type-radius×0x50 and
the octagonal approximation `major + 5/16·minor` must also be below that
window. It then forms camera-forward depth and lateral displacement from
doubled signed-dword x/z deltas, rejects forward depth beyond the window or
behind the camera radius, applies the horizontal view-plane allowance using
DAT_004298f2, and applies the vertical test `(abs(dy)-radius)>>2` against
depth plus radius. Accepted objects are bucketed below/above the cloud plane
into the two 0x244-entry draw lists. There is no small type-independent
render-range cutoff in this pass.

The .AI plot-slot cutoffs (for example `tre5,0,55 / 1prt,6,999999`) compare
directly against `high32(DAT_0042988a × (depth+radius))`. DAT_0042988a is
`(DAT_00429882 >> 0x18) << (DAT_004299c9 + DAT_004299c8)`. DAT_004299c9 is
`min(((viewport_width>>1)+framebuffer_pitch)/viewport_width, 3)+3`;
DAT_004299c8 is statically initialized to 1. In the normal cockpit frame
DAT_004299c9 is 4, so at the stock zoom scalar 0x40000000 the resulting
scale is 0x800 and one cutoff unit is 2^21 world units (four terrain
cells).

`object_cull_draw_pass` (004b2978) is not the polygon render cull. Its call
targets are positional-audio voice selection/parameter update helpers and
its tail enters radio-chatter audio update. The per-object byte copied from
type record +0xb2 is the .AI sound-volume byte, the bit trick
`0x394a9c58 >> (byte&0x1f)` is an audio-range radius, and the monotonic
0x40dcb4 table is the audio volume falloff. It must not be used as evidence
for polygon object draw distance.

Directional object shading uses the sine tables at 0x4531b0/0x4533b0 (angle
index >>0x17). Visible polygon objects are drawn through the POLYMGR object
renderer rather than the voxel column filler.

Spawn placement altitude rule (0043711d): when the POS placement altitude
field is zero, the loader calls terrain reader 0042caf6 at the placement
point and substitutes the terrain height; nonzero altitudes are copied
verbatim. POS positions are already object/world units (2^19 per terrain
cell, 0x15555 per foot) - the loader copies their bit patterns without
conversion. Spawn writes the unit object scale 0x15555 to DAT_00447ae0.

## Objects / simulation interface

- object table DAT_0046ed85: bit0 active, bits1-4 type nibble, 8-byte records(?)
  indexed via DAT_004a7d94; count limit DAT_0040eb48
- object state array DAT_004aa640 (altitude tests in triggers read this)
- per-object move/tick function pointers are copied from type records into
  the object-instance state; 004a7ec0 is specifically the `PLYR` move body,
  not a generic behavior dispatcher

## Reimplementation notes

- The renderer is the least portable part by design (self-modifying asm,
  fixed point). Strategy: implement against the decoded template semantics,
  verify with Unicorn differential tests per-scanline or per-column.
- Modern replacement (Vulkan/wgpu raycast or voxel compute) only needs to
  match OUTPUT - golden masters per frame. Internal structure can diverge.
- Self-modifying code means byte-exact emulation of the renderer loop is
  impossible from static dumps alone; the patch sites must be decoded first.

## Object transparency, keyed textures, and deferred polygon ordering

Oracle evidence: `00424685`, `00424c4f`, `0041cd40`, `00428fb0` dumps.

### Color-key transparency

Palette index zero is the color key for ordinary paletted object textures.
It is not a visible palette color and must survive texture-cache/palette
remapping as index zero. For small/mip-selected textured triangles,
`polymgr_triangle_emit_unclipped` samples the representative texel and
abandons the triangle when that texel is zero, but only when face flag
`0x80` is clear. Keyed texels are punch-through holes, not alpha blends.

Face flag `0x80` is the hi-color/filter-texture selector:
`texture_cache_load` bypasses `autoimage_register` for faces with `0x80`,
loads texture data through `004d2ad4`, then transforms every byte lane as
`(byte >> 2) & 0x3f` (the dword form is `>>2 & 0x3f3f3f3f`). Treating `0x80`
as a palette-alpha bit is not justified.

The textured hi-color span fillers (`0041ddd7` single-pixel and `0041de30`
two-pixel forms) are filter shaders rather than color painters. For each
pixel passing the unsigned depth test they execute:

```text
t   = transformed_texture_byte
old = framebuffer[pixel]
framebuffer[pixel] = L(t, old)      # primary shade table, row t/color old
```

There is no texel-zero test and no depth write. The rotor-blur texture
`COM13.PCX` is therefore a grayscale density/filter mask, not color art:
its dominant raw byte `0x80` becomes row `0x20`, the identity row, while
lower raw bytes select progressively darker rows below `0x20`. [BYTES]

Face byte `+0x0f` is a per-face mode/alpha-class byte, NOT the palette index
of the transparent color: `polymgr_vertex_lighting` computes diffuse
lighting only when `face[+0x0f] == 0` (nonzero = emissive/unlit), and it
participates in the deferred-polygon test. Its exact nonzero semantics live
in the handwritten span templates - do not use it as the palette key.

### Deferred ordering and blend/special classes

Per-object polygon walk (`00424685` lines 34-45):

```text
if (face.flags & 0x780) == 0:
    draw triangle immediately
else if ((face.flags & 0x100) == 0) || (face[+0x0f] != 0x80):
    if fewer than 0x100 entries queued:
        queue polygon; sort key = camz[v0] + camz[v1] + camz[v2]
    else:
        draw immediately
else:
    neither queued nor drawn   ; real invisible combination
```

Queued polygons shell-sort by signed depth key, largest first (far to
near), then draw (`004263c0`) - a painter-ordered deferred pass. Opaque
triangles are NOT depth-sorted. `rasterizer_mode_setup` (`0041cd40`)
selects distinct scanline filler families for bits `0x100/0x200/0x400` and
combined `0x600` - the special/blend classes. The byte-level filler facts
below give the exact table-index equations; faithful implementation must
also preserve the far-to-near deferred ordering and never render them
opaque.

The oracle thus uses both mechanisms: palette-zero punch-through keying for
ordinary paletted cards, and ordered deferred rendering for the
`0x100/0x200/0x400` special classes.

### Trees and foliage cards

Tree plot bodies (e.g. TRE6 `0045fc0e`): render trunk with object attitude,
then per attachment/clump - transform the attachment point, add object
position, zero pitch and roll, set clump yaw to camera yaw global
`DAT_0041be4c`, render clump. Leaf clumps are CYLINDRICAL camera-facing
cards (yaw-only), not spherical billboards; transparency is ordinary
palette-zero cutout unless the face carries a deferred special class.

### Flipbook animation and the flag

3DO face animation: nonzero face byte `+0x1a` selects an animation register;
the frame byte `DAT_00421ca8[register*2]` is multiplied by `0x1c` and added
to the face pointer - consecutive face records are frames of one surface
(`00424685` lines 22-32). Texture-cache init writes face byte `+0x19` as
frame count/limit into `DAT_00421ca9[register*2]`. Both `1PRT` and `FACE`
copy the low byte of per-object `DAT_00492d80[obj]` into the animation-
register frame byte; `FACE` renders with camera yaw and zero roll. A waving
flag is consecutive 3DO face frames driven by `DAT_00492d80` - implement
register-driven face advancement, not CPU vertex waving.

### Reimplementation status (transparency)

`cg-render::poly` now follows the oracle ordering split: opaque faces draw
in model order, deferred classes queue and shell-sort far-to-near, and the
invisible `0x100`/`+0x0f=0x80` combination draws nothing. Ordinary textures
retain palette-zero punch-through. Hi-color `0x80` textured polygon faces and
textured effect billboards consume six-bit shade rows and filter the existing
framebuffer through `L(row,old)` without writing depth. Deferred `0x200/0x400/0x600` faces implement the
nested `B(s,d)` equations through a mission-palette nearest-color 256×256
table and likewise never write depth. Where that table is unavailable in
isolated renderer tests, an ordered screen-door approximation at the inferred
3/4, 1/2, and 1/4 source coverages is the explicit fallback. Exact oracle
construction of `DAT_00417a00` remains undecoded; the repeated table-index
structure itself is byte-proven.

## Terrain/object depth integration and world tracking

Oracle evidence: `0042c489`, `00424c4f`, `00438279`, `00451b7d`,
`0042de7d`, `00450a71`, `00450bf2`, `00428900` dumps.

### Shared depth-buffer layout

`DAT_00451884` is a 16-bit-per-pixel depth buffer sized
`framebuffer_pixels*2 + 0x10`; `DAT_00451888` is the byte-per-pixel
framebuffer. Depth indexing exactly mirrors framebuffer byte offsets:
`depth16 = *(u16*)(depth_base + (y*pitch + x)*2)`. Sky/depth clear writes
`0xffffffff` dwords - every pixel starts at depth `0xffff`.

### Terrain depth writes

Column filler writes one u16 per filled pixel via `ROR EDI,0xa / MOV
[...],DI / ROL EDI,0xa`: depth = bits 10..25 of the terrain march distance
accumulator - `(distance_accumulator >> 10) & 0xffff` - NOT a normalized
`cell_distance*256/max_distance`. Terrain never reads depth while filling;
terrain occlusion is implicit in the front-to-back column march.

### Object depth keys

One constant depth key per triangle in `_DAT_004242a8` - no interpolated z:

```text
if face.flags & 0x0800: zkey_source = min_unsigned(camz0,camz1,camz2) * 3
else:                   zkey_source = camz0 + camz1 + camz2
key = ((u64)(u32)zkey_source * DAT_0042995a) >> 32
DAT_0042995a = (((u64)(DAT_00429956 - 0xf000) * 0x555555) >> 31) as u32
```

`DAT_0042995a` is resolution/projection-dependent, rebuilt per frame.
Visibility test: unsigned u16 `object_key < depthbuf[fb_offset]`. Tiny
triangles test depth before plotting but do not write depth back. Whether
large-span fillers write object depth is inside the undecoded span
templates; given far-to-near object sorting, terrain depth is consumed as
an occlusion frontier and object-object ordering is primarily painter's.

### Object ordering and cloud-plane crossover

Visible objects split at the cloud plane into high/low lists, each
shell-sorted far-to-near (`00428900` high, `00427660` low). Compositor:

```text
camera below clouds: high objects, cloud plane, terrain, overlay, low objects
camera above clouds: terrain, low objects, cloud plane, overlay, high objects
```

### Shared camera position and precision

Object and camera positions share fixed-point world units: one terrain cell
= `0x80000` world units, map wraps at `0x20000000`. Camera copies are
unshifted in `DAT_0041be34/38/3c`; `camera_ray_setup` shifts x/z/alt
uniformly left by 3 into raycaster format. Object culling/render uses the
same unshifted camera globals - one shared camera snapshot, no separate
object-renderer camera.

### Reimplementation state (oracle-correct unless noted)

1. Shared camera snapshot: both renderers consume raw unshifted world-unit
   positions and altitude - no elevation-byte quantization anywhere. The
   voxel raycaster converts internally to its march format.
2. Shared u16 depth space: terrain writes bits 10..25 of the planar-depth
   march accumulator; object keys are per-triangle constants
   `(camz0+camz1+camz2 or min*3) * scale >> 32` tested as unsigned
   `key < depthbuf`. The reimplementation's accumulator is in 16.16 cell
   units of planar depth; the oracle accumulator's exact units are
   undecoded, so bit-exactness of the depth values is unverified - the
   crossover-occlusion semantics are consistent by construction and
   covered by the altitude-sweep tracking probe in cg-render.
3. Oracle projection chain in poly.rs: KX/KY reciprocal coefficients
   (validated KX = 128·W, KY = −256·(2H/3) at zero roll), 8.8 fixed-point
   screen coordinates, truncating signed division, pitch displacement
   carried in center_y8. The terrain renderer shares the 2H/3 vertical
   focal length. Roll shear coefficients DAT_0042993a/46 are implemented
   byte-exactly in `poly::roll_shear_coefficients` (including the
   xraw·8/ybase·8 wrapping shear ordering at the projection site). The
   reimplementation consumes the COMPOSITE of the oracle's roll-dependent
   focal scaling and shear directly: polygon and ordnance projection apply
   it forward, while terrain construction uses the same coefficients for
   its straight-ray seeds (roll-cosine lateral contraction) and its
   sheared screen-position hybrid fill, and cloud/sky construction
   inverse-maps them into ray seeds. No finished framebuffer warp is part
   of the render path.
4. Object ordering: far-to-near painter sort by camera-space forward
   depth; within-object deferred queue for the 0x780 face classes sorted
   far-to-near after opaque triangles. Implementation gaps: the cloud-plane
   high/low object split compositing order, the 0x100/0x200/0x400 span
   filler blend equations (deferred classes render opaque but correctly
   ordered), the face +0x0f invisible-combination test.
5. Planar-vs-ray depth: the march direction vector carries the lateral
   tangent term unnormalized, so one march step is one planar-depth step on
   every column and terrain depth is planar camera depth matching object
   camz. The column sweep is tangent-linear (planar pinhole) in both
   renderers - the inverse of the polygon projection's x/z division.

### Open byte-level items

- Span filler templates `0x41d450..0x41e080`: exact blend equations, and
  whether normal span fillers write depth.
- Flag asset extraction: face `+0x0f/+0x19/+0x1a`, plot verb, texture zero
  coverage.

## Camera projection constants

Evidence: `voxel_camera_projection_setup` (0042c489) and
`polymgr_vertex_project` (00425aa0). High confidence for the visible
fixed-point dataflow; medium-high for the angle assignment because the trig
helpers use a custom register convention Ghidra does not model.

### Angle and viewport inputs

```text
W  = DAT_004299c0    viewport width, pixels
H  = DAT_004299c4    viewport height, pixels
X0 = DAT_004299b8    viewport left
Y0 = DAT_004299bc    viewport top
XO = DAT_0042992e    extra horizontal fixed-point offset, normally zero
AX = DAT_004e4254    horizontal aspect correction, 16.16
AY = DAT_004e4258    vertical aspect correction, 16.16
```

Trig lookup returns cosine in ESI, sine in EDI (proven by comparison of
00425a60 with 00428b71): cosine table `DAT_004533b0`, sine table
`DAT_004531b0`. Angular inputs in call order: roll DAT_0041be50 →
sin DAT_004298f6 / cos DAT_004298fa; fov fixed angle → sin DAT_00429906 /
cos DAT_0042990a; pitch DAT_0041be54 → sin DAT_004298fe / cos DAT_00429902;
yaw DAT_0041be4c → sin DAT_004298ea / cos DAT_004298ee. Roll confirmed by
shear terms vanishing at sin=0; pitch by DAT_00429936 vanishing at sin=0.

### FOV seed

```text
tan_q17 = floor((sin_fov << 17) / cos_fov)   # unsigned chain
q       = floor(tan_q17 / W)                 # DAT_0042994a
```

The exact fixed-angle immediate passed to x87 helper 00453133 is a byte-level
open item (custom EBX input invisible to Ghidra). Structural evidence and
NovaLogic practice strongly indicate a 45° half-angle - 90° horizontal FOV,
`tan_q17 = 0x20000`, `q = floor(0x20000/W)`. Not a fixed pixel focal length:
focal scales with resolution. Ideally `focal_x = W/2`, `focal_y = 2H/3` -
equal for native 4:3 modes.

### Horizontal projection coefficient

```text
prod      = (uint64)(uint32)q * (uint32)(roll_cos * 2)
DAT_0042994e = low32(prod >> 24)
KX = DAT_00424454 = floor(0x100000000 / DAT_0042994e)   # unsigned div
DAT_0042445c = KX >> 14
xraw = (int32)(((int64)KX * cam_x) / cam_z)
```

At zero roll / 45° half-angle ideal: `KX ≈ 128·W` (8.8 screen-scale focal
W/2). Oracle truncation makes the result slightly resolution-dependent.

### Vertical projection coefficient

```text
wa  = low32((uint64)(uint32)W * (uint32)AY >> 8)
kyb = high32_signed(wa * cos_fov)
KY  = DAT_00424458 = (int32)(((int64)kyb * roll_cos) / (int64)(-sin_fov))
DAT_00424460 = KY >> 14
```

KY negative in normal orientation. Ideal: `KY ≈ -256·(2H/3)·cos(roll)` while
horizontal carries a reciprocal roll factor - the coefficients are separate
oracle values, not collapsible into one constant.

### Pitch horizon displacement

`DAT_00429936` = pitch-dependent horizon displacement in 8.8 screen units:

```text
m   = low32((uint64)(uint32)W * (uint32)AY >> 7)
n   = high32_signed(m * roll_cos)
o   = high32_signed(n * pitch_sin)
den = high32 of doubled signed (pitch_cos * sin_fov)
DAT_00429936 = (int32)(((int64)o * cos_fov) / den)
horizon8 = Y0·256 + H·128 + DAT_00429936
```

Ideal: `DAT_00429936/256 ≈ (2H/3)·cos(roll)·tan(pitch)`; positive pitch_sin
moves the horizon downward in screen coordinates.

### Roll shear coefficients

```text
roll_sec = floor((0x8000·2^32 + floor(roll_cos/2)) / roll_cos)  # DAT_0042990e
rt       = low32((roll_sin · roll_sec) >> 23)                   # tan scaled
v1 = low32((AX · rt) >> 24); v2 = low32((v1 · roll_cos) >> 31)
B  = DAT_00429946 = low32((v2 · 0x16a0a) >> 16) << 13   # 0x16a0a = sqrt2 16.16
a0 = low32((AY · roll_sin + 0x40000) >> 19)
A  = DAT_0042993a = low32((a0 · 0x16a0a + 0x8000) >> 16)
```

`low32` = low 32 bits of the logical 64-bit right-shifted pattern as int32 -
matters for negative roll. The secant/tangent round trip in the B chain
collapses back to sine algebraically (`tan·cos = sin`); the secant detour
only costs integer truncation noise. After the ×8 factors at the projection
site the effective dimensionless shears are anisotropic: vertical
`sin·√2/2·AYnorm` (A multiplying xraw into ybase) and horizontal
`√2·sin·AXnorm` (B multiplying ybase into screen_x) - the B chain carries
one more factor of two (`<<13` after a 2^16-scale product) than the A chain.
Cardinal roll angles are exact table entries; a naive trig interpolation
residue of ±1 LSB at zero roll otherwise propagates through the rounded
reciprocal chain as a spurious −1 coefficient.

Because both coefficients multiply only the other axis' coordinate, the
shear pair alone is exactly separable into whole-row/column translations,
pivoting at the projection center - the center column and the viewport
center row. The horizontal pivot is the viewport center, NOT the
pitch-displaced horizon: `screen_y8 = center_y8 + ybase` with
`center_y8 = Y0·256 + H·128` carrying no pitch term means ybase - the
horizontal shear multiplier - is exactly the screen row's offset from
viewport center. DAT_00429936 inside ybase displaces which world content
projects to each row but cannot change the per-row screen-space shear
amount, so the shear field is pitch-independent and worst-case
displacement is bounded by the roll clamp alone.
The shear pair is however only half of the oracle's roll presentation -
see the next section for the focal scaling it composes with, without
which the image squashes anamorphically.

### Composite roll transform (focal scaling ∘ shear)

Byte evidence: the KX chain `DAT_0042994e ∝ q·roll_cos` with
`KX = floor(2^32/DAT_0042994e)` makes horizontal screen offsets scale as
`sec(roll)`; the KY chain multiplies by `roll_cos` outright, making
vertical offsets scale as `cos(roll)`. Both scalings apply BEFORE the
shear at the projection site. The composite forward transform of
center-relative pixel offsets is therefore:

```text
X = sec·(1 − A·B)·dx − B·cos·dy
Y = A·sec·dx      + cos·dy
```

with `A`/`B` the dimensionless effective shear rates. Algebraic
consequences at 4:3 (A = sin/√2, B = √2·sin, hence A·B = sin²):

- both diagonal terms are exactly `cos(roll)` - the image zooms out
  slightly and uniformly with bank but NEVER squeezes anamorphically.
  The bare shear pair without focal scaling leaves diagonal terms
  `cos²(roll)` horizontal vs `1` vertical - at 30° bank a 25% horizontal
  squash, at the 47.8° clamp 45%. That squash was the visible horizon
  squeeze artifact in the reimplementation before the focal scaling was
  composited in.
- the determinant is exactly 1 at every roll and aspect - `diag(sec,cos)`
  and both shears are area-preserving - so the inverse is the adjugate.
- at 45° roll the composite is EXACTLY the rotation matrix
  (`m01 = −sin`, `m10 = sin`, `m00 = m11 = cos`): the oracle's otherwise
  odd √2 shear constants are tuned for precisely that fixed point. Away
  from 45° the off-diagonal terms deviate slightly from exact rotation -
  the authentic oracle look, not a bug.

The terrain raycaster carries the same composite inside its ray seeds -
see "Terrain raycaster roll chain" below - so terrain, objects, ordnance
and sky transform identically in the oracle. The reimplementation applies
the composite at projection/seed construction (`poly::roll_composite_transform`
coefficients, 2.30 fixed point). The terrain marcher's per-column x/z rays
are STRAIGHT: each column marches a fixed direction vector built only from
the horizontal projection seed, the roll cosine (the lateral ray-seed
contraction of the oracle `DAT_004298d2/da` chain), and yaw trig. No
terrain height, vertical screen coordinate, or iterative feedback enters
the x/z step vectors - the oracle per-column advance at 0042a407..0042a421
is three memory-add instructions patched with frame constants. Roll's
vertical coupling rides in the row computation: the final row carries the
composite vertical shear term `m10·u` (the oracle `DAT_004298a2`
ray-height coupling) plus `m11·v` applied to the canonical zero-roll
vertical projection. The terrain filler writes through the oracle
screen-position hybrid: the plotted x coordinate shears horizontally as
rows move, at the rate `m01/m11` per row - which reduces to the polygon
horizontal shear coefficient at 4:3, matching the byte-proven shared
constant (`DAT_00429946 = DAT_004298b2 << 13`). Because adjacent columns
sit exactly one pixel apart in the fixed-point hybrid at every row, the
sheared column swaths tile the framebuffer with no overlap and no write
ordering dependence. The marched column range extends past the viewport
edges by the shear overhang - the oracle's `DAT_0042991e` column-count
widening by the `DAT_004298a6` shear compensation magnitude - so lanes
sheared in from off-screen are covered. Polygon objects, ordnance, and
world-space HUD markers use the equivalent forward focal+shear projection.
Because no source frame is resampled, there is no overscan sizing or crop
coverage constraint in the render path.

### Exact polygon vertex projection (00425aa0)

Reads `cam_x = v[+0x0c]`, `cam_z = v[+0x10]` (depth; vertices below
DAT_0041e778 unprojected), `cam_y = v[+0x14]`; writes 8.8 screen coords to
`v[+0x18/+0x1c]`:

```text
xraw  = (int32)(((int64)KX * cam_x) / cam_z)
yr    = (int32)(((int64)KY * cam_y) / cam_z)
ybase = yr + DAT_00429936 + high32_signed(DAT_0042993a * wrapping_i32(xraw*8))
screen_x8 = center_x8 + xraw - high32_signed(DAT_00429946 * wrapping_i32(ybase*8))
screen_y8 = center_y8 + ybase
center_x8 = X0·256 + W·128 + (XO >> 8)     # DAT_00424474
center_y8 = Y0·256 + H·128                 # DAT_00424478
```

Ordering matters: x shear uses pre-centering xraw; x correction uses ybase
before center_y8; the ×8 is wrapping 32-bit before sign extension; divisions
are truncating signed unless marked unsigned.

### Resolution behavior

The oracle is natively resolution-dependent: modes 320×240 through 1280×960
per capability bits (004d6d00). Normal cockpit viewport = full framebuffer
(X0=Y0=XO=0). PiP/composite views shrink the same viewport globals and the
same formulas operate viewport-relative. Aspect correction at mode setup:
`AX = (W·0x30000)/(H·4)`, `AY = (H<<18)/(W·3)` - both exactly 0x10000 for
4:3. Resolution-independent scaling in the reimplementation is architecturally
correct only if it preserves oracle integer truncation order.

### Sharing with the voxel terrain renderer

Terrain and polygons share the same frame-setup seeds (`DAT_0042994a`, trig
products, aspect corrections, ray constants `DAT_0042989a/92/a2/b2/d2/da`):
the terrain marcher consumes them as ray-step vectors, the polygon renderer
forms reciprocal coefficients KX/KY. Both use the same nominal angular
geometry but no single bit-exact focal constant; matching object/terrain
contact requires reproducing both fixed-point chains from the same truncated
inputs. Width scaling for one renderer and height for the other is NOT
oracle-correct - vertical object/horizon scale is `2H/3`-based, equal to W/2
only at 4:3.

### Terrain raycaster roll chain

Evidence: `camera_ray_setup` (0042c489) lines carrying `rt`, the
`0x16a09e6`/`0x16a0a`/`0xb505` product chains, and the consumers in
`voxel_heightfield_render` (00429a39), `voxel_sky_depth_clear` (0042de7d),
`voxel_cloudplane_render` (0042cde1). The terrain path implements the SAME
roll transform as the polygon projection in a different mechanical form:

- `rt = (roll_sin · roll_sec) >> 23` = tan(roll)·2^24 - the secant/tangent
  round trip shared with the polygon B chain.
- `DAT_004298a2` - per-column ray-height slope step:
  `((high32(rt·0x16a09e6) · ((q·k7e)>>16)) + 0x10000) >> 17` with
  `0x16a09e6` = √2 in 4.24 fixed point (distinct from the projection
  chain's 16.16 `0x16a0a`). Proportional to `tan(roll)·√2·q·k7e`: each
  screen column's ray carries a vertical slope component growing with the
  bank, which is what tilts the terrain horizon. This is the terrain
  analogue of the polygon vertical shear A.
- `DAT_004298b2` - the shared horizontal shear constant:
  `((AX·rt >>24)·roll_cos >>31)·0x16a0a >>16`; `tan·cos` collapses to sin,
  so the value is proportional to `sin(roll)·√2·AXnorm`. THE SAME dword is
  then consumed two ways: `DAT_00429946 = DAT_004298b2 << 13` is the
  polygon horizontal shear coefficient B, while `DAT_004298b2 >>= 8` in
  place becomes the terrain renderer's per-column step in the
  screen-position hybrid space (with
  `DAT_004298b6 = pitch·0x100 − DAT_004298b2` the per-row step of the
  vertical-FOV clip march). Terrain and polygon horizontal shear are
  therefore literally one oracle constant - coherent by construction, not
  by tuning.
- Focal scaling inside the ray seeds: `iVar5 = high32(q·roll_cos·2)` feeds
  `DAT_00429892 = (iVar5·k7e)>>16`, and the per-column world x/z step
  vectors `DAT_004298d2/da = high32((DAT_00429892·2)·yaw_trig)` shrink as
  `cos(roll)` - narrower angular spacing per screen column, i.e. terrain
  horizontal magnification grows as `sec(roll)`, matching KX. The per-row
  ray-height slope `DAT_0042989a` descends from `_DAT_00429952`, which
  carries `AX·roll_sec` - ray height rises as `sec(roll)` per scanline,
  i.e. vertical terrain magnification shrinks as `cos(roll)`, matching KY.
  The per-row world-horizontal steps `DAT_004298c2/c6` carry no roll
  factor: vertical screen motion is pure world-horizontal in voxel space,
  with roll entering only through the column coupling `DAT_004298a2`.
- `DAT_0042993e` - from `(rt·AY >>12)·roll_sec >>16·0xb505` with
  `0xb505` = 2^16/√2 - is consumed by the sky/depth clear and the cloud
  plane renderer as a per-scanline horizontal skew (Bresenham error-term
  steps `DAT_0042cba4`/`cba0`/`cb9c`); `DAT_00429942` is its reciprocal
  `2^32/(−DAT_0042993e)` for the initial clip division. Sky and cloud
  scanlines therefore shear horizontally at a roll-proportional rate,
  consistent with the same composite transform.

Net: terrain, sky, clouds, and polygon objects all present one consistent
rolled world because both renderers implement the same anisotropic shear
plus the same reciprocal focal scaling. The `tan` vs `sin` difference
between the terrain column coupling (`DAT_004298a2`) and the polygon
vertical shear (`DAT_0042993a`) is a units conversion artifact of the two
mechanisms - the ray-slope coupling is measured against ray parameters
that themselves scale with `sec(roll)` through the vertical focal chain;
the exact bit-level reconciliation of the two vertical rates is a residual
open item; the reimplementation nevertheless keeps the composite coherent
by using one shared transform for inverse terrain seeds and forward object
projection.

### Rolled-terrain integer noise response [BYTES+PROBE]

The stepped depth response to small roll changes is oracle-inherent. It is
not caused by an implementation-added rounding pass or by a misread shear
amplitude. The byte chain makes every relevant frame quantum an integer
step function of roll:

- `rollsec` at `0042c58e..0042c59d` is exactly
  `sar(cos,1); cdq; add edx,0x8000; idiv cos`; the reconstruction's
  `((0x8000<<32) + (cos>>1)) / cos` numerator is therefore correct,
  including its truncation behavior.
- `DAT_004298a2` at `0042c69b..0042c6c3` forms the secant/tangent round
  trip, multiplies by `0x16a09e6` (`round(sqrt(2)*2^24)`), takes high32,
  multiplies by the already truncated `q*V>>16`, adds `0x10000`, and
  shifts by 17. The additive rounding bits and shift direction are both
  explicit in the bytes.
- `DAT_004298b2` at `0042c6c8..0042c6e8` forms
  `((AX*tan24 >>24)*cos >>31)*0x16a0a >>16`, where `0x16a0a` is
  `round(sqrt(2)*2^16)`. `0042c828..0042c835` then copies the same dword
  left by 13 for polygon shear and arithmetic-shifts the terrain dword
  right by 8 in place. The terrain renderer genuinely consumes only that
  post-`sar 8` 8.8 screen-hybrid quantum; no hidden fractional byte is
  retained for terrain.
- `DAT_004298a6/e2/e6` at `0042c84f..0042c893` derive directly from that
  truncated quantum. The sign fold is `xor` with the sign mask followed
  by `<<8` plus `width<<16`; the missing `-1` in the negative absolute
  value is byte-exact, not a reconstruction omission.
- The vertical ray/distance quantum `DAT_0042989a` (`S`) at
  `0042c623..0042c657` is a separate integer step function through
  `AX*rollsec`, `q`, and `V`. It is part of the focal scaling, not the
  lateral shear constant, but its one-step jumps have the largest noise
  response in the synthetic probe.
- The ray-mip threshold at `0042c800..0042c823` is likewise integer. The
  final division is by `DAT_0042987a`, whose initialized value is
  `0x10000`; forming `(high32(product)<<16)/(0x10000)` collapses exactly
  to the high word used by the reconstruction. No amplitude or divisor
  has been dropped.

A floating-point pinhole reference using the same synthetic heightfield
separates geometry from quantization. Comparing planar hit depths in the
near field (within the mip0 crossing) gives these mean absolute errors
for the implementation at 320×200:

| roll | vs exact anisotropic rotation | vs continuous oracle shear composite |
|---:|---:|---:|
| 0° | 84.0 depth units | 84.0 depth units |
| 6.5° | 219.1 | 82.2 |
| 15° | 428.4 | 90.7 |
| 25° | 557.3 | 91.5 |
| 45° | 77.2 | 77.2 |

The zero-roll residual is the voxel march/vertical-fill quantization
baseline. The rolled implementation remains at that baseline when compared
with the continuous shear composite, while the error against exact camera
rotation grows with roll and collapses at 45°. The pure continuous
shear-vs-rotation reference difference is already large away from 45°
(mean 434.7, 807.2, and 1049.5 depth units at 6.5°, 15°, and 25°) and is
zero at 45°. This isolates the geometric error as the oracle shear chain
itself rather than a terrain ray-consumption bug.

For a `+0.02°` roll perturbation in the same probe, the continuous
reference mean absolute hit-depth movement is small (about 3.4–6.0 depth
units depending on roll and whether exact rotation or the shear composite
is used). The integer implementation instead has exact dead zones when no
final frame quantum crosses an integer boundary, and abrupt churn when one
does. Representative 320×200 detail-2 cases:

| base roll | integer transition | depth positions changed |
|---:|---|---:|
| 5.25° | none of `a2/b2/S/a92/mip0` | 0% |
| 6.25° | `a2 +1` | 25.2% |
| 6.5° | `S +2` | 66.2% |
| 7° | `b2 +1` (therefore shear clip/overscan `e2/e6` also move) | 28.7% |
| 9.75° | `a2 +1`, `S +2` | 64.9% |
| 11° | `a2 +1`, `b2 +1`, `S +2` | 71.7% |
| 15° | `mip0 crossing -1` with `a2/b2/S/a92` unchanged | 63.7% |
| 20.5° | `S +2` | 63.7% |
| 23° | `mip0 crossing -1` with `a2/b2/S/a92` unchanged | 70.8% |
| 25° | none of `a2/b2/S/a92/mip0` | 0.8% |
| 25.75° | `S +2` | 76.0% |
| 29.5° | `a2 +1`, `b2 +1`, `S +2` | 82.8% |

The lateral ray-spacing quantum `a92` is normally unchanged across these
cliffs; rare small `a92` transitions produce only minor churn unless they
coincide with another quantum. A `b2` transition is never only an
overscan-column-count transition: because `e2/e6` are linear in `b2`, the
per-row screen shear and the clip/overscan span change together. The
largest cliffs are instead `S` vertical-focal steps or exact ray-mip
integer crossings. Consequently smoothing this response would require a
deliberate non-oracle correction path with higher-precision frame
constants; it cannot be treated as a fidelity repair to the byte-decoded
oracle chain.

The visible cost of those integer quanta is resolution-dependent. At the
default angular zoom the horizontal quantum is `q = floor(2^17 / width)`;
its relative error therefore grows approximately linearly with width,
while the number of screen rows and columns over which a one-quantum shear
or focal error accumulates also grows. At 1900×1200 the default-FOV chain
has `q = 68` against an ideal value of about 68.985: terrain vertical focal
and object horizontal focal are both about 963.8 px, while the independent
object vertical focal is about 950.0 px, a static x/y focal mismatch of
about 1.45%. One final integer quantum corresponds approximately to these
screen-edge displacements:

| resolution | `a2` vertical shear at side edge | `b2` horizontal shear at bottom | one-`S` vertical focal error at vertical edge |
|---:|---:|---:|---:|
| 320×200 | 0.20 px | 0.78 px | 0.12 px |
| 640×480 | 0.78 px | 1.88 px | 0.59 px |
| 1024×768 | 2.00 px | 3.00 px | 1.50 px |
| 1900×1200 | 6.99 px | 4.69 px | 4.41 px |

The polygon shear chain retains the raw fractional coefficient, while the
terrain chain arithmetic-shifts that coefficient right by eight before use.
Terrain therefore rounds the horizontal shear to a whole 8.8 quantum per
scanline; object and terrain shear can diverge by almost `height/256` px at
the bottom of the aperture (about 4.69 px at 1200 rows) even before the
larger integer dead-zone/cliff response is considered. High resolution does
not create new oracle arithmetic, but it makes the arithmetic's truncation
error visible at modern pixel scales.

## CPU Enhanced presentation mode

`[enhancements] renderer = cpu-enhanced` is a presentation-only software
renderer variant. CPU Original remains the canonical oracle implementation:
it keeps the direct byte-decoded rolled terrain/object/cloud ray seeds and
all of the quantization behavior described above. CPU Enhanced keeps the
same indexed software rasterizers and simulation inputs, but changes only
presentation arithmetic:

- the width-tangent quantum uses the nearest representable value rather
  than the oracle width floor, avoiding most of the large static focal
  error at modern non-divisor widths;
- when camera roll is nonzero, terrain, objects, clouds, celestial imagery,
  ordnance, precipitation, and flare imagery render without roll into an
  overscanned scratch frame whose center is the same unpitched projection
  pivot as the output aperture;
- the completed indexed world is then mapped into the output viewport by
  one continuous version of the oracle shear/focal composite;
- in-cloud/glare whiteout, cockpit art, and HUD drawing remain post-world
  passes. World-anchored HUD points are projected in the unrolled source
  space and then receive the same forward composite transform as the
  framebuffer.

This removes roll-dependent integer cliffs from the direct ray-seed chains
and keeps terrain, objects, effects, and HUD anchors mutually coherent at
high resolution. It is not byte-exact oracle rendering: nearest-neighbor
indexed resampling still aliases, pitch/yaw/terrain-mip quantization still
exists, and even the continuous oracle shear composite is not exact pinhole
camera rotation away from its 45-degree fixed point. GPU presentation
remains the geometrically smooth interactive renderer; CPU Enhanced is the
higher-precision software presentation option, not a replacement reference
implementation.

## GPU presentation compositing

The GPU presentation path uses one shared terrain/object depth target, but
retains the oracle's painter-order effect layers. Terrain, ordinary mission
objects, and the celestial disc render before the translucent cloud plane;
ordnance imagery, precipitation, and lens-flare ghosts are marked as
post-cloud scene parts and render afterward in scene insertion order. The
celestial card sits fractionally inside the hardware far clip boundary rather
than exactly at `z == w`; exact-boundary coordinates can be clipped away by
the hardware pipeline even though the oracle software depth representation
uses maximum depth for open sky. The sun-glare whiteout is a final world
postprocess. The cloud plane depth-tests
against terrain and opaque objects but does not write depth, so post-cloud
effects are not physically occluded by the translucent plane itself.

This is narrower than the oracle object compositor: the high/low object
cloud-plane crossover described above remains unimplemented in the GPU path.
Ordinary object translucency is still grouped with the pre-cloud object pass,
while the post-cloud split exists specifically to preserve the oracle
ordnance → precipitation → flare → whiteout ordering.

## Byte-level projection and trig facts

Confidence: [BYTES] for the instruction dataflow; [INFER] for naming the
projection seed as the horizontal half-angle.

### FOV seed input

`voxel_camera_projection_setup` does not pass a fixed immediate to the x87
trig helper. The instruction sequence is:

```text
0042c59f  ebx = DAT_00429882              # optical zoom/projection scalar
...
0042c5bd  ebx = ebx >> 1                  # logical shift
0042c5bf  call 00453133
```

`DAT_00429882` is the runtime zoom/projection scalar documented in
`camera-system-spec.md`; its initial value is `0x40000000` and its clamped
range is `0x2aaaaa80..0x3fffffc0`. The helper's angular units are full-turn
`2^32`, so the default input `0x20000000` is exactly one eighth of a turn,
45°. That confirms the default 90° horizontal field of view implied by the
projection algebra, but the seed is zoom-dependent rather than fixed: over
the documented scalar range the seed is approximately 30°–45°, corresponding
to approximately 60°–90° full horizontal FOV. [BYTES+INFER]

### x87 trig helper 00453133

Input: signed integer angle in EBX, full turn `2^32`. The helper uses x87
`FSIN`/`FCOS` once per invocation and returns fixed-point results in custom
registers:

```text
angle_radians = pi * ebx / 0x80000000
EDI = sint32_nearest_even(sin(angle_radians) * 0x7fffffff)
ESI = sint32_nearest_even(cos(angle_radians) * 0x7fffffff)
```

The scale constant is constructed as floating-point `0x80000000 - 1`. The
conversion uses `FISTP` after `FNINIT`, therefore round-to-nearest-even, not
truncation. At the projection callsite ESI is stored as cosine
`DAT_0042990a` and EDI as sine `DAT_00429906`. [BYTES]

The separate table interpolator entered at `0045316a` (used for roll, pitch,
and yaw) also returns sine in EDI and cosine in ESI, but performs integer
interpolation in the 512-entry tables rather than x87 evaluation. [BYTES]

## Byte-level object scanline filler facts

Confidence: [BYTES] for instruction semantics and depth traffic; [INFER] for
assigning percentage weights to the palette-blend table.

### Patch-slot and depth discipline

In the cold filler templates the memory displacements are often the sentinel
`0x7fffffff`; those bytes are patch slots rewritten by the rasterizer SMC
repatcher. Two operand shapes are significant:

```text
[edi*2 + patched_depth_base]   one u16 depth entry, pixel-indexed like the framebuffer
[edi    + patched_frame_base]  one framebuffer byte
```

Normal opaque fillers - including untextured flat `0041d450`, untextured
gouraud `0041d480`, textured unshaded `0041d4d0`, textured shade-flat
`0041d7c0`, textured gouraud `0041d750`, and the high-precision family at
`0041dc00..0041dcd0` - use this discipline:

```text
if depth16[pixel] <= zkey:      # unsigned u16 comparison; equality occludes
    skip pixel
if texel is nonzero / span has a color:
    depth16[pixel] = zkey
    framebuffer[pixel] = shaded_or_raw_color
```

Thus normal large-span fillers do write depth. Transparent texel zero and
depth failures do not write depth. The value written is the same constant
per-triangle key held in BP from `DAT_004242a8`; there is still no z
interpolation within a triangle. [BYTES]

### Deferred-class test and write discipline

All `0x100/0x200/0x400` fillers first perform the same unsigned depth test
and draw only when `zkey < depth16[pixel]`. Their write discipline differs
from opaque fillers:

- `0x200`, `0x400`, and combined `0x600` fillers never write object depth,
  in either textured or untextured variants. [BYTES]
- `0x100` untextured fillers and the flat textured `0x100` filler
  `0041d520` never write object depth. [BYTES]
- The gouraud textured `0x100` filler `0041db60` is an oracle asymmetry:
  it writes `zkey` for nonzero texels before applying its lookup, while zero
  texels take the background-filtering path and do not write depth. [BYTES]
- If a textured `0x100` face has neither gouraud bit `0x1` nor lookup bit
  `0x2`, `rasterizer_mode_setup` selects the ordinary unshaded filler
  `0041d4d0`; in that combination the `0x100` shading/filtering path is not
  used and normal depth writes occur. [BYTES]

### Blend/filter equations

Define two byte-table operations exactly as indexed by the fillers:

```text
B(s,d) = byte at [DAT_00417a00 + (s << 8) + d]
         # 256x256 palette-pair blend lookup; base must be 64 KiB aligned
L(r,c) = byte at [[DAT_0041e378] + (r << 8) + c]
         # primary lighting/shade table, row r and palette color c;
         # DAT_0041e378 is a pointer copied from DAT_00417a04
```

For a textured span, let `t` be the sampled texel and `old` the existing
framebuffer byte. For untextured `0x200/0x400/0x600` spans, replace `t` by
the solid face color byte `DAT_0041e310`; there is no texel-zero test in
those untextured variants.

```text
0x400-only:
    if t != 0: fb = B(t, old)

0x200-only:
    if t != 0: fb = B(t, B(t, old))

0x200|0x400 combined:
    if t != 0: fb = B(B(t, old), old)

0x100:
    source = (textured and t != 0) ? t : old
    fb = L(shade_row, source)
```

For `0x100`, `shade_row` is the flat lighting row derived from
`DAT_0041e2f8`, or the per-pixel gouraud row carried in the shade
interpolant. The zero-texel path is therefore not a punch-through hole in
the `0x100` filter modes: the existing background pixel itself is passed
through the same lighting/fog row and written back. In `0x200/0x400/0x600`,
texel zero is a true skip that leaves both framebuffer and depth unchanged.
[BYTES]

`DAT_00417a00` is the same palette-pair table used by filtered image mip
downsampling. Its allocation requests size `0x10000` with alignment
`0x10000`, and the primary shade-table allocation uses the same alignment;
the low-byte/low-word replacement indexing used by the fillers is therefore
deliberate. If its rows represent nearest-palette 50/50 averaging, the
multiplicities above correspond approximately to source/background weights
of 1/2 for `0x400`, 3/4 for `0x200`, and 1/4 for combined `0x600`; those
weights are semantic inference, while the table-index equations are exact.
[INFER]

## Byte-level ordnance/flare helper facts

### FLR1 head and animation setup

The first aligned FLR1 instruction is at `00437585`; the plot-table entry at
`00436dfc` stores that address. `00437594` lies in the middle of the initial
object-state load and is not a valid decode boundary. The byte-aligned body
through `00437622` is:

```text
template = DAT_0043d2e0[obj]
anim_reg = template[+0xae]
DAT_00421ca8[anim_reg*2] = lowbyte(DAT_00492d80[obj])

DAT_004242b4/b8/bc = object x/z/y from
    DAT_0043f2e0/004412e0/004432e0
DAT_0042441c = yaw   DAT_0047ed80[obj]
DAT_004243fc = roll  DAT_00482d80[obj]
DAT_004243dc = pitch DAT_00480d80[obj]
DAT_00424464 = DAT_00447ae0[obj]       # scale input to the render setup
DAT_00424548 = DAT_00490d80[obj]       # lighting-adjust input; source use is object-dependent
DAT_004243d8 = 1
ESI = [DAT_00421da8]                   # selected LOD part-table entry
call 00424600                          # polymgr object render
call 004561a4                          # register screen-space flare
```

This is exactly the `1PRT` prologue/render sequence with the flare
registration call appended. No velocity array (`DAT_00496d80/00498d80/
0049ad80`) is read and there is no velocity-alignment calculation in the
FLR1 head. [BYTES]

### Flare corner visibility helper

`0045857b` is not a rasterizer and contains no framebuffer write or blend.
It is a point visibility predicate with custom register inputs: EBX is screen
x, EDI screen y, and EBP a caller-owned visibility counter. Inclusive
viewport bounds are tested against `DAT_0041e380/388` vertically and
`DAT_0041e384/38c` horizontally. For an in-bounds point it forms:

```text
depth_addr = DAT_00451884 + 2 * (y * DAT_0045188c + x)
```

loads the u16 depth entry, compares it with the u16 key at `DAT_004242a8`,
and increments EBP when `depth >= key` (equality passes here). It never
writes depth or color. [BYTES]

`00458526` calls that predicate four times for the corners of a rotated
screen square. With center `(x,y)` in EBX/EDI and rotation/half-size
coefficients `c=ECX`, `s=ESI`, the tested relative corners are:

```text
(-c+s, -c-s)
(+c+s, -c+s)
(+c-s, +c+s)
(-c-s, +c-s)
```

At zero roll these reduce to the four axis-aligned square corners. The
function only counts visible corners through the predicate. Flare pixel
production is therefore outside `00458526..004585c0`; assignment of that
production to the ordinary billboard/3DO raster path is structural inference
from the surrounding flare setup. [BYTES for the visibility helper and corner
walk, INFER for the downstream raster owner]

### Effect spawn register setup 004a86dc

The byte-aligned prologue establishes these exact register/object facts:

```text
type_record = 0x42e204 + input_EBX * 0x100     # EBX is shifted left 8
DAT_0042e1fc = type_record
AX = 0x600
call 0040db62                                  # positional sound trigger
ESI = input_EDI                                # preserve parent/source object index
call 004a7e37                                  # object slot claim
```

After the slot claim the initialization uses EDI as the new object index and
ESI as the source object index. It copies the source owner/killer link
`DAT_0049ed80` and x/z/y position arrays, sets the object flags byte
`DAT_004452e0[obj]` to 1, zeroes roll, writes scale `0x15555`, installs
behavior `type[+0x28]`, stores the type pointer, copies `type[+0xa8]` to
`DAT_00445ae0` and `type[+0xa0]` to hitpoints `DAT_0046cd80`, and zeroes
`DAT_00492d80` plus countdown `DAT_0049cd80`. The load of `type[+0x30]`
into ECX is dead: ECX is overwritten by `type[+0xa0]` without an intervening
store. The terminal `xchg esi,edi` restores the source object index to EDI
and leaves the new object index in ESI; the purpose of that custom return
convention is inference from the register flow. [BYTES for the dataflow,
INFER for the caller-visible contract]
