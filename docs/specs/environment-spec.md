# Environment & Atmosphere Specification

Environmental rendering and simulation in the Comanche Gold oracle (WC3.EXE):
sky gradient, cloud layer, water, wind, precipitation, lighting/shading, and
celestial objects. Evidence classes: [BYTES] hand-decoded from machine code,
[DECOMP] Ghidra decompilation, [INFER] inference, [OPEN] unresolved.

Cross-references: `voxel-renderer-spec.md` (terrain/sky scanline core),
`compression-spec.md` (LZP1/PCX containers), `flight-model-spec.md` (terrain
probe semantics), `ordnance-effects-spec.md` (land/water explosions),
`render-pipeline.md` (object shading pass).

---

## 1. Mission-header environment fields

The mission header (see `mission-format` docs / `cg-mission::mis.rs`) carries
the environment bindings, in line order:

| Header line | Field | Consumer |
|---|---|---|
| 8 | `Cloud Layer (feet)` | cloud-plane altitude (§3) |
| 9 | `skygradN.pcx ;Sky Palette gradient` | sky-gradient palette carrier (§2) |
| 10 | `Moon-Sun Object` (3DO name or `-`) | celestial body (§7) |
| 11 | `Star Field Data` (`.SKY` name or `-`) | starfield table (§7) |
| - | `Sun Slope` (integer, e.g. 25 or 70) | lighting angle (§6) |
| - | `Gamma`, `Saturation`, RGB adjust fields | palette system (§6) |

Terrain bindings (color/elevation/character maps and the character
displacement/shader/color tables) are the earlier header lines; the terrain
trio packing is specified in `voxel-renderer-spec.md` and
`engine/crates/cg-render/src/terrain.rs`.

---

## 2. Sky gradient

### 2.1 SKYGRAD assets are palette carriers [BYTES]

`SKYGRAD1.PCX`–`SKYGRAD4.PCX` exist in `CGOLD.PFF`/`RESOURCE.PFF`. All four
are nominal 4×4-pixel PCX files (~1933–1937 bytes) whose real payload is the
trailing 768-byte VGA palette:

- SKYGRAD2/3/4 pixel data is uniformly index `0xff` (`c4 ff` RLE runs);
  SKYGRAD1 carries a small varied 16-byte pattern. The pixels are not the
  gradient - decoding them as a 4×4 image is meaningless.
- Palette entries 0–15 are the sky-gradient ramp: a blue ramp, lightest at
  index 0, darkening toward index 15.
- Entry 16 is the horizon/haze color and differs per file, e.g.
  `(227,239,251)`, `(219,239,255)`, `(255,255,255)`, `(219,219,243)`.
- Entries 17–31 are uniformly `(35,35,35)` in all four files.
- The remainder of the palette is largely shared across the four variants
  (~240/256 entries identical). The variants differ chiefly in gradient
  darkness/hue - they are the time-of-day/weather atmosphere variants,
  selected per mission by header line 9, not at runtime.

### 2.2 Gradient application [BYTES]

The mission-load chain (`terrain_load_all` 00457b77) loads the named SKYGRAD
file. `FUN_0042dd81` copies palette entries 0–15 directly into the dynamic
palette system as protected colors (`FUN_00418523`, priority `0xf0000000`).
The sky clear does not perform nearest-color resolution at render time; it
emits literal palette bytes 1–16. Byte 0 is suppressed.

Before terrain and objects, `voxel_sky_depth_clear` (0042de7d) fills the
viewport with depth `0xffffffff` and a packed sky color byte pattern. The sky
color is computed **per scanline** from accumulator `DAT_00429968`, stepped
per row by `DAT_0042cbd0`:

```text
if accumulator > 0xf800:
    accumulator = 0xf800
if accumulator == 0xf800 or (accumulator & 0x800) != 0:
    al = ah = (accumulator >> 12) + 1
else:
    al = (accumulator >> 12) + 1
    ah = al - 1
    if ah == 0: ah = 1
if remaining_scanline_counter & 1: swap al,ah
```

The writer expands the pair into one little-endian dword `[ah,ah,al,al]`.
Thus an even-parity lower-half transition at level `n` writes pixels
`n,n,n+1,n+1`; an odd-parity scanline writes `n+1,n+1,n,n`. Repeating that
dword across the scanline produces the oracle's 2×2 ordered-dither gradient
transition [BYTES]. Saturated accumulators write uniform byte 16.

The row-step/seed chain is byte-decoded in terms of the camera globals but its
projection meaning belongs to the camera/projection specification:

```text
t    = (int32)(((int64)DAT_0042994a * DAT_004e4254) >> 14)
step = -high32((int64)t * DAT_004298fa)                → DAT_0042cbd0
seed = high32((DAT_0042cbbc << 16) * -(step << 15))
       + DAT_0042988e - step*4                         → DAT_00429968
```

