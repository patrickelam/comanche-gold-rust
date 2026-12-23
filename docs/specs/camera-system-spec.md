# Camera / view system specification

Oracle: WC3.EXE 3.51.11. This document describes the camera mode system:
how views are selected, what each mode does, how camera position and
orientation are computed, and how the camera interacts with the render
pipeline. Confidence levels are given per claim; unresolved items are
collected at the end.

## 1. Architecture overview

The camera system has two halves running in different parts of the frame:

1. **`camera_tracking_update` (004b3bd0)** - called from the simulation
   side (`sim_frame_step` 00450958), once per tick. Maintains:
   - exponentially smoothed position/orientation of the tracked object in
     `DAT_004b3b6c`–`DAT_004b3b80` (the camera never reads the raw object
     arrays for external views - it reads this smoothed copy, which is
     what gives external cameras their lag/looseness);
   - head-bob/shake oscillator tables at `DAT_004b44ad+` - four byte-table
     oscillators advanced per tick (index step `>>4`, terminator `-0x80`),
     accumulated at ×0x400000 / ×0x200000 scale into the camera offsets;
   - freelook keyboard state: key bytes `DAT_004c2410`–`DAT_004c241c`
     adjust the headlook offsets `DAT_004b446c`/`DAT_004b4470` (yaw/pitch
     offsets applied on top of the aircraft orientation);
   - a mouse-look path through `DAT_004acd18`/`DAT_004acd19`.
   - selection of the currently tracked object.

2. **`camera_render_dispatch` (004b4538)** - called once per rendered frame
   from the present/service wrapper (`game_frame_present_service`
   004b7b67). Selects the mode, calls the mode handler, then runs the
   object/HUD draw sequence. See §4.

Camera state is reset at mission start by **`camera_state_reset`
(004b3aa3)**: clears the head-movement accumulators at
`DAT_004b444c`–`DAT_004b4460`, seeds the smoothed orientation from the
tracked object's arrays, and restores the initial mode byte
(`DAT_004b44ab`).

## 2. Mode selection and the 24-entry mode table

### 2.1 Key decoding

Camera modes are selected by F-keys. The input layer
(`FUN_004c261a`) packs keyboard events into the key queue at
`DAT_004c2520` with modifier bits in the high bits of the event word:

- scan codes 0x3b–0x44 (F1–F10) map to camera modes 0–9;
- scan code 0x57 (F11) → mode 10 (0xa); scan code 0x58 (F12) → mode 11 (0xb);
- if `(keyevent & 0x600) != 0` - the modifier bits (Shift/Ctrl/Alt family,
  exact modifier identity unresolved) - the mode is offset by +0xc,
  giving modes 0xc–0x17.

Hence the table has exactly 24 entries: 12 base views × 2
unmodified/modified variants. Independent confirmation: demo playback
validation (`demo_playback_validate` 004b809e) rejects a recorded initial
camera byte at file offset 0x10 if it is > 0x17 - the valid mode range is
exactly 0..0x17.

Additional camera-related keys decoded in the same input path:

- scan codes 0x214/0x414, 0x215/0x415, 0x216/0x416 are camera/player
  object-cycling keys; 0x215/0x415 re-centers the tracked object
  (`DAT_00449aec = DAT_0040eb44`, the player object index).
- FreeLook: Home/End/Delete/PageDown rotate the camera in the free-look
  modes; Insert/PageUp re-center. These match the `DAT_004c241x` key
  bytes driving `DAT_004b446c`/`DAT_004b4470` in `camera_tracking_update`.

### 2.2 Mode table layout

`camera_mode_table` at 0x4b438c: 24 entries, stride 8:

| offset | size | meaning |
|---|---|---|
| +0 | 4 | handler function pointer (called with no arguments) |
| +4 | 1 | aux byte copied to `DAT_00457fa7` before the handler runs (probably sky/horizon or render-style selector - exact consumer unresolved) |
| +5 | 1 | interior tracked-object sound marker: if nonzero, `DAT_00449af8 = obj` and object sound-number lane `(&DAT_00466580)[obj] = 2` (`INSIDE.WAV`) |
| +6 | 1 | gates `DAT_00449af4`: the override is applied unless this byte is nonzero AND config bit `DAT_00412644 & 0x10` is set |
| +7 | 1 | (unobserved / padding) |

`DAT_00449af8` and `DAT_00449af4` are reset to -1 at the top of every
dispatch, so they are per-frame handler-controlled object overrides.
`DAT_00449af8` is the interior tracked-object identity consumed by the
Comanche/WING object tails for the `INSIDE.WAV` versus `COMANCHE.WAV`
persistent-loop selection documented in `audio-assets-spec.md` §8.1. The
direct `DAT_00466580[obj] = 2` write is therefore a sound-number write, not
a render-state write. `DAT_00449af4` remains the separate object visibility
override/exclusion channel; all consumers of the two globals are not fully
resolved.

The raw table bytes are extracted in the byte-decoded mode-table section
below. Many of the 24 entries are variants sharing a small number of code
bodies: the mode-handler code region 004b46f5–004b6d00 contains only five
Ghidra-recognized functions plus numerous orphaned code blocks reached only
through the table's indirect call. The byte-decoded handler inventory and
its remaining linear-sweep limitations are documented below.

### 2.3 Mode key map

The verified mode/key mapping is in the byte-decoded mode-table section
below. Manual and keyboard-chart names are naming hints only; the oracle
handler table is authoritative.

## 3. Camera state globals

