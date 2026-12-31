# HUD geometry byte decode

Byte-level decode of the cockpit/HMD geometry routines. Confidence tags:
**[BYTES]** direct instruction/data-byte decode, **[DECOMP]** Ghidra decompile,
**[INFER]** inference, **[OPEN]** unresolved.

Primary oracle routines: `004b0800`, `004b0c4c`, `004b16cc`, `004af313`,
`004b1205`, and `004b18d6`, supplemented by byte disassembly of the preceding
fixed-reference routine `004afa16` and dispatcher `004b1513`. Ghidra's
control-flow reconstruction is unreliable in these handwritten register-call
routines; the constants below were checked against the executable bytes.

## 1. Shared screen geometry and primitive semantics [BYTES]

The vector primitive rectangle registers are:

| global | meaning |
|---|---|
| `DAT_0045185c` | left / first x |
| `DAT_00451860` | top / first y |
| `DAT_00451864` | right / second x |
| `DAT_00451868` | bottom / second y |

Horizontal and vertical line helpers normalize reversed endpoints and plot both
endpoints inclusively. Rectangles therefore include their edge pixels.

`00452094` is a full one-pixel rectangle outline: top and bottom horizontal
edges plus left and right vertical edges.

`004520ee` is **not** a filled inset rectangle and not a conventional double
box. It is an eight-segment corner-bracket rectangle. For positive width
`W = right-left` and height `H = bottom-top`, each arm length is `W>>2` or
`H>>2`, endpoints inclusive:

- top edge: `left .. left+(W>>2)` and `right-(W>>2) .. right`;
- bottom edge: same x intervals;
- left edge: `top .. top+(H>>2)` and `bottom-(H>>2) .. bottom`;
- right edge: same y intervals.

The quarter lengths use signed arithmetic shifts in the original. This routine
is a corner-bracket primitive, not an inset or double frame.

`004520c1` is the same full rectangle outline as `00452094`, but drawn with
dotted horizontal/vertical line primitives.

`00452240` is the general clipped line primitive and draws arbitrary diagonal
or vertical lines.

### 1.1 Velocity-vector landing-support symbology [DECOMP + BYTES]

`004aeec2` is the velocity-vector/landing-support widget. Its fixed origin is:

```text
center_x = framebuffer_stride >> 1
center_y = framebuffer_height - (framebuffer_height >> 2)   ; 3/4 height
```

Velocity deflection uses the aircraft horizontal velocity components rotated
by object yaw, clamped to ±0x1afb8 on each axis, then multiplied by the
framebuffer stride shifted left 12 and kept as the high 32 bits. Positive
longitudinal deflection moves down-screen. The moving terminator rectangle has
half-size `(stride + 0x80) >> 8` horizontally and `(height + 0x80) >> 8`
vertically.

The landing pass is gated by aircraft control byte 6 bit `0x40` - the
hover-hold assist bit - and by per-aircraft byte `DAT_004aa7b2[obj]`. That
byte is zeroed before each object-contact scan and is written only when the
scan hits a landable victim while the helicopter gear underside is strictly
above victim type `+0x9c`; the same branch requires the hover-hold bit and a
positive `type+0x90-0x3ffff` denominator. Once the underside reaches the deck
and the seating branch runs, the byte remains zero, so the circle disappears
on contact. When active, the widget first draws a dotted reference rectangle
about the fixed origin with half-extents:

```text
reference_half_x = DAT_0045188c >> 4
reference_half_y = DAT_00451894 >> 4
```

`DAT_0045188c` is the framebuffer row pitch and `DAT_00451894` is the width-like
scaler used by the HUD geometry; in the normal indexed 8-bit modes both equal
the pixel width. In particular, the reference rectangle's vertical half-size is
not derived from logical screen height `DAT_00451890`.

The scan also stores two landing facts per aircraft:

| global | meaning |
|---|---|
| `DAT_004aa780[obj*4]` | octagonal horizontal distance to the support centre |
| `DAT_004aa758[obj*4]` | victim type+0x90 horizontal radius minus 0x3ffff |

If the denominator is nonzero, the ellipse radius is the unsigned integer
division:

```text
radius_x = ((stride >> 4) * horizontal_distance)
           / (type_horizontal_radius - 0x3ffff)
```

`004ad730` draws the ellipse only when `radius_x > 3`. At the inset edge of
the landable region the ratio is near the dotted rectangle's half-width; as
the helicopter moves toward the support centre the numerator falls and the
circle shrinks toward a point. This is a proximity/centering cue, not a
terrain-clearance or descent-rate cue.

`004ad730` is the shared four-symmetric midpoint-ellipse primitive. Its input
radius is horizontal. The vertical radius is scaled by the display aspect
`DAT_004e4258`, a 16.16 value computed as `(screen_height << 18) /
(screen_width * 3)`; for the stock 4:3 modes this is 54613, about 0.8333.

The outer hover-hold gate also draws four fixed reference ticks whether or not
`aa7b2` is active. Their offsets are `(DAT_0045188c + 0x20) >> 6`
horizontally and `(DAT_00451894 + 0x20) >> 6` vertically from the same fixed
origin. Each is emitted through the two-pixel-wide vertical-line helper with
identical top and bottom coordinates, producing a one-pixel-tall, two-pixel-
wide horizontal footprint at the left/right and upper/lower positions.

### 1.2 World-anchored HUD projection `0042ca84`/`00425aa0` [BYTES]

The projection used by TD boxes, waypoint stakes, memory markers, and weapon
steering symbols is a distinct fixed-point chain from the ordnance helper.
`0042ca84` expects the target triple in `0042ca60/64/68` and the camera triple
in `0041be34/38/3c`:

```text
dx = sar32(camera_x - target_x, 1)
dz = sar32(camera_z - target_z, 1)
lateral = (hi32(sin_yaw * dz) - hi32(cos_yaw * dx)) * 4
depth   = (hi32(cos_yaw * dz) + hi32(sin_yaw * dx)) * 4
vertical = target_alt - camera_alt          ; not halved
```

All arithmetic is wrapping 32-bit until the perspective divide. The trig
values are the interpolating oracle sine/cosine pair at amplitude essentially
2^31, and each `hi32` is the high dword of a signed 32×32 product.

`00425aa0` rejects signed depth below `DAT_0041e778` (`0x44000`). It then
divides the full signed 64-bit products by depth:

```text
xraw = (KX * lateral) / depth
yr   = (KY * vertical) / depth
xshear_operand = wrapping_i32(xraw) * 8        ; wrapping 32-bit
ybase = yr + DAT_00429936 + hi32(DAT_0042993a * xshear_operand)
yshear_operand = wrapping_i32(ybase) * 8       ; wrapping 32-bit
screen_x8 = DAT_00424474 + xraw - hi32(DAT_00429946 * yshear_operand)
screen_y8 = DAT_00424478 + ybase
```

`DAT_00429936` is the additive pitch displacement in 8.8 screen rows and is
part of every world-anchored HUD projection. Omitting it leaves designators
too high in the forward cockpit. The screen-center globals are composed during
viewport setup as:

```text
DAT_00424474 = (viewport_x << 8) + (viewport_w << 7) + sar32(DAT_0042992e, 8)
DAT_00424478 = (viewport_y << 8) + (viewport_h << 7)
```

