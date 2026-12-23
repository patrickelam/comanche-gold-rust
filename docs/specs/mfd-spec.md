# MFD / cockpit display decode

Byte-level decode status of the cockpit multifunction displays and related
windshield symbology. Confidence tags: [BYTES] byte-verified, [DECOMP]
Ghidra decompile, [MANUAL] external documentation, [INFER] inference.

## Critical structural finding

The F1/F3/F4 cockpit-view handlers and F7/F8 MFD close-up handlers live in
unpartitioned orphan code blocks - the MFD content dispatch is not fully
decompiled. Orphan ranges requiring further byte-level partitioning:

- 004b46f5–004b47c1
- 004b4960–004b4b56
- 004b4d12–004b5852
- 004b58f9–004b6c42

Camera mode table: virtual 0x4b438c–0x4b444b (24 entries × 8 bytes, maps
F-key modes to handler addresses; file offset = virtual − 0x400c00).

## Cockpit artwork pipeline [BYTES]

- FUN_004c0c3d loads four normal/companion artwork pairs through
  FUN_004c0d62. The byte-exact string assignments are: selector 0 =
  `CC_PIT.PCX` / `CC_Z.PCX` into struct `004be5e0`; selector 5 =
  `CC_WIN.PCX` / `CC_WINZ.PCX` into `004be5e4`; selector 6 = `CC_LT.PCX` /
  `CC_LTZ.PCX` into `004be5e8`; selector 7 = `CC_RT.PCX` / `CC_RTZ.PCX` into
  `004be5ec` [BYTES]. The normal image is the one used for viewport marker
  scanning and supplies the panel color index.
- The `_Z` image is **not a zoom or alternate panel variant**. It is a
  per-pixel lighting-zone mask. Loader tail `004c08a8` emits one packed
  two-byte token for every nonzero normal-image pixel: low byte = normal art
  color index, high byte = companion `_Z` zone index. Runs of zero normal
  pixels become skip tokens. Both source images are then freed; there is no
  later normal-versus-`_Z` selection point [BYTES].
- Before drawing a panel, `00428a3a` refreshes the ten-byte lighting-row
  table `DAT_00428a30`. Entry 0 is fixed at `0x20`; entries 1-9 are computed
  from the corresponding nine 3-dword direction vectors at `00428994`
  (rows 0-8) dotted with the orientation-transformed light vector from
  `00428a73`, scaled by the altitude/terrain-dependent terms
  `DAT_00424278/00424274`, clamped, and reduced to primary-shade-table rows
  (maximum 61). In storage order the direction rows are `(0,-0x8000,0)`,
  `(0x8000,0,0)`, `(-0x8000,0,0)`, `(0,0,-0x8000)`, `(0,0,0x8000)`, and the
  four diagonal combinations `(±0x5a7e,0,±0x5a7e)`. Byte inspection of the
  shipped companion images confirms that every `_Z` pixel beneath nonzero
  normal panel art is in the inclusive range 0-9 [BYTES].
- Panel compositor `004c0964`/`004c096e` is an RLE blit over the packed
  tokens. For each opaque token it uses the `_Z` byte to select
  `DAT_00428a30[zone]`, then uses the normal art byte as the color column in
  the 64×256 primary shade table pointed to by `DAT_00417a04`:
  `output = L(shade_row, normal_color)`. Thus cockpit panel lighting is
  dynamic and directional; `_Z` means lighting-zone mask, not zoom [BYTES].
- CC_LT/CC_RT are the left/right cockpit VIEW panel artwork for F3/F4 - not
  auxiliary displays. CC_WIN is the MFD close-up cockpit/window artwork.
- No evidence of small live displays beyond the two MFDs; all other cockpit
  instruments are HMD windshield symbology from the 004b1513 cascade.

## Full Screen Target Window (004b6f40) [DECOMP]