| address | role |
|---|---|
| `DAT_00412641` | current camera mode byte (0..0x17) |
| `DAT_004b44ac` | previous frame's mode |
| `DAT_004b44a9` | previous mode saved again per frame (transition scratch) |
| `DAT_004b44a8` | view-changed flag: set when mode differs from previous or composite view active; resets freelook offsets and forces tracked-object visibility refresh |
| `DAT_004b44ab` | initial mode seed, restored by `camera_state_reset` |
| `DAT_00449aec` | index of the tracked object (usually the player `DAT_0040eb44`) |
| `DAT_004a7d90[obj]` | per-object type-record pointer table read at dispatch top |
| `DAT_0041be34/38/3c` | camera world position x/z/y (consumed by object culling 00450a71, weather, renderer) |
| `DAT_0041be4c/50/54` | camera orientation yaw/roll/pitch (ordering per cockpit copy code; verify against object arrays `DAT_0047ed80`/`DAT_00480d80`/`DAT_00482d80`) |
| `DAT_004b3b6c`–`DAT_004b3b80` | smoothed tracked-object position/orientation |
| `DAT_004b446c/70/74` | freelook/headlook yaw/pitch offsets |
| `DAT_004b444c`–`DAT_004b4460` | head-movement (bob/shake) accumulators |
| `DAT_004b44ad+` | head-motion oscillator byte tables |
| `DAT_00457fa7` | per-mode aux byte +4 copy |
| `DAT_00449af8` / `DAT_00449af4` | per-frame object overrides (−1 = none) |
| `DAT_00457cbc` | camera-shake enable/amount selector; shake applied render-side |
| `DAT_004c23d5` | composite-view active flag |
| `DAT_004be602` | gate that disables the composite view |
| `DAT_004b3ba0` | mission end state (0 normal, 1 dying/crash sequence, 2 ended) |
| `DAT_004b3ba1` | end-sequence latch |
| `DAT_004b3b40` | end-sequence start time; compared with `DAT_00449b18` (frame/tick counter), threshold 0x167 |

Units: positions are fixed point with 1 terrain cell = 0x80000; angles are
full circle = 2^32; sine table `DAT_004531b0`, cosine table `DAT_004533b0`
(512 entries, indexed by `angle >> 0x17`, amplitude 2^31). Object positions
are signed dword lanes: additions, subtractions, smoothing state, and camera
bearing/distance deltas wrap modulo 2^32 before signed interpretation. The
short signed-dword delta is the positional continuity across the dword
boundary; widening these lanes to host integers manufactures a 2^32-unit
excursion that is not oracle behavior.

## 4. `camera_render_dispatch` (004b4538) - exact structure

Per the Ghidra decompile:

1. `FUN_004b841e()` - pre-pass (unresolved).
2. `obj = DAT_00449aec`; record = `(&DAT_004a7d90)[obj]`; clear
   `DAT_004c0958`; reset `DAT_00449af8 = DAT_00449af4 = -1`.
3. **Mission-end override** - if `DAT_004b3ba0 == 2`: latch
   `DAT_004b3ba1 = 1`, clear view-changed flag, force mode 0xc.
   If `DAT_004b3ba0 == 1` (dying): compute terrain-relative altitude of
   the tracked object as `obj.y − (heightfield_byte >> 8) * 0x20`
   (heightmap dword at `DAT_004291c4` indexed by fixed-point x/z,
   cell stride conversion `(pos + 0x40000) >> 7 & 0x3ff000` /
   `>> 0x11 & 0xffc`), then:
   - altitude ≥ 0x4fffed → mode 4;
   - altitude < 0xd5552 **and** more than 0x167 ticks since
     end-sequence start → latch + mode 0xc;
   - otherwise mode 0x10.
   This is the crash/death cinematic sequence: mode 4 (a cockpit or
   falling view) while still high, external mode 0x10 during descent,
   mode 0xc for the end state. (Modes 0xc/0x10/4 consistent with
   render-pipeline notes.)
4. **Composite bypass** - if `DAT_004be602 == 0` and `DAT_004c23d5 != 0`:
   call `camera_target_composite_handler` (004b6c42) directly, bypassing
   the mode table entirely; set view-changed flag.
5. **Normal dispatch** - save previous mode; if mode changed set
   view-changed flag; copy aux byte +4 to `DAT_00457fa7`; apply the
   visibility overrides per aux bytes +5/+6 (§2.2); call the handler
   through the table pointer.
6. `FUN_004b0e79()` - post-pass run after every mode (unresolved; likely
   HUD/instrument layer).
7. Unless `DAT_00457cbc == 1` (shake mode selector), run the per-frame
   object/HUD draw sequence: `object_cull_draw_pass` (004b2978) →
   `camera_hud_snapshot_copy` (004aa970) → 004b829c → 0040e7d6 →
   `debrief_text_state_setup` (004b1850, name uncertain in this context)
   → 004b8300.

## 5. Mode handlers - behavioral inventory

Only five functions in the handler region 004b46f5–004b6d00 are
recognized in the current Ghidra export; the rest of the table targets
are orphaned code blocks not yet partitioned as functions.

### 5.1 `camera_drop_handler` (004b47c1) - byte-decoded

Computes a **fixed world-space camera anchor** from the tracked object's
velocity lookahead plus a yaw-rotated lateral term; the exact byte-decoded
coefficients and the distinct F5/Alt+F5 variants are specified in the
fly-by/drop-camera section below. The anchor altitude is the terrain
heightfield sample plus `0x7fffe`. Camera orientation is then recomputed
every frame with the fixed-point atan2 helper `FUN_00453c63` so the camera
tracks the object as it passes. This is the mode-table **Drop CAM** handler
(Alt+F5, mode 0x10); F5 Fly-by CAM is the structural twin at 004b68e8.
Then runs the shared scene composite (§6).