Thus an odd viewport height has a half-row center in 8.8. Consumers shift the
final screen coordinates right by eight only after all point, pitch, and roll
terms have been added. In the ordinary forward viewport `viewport_x`,
`viewport_y`, and `DAT_0042992e` are zero.

## 2. `004b0800`: weapon-specific projected sight geometry [BYTES]

`004b0800` first clears `DAT_004aee18`, then dispatches on
`object_control_byte DAT_0046ed87[player*8] & 7`. This low three-bit value is
the same weapon/equipment state used by the weapon-status renderer:

| state | weapon/status meaning | `004b0800` drawing |
|---:|---|---|
| 0 | cannon | projected small rectangle with three external ticks |
| 1 | rockets | projected I-beam steering cue (the moving half of the two-piece rocket reticle) |
| 2 | Stingers | envelope test only; no shape |
| 3 | Hellfires | projected dotted engagement rectangle and conditional thick bar |
| 4 | artillery | no shape |
| 5 | team handoff | no shape |
| 6 | GPS Hellfires | no shape |
| 7 | unused/unknown | no shape |

States 0–3 can set `DAT_004aee18 = 1`. This is a weapon/envelope or steadiness
flag consumed by `004b16cc`; it is not by itself target visibility.

The cannon and rocket shapes in this routine are produced by projecting a
direction/point through the 3D transform pipeline (`00425a60`, `004258d5`,
`0042ca84`) and are therefore camera/attitude positioned. They are not fixed
screen-center sprites. That common projection uses an orienting vector, a
`-0x1000000` longitudinal offset, camera position addition, and the
perspective projection helper. The Hellfire rectangle is different: it consumes
the already projected fixed-reference center left by `004afa16`.

The cockpit dispatcher invokes `004afa16` before `004b0800`. For rockets the
visible reticle is the combination of those two passes: `004afa16` draws the
fixed airframe/boresight reference, while state 1 of `004b0800` draws the
fire-control-driven I-beam. The I-beam is the piece that drops or rises with
the rocket elevation solution; the fixed reference does not consume the rocket
servo. Exact `004afa16` geometry is in §2.5.

### 2.1 Envelope tests

The byte-exact comparisons are:

#### State 0, cannon

```text
-0x1fffffe0 <  DAT_0047cd80[player] < 0x0e38e380   ; strict
-0x1fffffe0 <  DAT_0047ad80[player] < 0x1fffffe0   ; strict
abs(DAT_0047cd80[player] - DAT_00478d80[player]) <= 0x5b05b0
abs(DAT_0047ad80[player] - DAT_00472d80[player]) <= 0x5b05b0
```

The first two comparisons are strict because the branches use `jge`/`jle`; the
difference tests are inclusive because they use `jg`/`jl` for rejection.

The projection input then uses:

```text
eax = DAT_00478d80[player] + DAT_00480d80[player] - 0xb60b60
ecx = DAT_00472d80[player] + DAT_0047ed80[player]
ebx = 0
```

The exact axis attribution of these three rotation/rate triples remains part of
the flight-model decode; the memory operands and constants above are exact.

#### State 1, rockets

```text
-0x0aaaaaa0 < incoming_eax < 0x0aaaaaa0             ; strict
abs(DAT_00476d80[player] - DAT_00474d80[player]) <= 0xb60b60
abs(DAT_0047ad80[player]) <= 0x16c16c0
```

`incoming_eax` is live across the branch and is not initialized inside
`004b0800`. Byte tracing through the cockpit dispatcher resolves its producer:
immediately before `call 004b0800`, dispatcher bytes
`004b15d0..004b15da` load eax with widget number 2 and call color helper
`004b187f`. Both return paths of `004b187f` leave the selected primary HUD pen
byte in eax (one path zeroes the upper bits first; the other entered with a
small zero-extended widget number). Thus the first rocket envelope comparison
is a vestigial register reuse test against a color byte, not a flight-model
attitude/rate comparison. Since the byte is in `0..=255`, it always satisfies
the signed ±`0x0aaaaaa0` interval in normal execution. The projection input is:

```text
eax = DAT_00480d80[player] + DAT_00476d80[player]
ecx = DAT_0047ed80[player]
ebx = 0
```

#### State 2, Stingers

```text
abs(DAT_0047cd80[player]) <= 0x0e38e380
abs(DAT_0047ad80[player]) <= 0x0e38e380
```

No shape is drawn.

#### State 3, Hellfires

```text
abs(DAT_0047cd80[player]) <= 0x093e93e0
abs(DAT_0047ad80[player]) <= 0x105b05a0
```

### 2.2 Cannon sight, state 0 [BYTES]

Let `(sx, sy)` be the successfully projected point (`DAT_0042ca78>>8`,
`DAT_0042ca7c>>8`). Define:

```text
hx = (screen_width  + 0x40) >> 7
hy = (screen_height + 0x40) >> 7
left   = sx - hx
right  = sx + hx
top    = sy - hy
bottom = sy + hy
```

At 640×480: `hx=5`, `hy=4`, giving an inclusive 11×9 rectangle.

Draw order:

1. full rectangle outline in the primary HUD color `DAT_004aee55`;
2. horizontal left tick at `y=(top+bottom)>>1`, spanning
   `left-half_width .. left`, where `half_width=(right-left)>>1`;
3. horizontal right tick at the same y, spanning
   `right .. right+half_width`;
4. vertical upward tick at `x=(left+right)>>1`, spanning
   `top-half_height .. top`, where `half_height=(bottom-top)>>1`.

There is no downward vertical tick and no center pixel. At 640×480 the
horizontal ticks extend five pixels outward and the vertical tick extends four
pixels upward from the box edge.

### 2.3 Rocket steering cue, state 1 [BYTES]

```text
hx = (screen_width  + 0x40) >> 7
hy = (screen_height + 0x20) >> 6
left/right/top/bottom = projected_center ± hx/hy
```

At 640×480: `hx=5`, `hy=8`.

The shape is exactly an I-beam:

1. horizontal line across the full width at `top`;
2. horizontal line across the full width at `bottom`;
3. vertical line at `x=(left+right)>>1` from `top` to `bottom`.

All lines use primary color `DAT_004aee55` and inclusive endpoints.

The envelope writes `DAT_004aee18` but does not gate the I-beam: even when a
comparison fails, control falls through to the same projection and drawing
bytes. Target-lock state is not read in this routine. With no valid target the
fire-control command is zero, so the servo chases back to zero and the I-beam
rejoins the fixed reference; while the servo is still transitioning after lock
loss the I-beam continues to draw at its current offset.

There is no horizontal rocket convergence input. The yaw operand is exactly
`DAT_0047ed80[player]`; only pitch receives `DAT_00476d80`. Because the
projected reference vector has fixed length, changing pitch also scales its
horizontal reach by the pitch cosine. That small geometric shortening is not a
horizontal fire-control channel.

### 2.4 Hellfire engagement rectangle, state 3 [BYTES]

The dotted rectangle is drawn only when:

```text
DAT_00429882 > 0x20b60b40     ; unsigned comparison
```

`DAT_00429882` is the optical zoom/projection scalar documented in
`camera-system-spec.md`, not target range. The rectangle path reads no target
position or target distance; target-lock state appears only in the later
side-bar gates below. Consequently the dotted rectangle is drawn whether or
not a target is locked, subject to the scalar gate.