NOT the left MFD - this is the corner thumbnail TADS image in panel-less
views (F2/F3/F4/F6), gated on DAT_0041263c bit 0x80 (menu option, NOT in the
mission-start default mask 0x3b), valid target, player slot, line of sight
(FUN_004506e7).

- Viewport w/8 × h/8 at x0 = w/32, y0 ≈ 0.86h - bottom-left corner.
  Pixel-doubled (blit_pixel_double 004529bf) in low-res.
- Camera positioned at the target object, yaw = atan toward player
  (FUN_00453c63), backed off 3× distance term along view axis, vertical
  offset from target struct +0x94; renders full scene (00457cc1) into the
  inset with reduced projection DAT_00429882 = 0x1c71c700, mip bias scaled
  ×3/8 when narrow. DAT_0042459c = 1 during inset render.
- Decimal caption (itoa 004b07cf, font draw 00413312) below inset - almost
  certainly target range.

## Threat indicator (round radar scope) [DECOMP - implementable now]

- hud_radar_scope_draw 004b137e: ellipse centered x = 7/8·w, y = h/4, radius
  ≈ (w/8·3)>>2 margin-adjusted (≈53px at w=640), vertical aspect scaled.
  Crosshair ticks; smaller inner ellipse flashes on (tick & 0x10) when threat
  byte (&DAT_004aa7a8)[player] set.
- Blip eligibility: object flags byte bit 0x02, excluding type byte +0xac==6
  unless team-visible; datalink filter (&DAT_00460b34)[team] (JSTARS gate).
- Fixed range constant 0xd04a769 world units across scope diameter (octant
  distance approximation max + 5/16·min). Heading-up orientation, ownship
  centered; rotation pair DAT_004b1a64/68 from camera sin/cos.
- Blip shapes: small 2-color plus/diamond pixel clusters, 7×7 crosses at
  width ≥512; type +0xac==6 distinct diamond; flags bit 0x04 single pixel.
- Colors: DAT_004181b4..c5 table indexed by team/player/self/lock state,
  copied by hud_color_state_init 004aee6a. Locked target gets surrounding
  marker in DAT_004181b6.
- Dot color semantics [MANUAL]: blue team mate/human, green friendly, red
  enemy air, yellow enemy ground, orange circle mission target.
- Target-label pass 004ae8db (fn-db mislabels as radar_map_draw): iterates
  6 AI target-memory slots, projects remembered positions, draws id text
  next to blips in clamped clip rects sized (w+0x20)>>6.

## MFD page model [MANUAL - authoritative external]

- Views: F1 forward cockpit, F2 full screen, F3 left cockpit, F4 right
  cockpit, F5 fly-by, F6 external chase, F7 left MFD close-up, F8 right MFD
  close-up, F9–F12 enemy/teammate views; Alt variants SpinCam/Letterbox.
- MFD keys: `<`/`>` zoom monitor out/in, `I` cycle map display detail,
  `D` cycle HMD detail, `H` cycle HMD colors, `M` map help.
- Left MFD: monochrome sensor view after startup; switches to TADS view when
  a target is designated; switches to system-damage display when damage
  taken; returns to TADS on next targeting.
- Right MFD: moving map - contoured terrain from above with threats/mission
  targets/waypoints; zoom levels on `<`/`>`, detail modes on `I`. The renderer
  samples color indices baked into the low bytes of the packed terrain
  mip-pyramid texels rather than reading `<name>_c.pcx` directly; whether the
  pyramid is built from that mission color image remains open.

## Input plumbing [DECOMP]

- player_input_mapper 004acde8: DAT_0041263c bits 0x10/0x20 propagate HMD
  detail/color state into control byte DAT_004acd20 bits 0x40/0x20.
- Keybind setup FUN_004c1bd5: scancode table DAT_004c2380+; F1–F4 scancodes
  0x3b–0x3e; numpad variants selected by DAT_0041263c bit 0x04.

## Implementation guidance

1. Do not reuse 004b6f40 geometry for the left MFD - it is the corner
   thumbnail. Use the marker-scanned viewport tables in this document for
   F1/F3/F4/F7/F8 rectangles.