### 5.2 `camera_cockpit_freelook_handler` (004b4b56) - high confidence

The forward/fullscreen cockpit family:

1. Copies the tracked object's position into camera position globals
   `DAT_0041be34/38/3c` and orientation into `DAT_0041be4c/50/54`.
2. Applies the headlook offsets `DAT_004b446c/70/74` through the
   sine/cosine tables - yaw/pitch rotation of the view independent of
   aircraft attitude - with roll clamped to ±0x22000000 (≈ ±48°).
3. If the object's type record is `DAT_0042e204` (the PLAYER.AI Comanche
   player object), offsets the camera position through the
   attachment-point helper `FUN_00425744` - i.e. the eye point is the
   cockpit seat attachment point of the 3DO model, not the object origin.
   (`FUN_00425744` owns the "Attachment point A not found" error string.)
4. Runs viewport setup, `scene_render_compositor` (00457cc1), the
   effects pass 00457e2c, and the picture-in-picture target inset
   `target_camera_inset_render` (004b6f40).

Freelook offsets are reset only when the view-changed flag
`DAT_004b44a8` indicates a mode transition - freelook persists frame to
frame within one view.

### 5.3 `camera_cockpit_direct_handler` (004b5852) - medium confidence

A simpler cockpit primitive: for player object slots < 10, copies object
position/orientation **verbatim** into the camera globals with a fixed
pitch bias of +0x2d82d80 (≈ +4° of pitch - a built-in downward/upward
eye tilt). Object slots ≥ 10 (non-aircraft) fall back to mode 1 through
`camera_cockpit_freelook_handler`. Also reused as a building block by the
composite view.

### 5.4 `camera_target_composite_handler` (004b6c42) - medium confidence

Special composite view entered while `DAT_004c23d5` is active: forces
the tracked object visible, runs the direct cockpit camera primitive,
then renders target/instrument layers through `FUN_004b14e2`,
`FUN_00428a3a`, `menu_text_panel_draw` (004b284c) and
`menu_mouse_state_reset` (004c0964). Bypasses the mode table entirely.

### 5.5 `target_camera_inset_render` (004b6f40) - high confidence

Not a mode handler - the picture-in-picture inset used by cockpit views:
saves all camera/viewport globals, builds a small roughly 1/8-screen
viewport near the top-right, points the camera at the object linked
through `DAT_0048ad80` (the current target), renders the scene for it,
draws a caption text, then restores every saved global. Uses
`blit_pixel_double` (004529bf) in low-res mode.

### 5.6 Remaining modes

The handlers for the other modes - external chase, external front,
rear/front 3/4, missile view, VR/tracking head-mounted mode, spin cam,
letterbox, drop cam, enemy view, team-mate views - are in the orphaned
blocks at 004b46f5–004b47c1, 004b4960–004b4b56, 004b4d12–004b5852 and
004b58f9–004b6c42. The external family almost certainly consumes the
smoothed object state `DAT_004b3b6c`–`DAT_004b3b80` (that smoothing
exists specifically so external cameras lag the aircraft) and the
flyby/fixed-camera timers maintained by `camera_tracking_update`, but
per-mode confirmation requires partitioning those blocks (§9).

## 6. Scene compositing and camera shake

After the handler establishes camera position/orientation, most modes
share the compositor **`scene_render_frame` (00457cc1)**:

- if `DAT_00457cbc != 0`, applies a **render-only camera shake**: offsets
  camera x/z along the view sin/cos vectors (amplitude factor 0x71c7) and
  perturbs view yaw/pitch, then restores the camera after the frame -
  shake never affects simulation state;
- renders sky/celestial (0042c489), terrain passes (004585fa stars /
  00458009 sun billboard), collects visible objects
  (`object_render_collect` 00450a71 - frustum test against
  `DAT_0041be34/38/3c` rotated by camera sin/cos `DAT_004298ea/ee`),
  draws both object plot passes in cloud-layer-dependent order (swapped
  when the camera y `DAT_0041be3c` is above/below the cloud plane
  `DAT_0042cc0c`), finishes with the precipitation pass 00457895.

See `voxel-renderer-spec.md` §8 for the shake details and
`render-pipeline.md` for the terrain/object pipeline.

## 7. VIEWS.PFF

**No runtime role in the camera system.** `VIEWS.PFF` is not referenced
anywhere in WC3.EXE's strings: the archive mounter `FUN_00401000` opens
exactly `CGOLD.PFF`, `RESOURCE.PFF` and (CD path) `KDV.PFF`. VIEWS.PFF
exists only on some CD pressings and is absent
from in-hand rips. In other NovaLogic titles of the era VIEWS.PFF holds
cockpit panel artwork; here the cockpit panel art (`PANEL_OB.PCX`,
`CC_PIT.PCX`, `CC_WIN.PCX`, `CC_LT/RT(_Z).PCX` etc.) is loaded from the
mounted archives. Whether cockpit art is duplicated into RESOURCE.PFF at
install time or VIEWS.PFF is a pure install-time payload is unresolved,
but it is irrelevant to the camera state machine itself.

## 8. Impact on the flyover / reimplementation

The current flyover prototype (`engine/crates/comanche/src/main.rs`)
implements a simplified direct cockpit camera: copies player position
(2^19 → 2^16 fixed-point conversion), feeds pitch into the horizon line
and roll into a post-render frame rotation. Divergences from oracle
behavior, in priority order:

1. **No seat attachment offset** - oracle cockpit views place the eye at
   the 3DO attachment point, not the object origin (matters once the
   cockpit interior / panel renders; affects collision with terrain).