`DAT_0042cbd0` is normally negative, so the ramp lightens or darkens downward
according to the camera/projection state. Horizontal clipping uses a
Bresenham-like pair of advance globals (`DAT_0042cb9c/a0/a4`); those patch
slots are part of the camera ray-seed chain.

### 2.3 Sky palette colors and dark-atmosphere class [BYTES]

`FUN_0042dd81` copies SKYGRAD entry 16 verbatim into the primary haze/fog
color `DAT_00415188/89/8a`. It copies entry 0 verbatim into the secondary
haze color `DAT_0041518b/8c/8d`. Entry 16 is a blend target for fog and is not
one of the sixteen sky-clear bytes.

Before inserting the ramp, the loader sums the three raw channel bytes of
entry 0. If the sum is below `0x3d`, byte `DAT_00454d20` is set to `0x3f`;
otherwise it is zero. This is the dark-atmosphere inversion value consumed by
the cloud texel transform, cloud mip bias, and whiteout row selection.

The dynamic palette negotiator can reorder and quantize unprotected colors,
but the protected sky insertion is what makes the fixed bytes 1–16 meaningful.
The complete dynamic palette reduction algorithm remains a palette-system
specification item; environment renderers must treat sky bytes as literal
indices, not as colors nearest-matched into a static `_PAL.PCX` palette.

---

## 3. Cloud layer

### 3.1 Cloud textures [BYTES]

`CLOUDS01.PCX`–`CLOUDS06.PCX` are **not PCX** despite the extension: they are
LZP1-compressed images (magic `4c 5a 50 31`, format in
`compression-spec.md`), each decoding to 512×512 pixels with a per-file
palette. Palettes differ per file - some are grayscale-blue ramps;
`clouds01` begins with magenta-ish (`ff0000ff`-ordered) entries, suggesting
a transparent/index-0 convention or palette-cycling reserve [INFER].

### 3.2 Cloud-plane altitude [DECOMP]

During mission load (`FUN_00436930`; mislabeled "ai_part_load" in older
fn-db entries):

```
DAT_0042cc0c = min((cloud_layer_feet - lowest_elevation_feet) * 0x15555, 0x1fffffff)
DAT_0042cc10 = DAT_0042cc0c << 3
```

`0x15555` is the world-units-per-foot scale (2^19 units per terrain cell
geometry). `DAT_0042cc0c == 0` disables the cloud plane entirely. Byte
`DAT_0042cc20` is set to 2 at mission start and selects the cloud render
quality/mode in `voxel_cloudplane_render` (0042cde1), which has distinct
above-plane and below-plane paths depending on camera altitude versus the
plane.

### 3.3 Compositing order [DECOMP]

`scene_render_compositor` (00457cc1) flips the painter order of cloud plane
versus terrain/objects depending on whether the camera is above or below the
cloud plane - the plane is a translucent layer either in front of or behind
the terrain as seen by the camera.

### 3.4 Cloud texel transform and mip chain [BYTES]

After LZP1 decode, `FUN_0042cc36` transforms every level-0 dword four bytes at
a time:

```text
texel_byte = ((raw_byte >> 2) & 0x3f) ^ DAT_00454d20
```

`DAT_00454d20` is either `0x00` or `0x3f` (§2.3). Cloud texels are therefore
shade-table row selectors in the range 0–63, not palette indices.

`FUN_0042cccf` builds eight downsampled levels. For target mip `m` (1–8),
each output texel is the rounded 2×2 average of the preceding level plus a
small signed bias:

```text
avg = (a + b + c + d + 2) >> 2
bias = ((m - 1) * 3) >> 2
if DAT_00454d20 != 0: bias = -bias
out8 = low8(avg + bias)
if out8 > 0x3f: out8 = 0x3f
```

The comparison is the oracle's unsigned byte comparison. In the negative-bias
dark-atmosphere case, arithmetic that wraps below zero therefore clamps to
`0x3f` rather than to zero. `DAT_0042cc21` is the trailing-zero count of the
square texture width; per-level shift bytes descend from that value by one per
mip.

### 3.5 Cloud translucency and replication [BYTES]

Cloud compositing uses the **primary 64×256 shade table** `DAT_00417a04`,
indexed as `(texel_row << 8) | framebuffer_byte`. It does not use the 64 KiB
palette-pair blend table `DAT_00417a00`. This resolves the former ambiguity
in voxel-renderer-spec §10 item 4.

Mode 2 (the normal high-detail mode) walks scanlines in two-pixel groups. The
inner loop reads the framebuffer byte at the **second** pixel of the group,
blends it with the single cloud texel selected for the group, and replicates
the resulting byte over both pixels. The asymmetric read is observable in the
indexed framebuffer. In the machine-code templates the read/write immediates
are patched with `framebuffer_pitch+1` and `framebuffer_pitch`; relative to
the output group the read is therefore `fb+1` [BYTES].