Its center is `(DAT_004aedb4, DAT_004aedb8)`. Those coordinates are written by
the preceding attitude/boresight projection in `004afa16`, so the rectangle is
anchored to the projected aircraft/boresight reference rather than to the
locked-target position.

Define the 32.32-ish ratio:

```text
q = floor((0x20b60b40 << 32) / DAT_00429882)
S = high32(q * screen_width)
```

Then:

```text
hx = S >> 1
hy = bits16..47 of signed((S >> 2) * DAT_004e4258)
left   = center_x - hx
right  = left + 2*hx
top    = center_y - hy
bottom = top  + 2*hy
```

`DAT_004e4258` is initialized to `0x00010000`, so with that aspect value
`hy = S>>2` in the ordinary positive range. The rectangle outline is dotted
(`004520c1`) in primary color.

After the dotted rectangle, a thick vertical bar may be drawn at `x=right` in
primary color. The byte-tested gates are:

```text
missile = DAT_0049ed80[player]
(DAT_004452e0[missile] & 1) != 0
((DAT_0043d2e0[missile] - 0x42e204) >> 8) == 6
DAT_0048ad80[player] >= 0
```

The bar length calculation is:

```text
height = bottom - top
denominator = 2 * DAT_00484d80[missile]
numerator   = DAT_00474d80[missile] - 1

if numerator < denominator:
    ratio = floor((numerator << 32) / denominator)
    bar_length = high32(ratio * height)
else:
    bar_length = height

bar_top = bottom - bar_length
```

The line runs from `bar_top` through `bottom`, is 3 pixels thick when
`screen_width < 600`, and 5 pixels thick otherwise. `DAT_0049ed80[player]` is
the launcher-side back-link to the in-flight missile written at missile spawn;
`DAT_0049ed80[missile]` remains the missile-to-launcher owner link. For the
missile object, `DAT_00474d80` is the current slant range to the target,
recomputed by the guidance solution, and `DAT_00484d80` is half the initial
launch-time range metric computed by the spawn code. Therefore
`2*DAT_00484d80` reconstructs that initial range and the bar is a
range-to-go fraction of the original launch solution, not a direct timer. The
initial metric is not exactly the same quantity as the later slant-range
updates: at spawn its vertical term is measured from the launcher rather than
from the target. See `guided-weapons-spec.md` for the exact spawn/guidance
writes.

### 2.5 Fixed boresight reference, `004afa16` [BYTES]

`004afa16` is the fixed reference pass immediately preceding the weapon sight
in cockpit dispatcher `004b1513`. Its orientation input bytes are:

```text
ecx = DAT_0047ed80[player]       ; airframe yaw
eax = DAT_00480d80[player]       ; airframe pitch
ebx = 0                          ; roll
```

It rotates the same `(x,z,y) = (0,-0x1000000,0)` reference vector, adds camera
position `DAT_0041be34/38/3c`, and calls the perspective projector. On
success the projected center is stored as:

```text
DAT_004aedb4 = DAT_0042ca78 >> 8   ; center x
DAT_004aedb8 = DAT_0042ca7c >> 8   ; center y
```

No weapon servo is included. Define:

```text
inner_gap     = (screen_width  >> 8) + 1
outward_arm   = (screen_width  >> 6) + 1
downward_tick = (screen_height >> 7) + 1
```

The exact shape at center `(cx,cy)` is:

1. left horizontal arm at `y=cy`, spanning
   `cx-inner_gap-outward_arm .. cx-inner_gap`;
2. left vertical tick at `x=cx-inner_gap`, spanning
   `cy .. cy+downward_tick`;
3. right horizontal arm at `y=cy`, spanning
   `cx+inner_gap .. cx+inner_gap+outward_arm`;
4. right vertical tick at `x=cx+inner_gap`, spanning
   `cy .. cy+downward_tick`.

All endpoints are inclusive and all lines use primary color `DAT_004aee55`.
There is no center pixel, no horizontal segment across the center gap, and no
upward tick. At 640×480 the constants are `inner_gap=3`, `outward_arm=11`,
and `downward_tick=4`; at 320×200 they are `2`, `6`, and `2`.

The word "fixed" means fixed with respect to weapon fire control: this pass
uses airframe pitch/yaw only. It is still a projected world reference rather
than a hard-coded screen-center sprite. For rockets it forms the stationary
reference against which the servo-driven I-beam of §2.3 visibly drops or
rises.

### 2.6 Beam-rider designator cue, clean-room extension

The beam-riding ATGM uses the same fixed boresight reference plus a separate
moving designator pipper. The pipper is a downward-pointing V whose arms sit
at roughly fifty degrees from horizontal. Its two arms stop short of the
lower apex so the exact beam point remains visually open. The apex pixel is
the tiered magnetism cue: it is plotted in the secondary colour while the
outer magnetism cone only leans the beam in weakly, and in the primary
colour once the inner snap cone has placed the beam exactly on the target.

The pipper's world projection uses the same longitudinal reference-vector
family as the other weapon sights, but its orientation is airframe attitude
plus the two virtual beam-designator servo lanes. It never projects a target
object position directly. With no assistance the servo lanes return to zero
and the pipper rejoins the fixed boresight reference.

When a beam-riding aircraft has the missile class selected and a live direct
lock is available, a dotted octagonal aperture is drawn around the fixed
boresight center. The aperture represents the ±5.0° raw-boresight inner snap
cone: its full angular width is 10.0°, scaled through the same optical
projection-scalar relationship as the Hellfire engagement rectangle. The
wider ±7.0° outer magnetism cone is not drawn; its onset is communicated by
the pipper leaning in and the secondary-coloured apex pixel instead. The
octagon is centered on the raw boresight rather than on the displaced pipper
because the capture test itself is measured from raw airframe attitude.
Without a live direct lock the aperture is hidden, while the centered pipper
still communicates that the weapon remains manually beam-guided.

This extension replaces only the beam-riding aircraft's Hellfire-state sight.
Stock Hellfire aircraft retain the dotted engagement rectangle and range bar
of §2.4 unchanged.

## 3. `004b0c4c`: target designation box and labels [BYTES]

`004b0c4c` is the target-positioned TD-box orchestrator. It does not draw the
cannon/rocket/Hellfire steering cues; those belong to `004b0800`.

### 3.1 Memory-target pass

For player/special aircraft slots `<10`, if control byte bit `0x40` is set,
`004b0c4c` first calls `004ae8db`. That pass iterates six target-memory slots.
`004aeb0a` projects each valid remembered position, skipping the object equal
to the current target, and uses the same nominal box half-size and clipping
family as the active TD box.

Memory markers are not full rectangles. `004aecd4` draws four two-pixel-wide
vertical corner ticks:

- at `x=left`, rows `top .. top+1` and `bottom-1 .. bottom`;
- at `x=right`, rows `top .. top+1` and `bottom-1 .. bottom`.

The width of two pixels comes from writing a duplicated color byte as a word.
Memory labels are positioned like active-target labels. Exact stale/active
color selection depends on memory-slot ordering state and remains **[OPEN]** at
fine granularity, but the primary/secondary colors involved are
`DAT_004aee55`/`DAT_004aee56`.

### 3.2 Active-target projection

If the current target index `DAT_0048ad80[player]` is negative, nothing is
drawn.

For a player/special aircraft object slot `<10`, the projected position is the
memorized target triple:

```text
x = DAT_004aa6e0[player]
z = DAT_004aa708[player]
y_or_vertical = type+0x94 + DAT_004aa730[player]
```