2. Defensible mapping: left MFD = TADS camera when target locked / sensor
   otherwise / damage page when hit; right MFD = moving map from the packed
   terrain pyramid with threat dots per the byte-decoded colors/shapes, zoom
   `<`/`>`, detail `I`.
3. Priority oracle work: partition the orphan blocks for authoritative
   control-flow recovery of the page shell, damage diagram, and environment
   inputs to cockpit lighting. Do not implement manual MFD page swapping: the
   page-index dwords have no direct writers and are fixed right/left selectors.
   Implement `_Z` companions as lighting-zone masks, not zoom artwork.

## Byte-decoded MFD page system [BYTES]

### Page table and state (cracked)

```
0x4b4d14: dd 004b518c   ; page 0 - moving map (right-MFD style)
0x4b4d18: dd 004b4d24   ; page 1 - sensor/TADS/damage selector (left-MFD style)
0x4b4d1c: dd 0          ; right-MFD page index: fixed map selector
0x4b4d20: dd 1          ; left-MFD page index: fixed sensor/TADS selector
```

Callers: F1 cockpit calls both pages in-panel with slot argument esi=1
(right, page index [0x4b4d1c]) and esi=2 (left, page index [0x4b4d20]),
inside a save/zero/restore of gate global 0x436228. F7 close-up uses page
index [0x4b4d20] (left), F8 uses [0x4b4d1c] (right), both with esi=5. Those
four sites (`004b473e`, `004b47a4`, `004b551d`, `004b552e`) are the only
dword-immediate references to the two page indices in the executable, and
all four are `mov eax,[index]` reads immediately before the indirect page
call. No direct runtime write, increment, or exchange instruction targets
either dword. This is strong byte evidence that they behave as fixed selectors
rather than manually switchable page state; only an undiscovered indirect or
computed write could overturn that conclusion. The left page still changes
internally among sensor/TADS/damage through the selector logic. The
MFD frame counter byte 0x412627 is incremented once per close-up frame and
participates in the color-index selection (cycling highlight).

### Per-slot viewport geometry tables

Indexed by the slot argument esi ×4:

| table | role |
|---|---|
| 0x4c058c | viewport x0; negative (sign bit) disables the slot entirely |
| 0x4c053c | viewport y0 (plus panel-slide offset DAT_004c0958) |
| 0x4c05b4 | viewport width |
| 0x4c0564 | viewport height |

Slot 0 = cockpit forward view, 1/2 = in-panel right/left MFDs, 5 = close-up
fullscreen MFD, 6/7 = side-panel viewports. Helper 004b5b7b writes these
into the render viewport globals 0x41be58/5c/64/68 and the text viewport
globals 0x412540-0x41254c / 0x45185c-78.

### Viewport-table initialization from artwork markers [BYTES]

The initialization is the bitmap scan in `004c0717`/`004c077e`, followed by
resolution scaling in `004c05dc`; it is not hand-coded coordinate data.
`004c0717` invokes `004c077e` three times for each normal artwork image,
with marker byte and table-offset pairs:

```text
marker 0x00 -> pass offset 0
marker 0xff -> pass offset 1
marker 0xfe -> pass offset 2
```

The pass offset is added to the selector `_DAT_004c0538`. Consequently:

```text
CC_PIT scan, selector 0:
    slot 0 = 0x00 forward-view aperture
    slot 1 = 0xff right in-panel MFD aperture
    slot 2 = 0xfe left in-panel MFD aperture

CC_WIN scan, selector 5:
    slot 5 = 0x00 MFD close-up aperture

CC_LT scan, selector 6:
    slot 6 = 0x00 left cockpit-view aperture

CC_RT scan, selector 7:
    slot 7 = 0x00 right cockpit-view aperture
```