Mode 4 uses the same structure but reads the third pixel of a four-pixel
group (`pitch+2` versus the write's `pitch`) and replicates one blended byte
over four pixels. `DAT_0042cc20` selects the mode; value 2 is installed by
the normal high-quality initialization paths, while user/display setup can
copy a different saved detail value into it.

Below the cloud plane, texel row `0x20` is an explicit transparency key and
the group is skipped. Above the plane there is no key test: row `0x20` is the
identity row of the primary shade table, so the same write is a visual no-op
while still performing the framebuffer replication write.

Cloud mip selection is scanline-local. After the plane-intersection distance
`u = (cloud_altitude<<3 - camera_altitude<<3) / DAT_00429968` is known, the
oracle computes:

```text
mip = min(u >> (trailing_zero_count(cloud_width) + 4), 8)
```

for nonnegative `u` when `DAT_00429968 > 0`. The per-level texture-address
shift is `trailing_zero_count(cloud_width) - mip`; the complementary texel
packing shift is `0x20` minus that value. This is not the terrain renderer's
mip-quality threshold chain [BYTES]. The exact provenance of
`DAT_00429968` is camera/projection scope.

### 3.6 Whiteout inside the cloud layer [DECOMP]

`scene_render_effects` (00457e2c) computes a whiteout level when the camera
is inside the cloud layer:

```
diff  = |cloudplane_alt - camera_alt|
raw   = 0x38 - (diff >> 0x11)
active only when raw > 0x20; level = min(raw, 0x38) → DAT_00457cc0
```

The dark-atmosphere inversion flag `DAT_00454d20` XORs the active level with
`0x3f` after the `raw > 0x20` gate. `DAT_00457cc0` is reset to zero by
`sun_flare_render` (004580fa) earlier in the same per-frame path, so the
addition into that byte is effectively a fresh current-frame level.
`FUN_00457e85` then applies the whiteout as a **per-pixel shade-table remap
pass over the viewport framebuffer**: the table base `DAT_00417a04` uses the
whiteout level as its high byte, indexed by the existing framebuffer byte,
writing pixel pairs row by row. Whiteout therefore fades the entire rendered
scene toward white as a post-process rather than affecting individual
renderers.

---

## 4. Water

### 4.1 Water is a terrain type encoding, not a separate surface [DECOMP/INFER]

Terrain character/type byte values `>= 0xf0` (lane 1 of the packed terrain
dword) encode the special/water class:

- Flight/contact probes treat `>= 0xf0` cells as special: normal slope and
  ground-contact handling is suppressed, so airframes submerge rather than
  landing on the water surface (flight-model-spec §9.5). These character-byte
  reads use truncating level-0 cell coordinates, unlike the nearest-cell
  direct height probe.
- `FUN_004a863a` (land/water explosion spawn): terrain byte `< 0xf0` selects
  type-2 land explosion, `>= 0xf0` selects type-3 water explosion
  [DECOMP]. `waterexp.wav` is the associated positional sound asset.
- Persistent ground fire (`FUN_004a9cd0`) is only created on land; on water
  the land/water explosion path runs instead.
- Crashed aircraft wrecks persist on land but sink and despawn on water -
  no wreck persistence on water cells (destruction-spec).
- `NANU`/`SHAL` unit plot classes are the shallow-water/watercraft movement
  types [OPEN details].

### 4.2 Water rendering [INFER/OPEN]

No dedicated water-surface renderer, reflection pass, wave animation, or
per-frame water color modulation has been found in the oracle:

- Water areas render through the same voxel terrain pipeline as land; their
  color comes from the terrain color map and the character
  displacement/shader detail texturing. Water appearance (color, texture,
  specular-like brightness) is therefore **authored into the terrain assets**
  and the character detail tables, not produced procedurally.
- No animated palette cycling or texture scroll associated with water types
  has been identified; if wave/ripple animation exists it would have to live
  in the character-shader table application, whose near-field detail
  mechanism is itself undecoded (voxel-renderer-spec §10) [OPEN].
- The type byte does contribute numerically to terrain height probes
  (`(dword >> 8) * 0x20` direct reader - flight-model-spec), so water types
  `>= 0xf0` slightly raise the numeric probe result; at scale 20 this is a
  small fraction (1/4096) of one elevation step and is not an altitude
  semantic.

---

## 5. Wind

### 5.1 Mission-file syntax [BYTES]

The mission `Wind` section contains timeline segments:

```
W,start,stop,heading,speed
```

- `start`/`stop`: mission ticks (observed stop values up to 360000000)
- `heading`: direction units in the 0–255-ish byte range
- `speed`: small integers (observed 4–12)

Multiple `W` lines form an overlapping/sequential timeline.

### 5.2 Wind update [DECOMP]

`wind_update` (00455d09), per mission tick (`DAT_00449b18`):

- Iterates the segment list (count `DAT_00455a24`); segment start/end tick
  arrays at `DAT_00455a28`/`DAT_00455aa8`. If no segment is active, all wind
  state is zeroed. Mission init reset at 00455ced.
- The master RNG `DAT_00449b08` (LFSR: rotate + add `0x1abb09`) drives
  gust randomness.
- Gust strength accumulator `DAT_00455c38` random-walks; gust jitter
  accumulator `DAT_00455c3c += rng & 7`; shifted `>> 5` it indexes the gust
  shape table `DAT_00455c40`, wrapping at `0x9b`.
- Strength update per tick:
  `strength = (gusttable[idx] * speed_factor[segment] + (rng & 0x1f) + prev) >> 1`
  with per-segment speed factors at `DAT_00455ba8` - a leaky integrator
  mixing the gust waveform, noise, and previous strength.
- Wind vector in world units:
  ```
  DAT_00455c2c = -(sin[heading >> 0x17] * strength) >> 32   (x)
  DAT_00455c30 =  (cos[heading >> 0x17] * strength) >> 32    (z)
  ```
  using the shared sine/cosine tables `DAT_004531b0`/`DAT_004533b0`.
- Also derives view-relative jitter byte spreads `DAT_00455cdc`–`DAT_00455ce9`
  (multiples/fractions of `DAT_00455ce9`) used for sensor/camera shake-style
  effects [INFER].

### 5.3 Wind consumers [DECOMP]

- **Aircraft/objects**: `object_update_core` (004a7ec0) adds wind into the
  velocity integration - x velocity `+= DAT_00455c2c`, z velocity adjusted by
  `DAT_00455c30` - so wind physically advects the player helicopter and all
  integrated objects.
- **Precipitation**: `weather_move_snow` (00457a30) advects particles by
  `DAT_00455c2c * 0x80` (x) and `DAT_00455c30 * -0x80` (z) per tick, in
  addition to fall speeds.
- **Fire/smoke particles**: `move_fire_particle_update` (004a8a4f) rises at
  `0x5555`/tick, expands radius by `0xaaa`/tick, and advects horizontally by
  `DAT_00455c2c + 0x1555`. Byte-level inspection suggests both x and z
  displacement use the same ecx value (`DAT_00455c2c + 0x1555`) even though
  `DAT_00455c30` is loaded into eax - a possible oracle quirk or truncated-
  dump artifact [OPEN - verify at byte level].

---

## 6. Weather precipitation

### 6.1 Mission mode and inventory [BYTES]

Mission header line 33 (1-indexed; parser index 32) is copied as a full
dword by mission loader `FUN_00436930` at
00436b9b into `DAT_00436228`. There is no clamping or boolean normalization:

| `DAT_00436228` | Weather |
|---|---|
| exactly 1 | snow |
| exactly 2 | rain |
| any other value | no precipitation movement, culling, or drawing |

Snow and rain are the only precipitation particle types. Fog is not a third
precipitation mode: fog/haze is the atmosphere shade-table system coupled to
terrain/object distance and sky palette entry 16, while cloud whiteout is the
separate whole-screen post-process in §3.6. The mission files do select storm
sky gradients (`stmgrad*.pcx`) for several rain missions, but that sky binding
is independent of the precipitation dword.

The retail `RESOURCE.PFF` mission inventory has five valid snow missions
(`C3M3`, `C3M4`, `C9M4`, `C9M6`, `MP08`), five valid rain missions (`C2M5`,
`C6M4`, `C7M5`, `C8M2`, `C9M2`), and mode zero in the other structurally valid
missions. `C2M9.MIS` and `MP05.MIS` are malformed/short header outliers in the
archive rather than additional weather types.

### 6.2 Allocation, colors, and update cadence [BYTES]

Renderer initialization `00457764` writes particle count `DAT_00457760` from
framebuffer width `DAT_0045188c`: `0x1c0` (448) at width >= 300 and `0xe0`
(224) at width in `[150,300)`. The machine code below width 150 repeatedly
branches back to the 224 assignment; dead trailing bytes contain an unrealized
`0x70` tier. Retail display modes use only the first two counts.

Palette initialization `0045878f` writes fixed RGB probes - pure white
`(255,255,255)` for snow and light blue `(128,128,255)` for rain - then passes
them through mission palette adaptation `0041b4f1` before nearest-matching
into the mission palette. The resulting palette indices are stored in snow
byte `DAT_0045878d` and rain byte `DAT_0045878e`; they are not literal VGA
colors and are not fog-modulated.

The movement hook is called from the object-update half at 00450a07 into
`weather_update` (00457860). Modes other than 1/2 return immediately. Both
handlers advect every active particle each tick as:

```text
x   += DAT_00455c2c << 7
z   -= DAT_00455c30 << 7
alt -= 0x1111    # snow, 00457a30
alt -= 0x3333    # rain, 00457b30
```

`DAT_00455c2c/c30` are the same wind-vector dwords consumed by object
advection. All arithmetic is wrapping dword arithmetic.

### 6.3 Particle storage, spawn RNG, and recycling [BYTES]

Positions are three parallel dword arrays: x at 00456260, z at 00456960, and
altitude at 00457060, with capacity for 448 entries. No warm-up or initial
spawn loop exists; the zero-initialized arrays enter the first visibility pass
as written.

Respawn helper `0045779d` consumes the visual LFSR state `DAT_00455900`,
initialized to `0x5c14de1d` by `FUN_00455917`. Its step is the oracle rol-9
step plus sign-masked `0x1abb09`. The helper draws three successive states,
arithmetic-shifts each right ten, and treats them as x/z/altitude offsets. If
all three offsets lie inside the inclusive box `[-0xffffc,+0xffffc]`, the whole
triple is rejected and three more draws are consumed. Once at least one lane is
strictly outside that box, the offsets are added with dword wrapping to camera
globals `DAT_0041be34/38/3c`. From the initial state the first accepted triple
is x `0x000a6f0e`, z `0x001e1d5c`, altitude `0xfffabed8`, ending state
`0xeafb61f9` before camera addition.

This LFSR is shared visual-effect state, not a weather-private stream: other
oracle visual helpers can consume `DAT_00455900` when active. A byte-exact
implementation must therefore interleave weather respawns with those consumers
at one shared state owner.

Visibility pass `00457895` loops over the active count. For each particle it
first applies horizontal shell tests using `particle.x-camera.x` and
`camera.z-particle.z`. The oracle's pseudoabsolute value is only
`value ^ (value >> 31)` - it omits the subtraction that would form true abs,
so negative magnitudes are one lower than positive mirrors. Failing lanes or
an octagonal sum `major + 5*(minor>>4)` reaching unsigned `0x1ffff8` causes an
immediate respawn and reevaluation. The pass then computes:

```text
x2 = (particle.x - camera.x) * 2
z2 = (camera.z - particle.z) * 2
forward = hi32(cos_yaw*z2) - hi32(sin_yaw*x2)
lateral = (hi32(cos_yaw*x2) + hi32(sin_yaw*z2)) >> 1
```

`forward` must be <= `0x1ffff8` by the oracle's unsigned compare (negative
values reject as large unsigned values), `lateral` must lie within `±forward`,
and `(pseudoabs(particle.alt-camera.alt) >> 2) <= forward`. Any failure
respawns the particle in the same loop iteration. Particles are therefore
kept in a shallow forward octagonal/frustum-like shell around the camera.