For ordinary object slots `>=10`, it is the live position:

```text
x = DAT_0043f2e0[target]
z = DAT_004412e0[target]
y_or_vertical = type+0x94 + DAT_004432e0[target]
```

Here `type` is `DAT_0043d2e0[target]`; if null, nothing is drawn. The names of
the second and third position components follow the project-wide x/z/y array
convention; the important byte fact is that `type+0x94` is added to the third
component before projection.

After successful projection:

```text
hx = (screen_width      + 0x20) >> 6
hy = (framebuffer_pitch + 0x20) >> 6
left   = sx - hx
right  = sx + hx
top    = sy - hy
bottom = sy + hy
```

The vertical half-size uses `DAT_00451894`, the framebuffer pitch/stride, not
logical screen height `DAT_00451890`. In the normal indexed 8-bit framebuffer
where pitch equals width, this is the familiar `(width+0x20)>>6` value. At
640×480 nominal pitch 640, `hx=hy=10` and the inclusive box is 21×21 pixels.

### 3.3 TD-box clipping [BYTES]

The box is clamped against the vector clip rectangle
`DAT_0045186c/70/74/78`. When an edge violates the clip:

- the violating edge is set to the clip edge;
- the opposite edge is shifted by the same amount, initially preserving box
  size where possible;
- a clipping counter is incremented.

If any clipping occurred, the box is then shrunk inward by half the nominal
margin on every side:

```text
sx_margin_half = (screen_width      + 0x20) >> 7
sy_margin_half = (framebuffer_pitch + 0x20) >> 7
left   += sx_margin_half
right  -= sx_margin_half
top    += sy_margin_half
bottom -= sy_margin_half
```

This second shrink is deliberate byte behavior, not an implementation artifact.

### 3.4 Target label [BYTES]

Text state after clipping:

```text
text_x = (left + right) >> 1
text_y = bottom + 1
DAT_00412625 = 1       ; centered-string mode
DAT_0041262a = 1       ; clip/page-break-related mode byte
```

The label is emitted only when the target persistence timer
`DAT_004aedc4 == 0`. That timer is maintained elsewhere in `004b3bd0`:

- no target: reset to `0x16`;
- changed target: reset to `0x16` and remember the new target;
- same target: decrement once per update until zero.

Thus target labels and the high-priority X cue appear only after the same
target has persisted for 22 of these update ticks.

Label source:

- if `DAT_0040eb48 == 1` or target index `>9`: type-record string at
  `type+0xb8`;
- otherwise for aircraft/special slots in multiplayer: network player lookup
  `004cf8b2`, then player-name text at returned record `+8`.

`004b16cc` is called after the label decision whether or not the label was
emitted.

## 4. `004b16cc`: target-positioned reticle/box renderer [BYTES]

`004b16cc` is only 261 bytes. It computes no world position itself. It consumes
the clipped rectangle left by `004b0c4c` in `DAT_0045185c/60/64/68`; therefore
it is target-positioned, not fixed-screen. It uses only:

- `00452094` full rectangle outline;
- `004520ee` corner-bracket rectangle;
- `00452240` clipped general line.

### 4.1 Box style selection

The branch condition is:

```text
use_corner_brackets =
    DAT_004aee18 == 0 ||
    (player_slot < 10 && DAT_004aa7bc[player_slot] == 0)
```

`DAT_004aa7bc[player]` is the low-slot current-target visibility/memory byte
maintained by the object/targeting logic.

If `use_corner_brackets` is true:

1. draw outer corner brackets in primary color `DAT_004aee55`;
2. inset the rectangle by one pixel on every side;
3. draw corner brackets again in standard color index 16
   (`DAT_004181c4`, RGB `0x54 0x54 0x54`).

Otherwise:

1. draw the full rectangle in primary color;
2. inset by one pixel on every side;
3. draw the full rectangle again in standard color index 16.

There is no filled rectangle. Calling `004520ee` an inset frame is incorrect;
the inset in this routine comes from explicitly decrementing/incrementing the
rectangle coordinates between two identical primitive calls.

### 4.2 Expanded overlay rectangle

After the two box passes, the routine applies net expansion relative to the
original rectangle:

```text
left   -= 2
right  += 2
top    -= 2
bottom += 2
```

This comes from a one-pixel inward step followed by a three-pixel outward step
on every side. All later overlays use this expanded rectangle.

### 4.3 High-priority locked-target X

Let `target = DAT_0048ad80[player]` and
`flags = DAT_004452e0[target]`. Two diagonals forming an X are drawn through
the expanded rectangle only when all of the following are true:

```text
(flags & 0x80) != 0       ; team bit
(flags & 0x40) == 0       ; opposite team bit clear
(flags & 0x20) != 0       ; high-priority target
DAT_004aedc4 == 0         ; persistence timer elapsed
```

The first diagonal uses the expanded rectangle endpoints as stored. The second
swaps left and right, producing the opposite diagonal. Both use primary color.
There are no cardinal crosshair arms and no center pixel in `004b16cc`.

Because bits `0x80/0x40` are faction bits and bit `0x20` is the high-priority
bit, this is the locked high-priority enemy shoot/emphasis cue. It is not
weapon-select-specific within this routine.

### 4.4 Mission-tracked-unit emphasis

After the X test:

```text
unit = DAT_0046b580[target]
if DAT_00460b34[unit] != 0:
    draw corner-bracket rectangle over the expanded rectangle
```

The color byte reaching this final call is the preserved current drawing color
(normally primary). Thus mission-tracked targets receive an additional outer
corner-bracket rectangle two pixels outside the nominal TD box.

## 5. `004af313`: weapon-in-priority/status readout [BYTES]

### 5.1 Font and initial position

The font bank index is:

```text
font_index = 4 + DAT_00412627
```

`DAT_00412627` is the resolution class 0/1/2/3 selected by width thresholds
399/639/799. The shipping font bank order is:

| bank | file |
|---:|---|
| 0 | `helv8.FNT` |
| 1 | `helv12.FNT` |
| 2 | `helv24.FNT` |
| 3 | `HUD5.FNT` |
| 4 | `HUD8.FNT` |
| 5 | `HUD12.FNT` |
| 6 | `HUD16.FNT` |
| 7 | `HUD24.FNT` |
| 8 | `HUD32.FNT` |

Weapon/status text therefore uses HUD8/HUD12/HUD16/HUD24 for resolution
classes 0/1/2/3.

Relevant FNT header bytes are:

| file | `+5` cell metric used as `DAT_0041256c` | `+6` horizontal gap `DAT_00412568` | `+7` vertical metric |
|---|---:|---:|---:|
| HUD8.FNT | 7 | 1 | 3 |
| HUD12.FNT | 11 | 1 | 5 |
| HUD16.FNT | 13 | 2 | 6 |
| HUD24.FNT | 22 | 2 | 10 |
| HUD32.FNT | 26 | 5 | 13 |

Initial text coordinates are exactly:

```text
x_center_input = (screen_width * 3) >> 5
y_input        = screen_height - font_metric(+5) - (screen_height >> 2)
DAT_00412625   = 1                         ; centered-string mode
```

At 640×480 with HUD16 (`+5=13`): `x=60`, `y=347`.

The status/mode line below uses the same x and:

```text
second_y_input = first_y_input + 2 * font_metric(+5)
```