The intervening scans also write overlapping slots 8/9 or negative-disabled
sentinels, but the final values above are the ones consumed by the view
handlers. After scanning, `004c0717` walks the bitmap and zeroes every byte
greater than or equal to `0xfe`; the marker/aperture colors therefore become
transparent/black in the composited panel art.

`004c077e` finds the first and last marker byte in row-major order, derives
an initial rectangle, and then scans the middle marker row forward and
backward to expand the horizontal edges. The raw width calculation itself
contains padding terms; the vertical scaler then adds one pixel after scaling.
Treat both as deliberate byte behavior rather than correcting them away. The
scaling byte sequence in `004c05dc` is:

```text
x0 = floor(x0_raw   * screen_width  / source_width)
w  = ceil (w_raw    * screen_width  / source_width)
y0 = floor(y0_raw   * scan_height   / source_height)
h  = ceil (h_raw    * scan_height   / source_height) + 1
```

For the forward cockpit scan only, `scan_height` is
`screen_height + ((screen_height + 0x10) >> 5)`. For the close-up and side
cockpit scans it is just `screen_height`. Horizontal results for slots 1, 2
and 3 are then aligned to four-pixel boundaries: x0 is rounded down to a
multiple of four and the width becomes
`(width + (original_x0 & 3) + 3) & ~3`. Finally slot 0 is forced to
`x0=0`, `y0=0`, `width=screen_width`; its scanned height is retained.
Negative x0 entries are left negative and disable a slot.

The byte-derived table values at the stock 640×480 indexed mode are:

| slot | viewport | x | y | width | height |
|---:|---|---:|---:|---:|---:|
| 0 | forward cockpit world | 0 | 0 | 640 | 379 |
| 1 | right in-panel MFD | 340 | 346 | 152 | 113 |
| 2 | left in-panel MFD | 152 | 347 | 148 | 112 |
| 5 | MFD close-up | 84 | 66 | 472 | 350 |
| 6 | left cockpit-view aperture | 0 | 0 | 641 | 460 |
| 7 | right cockpit-view aperture | 0 | 0 | 641 | 449 |

The slot-6/7 widths are byte-computed values before render clipping and
extend one pixel beyond the nominal right edge; they should not be
"corrected" without oracle evidence. At 320×200 the same scaler gives the
in-panel rectangles `(x=168,y=144,w=76,h=48)` right and
`(x=76,y=144,w=76,h=47)` left, and the close-up rectangle
`(x=42,y=27,w=236,h=147)`.

### Forward-cockpit panel slide `DAT_004c0958` [BYTES]

`DAT_004c0958` is not always zero. Camera dispatcher prologue `004b4538`
clears it at `004b454c` before view dispatch. The forward cockpit handler
`004b5441` then recomputes it every frame and calls compositor entry
`004c096e`, which preserves the value. Other cockpit handlers leave the
dispatcher-cleared zero intact, and close-up compositor entry `004c0964`
also explicitly resets it to zero.

The input is a smoothed copy of player pitch `DAT_00480d80[player]`:

```text
DAT_004b3b44 += (DAT_00480d80[player] - DAT_004b3b44) >> 5   ; arithmetic shift
```

The forward handler then computes, with angles in the oracle's wrapping
`2^32`-per-circle units:

```text
t    = DAT_004b3b44 + 0x0fa4fa40       ; +22 degrees
if sign bit set:      t = 0
if unsigned t > 0x1f49f480: t = 0x1f49f480   ; clamp at +44 degrees
rows = DAT_004c095c + 1                ; (screen_height+0x10)>>5, plus one
product = (t << 3) * rows              ; unsigned 64-bit product
DAT_004c0958 = -high32(product)
```

At 480 pixels high, `rows=16`, so the offset ranges from 0 down to -15 pixels;
neutral pitch gives -7. At 200 pixels high, `rows=7`, so the range is 0 down
to -6. The same signed offset is added to panel-art drawing and to viewport
y origins, keeping the cockpit art and live apertures aligned while the
panel slides with smoothed pitch.

### Page 1 (004b4d24) - sensor/TADS/damage selector