### 6.4 Projection, depth occlusion, and pixel shapes [BYTES]

Surviving particles are drawn by `00457970`/`00457a80` through helper
`00438279`, which chains `0042ca84` and polymesh projection `00425aa0`. This
is the exact HUD-style projection chain: horizontal camera deltas are halved
before the high-multiply yaw rotation, then scaled by four; the near plane is
`DAT_0041e778` (`0x44000`); x/y remain in 8.8 fixed point through the KX/KY
division, pitch displacement `DAT_00429936`, and roll shear coefficients
`DAT_0042993a/46`.

The helper tightens the viewport clip so the projected center satisfies
`x+1 < right`, `x > left`, `y+1 < bottom`, and `y-1 > top`. It then forms the
unsigned depth key `(depth*3) * DAT_0042995a >> 32` and draws only when the
u16 depth-buffer word at the center pixel is greater than that key.
Precipitation is therefore occluded by terrain and objects; the single center
sample gates the whole particle.

The ESI value used for particle-size tiers is the visibility-pass `forward`,
not a rescaled z-buffer key. Snow tiers and exact write order are:

| forward depth | snow pixels |
|---|---|
| `<= 0xaaaa8` | blend right, left, one row down, one row up; solid center |
| `<= 0x12aaa6` | one solid center pixel |
| `<= 0x1aaaa4` | one single-blend center pixel |
| larger | one chained double-blend center pixel |