2. **No fixed pitch bias** - the direct cockpit primitive adds ≈ +4°
   (0x2d82d80) pitch on top of aircraft attitude.
3. **No freelook/headlook layer** - the independent yaw/pitch offsets
   with ±0x22000000 roll clamp are missing entirely.
4. **No camera smoothing** - external views in the oracle consume the
   exponentially-smoothed object copy; the current chase behavior
   (rigid lock) matches neither cockpit nor external oracle feel.
5. **Roll implementation** - the oracle rotates the camera-space view
   rays (roll lives in the orientation the voxel raycaster consumes);
   the prototype post-rotates the finished frame, which differs at the
   screen edges and for object/HUD compositing.
6. **No mode system** - F1–F12 ×2 selection, transition flag semantics,
   death-cinematic mode forcing, the visibility overrides, and the
   target inset are all absent.
7. **No render-side shake** - `DAT_00457cbc` shake is a small,
   self-contained feature independent of the mode system.

For mission rendering, the mode table semantics (§2–§5) are what the
reimplementation needs: per-mode handler behavior, the aux-flag object
overrides, and the dispatch-time mission-end forcing. Demo files
(DEMO.REC) record the initial camera mode byte at offset 0x10, so
playback fidelity also depends on the mode system.

## 9. Open items / next steps

The remaining byte-level open items are enumerated in “Still undecoded
byte-level” at the end of this document: team-mate view handlers, the
headtracker interface, the missile launcher-link writer, zoom-art variant
selection, and exhaustive Ghidra partitioning/control-flow recovery of the
orphaned handler regions. Broader renderer-presentation approximation
remains documented in §8.

## Mode key map and modifier bits

Mode/key mapping [MANUAL cross-checked against crash-cinematic forcing]:

| mode | key | name |
|---:|---|---|
| 0 | F1 | Forward Cockpit / Cockpit Bar View |
| 1 | F2 | Full Screen View |
| 2 | F3 | Left Cockpit View |
| 3 | F4 | Right Cockpit View |
| 4 | F5 | Fly-by CAM |
| 5 | F6 | External Chase View |
| 6 | F7 | Left MFD Close-up |
| 7 | F8 | Right MFD Close-up |
| 8 | F9 | Enemy View (camera behind enemy toward player) |
| 9 | F10 | Your View of Enemy (camera behind player toward target) |
| 10 | F11 | Team Mate View (cockpit-like from wingman) |
| 11 | F12 | External Team Mate View (limited rotation) |
| 0xc | Alt+F1 | Spin Cam |
| 0xd | Alt+F2 | Letterbox View |
| 0xe | Alt+F3 | Full Screen Left View |
| 0xf | Alt+F4 | Full Screen Right View |
| 0x10 | Alt+F5 | Drop CAM View |
| 0x11 | Alt+F6 | External Front CAM |
| 0x12 | Alt+F7 | Rear 3/4 CAM |
| 0x13 | Alt+F8 | Front 3/4 CAM |
| 0x15 | Alt+F10 | Missile View |
| 0x17 | Alt+F12 | VR Headset Tracking View |

(0x14/0x16 unconfirmed.) The crash cinematic forces mode 4 → 0x10 → 0xc
(Fly-by → Drop Cam → Spin Cam), corroborating the table.

### Modifier bits [DECOMP]

`input_key_down_enqueue` 004c261a packs modifiers into the high event byte:
0x100 Right Shift, 0x200 Alt, 0x400 Ctrl, 0x800 Backspace-derived
(unresolved). Scan state base DAT_004c23a0: Ctrl 0x1d, Right Shift 0x36,
Alt 0x38, `/` 0x35, `;` 0x27, `'` 0x28. The camera-view modifier test
`(event & 0x600) != 0` means Alt OR Ctrl - Ctrl+F-keys also select
alternate view rows.

### Tracked-object terminology

`DAT_00449aec` is a player SLOT, not an object index; `DAT_004a7d90[slot]`
maps player slot → object index stored in `DAT_004a7d8c`. Alt/Ctrl+Y resets
tracked slot to local player; Alt/Ctrl+U cycles player slots. Alt/Ctrl+T is
mission-replay takeover (FUN_004b81aa), not camera cycling. No evidence this
cycling selects missiles - missile-view selection must be in the orphaned
Alt+F10 handler or ordnance-fire code.

### Help overlay

The mode keyed on scan 0x35 (`/`) is the HELP composite overlay held-visible
while `/` is held - not a target composite. 004b6c42 forces tracked-object
render state, runs cockpit primitive 004b5852, draws text panel 004b284c and
one cockpit bitmap pair. Suppressed while chat input capture active.

### Death/crash camera sequence [DECOMP]

Starts when player hp < 1 in single player. State 1: altitude above
0x4fffed → force Fly-by (4); below 0xd5552 and elapsed > 0x167 ticks →
latch Spin Cam (0xc); otherwise Drop CAM (0x10). State 2: latch end, force
Spin Cam.

### Optical zoom [DECOMP]

Keys: `;` zoom in, `'` zoom out, Right Shift fine-step modifier. Global
scalar DAT_00429882, initial 0x40000000. Per tick while held - in: +0x38e38e0
(0x5b05b0 with Shift), clamp max 0x3fffffc0; out: −0x16c16c0 (−0x5b05b0),
clamp min 0x2aaaaa80. Consumed by raycaster projection setup 0042c489,
target/HUD viewport logic, bearing/compass angular logic; target inset
temporarily overrides to 0x1c71c700. `<`/`>` are MFD-mode zoom in close-ups
- a different system.