Decision chain per frame:

1. Target link `[tracked*4+0x48ad80]` valid AND line-of-sight helper
   004506e7 passes → **TADS page** (below). Failure of either falls through.
2. No target: if rotor/cockpit-state countdown `DAT_004b3b3c != 0` → tail
   to 004b5ce3 (the fixed-green rotor/cockpit-state instrument). This is
   not damage-driven.
3. Else subsystem health scan: compares per-slot values
   `[edi*4+0x46cd80]` and `[edi*4+0x4aa460/88/b0/d8/500/528]` against
   thresholds 5 (one against 8); if any is at/below threshold → 004b5c1a
   (color-coded severe-damage systems display); all healthy → 004b5c55
   (sensor page).

Render endpoints: 004b5c1a → viewport shrink (~1/8 inset) + call
004b65e0; 004b5ce3 → same viewport math + transformation matrix written
into 0x4b2d6c-0x4b2d98 + call 004b3460 (the rotor/cockpit-state vector
instrument - matrix entries are scale terms built from
`[edi*4+0x4aa398]`, the rotor output channel); 004b5c55 → sensor feed:
when the viewport is narrow (2×width ≤ screen width) call 004b6e5f,
otherwise (fullscreen close-up) render the live scene 00457cc1 directly
into the MFD viewport with inset-render flag byte 0x42459c = 1 and
pixel-doubling 004529bf.

**Sensor feed 004b6e5f** [BYTES]: a nearest-neighbor downscale copy of the
already-rendered main framebuffer into the MFD rectangle, each source
pixel translated through the byte lookup table at [0x451840] - the
monochrome (green FLIR-style) palette mapping. So the left-MFD sensor
view is literally a recolored small copy of the pilot's own view, not a
separate rendering.

**TADS render (inside 004b4d24, 0x4b4dbd-0x4b518b)**: saves all camera /
viewport / projection globals; viewport = MFD slot rect; ownship hidden
(DAT_00449af4 = player object); camera x/z = target position, camera y =
target y + type-record +0x94 offset; yaw = atan2 toward the player
(helper 00453bb4) with EAX=`player_z-target_z` and ECX=`player_x-target_x`;
pitch uses helper 00453c63 with EAX=the horizontal octant distance left in
ECX by the bearing helper and ECX=`target_center_y-player_y`; roll 0. The
rotation coefficients are built in roll/yaw/pitch order by 00425a60, the
vector `(x=0,y=3·[target*4+0x445ae0],z=0)` is transformed by 004258d5, and
the outputs are added directly to camera x/z/y. At zero roll this is
`x += 3r·cos(pitch)·sin(yaw)`, `z += 3r·cos(pitch)·cos(yaw)`, and
`y += -3r·sin(pitch)`. This is consistent with the object culler's camera
depth form `-dz·cos(yaw)-dx·sin(yaw)`: yaw zero looks along negative z.
Zoom scalar DAT_00429882 forced to 0x1c71c700 and
mip bias adjusted ×3/8 when narrow; scene render + effects with byte
0x42459c = 1; pixel-doubling 004529bf in low-res; then the text layer.
The type-record display name at type+0xb8 is drawn first (for player-slot
objects < 10 a player-name path via 004cf8b2 replaces it). The second row
uses the caption template at 004b3ba2, initially `XXX - 0000 ft`. The type
class byte +0xac selects a fixed four-byte string embedded at 004b3bb0 -
not a pointer table - and its dword is ORed with 0x20000000 before being
copied over the template prefix: 0=`XXX`, 1=`TRK`, 2=`WNG`, 3=`AIR`,
4=`GUN`, 5=`MSL`, 6=`PAD`. Range is the horizontal octant distance left by
the bearing helper, clamped to zero after subtracting first the target
radius and then the tracked/player radius, then converted exactly as
`high32_unsigned(0x18006 * distance)` and written as four decimal digits by
itoa 004b07cf. Both rows use font 00413312 in color table entries
0x4124fc indexed by the cycling counter. All globals restored on exit.