Rain tiers are:

| forward depth | rain pixels |
|---|---|
| `<= 0xffffc` | solid one row down, blended center, blended one row up, blended two rows up |
| `<= 0x1aaaa4` | blended one row down, center, and one row up |
| larger | blended center and one row down |

Blending uses the 64 KiB palette-pair translucency table whose pointer is
`DAT_00417a00`, indexed as `(source << 8) | old_framebuffer_byte`. The far
snow double blend chains the first result as the source lane of the second
lookup against the same original destination byte.

`scene_render_compositor` (00457cc1) calls the precipitation visibility/render
pass at 00457e08 after terrain, cloud-plane, object, and projectile/effect
imagery and before the sun-flare/whiteout screen effects. Precipitation is the
last world-space pass, not a cockpit overlay.

---

## 7. Lighting and shading

### 7.1 Sun slope → lighting angle [DECOMP]

The `Sun Slope` header integer is scaled into the sun-angle global during
mission load (`FUN_00436930`):

```
DAT_00454d29 = sun_slope_value << 0xf
```

`FUN_0045585c` then derives `DAT_0042427c = -convert(DAT_00454d29)`
(via `FUN_00453c63`) - the sun elevation component used by the celestial
projection (§7) - and runs a **terrain self-shadowing propagation pass**
over a 256×256 working grid at `DAT_004291cc`:

- For each of 256 rows, a shadow-height accumulator `uVar6` propagates along
  the row, decaying by `sun_slope_scaled * 4` per cell and clamping at zero;
  where the accumulator exceeds the terrain cell height, the cell is in
  shadow and byte 1 of the working dword is overwritten with the shadow
  magnitude (`uVar6 >> 0x14`); illuminated cells get byte 1 zeroed. Upper
  height bits are preserved.
- This is a one-dimensional horizontal-sweep shadow buffer: terrain casts
  shadows away from the sun azimuth, with the slope controlling shadow
  length/softness. Low sun slopes produce long shadows; high slopes produce
  nearly vertical lighting.
- Output feeds the terrain shading/detail path [INFER - exact downstream
  consumption of the shadow byte in the color pipeline remains undecoded,
  voxel-renderer-spec §10].

### 7.2 Object directional lighting [DECOMP]

Object polygon shading uses the light vector `DAT_00424288/8c/90`:

- Initialized in 00428a73 with a vertical reference (`-0x1000000` through
  the matrix helpers) producing light components with x/z zeroed and y in
  `DAT_0042428c`, then transformed per frame/camera.
- `FUN_00428fb0` computes per-face illumination as the dot product of the
  face normal with the light vector (`>> 0x20` fixed-point multiplies, or
  `pmaddwd` MMX path shifted `>> 0x16`), XORed with the polarity flag
  `DAT_004242ac`; negative results clamp/flip for back-face handling.
- 00425200 builds a normalized light basis: divides the light vector by a
  magnitude estimate `(5/16)(x²+y²-ish) + ... + 1` style Newton refinement
  and stores results in `DAT_00424298/9c/a0`.
- Cockpit panel lighting reuses the same `FUN_00428fb0` dot-product helper.
  `00428a3a` evaluates nine fixed cockpit-surface direction vectors at
  `00428994` into shade-row table `DAT_00428a30`; the `_Z` companion cockpit
  images select among those zones per panel pixel, and the panel compositor
  applies the primary shade table. The exact token format, vectors, and draw
  equation are specified in `mfd-spec.md` [BYTES].

### 7.3 Palette gamma tables and nearest-color match [BYTES]

The interpolation system uses two static 256-entry byte tables already present
in the executable image:

```text
DAT_00415080[x] = round(255 * (x/255)^(5/4))   # gamma → linear light
DAT_00414f80[x] = round(255 * (x/255)^(4/5))   # linear light → gamma
```

`round` here means nearest integer (`floor(value + 0.5)`); those formulas
reproduce every table byte. These tables are fixed renderer constants. They
are not generated from the mission `Gamma` header field.

`FUN_00417620` prepares the final palette for nearest-match lookup by copying
all 256 RGB triples into `DAT_004171a0` with every channel halved (`>> 1`),
then selection-sorting palette entries 1–255 by the green channel while
carrying the original palette index in `DAT_004174a0`. `DAT_004175a0` maps a
halved green value to the first sorted position with that green or greater.

`FUN_00417740` nearest-matches target RGB `DAT_0041518e/8f/90` by expanding
outward in both directions through that green-sorted order. Target channels
are halved. Candidate channel differences index three static squared-error
tables:

```text
red error   = (30 * delta_r_half)^2
green error = (45 * delta_g_half)^2
blue error  = (25 * delta_b_half)^2
```

The scan uses partial-error pruning in red→green→blue accumulation order,
updates only on strictly smaller total error, and exits early on zero error.
The resulting sorted position is translated back through `DAT_004174a0`; the
nearest-match result is returned in `bl`.

### 7.4 Primary and secondary shade tables [BYTES]

`shade_tables_build_primary` (00419b2d) allocates the 16 KiB primary table
`DAT_00417a04` - 64 rows × 256 palette indices, allocation tag `0x73686164`
(`"dahs"`). Row `0x20` is exactly identity. Rows `0x00–0x1f` dim toward
black; rows `0x21–0x3f` fog toward the primary haze color
`DAT_00415188/89/8a` (SKYGRAD entry 16).

For row `r`, define the tint weight:

```text
w = abs(r - 0x20) * 8 - 1       # rows 0..31 use black as tint
```

Equivalently the sequences are `0xff,0xf7,...,7` downward through the dim
half and `7,0xf,...,0xf7` upward through the haze half. Palette index 0 in
each nonidentity row is written as zero. For indices 1–255 and each channel,
`FUN_00418292` computes in gamma-linear space:

```text
tint_linear   = (gamma_linear[tint_channel]   * w)       >> 8
source_linear = (gamma_linear[source_channel] * (255-w)) >> 8
mixed_gamma   = gamma_inverse[(source_linear + tint_linear) & 0xff]
row[index]    = nearest_palette_index(mixed_gamma RGB)
```

The two products are truncated individually before addition. Because the
weights sum to 255, normal colors cannot overflow the byte sum; the machine
code nevertheless keeps only the low byte.

`FUN_0041a5a9` allocates the secondary table `DAT_00417a08` with the same
64×256 shape, allocation tag `0x68617a74` (`"tzah"`). Row `0x20` is identity
and rows `0x21–0x3f` are built by the same formula toward the secondary haze
color `DAT_0041518b/8c/8d` (SKYGRAD entry 0). Rows `0x00–0x1f` are not
populated by the oracle builder. Terrain mip-color baking consumes rows
`0x20 + 2*level` of this secondary table (§7.6).

### 7.5 Palette-pair translucency table [BYTES]

`FUN_00417a0c` allocates the 64 KiB table `DAT_00417a00`, allocation tag
`0x6d697874` (`"txim"`). It is indexed as:

```text
B(source, destination) = table[(source << 8) | destination]
```

The builder iterates only one triangle of the matrix and writes both
orientations. Special cases:

```text
if destination == 0: result = source
if source == 0 or source == destination: result = destination
```

For nontrivial pairs, each endpoint RGB is converted through the gamma-linear
table. Each channel is averaged with the exact carry-rounding idiom:

```text
linear_avg = (linear_source + linear_destination + 1) >> 1
channel    = gamma_inverse[linear_avg]
```

The mixed RGB is then nearest-matched into the palette by `FUN_00417740`
(§7.3). After writing the forward entry, the oracle writes the reversed entry
with endpoint-collapse correction: if the forward blend equals the source,
the reversed entry is the destination; if it equals the destination, the
reversed entry is the source; otherwise the reversed entry is the same blend
result. This makes the table intentionally not a plain independent evaluation
of both orientations.

This table is used by deferred polygon/effect blend classes and by terrain
mip-color construction. It is not used by the cloud plane; clouds use the
primary shade table (§3.5).

### 7.6 Terrain mip-cell construction [BYTES]

Before mip construction, `FUN_004557f0` rewrites the packed level-0 terrain
cells in place. `DAT_00454d59` holds a pointer to dword displacement/detail
entries indexed by terrain byte 1. For each cell, the original low 16 bits
are cleared, the selected displacement dword is added into the packed value,
and byte 1 is then restored. When bit 7 of the post-add byte 1 is clear, the
cell color is first remapped through the primary shade table row given by
that post-add byte; when the low byte of the post-add value is also nonzero,
the shaded color is blended once through the palette-pair table with that low
byte as source. When bit 7 of the post-add byte 1 is set, the shader path is
skipped and the low byte of the post-add value becomes the color directly.
The pass also duplicates the first row
after the end of the map and zeroes the low word of each displacement-table
dword entry. Consequently mip inputs are not the raw mission
elevation/character/color planes; they are packed, displacement-adjusted
dwords.

`FUN_00455393` performs nine mip-generation passes. `FUN_0045506c` builds the
interior of each target mip and `FUN_004551a2` handles edge columns. For an
interior output cell, a 3×3 neighborhood of source packed dwords is compared
as **unsigned dwords** and the maximum dword `M` retained. Because elevation
occupies the upper bits this is primarily a maximum-height reduction, but
character/type and low-byte ties participate in the exact dword ordering.

Color reduction uses only the four upper-left 2×2 source colors plus the low
color byte of `M`. With `c00` the upper-left color, `c01` its right neighbor,
`c10` below it, `c11` the lower-right color, `cm` the low byte of the maximum
dword, and `B` the palette-pair blend table of §7.5:

```text
p0 = B(c01, c00)
p1 = B(c11, c10)
p2 = B(p1, p0)
mixed = B(p2, cm)
row = 0x20 + 2*mip_pass          # mip_pass is 0..8
out_color = secondary_shade[row][mixed]
out_cell  = (M & 0xffffff00) | out_color
```

Thus coarse mips are progressively baked toward SKYGRAD entry 0 through the
secondary haze table; pass 0 uses identity row `0x20`. The upper 24 bits -
including height and byte 1 - come from the single maximum packed dword, not
from independent per-plane maxima. Edge outputs use the separate wraparound
neighborhood path in `FUN_004551a2` rather than the interior 3×3 template.

Mission `Gamma`, `Saturation`, and RGB-adjust header fields feed the broader
palette system at load time; their exact per-field math remains open. They do
not alter the fixed 5/4-power interpolation tables above.