The projection half-angle is `(scalar >> 1)` in full-turn units: at
0042c5bd-0042c5bf the scalar is shifted right once before the trig helper.
The horizontal tangent chain at 0042c5d0-0042c5e0 and the vertical cotangent
chain at 0042c920-0042c947 make both projection focal scales proportional to
`cot((scalar >> 1) in full-turn units)`. Relative to the default scalar
0x40000000 (45° half-angle), object focal magnification is therefore a
cotangent ratio, not the linear ratio `0x40000000 / scalar`: the minimum
scalar 0x2aaaaa80 (30° half-angle) magnifies by approximately 1.732 rather
than 1.5. [BYTES]

### Cockpit art variant pairs [DECOMP]

Four load invocations each merge TWO PCX resources: CC_PIT+CC_Z (forward),
CC_WIN+CC_WINZ (window/full), CC_LT+CC_LTZ (left), CC_RT+CC_RTZ (right).
`_Z` = zoom variants. Output descriptors DAT_004be5e0/e4/e8/ec. Selection
threshold in orphaned handlers [OPEN].

### FreeLook dynamics [DECOMP]

Yaw keys adjust DAT_004b446c ±0xb60b60/tick (~1°/tick at 30 Hz); pitch keys
DAT_004b4470 ±0x888888 (~0.75°); pitch clamp ±0x18e38e20 (~35°); recenter
zeroes both. Cockpit handler: yaw offset subtracted from aircraft yaw,
pitch/roll rotated through headlook yaw, resulting roll clamped ±0x22000000
(~47.8°), fixed cockpit pitch bias +0x2d82d80 (~4°), eye position plus 3DO
seat attachment correction.

### HUD detail matrix [DECOMP]

Key scan 0x20 (`D`) cycles DAT_00412633 0→1→2→3→0. In cockpit_hud_render
004b1513: detail 0 = no widgets. All nonzero levels (aircraft slots <10):
attitude/horizon 004afa16, message line 004b0e2b, target overlay 004b0800,
player status 004b0c4c, waypoint marker 004b1205, weapon status 004af313,
score text 004af141. Levels 1–2 add bearing numeric 004b18d6. Levels 2–3
add airspeed 004afbb9, flight vector 004aeec2, vertical scale 004b0132,
radar scope 004b137e, torque gauge 004afcae, text gauge 004b0330. Level 3
adds marker box 004b069f, pitch ladder 004afb10, compass tape 004af6b9.
Structure: 0 off, 1 core, 2 medium, 3 fullest - bearing numeric peculiarly
omitted at level 3.

### Target inset geometry

Lower-left: width w/8, height h/8, x0 = w/32, y0 ≈ 0.852h plus cockpit
adjustment. Gate DAT_0041263c bit 0x80. Only when tracked object alive and
target link valid; zoom scalar overridden 0x1c71c700.

### Mode-table aux bytes [DECOMP]

Byte +4: sun lens-flare enable mask (DAT_00457fa7/8). Bytes +5/+6 split
interior audio marking from ownship rendering: aux5 nonzero →
DAT_00449af8 = obj and object sound number 2 (`INSIDE.WAV`); when aux6 == 0
or config bit DAT_00412644 & 0x10 clear, DAT_00449af4 = obj - the object
exclusion that hides ownship in cockpit views. The retail `WC3.MNU` BAR2
line `See Blades from Inside ~|Y.4` byte-proves that menu row as the writer
of detail bit `Y.4` (`DAT_00412644 & 0x10`). When the bit is set in a row
whose aux6 byte is nonzero, `DAT_00449af4` remains -1 and the ordinary
object plot no longer skips the tracked ownship; rotor blades/blur become
visible from the cockpit through normal object rendering. The object-list
consumers at 00450bf2/00450c70 skip only the index equal to DAT_00449af4.

### Pre/post passes resolved

FUN_004b841e is multiplayer position packet receive; FUN_004b0e79 is the
overlay/status/debrief text pass (centered mission text, playback/chat
labels, end-of-mission scoreboard when DAT_004b3ba1 latched). Camera
dispatch is frame compositing plus network telemetry.

### Orientation ordering [DECOMP]

DAT_0047ed80[obj] = yaw → DAT_0041be4c; DAT_00480d80[obj] = pitch →
DAT_0041be54; DAT_00482d80[obj] = roll → DAT_0041be50.

### Remaining open items

Remaining byte-level open items are the team-mate view handlers, the
headtracker interface, the missile launcher-link writer, zoom-art variant
selection, and exhaustive control-flow partitioning of orphaned handler
regions; they are enumerated at the end of this document.

## Byte-decoded mode table [BYTES]

Raw extraction of the 24 entries at 0x4b438c–0x4b444b (handler pointer,
then aux bytes +4/+5/+6/+7). Aux7 is 0 in every entry:

| mode | handler | aux4 | aux5 | aux6 | identity (manual cross-ref) |
|---:|---|---:|---:|---:|---|
| 0 | 004b5441 | 0 | 1 | 1 | F1 Forward Cockpit |
| 1 | 004b4b56 | 1 | 1 | 0 | F2 Full Screen |
| 2 | 004b5281 | 0 | 1 | 1 | F3 Left Cockpit |
| 3 | 004b5361 | 0 | 1 | 1 | F4 Right Cockpit |
| 4 | 004b68e8 | 1 | 0 | 0 | F5 Fly-by CAM |
| 5 | 004b5602 | 1 | 0 | 0 | F6 External Chase |
| 6 | 004b475b | 0 | 1 | 0 | F7 Left MFD Close-up |
| 7 | 004b46f5 | 0 | 1 | 0 | F8 Right MFD Close-up |
| 8 | 004b58f9 | 1 | 0 | 0 | F9 Enemy View |
| 9 | 004b6aa0 | 1 | 0 | 0 | F10 Your View of Enemy |
| 10 | 004b6c81 | 1 | 1 | 0 | F11 Team Mate View |
| 11 | 004b6cc9 | 1 | 0 | 0 | F12 External Team Mate |
| 0xc | 004b6d00 | 1 | 0 | 0 | Alt+F1 Spin Cam |
| 0xd | 004b4960 | 1 | 1 | 0 | Alt+F2 Letterbox |
| 0xe | 004b4a7c | 1 | 1 | 0 | Alt+F3 Full Screen Left |
| 0xf | 004b4ac8 | 1 | 1 | 0 | Alt+F4 Full Screen Right |
| 0x10 | 004b47c1 | 1 | 0 | 0 | Alt+F5 Drop CAM |
| 0x11 | 004b55cd | 1 | 0 | 0 | Alt+F6 External Front |
| 0x12 | 004b5556 | 1 | 0 | 0 | Alt+F7 Rear 3/4 |
| 0x13 | 004b5593 | 1 | 0 | 0 | Alt+F8 Front 3/4 |
| 0x14 | 004b58f9 | 1 | 0 | 0 | Alt+F9 = F9 (same handler, same aux) |
| 0x15 | 004b5a94 | 1 | 1 | 0 | Alt+F10 Missile View |
| 0x16 | 004b6c81 | 1 | 1 | 0 | Alt+F11 = F11 (same handler, same aux) |
| 0x17 | 004b4b14 | 1 | 1 | 0 | Alt+F12 VR Headset Tracking |

Additional table facts implied by the bytes:

- 004b5852 (direct cockpit primitive) and 004b6c42 (help overlay) do not
  appear in the table - they are building blocks only.
- aux4 (sun/flare mask) is 0 for all panel-composited cockpit views (0,2,3)
  and the MFD close-ups; 1 for all fullscreen/external views. aux5=1
  exactly for the modes that render ownship-related panel/cockpit
  compositing and mark the tracked aircraft for the interior loop; external
  camera modes have aux5=aux6=0.

## Byte-decoded handler behavior [BYTES]

Common idioms: object arrays indexed by object index - position x/z/y at
edi*4+0x43f2e0/0x4412e0/0x4432e0, type-record pointer at edi*4+0x43d2e0
(byte +0x94 of the record is a vertical camera offset consumed only by
the smoothed tracking copy, the spin/enemy pullback bases, and the target
inset - the cockpit primitives 004b5852/004b4b56 copy raw object altitude
and never add it; +0xac the type
byte; +0xac also used for type-name indexing), velocity x/z/y at
edi*4+0x496d80/0x498d80/0x49ad80, orientation yaw/pitch/roll at
edi*4+0x47ed80/0x480d80/0x482d80, target link at edi*4+0x48ad80, linked
(missile) object at edi*4+0x49ed80, per-object radius/size at
edi*4+0x445ae0, flags byte at obj+0x4452e0. Every mode handler begins by
copying the previous-mode byte `DAT_004b44ac` into `DAT_004b44aa` (the
mode to restore for toggle/revert logic). Fullscreen viewport setup writes
screen w/h from 0x45188c/0x451890 into 0x4299c0/c4, zeroes 0x4299b8/bc
and 0x42992e/32; scene render is always `call 0x00457cc1` then
`call 0x00457e2c`. Camera y terrain clearance uses the heightfield pointer
at [0x4291c4] (see mip-pyramid note in mfd-spec).

### F6 External Chase (004b5602)

- On view-changed: seeds chase distance `DAT_004b4478 = 0x3eaa9b`
  (≈7.8 terrain cells), zeroes freelook yaw/pitch, copies object
  orientation and position (+type +0x94 vertical offset) into the smoothed
  copy 0x4b3b6c-80.
- Camera position = smoothed position copy; velocity copied into
  0x4b3b8c-94. Camera yaw = smoothed yaw + freelook yaw `DAT_004b446c`;
  pitch/roll rotated into the yaw-offset frame exactly as in the cockpit
  freelook handler: pitch' = pitch·cos(Δ) + roll·sin(Δ) + freelook pitch,
  roll' = roll·cos(Δ) − pitch·sin(Δ), where Δ = camera yaw − raw object
  yaw.
- Pullback: `call 0x00425a60` / `call 0x004258d5` with ecx = distance. The
  rotation helper maps that longitudinal vector at zero roll/pitch to
  `(x,z) = (distance·sin(yaw), distance·cos(yaw))`, and the handler ADDs
  those outputs to camera x/z at 004b5770–004b577a. Since the camera/view
  forward vector is `(-sin yaw,-cos yaw)`, this positive sine/cosine endpoint
  is behind the view. The vertical component
  `2·distance·imul [0x424440]` is subtracted from camera y (0x424440 is the
  pitch sine in the projection frame).
- Terrain clamp: heightfield at camera x/z via 0042caf6, camera y kept
  ≥ terrain + 0x7fffe (≈1 cell).
- After scene render: the target inset 004b6f40 (with gate global
  0x436228 saved, zeroed, restored) and - unlike other external modes -
  the full HUD cascade 004b1513. Freeloook state then copied into
  0x4b447c/80/84.

### Rear 3/4 / Front 3/4 / External Front (004b5556 / 004b5593 / 004b55cd)