### Combined angle/distance helper 00453c63 [BYTES]

The helper consumes two pre-halved signed dword inputs in EAX/ECX, forms the
sign-xor pseudoabs pair, and composes an octant angle through the eight XOR
base values at 00453cfc. Its 1025-entry ratio table at 00453d1c is not
copied into the clean-room source: every shipped entry is exactly
`floor((atan(index/1024)/(2π))·2^32·0.9999998962807315)`, so the curve can be
evaluated directly at the byte-computed integer ratio index. The ECX-side
magnitude returned with the angle is restored to the original input scale as
`2·(major_half + 5·(minor_half>>4))`. This is the octant distance reused for
TADS pitch and caption range.

### Page 0 (004b518c) - moving map

Small wrapper: viewport setup into the slot rect, color-index selection,
then camera position := player position with height <<3 stored at
0x41be48, camera yaw into 0x41be4c, screen width into 0x41be60, call
**004b1a7d (the map renderer)**, restore camera globals.

**Map renderer 004b1a7d** [BYTES]:

- Zoom: per-player scalar `[player*4+0x4aa2f8]`, initialized to
  `0x063ffe70` at 004aa834. The control-byte zoom bits in
  `[player*8+0x46ed85]` are consumed at 004ab89a: bit `0x04` performs
  `zoom += zoom >> 6` clamped at `0x13caa5b8`; bit `0x02` performs
  `zoom -= zoom >> 6` and rejects a result below `0x0063ffe7`. The
  shipped keyboard mapper puts bit `0x04` on comma/`<` and bit `0x02` on
  period/`>`, so the scalar is a zoom-out extent, not a magnification.
  The renderer unsigned-divides it by viewport width into
  world-units-per-pixel 0x4b1a6c, shifts that quotient left five into
  0x41be30, and uses `zoom + (zoom >> 4)` as the object/waypoint culling
  margin at 0x4b1a60. The scalar is approximately the world half-span
  covered by the viewport because the object projection chain carries an
  additional high-half multiplication.
- Detail mode: per-slot byte `[slot*8+0x46ed85]` bits 0x18 >>3 → detail
  0-2 stored at 0x4b1a7c (the `I` key cycles this byte). Dispatch:
  detail 0 → 0041c470, detail 1 → 0041c610, detail 2 → 0041bea0 - three
  variants of the same affine terrain blitter (different sampling cost).
- Orientation: rotation pair DAT_004b1a64/68 = camera sin/cos
  0x4298ea/ee × zoom scale - **heading-up**, ownship centered (confirms
  the earlier radar-scope note; both share the rotation pair).
- **Terrain source - colormap finding**: 0041bea0 picks a mip level by
  zoom: `(scale>>0x17)+1`, bsr capped at 9, indexed into the pointer
  table at 0x4291c4 - the SAME base as the heightfield pointer. The
  terrain data is a mip pyramid of dword texels (x-index stride 4 bytes:
  masks 0xffc/0x3ff000 in the height sampling code): the texel low byte
  is the map color index (`mov al,[eax*4+mipbase]` → framebuffer), the
  upper bytes hold height (death-cam collision zeroes the low byte and
  shifts >>3). The moving map therefore does NOT read the mission
  `_c.pcx` directly at render time; the top-down color is baked into the
  low bytes of the terrain pyramid texels (wherever the pyramid is
  built - plausibly from `_c.pcx` at mission load, still unverified).
  Inner loop is a scanline affine sampler stepped by the rotated zoom
  vector - classic 1998 software texture mapping, with variant inner
  loops selected through the pointer data at 0x41c00b-0x41c02a.
- Layered passes after the terrain blit: 004b2068 (base map blit),
  004b1f2a if byte 0x412643 bit 0x01 (optional overlay - contours/grid?),
  004b1e19 (waypoint/mission-object pass), 004b25fd if per-slot byte
  `[slot*8+0x46ed87]` bit 0x40, then the object-blip pass 004b1baa and
  004b2729 (frame/caption pass).