---

## 8. Celestial objects and night

### 8.1 Sun/moon object [DECOMP]

`celestial_objects_load` (00457fa9) reads the mission `Moon-Sun Object`
field:

- `-` means no celestial body.
- Otherwise the named `.3DO` is loaded; the sun flag `DAT_00457fa8` is set
  when the name begins with `S`/`s` (SUN.3DO vs MOON variants) - the flag
  gates the lens-flare path, i.e. only the sun flares.
- `flare.3do` is cross-referenced for the flare ghosts.

### 8.2 Sun rendering and lens flare [DECOMP]

- `sun_render` (00458009): billboard projected only when camera yaw
  (`DAT_0041be4c`) is within `±0x60000000` (angular units) of the sun
  bearing `DAT_00424280` - i.e. the sun is culled unless roughly in the
  forward hemisphere. Scale factor `>> 0x22`.
- `sun_flare_render` (004580fa): same projection window, scale `>> 0x21`;
  when enabled (`DAT_00457fa8 & DAT_00457fa7`), chains 4 lens-flare ghost
  sprites via `FUN_00458526` along the sun-to-screen-center axis [INFER -
  ghost spacing details].
- Vertical position uses `DAT_0042427c` (the negative converted sun slope,
  §7.1) indexed through the sine table - the sun's elevation above the
  horizon is the Sun Slope mission parameter. High sun slopes place the sun
  near the zenith, out of typical view; low slopes place it near the horizon.

### 8.3 Starfield [DECOMP/BYTES]

- `starfield_data_load` (004585d5) loads the mission `Star Field Data` file
  as a raw binary dword table; star count = filesize >> 2, stored in
  `DAT_004585c0`.
- `STARS1.SKY` (400 bytes = 100 stars) and `STARS2.SKY` (1600 bytes = 400
  stars) exist in the PFFs - `.SKY` files **are** the star-field tables, 4
  bytes per star [BYTES].
- `starfield_render` (004585fa): per star, projects by angle (fixed sky-sphere
  directions encoded in the table [INFER - dword layout undecoded, OPEN]),
  applies twinkle from a dedicated LFSR `DAT_004585d1`, and writes 1–5
  blended pixels per star at palette base index `+0x20` - inside the sky
  palette region, so star brightness participates in the same palette/shade
  system as the sky.
- `-` in the header disables the starfield.

### 8.4 Night and time-of-day model [INFER]

There is no explicit night-mode flag or time-of-day clock in the oracle.
Time-of-day atmosphere is **baked per mission** from three independent
bindings:

1. The SKYGRAD variant (§2) - sky brightness/haze palette.
2. Sun Slope (§7) - lighting angle, shadow length, sun elevation.
3. Celestial bindings - SUN vs MOON object, starfield on/off.

"Night" missions are therefore missions authored with a dark SKYGRAD
palette, a moon object, and a populated star field; there is no runtime
transition mechanism [INFER - supported by absence of any clock-driven
repalette or celestial switching in the per-frame path].

---

## 9. Render-pipeline ordering summary [DECOMP]

Per frame, in order:

1. Sky/depth clear (per-scanline gradient fill, depth `0xffffffff`) -
   0042de7d
2. Terrain voxel raycast with the packed-cell mip chain of §7.6
3. Objects/particles (painter-sorted)
4. Cloud plane - before or after terrain per camera altitude versus plane
   (00457cc1 compositor)
5. Celestial billboard + lens flare (sun window test)
6. Starfield (when enabled)
7. Precipitation particles
8. Whiteout post-process remap (inside cloud layer)

Exact interleaving of 5–7 against the cloud plane and HUD is partly
ordering-inferred [INFER].

---

## 10. Open items

1. Weather-mode byte `DAT_00436228` provenance - mission field or trigger.
2. Water surface detail: whether character-shader tables produce any wave
   or ripple animation for `>= 0xf0` types; depends on the undecoded
   near-field detail texture mechanism.
3. Fire-particle wind advection x/z quirk in 004a8a4f - byte-level
   verification of whether z uses `DAT_00455c30` or repeats the x value.
4. Sun-slope → `DAT_0042427c` conversion exact math inside `FUN_00453c63`.
5. Shadow byte (§7.1) downstream consumption in terrain shading.
6. Gamma/saturation/RGB header-field exact palette math within the dynamic
   palette negotiator.
7. Complete dynamic palette reduction/ordering algorithm, including the exact
   mechanism preserving protected sky entries at bytes 1–16.
8. Cloud camera-seed provenance for `DAT_00429968` and the scanline clipping
   patch slots (shared with camera/projection scope).
9. Exact edge-neighborhood transcription of `FUN_004551a2` for terrain mips.
10. Star table dword layout (4 bytes/star: position encoding + magnitude?).
11. Lens-flare ghost spacing/scaling exact formulas in `FUN_00458526`.