Tiny stubs that seed the chase parameter block and jump into the chase
body at 0x4b562f. All share distance 0x455544 (≈8.7 cells); pitch offset
0xf7777780 (≈ −12°) for the 3/4 views, 0 for external front; yaw offsets:
rear 3/4 0xf05b05c0 (≈ −22°), front 3/4 0x8fa4f9c0 (≈ +202°/−158°),
external front 0x80000000 (180°). Since these are the standard freelook
offset globals, the user can adjust all four chase-family views with the
freelook keys after entry.

### F5 Fly-by CAM (004b68e8) vs Alt+F5 Drop CAM (004b47c1)

Both are fixed world-anchor panning cameras sharing one code shape:
velocity-lookahead anchor ahead of the object plus a yaw-rotated fixed
standoff term. The standoff table index is `(yaw + 0x2aaaaa80) >> 0x17`
(about 60°, quantized into the 512-entry sine table); cosine is the same
table at index +128. The source constant `0xff955570` is signed -80 feet
in world units, but it is multiplied with signed 32×32→64 `imul` and the
handlers keep the high dword against 2.31 table entries, so the resulting
standoff magnitude is 40 feet. This term matters even when horizontal
velocity is zero: a vertically falling wreck does not share the camera's
exact x/z column.

The x/z lead vector's octagonal magnitude (`max + 5·(min >> 4)`) is
converted to a mode-specific reseed threshold before the anchor is stored:
Fly-by uses `(magnitude >> 2) * 5`; Drop CAM uses `(magnitude >> 1) * 3`.
Both clamp the result upward to `0x10aaa68` (200 feet). The anchor reseeds
whenever the object's horizontal distance from the stored anchor exceeds
that stored threshold, and the camera is aimed with the atan2 helper
00453c63 (yaw then pitch, roll 0). Neither handler performs object-camera
collision clipping; the rotated standoff and lead hysteresis are the only
anti-intersection behavior.

Differences:

- Fly-by (F5): lookahead ×2^8 on horizontal velocity; anchor y follows
  object altitude plus vertical-velocity lookahead ×2^7, clamped below at
  terrain + 0xffffc (≈2 cells) - the camera flies ahead at altitude.
- Drop CAM (Alt+F5): lookahead ×2^6; camera y = terrain height + 0x7fffe
  unconditionally - the camera is effectively dropped to ground level and
  pans up at the aircraft. Distinct state blocks: flyby 0x4b4498-a4, drop
  0x4b4488-94.

Neither draws HUD or the target inset. The crash cinematic sequence
(Fly-by high → Drop CAM descent → Spin Cam latched) is exactly this
progression of increasingly ground-bound cameras.

### Alt+F1 Spin Cam (004b6d00)

- On view-changed: distance `DAT_004b3b64 = 0x27fff6` (≈5 cells), orbit
  yaw state 0x4b3b5c = object yaw + 0xc0000040 (starts ~270° around),
  pitch state 0x4b3b60 = 0, height offset 0x4b3b68 = 0.
- Camera x/z = object position, y = object y + type+0x94 + 0x4b3b68;
  orientation = free yaw/pitch state (not object attitude), roll 0;
  pullback by 0x4b3b64 with the same vertical component math as chase;
  terrain clamp +0x7fffe; fullscreen scene render, no HUD/inset.
- The orbit advance must live in `camera_tracking_update` (0x4b3b5c
  increment per tick - unverified, no writer observed inside the handler).

### F9/Alt+F9 Enemy View (004b58f9)

- Requires a valid target link 0x48ad80: target position, type-offset
  height and radius cached in scratch 0x4b3b4c-58. On view-changed with no
  valid target: calls 00401642 (eax=1, cl=0, ch=0xd2, edx=0x8000 - an
  alert/message invocation), restores the previous mode byte and
  re-dispatches - the mode refuses to engage without a target.
- Camera at the target position; yaw = atan2 toward the player object
  + 0x80000000 (camera behind the enemy facing the player); pitch negated
  toward the player; pullback = 2× target radius; terrain clamp +0xaaaa8
  (lower than the chase 0x7fffe - ≈0.67 cell); fullscreen, no HUD.

### Alt+F10 Missile View (004b5a94)