- Blip pass 004b1baa: iterates all 2048 object slots; eligibility flags
  byte obj+0x4452e0 & 0xe0; culls |dx|,|dz| against the zoom half-extent;
  rotates offsets by the 0x4b1a64/68 pair, scale-multiply by [0x4e4258]
  (reciprocal zoom constant), centers and clips to the viewport. Colors
  from the DAT_004181b4-c2 table: bit 0x20 → 0x4181b8, bits 0x20+0x40 →
  0x4181b6, mission target `[0x42e1cc]` and player slots < 10 → 0x4181ba,
  self → 0x4181b4. Velocity vectors are drawn first (velocity <<7 rotated,
  line draw 00452240 in color 0x4181c2). If the object's target link at
  `[object*4+0x48ad80]` equals the player slot, the line start remains at
  the object and its endpoint is replaced with the map center, producing a
  threat line toward ownship in 0x4181be - this is not the player's current
  target marker. Datalink/JSTARS-gated objects (team byte obj+0x46b580
  indexed into 0x460b34) get a square outline 00451ea9 in 0x4181bf sized
  from the active font cell height. Objects with a valid type record draw
  one centered font glyph: byte type+0xac plus one is stored as the
  one-character string at 0x4b1ba8 and passed to FONTMGR 00413312. The
  object/waypoint text coordinate is `screen_y - cell_height +
  baseline_offset`; horizontal mode 1 subtracts half the measured advance.
- Waypoint pass 004b1e19: iterates byte count 0x460790, reads x/z arrays
  0x45ffb0/0x460330, uses the same wrapping signed deltas, culling,
  reciprocal rotation, and inclusive viewport clipping. Color is 0x4181c1
  for the active route cursor `[player*4+0x4aa320]` and 0x4181c4 for all
  inactive waypoints. The glyph is `(index & 0x0f) + 0x10`.
- Route pass 004b2068: with at least one waypoint it projects the active
  waypoint and draws active→ownship in 0x4181c2. With at least two it
  additionally draws active→next, wrapping the next index at the count.
  It does not draw the whole remaining route chain.

### Decode-quality notes / remaining blocked items

- All of the above is linear-sweep byte decode, with selected hot paths
  cross-checked through capstone. Instruction boundaries are verified by branch-target
  consistency in the hot paths, but Ghidra partitioning of the orphans is the
  authoritative control-flow check: run create_functions.java on 004b46f5,
  004b475b, 004b4960, 004b4a7c, 004b4ac8, 004b4b14, 004b4d24, 004b518c,
  004b5281, 004b5361, 004b5441, 004b5556, 004b5593, 004b55cd, 004b5602,
  004b58f9, 004b5a94, 004b5b7b, 004b5c1a, 004b5c55, 004b5ce3, 004b65e0,
  004b68e8, 004b6aa0, 004b6c81, 004b6cc9, 004b6d00, 004b6e5f, 004b1a7d,
  004b1baa, 004b2068, 004b1e19, 004b1f2a, 004b25fd, 004b2729, 004b3460,
  0041bea0, 0041c470, 0041c610.
- The pointer table at 004b5da4 (entries into 004b5e60-004b6508) plus the
  small dword pairs after it (values 0xc1-0x15c - pixel coordinate pairs)
  belong to the damage/systems diagram pages; not yet decoded.
- Not yet located: the terrain-pyramid construction (the `_c.pcx` question).
  The launcher/projectile link array 0x49ed80 is decoded in
  `guided-weapons-spec.md`; missile spawn stores the missile index in the
  launcher's entry and the launcher index in the missile's entry. The MFD
  page indices have no direct writers in the executable and behave as fixed
  selectors.
- The viewport marker scan always uses the normal artwork image. The `_Z`
  companion is a lighting-zone mask packed into the panel token stream at load
  time; no normal-versus-`_Z` artwork selection exists.