FONTMGR is stateful: glyph rendering advances `DAT_00412550`, line measurement
can recenter around the x value current at entry, and carriage-control bytes in
the menu-string storage affect subsequent lines. The formulas above are the
byte-exact inputs supplied by `004af313`; the readout box formula below is
therefore expressed relative to FONTMGR's actual measured start/cursor rather
than as a hard-coded screen rectangle.

### 5.2 Exact labels and per-state data

The labels come from the `_HMD` section of `WC3.MNU`. The actual menu text is
`TEAM HANDOFF` without a hyphen and `GPS HELLFIRES` plural.

| state low bits | first-line label | count source | decimal width | color rule for count/box |
|---:|---|---|---:|---|
| 0 | `CANNON` | dword `DAT_004a0d80[player]` | 4 | always primary |
| 1 | `ROCKETS` | byte `DAT_004a3d80[player]` | 2 | secondary if stores rail `<0x40000000`, else primary |
| 2 | `STINGERS` | byte `DAT_004a4d80[player]` | 2 | secondary if stores rail `<0x40000000`, else primary |
| 3 | `HELLFIRES` | byte `DAT_004a4580[player]` | 2 | secondary only if `DAT_0043621f==0` and stores rail `<0x40000000` |
| 4 | `ARTILLERY` | byte `DAT_004a5580[player]` | 2 | always primary; no rail test |
| 5 | `TEAM HANDOFF` | none | - | link-state text instead |
| 6 | `GPS HELLFIRES` | byte `DAT_004a5d80[player]` | 2 | same color rule as state 3 |
| 7 | none | none | - | no weapon first line |

The stores rail is `DAT_00490d80[player]`, range `0..0x40000000` in steps of
`0x1000000`. The HUD comparison is an unsigned `jae` test:

```text
rail >= 0x40000000  => primary count color
rail <  0x40000000  => secondary count color
```

For Hellfire states 3 and 6, a nonzero `DAT_0043621f` suppresses the secondary
fallback and leaves the count primary even when the rail is below threshold.
The meaning of `DAT_0043621f` is **[OPEN]**.

The weapon label itself is rendered before the rail color decision, in primary
color. Only the numeric text and its box can switch to secondary.

### 5.3 Numeric formatting and boxed count [BYTES]

Decimal conversion is fixed-width, leading-space padded, and writes backward
into static zero-templates:

- width 4 uses template/start `004aee4a` (`"0000"` storage);
- width 2 uses template/start `004aee43` (`"00"` storage).

At most the requested number of digits is emitted. If the value has more
digits, conversion stops at the width, so the least-significant digits are what
fit in the field. Zero is rendered as a zero digit padded to the width; there
is no separate empty/blank ammunition state in this routine.

After rendering the number, `004b0796` frames it using FONTMGR state:

```text
box_top    = text_y - 1
box_bottom = text_y + font_metric(+5)
box_left   = numeric_line_start_x - (font_gap(+6) + 1)
box_right  = numeric_cursor_x_after_render
```

The rectangle is the full inclusive outline `00452094`, in the same primary or
secondary color selected for the digits. For HUD8/HUD12 the horizontal gap is
1, so the left edge is `numeric_start_x-2`; for HUD16/HUD24 it is
`numeric_start_x-3`.

`MALFUNCTION` exists in the `_HMD` string table but is not referenced by any
`004af313` state branch. States are tested only for low-bit values 0–6; state
7 draws no weapon label/count.

### 5.4 Team handoff link states [BYTES]

State 5 first renders `TEAM HANDOFF`, then selects exactly one second string:

```text
if DAT_0043622d <= 0:          NOT RESPONDING
elif DAT_004a7d80 < 0:         LINK READY
else:                          LINK ACTIVE
```

The comparisons are signed. No numeric ammunition box is drawn in state 5.
After the link-state block the code reduces the current text y by
`font_metric(+5)+1` before the common target-mode line setup.

### 5.5 Target-mode second line [BYTES]

The second line is always attempted after the weapon/state branch. Its x input
is again `(width*3)>>5`; its y input is increased by `2*font_metric(+5)` from
the initial weapon-line input, subject to FONTMGR state carried through the
first line.

Default string is `TRGT CYCLE`. If control byte bit `0x80` is set it becomes
`TRGT PRIORITY`. If control byte bit `0x40` is set, targeting-memory mode
overrides both with:

```text
TRGT HOLD |#a0
DAT_0041259c = DAT_004adb14[player]    ; numeric escape input / valid count
```

Thus bit `0x40` has priority over bit `0x80` in the rendered string.

In multiplayer (`DAT_0040eb48 != 1`), the routine then uses `DAT_00449aec`
through network player lookup `004cf8b2` and renders the returned player record
at `+8`. This is a multiplayer identity supplement on the target-mode line.

## 6. HUD color resolution and cycling [BYTES/DECOMP]

### 6.1 Standard color table

`004181fc` resolves eighteen RGB triples through the active palette with
`00417740` and stores palette indices at `DAT_004181b4..004181c5`:

| table offset | byte address | RGB | use/notes |
|---:|---|---|---|
| 0 | `004181b4` | `ff ff ff` white | mode-0 primary |
| 1 | `004181b5` | `a1 a1 a1` light gray | mode-0 secondary |
| 2 | `004181b6` | `ff 67 67` salmon/red | radar/emphasis uses elsewhere |
| 3 | `004181b7` | `92 31 31` dark red | radar/emphasis uses elsewhere |
| 4 | `004181b8` | `33 ff 33` green | mode-1 primary |
| 5 | `004181b9` | `1d 92 1d` dark green | mode-1 secondary |
| 6 | `004181ba` | `33 cb ff` cyan | standard table |
| 7 | `004181bb` | `1d 75 92` dark cyan | forced dim/inactive flash color |
| 8 | `004181bc` | `fa f0 3f` yellow/amber | mode-2 primary |
| 9 | `004181bd` | `e6 d7 14` dark yellow/olive | mode-2 secondary |
| 10 | `004181be` | `ff 97 4f` orange | standard table |
| 11 | `004181bf` | `92 56 2d` brown/dark orange | standard table |
| 12 | `004181c0` | `df df df` gray | standard table |
| 13 | `004181c1` | `c1 c1 c1` gray | standard table |
| 14 | `004181c2` | `a1 a1 a1` gray | standard table |
| 15 | `004181c3` | `7d 7d 7d` gray | standard table |
| 16 | `004181c4` | `54 54 54` dark gray | TD-box one-pixel inset color |
| 17 | `004181c5` | `00 00 00` black | waypoint-arrow shadow |

These are palette indices only after runtime nearest-color resolution; the RGB
triples are the byte-visible source constants.

### 6.2 Default mode and H-key cycle

`004aee6a` initializes:

```text
DAT_004aee57 = 0

primary array:
DAT_004aee58 = DAT_004181b4   ; white
DAT_004aee59 = DAT_004181b8   ; green
DAT_004aee5a = DAT_004181bc   ; yellow/amber

secondary array:
DAT_004aee5c = DAT_004181b5   ; light gray
DAT_004aee5d = DAT_004181b9   ; dark green
DAT_004aee5e = DAT_004181bd   ; dark yellow/olive
```

Thus the byte-proven default mode is white primary with light-gray secondary.
Green is mode 1, not the default.

Scan code `0x23` (`H`) increments `DAT_004aee57` and wraps only when the new
value is greater than 3. The cycle order is therefore:

```text
0 white/light-gray -> 1 green/dark-green -> 2 amber/dark-amber -> 3 -> 0
```

No initialization of `DAT_004aee5b` or `DAT_004aee5f` has been found. Since
these bytes are zero-initialized, mode 3 selects palette index zero for both
primary and secondary unless another undiscovered runtime write occurs. This is
byte evidence, but the intended presentation/name of mode 3 is **[OPEN]**.
There is no byte support in these paths for treating red as the normal cyclic
warning companion.

### 6.3 Normal, secondary, inactive, inset use

- `DAT_004aee55`: primary line/text color.
- `DAT_004aee56`: secondary/dim color. Used for the following waypoint,
  not-fully-armed weapon counts, and memory/stale presentation paths.
- `DAT_004181bb`: forced dim/inactive color. `004b187f` sets both HUD color
  bytes to this dark cyan when the per-element countdown in table
  `004b17d4` is positive and flash bit `DAT_00449b18 & 0x10` is clear;
  otherwise it restores the cyclic pair.
- `DAT_004181c4`: dark-gray one-pixel inner TD box pass.
- `DAT_004181c5`: black vertical shadow pass for off-screen waypoint arrows.

## 7. Waypoint stake `004b1205`/`004b12e2` [BYTES]

### 7.1 Waypoint selection and fonts

The routine reads waypoint count as byte `DAT_00460790`.

- count `<1`: return;
- count `>=2`: draw the waypoint after the current one first;
- then draw current waypoint `DAT_0045ffac`.

The following waypoint index is `(current+1) mod count` using unsigned byte
count arithmetic. It is drawn in secondary color `DAT_004aee56` with font bank
`4+resolution_class`.

The active waypoint is drawn second in primary color `DAT_004aee55` with font
bank `5+resolution_class`. Therefore the active waypoint uses the next larger
HUD font: HUD12/HUD16/HUD24/HUD32 for resolution classes 0/1/2/3.

### 7.2 World position and terrain height

For waypoint index `i`:

```text
x = DAT_0045ffb0[i]
z = DAT_00460330[i]

sample_x = (x + 0x40000) >> 0x11 & 0x00000ffc
sample_z = (z + 0x40000) >> 0x07 & 0x003ff000
raw = dword[DAT_004291c4 + sample_x + sample_z]
height = (raw & 0xffffff00) >> 3
```

The projected point is `(x,z,height)` through `0042ca84`. If projection fails,
no stake or label is drawn for that waypoint.

### 7.3 Screen geometry

Let projected base coordinates be:

```text
sx = DAT_0042ca78 >> 8
sy = DAT_0042ca7c >> 8
stake_height = screen_height >> 5
```

Then:

```text
x1 = x2 = sx
y1 = sy
y2 = sy - stake_height
text_x = sx
text_y = y2 - font_metric(+5) + 1
```

The stake is a single vertical clipped line. At 480 pixels high it is exactly
15 pixels of coordinate span, endpoints inclusive.

The label is one font glyph, not ASCII decimal text:

```text
glyph_code = 0x10 + (waypoint_index & 0x0f)
```

The code patches byte `004b1ba8` and renders the one-byte NUL-terminated string
there. Waypoint numbers therefore depend on custom FNT glyphs at codes
`0x10..0x1f`.

## 8. `004b18d6`: waypoint off-scale bearing arrows, not a numeric readout [BYTES]

Despite the existing fn-db name `hud_bearing_readout_draw`, `004b18d6` emits no
decimal digits. It computes the current waypoint bearing and conditionally
draws a one-glyph off-scale arrow. The digital heading/compass tape is a
separate routine (`004af6b9`).

### 8.1 Bearing computation and threshold

```text
wp_x = DAT_0045ffb0[DAT_0045ffac]
wp_z = DAT_00460330[DAT_0045ffac]

arg_x = camera_x - wp_x       ; DAT_0041be34 difference in ecx
arg_z = camera_z - wp_z       ; DAT_0041be38 difference in eax
bearing = atan_helper_00453c63(arg_z, arg_x)
diff = signed_wrap(bearing - camera_yaw DAT_0041be4c)
threshold = (DAT_00429882 >> 1) - ((DAT_00429882 >> 1) >> 5)
          = 31/64 * DAT_00429882
```

If `-threshold <= diff <= threshold`, the function returns without drawing.

### 8.2 Arrow geometry

When outside the threshold:

```text
positive beyond threshold:
    x = text_clip_left   DAT_00412540 + font_metric(+5)
    glyph = 0x1c

negative beyond threshold:
    x = text_clip_right  DAT_00412544 - font_metric(+5)
    glyph = 0x1d

base_y = 2 * font_metric(+5)
```

The sign terms above refer to the byte-level signed difference defined in this
section, not to an independently proven screen-left/world-turn convention.

The glyph byte is patched into the one-byte string at `004aee3f`. Two render
passes occur at the same x:

1. black `DAT_004181c5`, at `base_y+1`;
2. normal primary `DAT_004aee55`, at `base_y`.

It is therefore a one-pixel vertical shadow, not a horizontally offset outline.

### 8.3 Compass-tape waypoint marker in `004af6b9` [DECOMP]

The compass-tape routine contains a second waypoint-bearing marker distinct
from `004b18d6`. It initializes the one-byte string at `004aee3f` to glyph
`0x1a`, substitutes `0x1c` or `0x1d` when the bearing is outside the same
angular clamp, clamps the angular input to the corresponding tape edge, and
renders the same two-pass black-shadow/primary sequence. Thus glyph `0x1a` is
the on-scale tape marker; inside-threshold bearings are not invisible in the
full compass-tape path. At the default angular full-scale `DAT_00429882 =
0x40000000`, the clamp `(DAT_00429882>>1)-(DAT_00429882>>6)` is
`0x1f000000`, or exactly 45 degrees. Edge equality remains on-scale because
the byte comparisons branch to arrows only outside the clamp.

The cockpit dispatcher `004b1513` can call both routines in the same detail
mode: `004b18d6` supplies the low-detail side-edge arrow, while `004af6b9`
draws the digital heading/tape and tape-attached marker.

## 9. HMD detail-level dispatch [BYTES/DECOMP]

`DAT_00412633` is the cyclic HMD detail state. Scan code `0x20` (`D`)
increments it and wraps only when the incremented value is greater than 3,
so the state sequence is `0 -> 1 -> 2 -> 3 -> 0`. A whole-image scan for the
dword address bytes finds only ten direct references: reads/compares in the
HUD widgets plus the adjacent read/write pair in the scan-code handler at
`004c01d3`/`004c01e0`. The write at `004c01e0` is the only direct runtime
write of the byte in the executable. Scan code `0x23` is the separate `H`
color cycle handled immediately after it; it is not the detail key. No
dedicated initialization instruction targets `DAT_00412633`; the static byte
is zero, so any nonzero mission-start default would have to come from an
indirect block/menu/configuration copy rather than a direct instruction.

The cockpit HUD cascade `004b1513` runs only when both of these are true:

```text
DAT_00412633 != 0
DAT_0046cd80[player_slot] > 0        ; signed hull/health gate
```

The first seven passes are independent of detail level once the cascade runs:

1. `004b14e2` - font resolution-class update;
2. `00412913` - font selection;
3. `004afa16` - fixed boresight reference;
4. `004b0e2b` - right-aligned top mission/status line;
5. `004b0800` - weapon-specific projected sight;
6. `004b0c4c` - TD box and labels;
7. `004b1205` - waypoint stakes.