- Follows the object linked through `[object*4+0x49ed80]` of the tracked
  object. Validity: link non-negative, flags byte bit 0x01 set, and
  reciprocal link `[missile*4+0x49ed80]` equals the tracked object index -
  i.e. 0x49ed80 is a launcher↔projectile pair array. Byte-scan evidence:
  object initialization at 004a7e5x writes the object's own index into
  BOTH 0x48ad80 (target link) and 0x49ed80 - links are self-referential
  when idle, which is exactly what the missile-view reciprocity test
  rejects. Relink writers exist in the weapons/object-update region
  004386df-00438722 (a swap that reads `[esi*4+0x49ed80]` and rewrites
  both arrays) and at 004a8486 (`mov [edi*4+0x49ed80], esi` - object
  index stored as another object's link); precise launch-time selection
  of the followed projectile awaits decoding of those functions.
- If invalid: falls back into the cockpit freelook body at 0x4b4b68.
- Handler overrides the dispatch visibility globals: `DAT_00449af8 = -1`,
  `DAT_00449af4 = missile object` - the missile itself is excluded from
  rendering (the camera rides inside it).
- Camera position/orientation copied verbatim from the missile (no
  smoothing, no pullback, no pitch bias); velocity copied to 0x4b3b8c-94;
  fullscreen scene render; no HUD, no inset.

### Alt+F2 Letterbox (004b4960)

Verbatim cockpit camera copy (no freelook, no pitch bias); viewport full
width × half height, vertically centered; black bars drawn with 00451ea9
covering y ∈ [0, h/4+1) and [3h/4, h−1); scene render into the remaining
strip. No HUD.

### Alt+F3/F4 Full Screen Left/Right (004b4a7c / 004b4ac8)

Object orientation copied verbatim; original orientation saved to
0x4243dc/fc/0x42441c; pitch bias +0x2d82d80 applied, yaw rotated ±90°
(0x40000000, left +, right −) with the same pitch/roll swap-negate frame
rotation as F3/F4; then jumps into the cockpit freelook body at 0x4b4b9a -
i.e. fullscreen panel-less side views.

### Alt+F12 VR Headset Tracking (004b4b14)

On view-changed calls 004b375f (tracker init/poll, result ignored).
Unless shake mode `DAT_00457cbc == 1`: calls 004b37d0 returning
yaw/pitch/roll triple in eax/ebx/ecx; stores **negated** yaw/pitch into
freelook globals 0x4b446c/70 and roll into 0x4b4474, then falls through
into the F2 cockpit freelook body 004b4b56. VR mode is therefore the
cockpit freelook view with offsets driven by the headtracker instead of
the keyboard; 004b375f/004b37d0 are the tracker interface (byte-level,
not yet decoded).

### F1 Forward Cockpit (004b5441)

- Copies mode byte into both 0x4b44aa (restore slot) and 0x4b44ab (the
  mission-restart initial-mode seed - entering F1 reseeds the reset mode).
- Runs the direct cockpit primitive 004b5852 - no freelook layer (the
  independent yaw/pitch offsets are an F2/external feature only).
- Panel slide animation: eax = `DAT_004b3b44` + 0xfa4fa40 clamped to
  [0, 0x1f49f480], scaled <<3 × (DAT_004c095c+1), negated into
  `DAT_004c0958` - the vertical viewport offset consumed by all the
  cockpit/MFD viewport computations (panel raises/lowers into place).
- Player eye at the seat attachment (type 0x42e204, helper 00425744) as in
  F3/F4; `DAT_00424464 = 0x15555` render parameter; `DAT_004244d8`–adjacent
  flag dword 0x4243d8 = 1 while in panel views.
- After scene render + 00428a3a + 004b14e2: saves/zeros gate 0x436228 and
  calls the MFD page renderers through the page table - right MFD page
  index [0x4b4d1c] with slot argument esi=1, left MFD page index
  [0x4b4d20] with esi=2 - then restores the gate, composites the CC_PIT
  panel artwork 0x4be5e0 through 004c096e (variant entry point: see below)
  and runs the HUD cascade 004b1513.

### F3/F4 Left/Right Cockpit (004b5281 / 004b5361)

Direct cockpit primitive, then camera yaw ± 0x40000000 (left +90°, right
−90°) and the view-frame quarter-turn: new pitch = ∓roll, new roll =
±pitch (xchg/negate pair). Viewport height from the per-slot table at
esi=6/7 (0x4c0564/0x4c058c arrays) plus panel offset 0x4c0958, gated on
the slot-enable sign bit. Seat attachment correction as F1. Scene render,
00428a3a, panel composite 004c0964 with artwork descriptors 0x4be5e8
(CC_LT) / 0x4be5ec (CC_RT), HUD cascade. No MFD page calls - the side
panels have no live displays.

### F7/F8 MFD close-up handlers (004b475b / 004b46f5)

Toggle semantics: if the view-changed flag is set and the mode did not
actually change since last frame (0x4b44a9 == 0x4b44ac), the handler
restores the saved mode byte from 0x4b44aa into the mode global
DAT_00412641, pops its own return and re-enters the dispatcher at
0x4b4538 - pressing the same close-up key again returns to the previous
view. Otherwise: direct cockpit primitive 004b5852, 004b14e2, increment
the MFD frame counter byte 0x412627, 00428a3a, then dispatch the MFD page
renderer through the table at 0x4b4d14 - F7 uses the left page index
[0x4b4d20], F8 the right page index [0x4b4d1c], both with slot argument
esi=5 - and composite the CC_WIN window artwork descriptor 0x4be5e4 via
004c0964. The scene itself is the cockpit view; the close-up is the
fullscreen MFD page drawn on top inside the window frame.

### MFD page table (0x4b4d14) [BYTES]

```
0x4b4d14: dd 004b518c   ; page 0 renderer - moving map
0x4b4d18: dd 004b4d24   ; page 1 renderer - sensor/TADS/damage selector
0x4b4d1c: dd 0          ; right-MFD page state (initial 0 = map)
0x4b4d20: dd 1          ; left-MFD page state (initial 1 = sensor/TADS)
```

So there are exactly two page implementations; the left MFD's
sensor/TADS/damage switching is internal to page 1 (see mfd-spec).

### Still undecoded byte-level (blocked on time, not on Ghidra)

- 004b6aa0 (F10 Your View of Enemy), 004b6c81 (F11/Alt+F11 Team Mate),
  004b6cc9 (F12 External Team Mate) - structurally expected to mirror the
  enemy/chase math with the wingman slot; not yet byte-decoded.
- 004b375f/004b37d0 headtracker interface.
- The writer of the launcher↔projectile link array 0x49ed80 (missile-view
  trigger) - needs a byte scan or Ghidra xref.
- Zoom-art (_Z variant) threshold: no reference to the optical zoom scalar
  DAT_00429882 exists in the panel compositor region 004c0964-004c0c3d, so
  the CC_LT/CC_LTZ selection is not zoom-driven there; the merged PCX pair
  is probably selected by resolution or inside the RLE data/loader
  (FUN_004c0c3d/004c0d62) - unresolved.
- Full Ghidra partitioning of the orphans is still required for
  control-flow-accurate decompiles; the byte decode above is linear-sweep
  quality (branch targets verified consistent but not exhaustive).