When the current object slot is below 10, `004af313` (weapon-in-priority
status) and `004af141` (score/status text) are also detail-independent. The
remaining widgets are selected as follows:

| detail | widgets beyond the common pass |
|---:|---|
| 0 | no HUD cascade at all |
| 1 | common pass plus `004b18d6` standalone off-scale waypoint arrows |
| 2 | detail-1 set plus airspeed `004afbb9`, velocity/landing vector `004aeec2`, vertical scale `004b0132`, radar scope `004b137e`, torque gauge `004afcae`, small text gauge `004b0330` |
| 3 | detail-2 set except standalone `004b18d6`; additionally marker/box widget `004b069f`, pitch ladder `004afb10`, compass tape `004af6b9` |

The byte-exact branch structure is:

```text
if detail < 3:  call 004b18d6
if detail != 1:
    call 004afbb9, 004aeec2, 004b0132, 004b137e, 004afcae, 004b0330
    if detail != 2:
        call 004b069f, 004afb10, 004af6b9
```

Thus detail 3 omits the standalone side-edge arrow routine because the full
compass-tape routine carries its own waypoint marker and tape-edge arrows.
Detail 1 is the minimal in-flight HMD; detail 2 adds the primary flight
instruments; detail 3 restores the attitude/compass instruments.

### 9.1 Message text positions [BYTES]

The detail cascade's `004b0e2b` pass is the right-aligned top status line,
not the centered trigger-message emitter. It sets layout mode 0, places the
top row at `(framebuffer_pitch + 0x20) >> 6`, and sets the right clipping
edge to `framebuffer_pitch` minus that same margin before drawing the
zero-terminated buffer at `004aee62`. Mode 0 in the shared layout engine is
right alignment against the right clipping edge.

Centered trigger `TEXT`/RMxx and mission-end message drawing is set up by
`004b0e79`, which is called from the mission/trigger path rather than by the
`004b1513` HMD cascade. Its position initialization is:

```text
clip_left   = 0
clip_top    = 0
clip_right  = framebuffer_pitch - 1
clip_bottom = framebuffer_height - 1
font bank   = 4 + DAT_00412627             ; resolution class
mode        = 1                            ; centered
center_x    = framebuffer_pitch >> 1
first_y     = clip_bottom - font_cell_height - 1
```

The measuring pass in `00413312` advances by `glyph_width +
horizontal_spacing` for each printable byte, then subtracts one trailing
`horizontal_spacing` count before returning the layout width. Centering uses
`(framebuffer_pitch >> 1) - (layout_width >> 1)` in that operation order.
After each drawn string, `004b0fd9`-`004b0fe3` subtracts `font_cell_height +
1` from the y pen, so successive message lines stack upward from the bottom
line rather than downward.

### 9.2 Mission-target status line `004af141` [BYTES/DECOMP]

`004af141` is the cockpit score/status text routine. Its strings are external
menu resources in the `>_HMD` block of `WC3.MNU`, not executable string
literals. The single-player target line resource is:

```text
TARGETS |#a0
```

`004af141` first seeds FONTMGR with centered mode at:

```text
center_x = framebuffer_width - (framebuffer_width >> 3)
initial_y = framebuffer_height - 2*font_cell_height - (framebuffer_height >> 2)
```

It emits three status-string calls unconditionally - the player-status
string and the CR-terminated blank-line substitutes - then resets the color
byte to the cyclic primary pen and branches on the melee byte
`DAT_00436221`. When it is not exactly 1 (single player and co-op
multiplayer), the fourth call is `TARGETS |#a0` carrying the global target
count `DAT_00460b28` and the routine returns. In melee multiplayer the
fourth call is `KILLS |#a0` carrying the local slot's player-on-player
kill count `DAT_0043a750[local_slot]`, and a fifth call one line advance
lower is `DEATHS |#a0` carrying `DAT_0043a778[local_slot]`; both are gated
on the local slot index being below 10. Since every resource line is
carriage-return terminated and the
FONTMGR newline advance is `font_cell_height + 1`, the single-player target
line starts three line advances below `initial_y`:

```text
target_y = initial_y + 3*(font_cell_height + 1)
```

The routine does not select a new font itself. It follows `004af313` in the
cascade, whose final font selection is bank `4 + DAT_00412627`; that font
state therefore also applies to the target line. Before the target call the
routine reloads the color byte from cyclic primary pen `DAT_004aee55`.

The FONTMGR coordinate passed to these calls is the glyph-cell top, not the
baseline. The layout engine temporarily adds the font header baseline byte to
its internal row state and subtracts the same byte again when forming the
glyph framebuffer address, cancelling the baseline conversion for callers.
For `TARGETS |#a0`, numeric-escape operand `a` reads the 32-bit value supplied
in `DAT_0041259c`. Width digit `0` selects the ten-digit conversion form whose
leading positions are byte `0x1e`; glyph `0x1e` is undefined and has zero
advance in the HUD fonts, so the visible result is the natural unsigned dword
decimal with no padding. Negative internal counts therefore display through
their unsigned dword bit pattern.

The value copied into `DAT_0041259c` is global target count `DAT_00460b28`.
Death bookkeeping at `0043a7c8` increments the once-only per-unit kill census,
rewrites the dead object's unit byte to `0x1f`, and then tests the object's
old objective lane `DAT_00460b34[unit]`. Only when that lane is nonzero does
the oracle decrement both the lane and `DAT_00460b28`. Consequently a lane
bottoms out at zero; overkill in a unit cannot make the lane or global count
negative. This decrement is independent of which attacker receives kill
credit.

### 9.3 Left instrument cluster: `004b0132`, `004b0330`, `004b069f` [DECOMP]

Three routines draw the left-side altitude/vertical-speed cluster at 640×480.
Shared derived sizes: `cell` is the font cell height (13 for the HUD16 font),
`aedd0 = (cell*5+7)>>3` (9), and `a7d84 = ((width+0x40)>>7)*2` (10).

`004b0132` (vertical scale, runs before the radar) draws two boxed readouts
that right-justify to `12544 = (width>>3)-((width+0x40)>>7)` (75) using the
FONTMGR layout width - cursor advance less one trailing spacing count - so a
five-cell field on the seven-pixel digit pitch starts at
`12544-(35-h_sp)` = 42 and its box spans `[start-h_sp-1, cursor]` = [39,77],
rows `[anchor-1, anchor+cell]`, `anchor = height>>1` = 240:

1. A fixed five-digit readout at `anchor = 240`. The formatted value is
   register-carried into the routine and unresolved in the byte decode; the
   c1m2 captures show `928`/`996`, which the affine fit
   `(alt-0x33271d)/0x2143` reproduces from the Rust altitude fields.
2. A two-digit readout at the same anchor displaced by
   `-(vy_clamped*cell)>>14`, where `vy` is the object's vertical-speed dword
   clamped to ±`0x14000`. Before it draws, the FONTMGR and line clip bands are
   narrowed to the sign-of-vy side of `cy` (negative vy keeps rows
   `>= cy+cell+1`, positive vy keeps rows `<= cy-1`), so the moving box is
   clipped against the fixed one.
3. A `>` chevron on the moving box's right edge: vertex at
   `(box_right + (box_width>>1), box_mid_y)`, arms to the box's top-right and
   bottom-right corners, then a vertical stem from the vertex to
   `cy+cell/2` = 246 and a horizontal arm from `box_right` to the stem.

`004b0330` (ALT tape, third-from-last in the cascade) draws:

1. The `ALT` label left-aligned at `x = (width>>3)+aedd0*4` = 116, cell top
   `cy-(cell+2)` = 225.
2. A boxed three-digit readout in the same column at `cy`, containing radar
   height in feet (`agl/0x15555`). Box `[113,239]-[137,253]`.
3. A two-pixel tape rail at `x = (width>>3)+aedd0*2` = 98, spanning
   `[deflect, deflect+height/4]` where

   ```text
   v       = clamp((agl*0xc003>>32) - 8, 0, 500)
   deflect = cy + cell/2 - (500-v)^2*(height/4)/250000
   ```

   The quadratic compresses low AGL near the rail bottom (`deflect -> 246`
   at v=0) and approaches the rail top only as v nears 500.
4. Three-pixel rail ticks at `x = rail_x+2` extending to `rail_x+4`, at
   `deflect + (height*K)>>32` for K in {`0x28f0000`, `0xa3d0000`,
   `0x170a0000`, `0x28f50000`} (rows +4, +19, +43, +76 at 480p) plus both
   rail ends.
5. A connector bar at `cy+cell/2` = 246 from the rail to the readout box's
   left edge (x98 to x113).
6. For object-table slots below 10, an external-altitude target caret is
   drawn left of the rail. The driving field is `aa690[slot]` (the dynamics
   external altitude target), converted with the same
   `clamp((target*0xc003>>32)-8, 0, 500)` scale; its centre row is
   `deflect + (500-v)^2*height/1000000`. Every row starts at
   `rail_x+2-a7d84`. When `height < 0x169` the caret is five rows tall:
   short rows at centre±2 end at `rail_x-5`, and widened rows at centre±1
   end at `rail_x-1`. At taller heights it is seven rows tall: short rows at
   centre±3 end at `rail_x-7`, and widened rows occupy the other body rows.
   Byte6 bit `0x10` of the slot control record selects the active pen
   `DAT_004181b6` and inserts the widened centre row; with the bit clear the
   pen is `DAT_004181b7` and the centre row is left open. This bit is the
   K/L altitude-lock state, distinct from the Vertical Stabilizer
   configuration bit `0x20`.

`004b069f` (immediately after the tape) adds a `<` marker riding the
readout box's left edge at `aedd4 = 113`: a vertical segment
`[T, T+cell]`, arms from both ends to a vertex at `(aedd4-aedd0, T+cell/2)`,
and a stem from the segment bottom to `cy`. The deflection is
`T = cy - (DAT_004b3b9c*cell)>>17` with `DAT_004b3b9c` clamped to ±`0xa0000`;
the driving global is unresolved and Rust substitutes `vy`.

## 10. Comparison with `engine/crates/comanche/src/hud.rs`

The Rust implementation now mirrors much of the byte-decoded vector geometry,
but still differs in these important ways:

1. **Colors correct.** Rust implements white/light-gray mode 0,
   green/dark-green mode 1, amber/dark-amber mode 2, the H-cycle wrap, and
   mode 3's distinct zero-initialized primary/secondary byte pair.
2. **Weapon shapes mostly correct.** Rust implements the projected fixed
   boresight, cannon box/ticks, rocket I-beam, Hellfire dotted rectangle, and
   launcher-linked Hellfire range bar. Weapon-servo inputs are reasonable
   analogs but remain dependent on incomplete flight-model array attribution.
3. **TD-box geometry and projection mostly correct.** Rust implements nominal
   sizing, clipping/shrink behavior, full-versus-bracket passes, diagonal X,
   mission-tracked outer brackets, and the byte-decoded world-projection chain
   in §1.2. The normal render path wires persistence, visibility/envelope
   state, labels, memory slots, and high-priority enemy state. Mission-tracked
   state and multiplayer-name substitution remain unwired.
4. **Waypoint stake correct.** Rust implements vertical span `height>>5`,
   following-then-active order, secondary/following and primary/active pens,
   distinct font banks, glyph `0x10+(index&0xf)`, the byte-exact direct
   heightfield sample, and the §1.2 world projection.
5. **Bearing/compass split.** Rust mirrors the two distinct oracle marker
   paths: custom glyph `0x1a` on the compass tape inside the default ±45°
   window, tape-edge arrows `0x1c/0x1d` outside it, and the separate
   low-detail side-edge arrows from `004b18d6`. The tape projection still uses
   integer-degree linear interpolation rather than the oracle's perspective
   shear arithmetic, so exact x/y placement remains approximate.
6. **Weapon status partially wired.** Rust draws the byte-shaped
   `draw_weapon_status_block` in the normal HUD pass with weapon-slot state,
   ammunition count, stores-rail state, and target-memory mode. The Hellfire
   no-dim byte and team-link response globals remain unwired; team-link state
   uses the not-responding default.
7. **Trigger message position correct.** Rust routes trigger messages through
   the resolution-selected FNT font, bottom-line origin, centered layout order,
   and trailing-spacing subtraction in §9.1. Multi-message upward stacking is
   not fully represented because the shell stores one active message string.
8. **Mission-target status correct for single player.** Rust draws
   `TARGETS <unsigned-count>` at the §9.2 right-side position in the cyclic
   primary pen and drives it from the oracle objective-lane sum. Multiplayer
   `KILLS`/`DEATHS` rows remain unimplemented.
9. **Detail branching partially correct.** Rust implements the zero-detail
   cascade gate and the oracle detail 1/2/3 branch shape, including the
   standalone-arrow/full-compass split. The left instrument cluster
   (`004b0132` VSI readouts/chevron, `004b0330` ALT tape, `004b069f` `<`
   marker) is implemented per §9.3 except the tape's small-slot `>` marker
   channel; the pitch ladder `004afb10` remains unimplemented.

## 11. High-confidence implementation rules

1. Keep world/weapon steering symbology (`004b0800`) separate from TD-box
   symbology (`004b0c4c`/`004b16cc`).
2. Do not invent cardinal crosshairs for `004b16cc`; implement full/bracket
   rectangles, the diagonal high-priority X, and mission-tracked outer brackets.
3. Treat `004520ee` as corner brackets, not an inset box.
4. Use inclusive endpoints for all horizontal/vertical rectangle and tick
   geometry.
5. Use framebuffer pitch rather than logical height for TD-box vertical size.
6. Initialize HMD colors to white/light-gray; implement H as
   white/green/amber/mode-3 cyclic state.
7. Render weapon labels exactly as the `_HMD` strings, including `TEAM
   HANDOFF` without a hyphen and `GPS HELLFIRES` plural.
8. Do not draw decimal bearing text from `004b18d6`; it is the off-scale arrow
   routine.
9. Gate the entire cascade on detail state nonzero and positive player hull;
   implement detail states 1/2/3 with the exact widget groups in §9.
10. Project world-anchored HUD symbols through `0042ca84`/`00425aa0`, including
    the additive `DAT_00429936` pitch displacement and the 8.8 viewport center.
    Do not substitute the ordnance integer-pixel pinhole helper.
11. Keep `004b0e2b` top status text separate from `004b0e79` bottom trigger
    messages; they use different layout modes, origins, and alignments.
