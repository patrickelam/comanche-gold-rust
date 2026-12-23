# HUD / HMD weapon and targeting symbology

Confidence tags: [BYTES] byte-verified, [DECOMP] Ghidra decompile,
[MANUAL] external documentation, [INFER] inference, [OPEN] unresolved.

## Render path

HMD symbology is procedural vector graphics plus FNT1 text, not cockpit
bitmap artwork. The cockpit HUD cascade is `004b1513`; weapon- and
target-related members:

| routine | role | confidence |
|---|---|---|
| `004af313` | weapon-in-priority/store status text and numeric readouts | [DECOMP] |
| `004b0c4c` | target-memory and active-target designation-box orchestration | [DECOMP] |
| `004b0800` | weapon-specific projected sights: cannon, rocket I-beam, Hellfire engagement rectangle | [BYTES] |
| `004b16cc` | target-positioned TD-box frame/bracket and overlay renderer | [BYTES] |
| `004ae8db` | target-memory label pass; projects remembered positions, draws IDs | [DECOMP] |

`004b16cc` (261 bytes) uses only clipped line primitive `00452240`, solid
rectangle frame `00452094`, and corner-bracket rectangle `004520ee` - a small
procedural vector TD-box overlay, not a sprite [BYTES]. The byte-exact split
and shapes are documented in `hud-geometry-spec.md`.

## HUD subject selector `DAT_004a7d8c` (byte-verified)

Every HUD primitive indexes the per-object lane tables through the subject
selector `DAT_004a7d8c` rather than a hardcoded player index. The cannon
envelope/sight body at `004b0800` begins `mov edi,[0x4a7d8c]` and then reads
the weapon byte `[edi*8+0x46ed87]` (`and 7`; zero selects the cannon path)
plus the desired/actual gun-servo lanes `47cd80/47ad80/478d80/472d80` - all
indexed by the subject. The team-mate mode-entry bodies write the selector
from the tracked-object slot [BYTES]:

- `004b6c81..004b6c99` (F11 body): `mov eax,[0x42e1cc]; test eax,eax;
  js <bail>; mov [0x4a7d8c],eax; mov [0x449af4],eax; mov [0x449af8],eax`
- `004b6cc9..004b6cd7` (F12 body): same copy into `0x4a7d8c` before the
  external-chase setup.

Consequences, all byte-implied:

- In F11/F12 the cannon reticle, weapon-envelope test, and weapon byte are
  the **tracked airframe's own lanes** - the wingman's reticle follows the
  wingman gun servo, and the weapon-in-priority state byte is the WING
  fire-control mode (`controls[7]`, modes 0..=3 = cannon/rockets/Stingers/
  Hellfires in weapon-slot order).
- In cockpit modes the tracked slot is the player itself (spawn writes
  `mov [0x42e1cc],edi` at `00437caa`), so the selector collapses to the
  player lane and behavior is unchanged.
- The same selector serves kill-credit ownership and camera mapping (see
  `damage-model-spec.md`/`multiplayer-protocol.md` lane tables); the correct
  reading of those entries is "the embodied cockpit subject", which is the
  local player except while a team-mate view is active.

## TD box pipeline (byte-decoded)

The TD box is drawn by `004b0c4c` (orchestration) + `004b16cc` (box
renderer) [DECOMP]:

1. `DAT_004a7d8c` is the HUD **subject** slot, not the target. The
   orchestration loads it into `esi` (`004b0c4c`) and resolves the target
   through the subject's owner-target link `edi = DAT_0048ad80[esi]`; a
   negative link bails out. The split at `cmp esi,0xa` keys on the
   **subject**: subjects in low slots (< 10, the player/aircraft lane
   range) read the continuously refreshed memorized tracking positions
   from per-subject arrays `DAT_004aa6e0/708/730` (stride 4); subjects in
   high slots read the target's live object state through the object
   tables `DAT_0043f2e0/412e0/432e0`. In both branches the target type
   record's +0x94 vertical center is added. If the subject's byte at
   `DAT_0046ed87 + esi*8` has bit 0x40 set, `004ae8db` first renders the
   target-memory label pass. Because the wingman occupies a low slot, its
   F11 TD box uses the same memorized-position mechanism as the player's.
2. Projection `0042ca84`: camera-relative yaw rotation - both horizontal
   offsets are halved (`>>1`), rotated by camera sine/cosine
   (`DAT_004298ea/ee`) via hi32 multiplies, the lateral axis scaled ×-4
   and the depth axis ×4, then `00425aa0` performs the perspective divide
   leaving screen coordinates in 24.8 fixed at `DAT_0042ca78/7c`.
3. Box half-extents: horizontal `(DAT_0045188c + 0x20) >> 6`, vertical
   `(DAT_00451894 + 0x20) >> 6`. DAT_0045188c/90/94 are the video-geometry
   globals (width, height, pitch) - written through the init-copy calls
   in the mission setup (`FUN_004cd3a6` copies into the 00451884 block),
   read in dozens of text/projection sites, never per-target. The TD box
   is therefore a FIXED screen-relative size independent of target type
   or range: at 320x200 the half-extent is 5 px (11 px box), at 640x480
   it is 10 px (21 px box). The `(width + 0x20) >> 6` formula is now
   byte-verified as the TD-box half-extent computation, not a gunsight
   formula; target type and range do not scale the nominal box.
4. Clamping: the box is clamped to the viewport rectangle
   `DAT_0045186c/70/74/78` edge-by-edge; every clamped edge increments a
   counter, and if any edge clamped the half-extents shrink to
   `(extent + 0x20) >> 7` (half size) - the caret clamping behavior.
5. Target ID text is positioned at `(left+right)/2`, `bottom+1`
   (`DAT_00412550/554`) and emitted via `00413312`; for memory slots an
   extra helper `004cf8b2` composes the slot digit first (skipped when
   `DAT_0040eb48 == 1` - multiplayer - or for live-object slots).
6. `004b16cc` then draws the box itself. Corner brackets `004520ee` are used
   when `DAT_004aee18` is clear or a memory-slot target has its visibility
   byte clear; full rectangles `00452094` are used otherwise. The rectangle
   grows by 1 px per side and the same primitive repeats one pixel inward in
   dark gray. The rect then grows 3 px further, and when the target flags
   byte `DAT_004452e0[obj]` has bits 0x80 set, 0x40 clear, 0x20 set, the
   target is not a friendly/neutral team member, `DAT_004aedc4 == 0`, and the
   persistence timer has expired, two clipped diagonals form the
   high-priority-enemy X. Finally, mission-tracked units
   (`DAT_00460b34[obj] != 0`) receive additional outer corner brackets - the
   distinct highlighting.

## Weapon classes and inventory

Player weapon-class byte `DAT_0042e1f0` selects hard-coded ordnance paths
[BYTES]:

| class | inventory pool | ordnance type | weapon |
|---:|---|---:|---|
| 1 | `0x4a3d80` | 5 | rockets |
| 2 | `0x4a4d80` | 1 | Stinger |
| 3 | `0x4a4580` | 6 | Hellfire |
| 6 | `0x4a5d80` | 6 + homing tick override | GPS Hellfires [BYTES] |

Mission headers carry counts in order cannon, rockets, Stingers, Hellfire,
artillery, wingmen, Sidewinders [DECOMP]. Editor permits up to 255
Hellfires/Stingers and 65,535 cannon rounds/rockets with realistic loadout
off [MANUAL]; realistic loadout constrains hardpoints - one Hellfire, two
Stingers, or one four-rocket pod per hardpoint [MANUAL]. Whether rocket HUD
presentation counts singles, pods, pairs, or salvos is [OPEN]; trigger
predicates read per-object byte counts but that does not prove display
units or width.

## Weapon selection controls

Externally documented Comanche 3/Gold keyboard assignments [MANUAL]:

| key | command |
|---|---|
| `Z` | cannon |
| `X` | rockets |
| `C` | Stingers |
| `V` | Hellfires |
| `B` | artillery |
| `N` | team handoff |
| `[` / `]` | cycle weapon priority backward/forward |
| Space / keypad 5 / joystick trigger | fire weapon |

Targeting commands from the same period source [MANUAL]:

| key | command |
|---|---|
| Enter | cycle targets |
| `W` | cycle waypoints |
| Tab | set TM-HOLD |
| `Q` | cycle TM mode |
| Backspace | break target lock |
| `O` | TM heading |
| `P` | TM priority |

No direct key is documented for control state 6, whose `_HMD` label is `GPS
HELLFIRES`; it may be cyclic-only [INFER]. These bindings still require
verification against `player_input_mapper` `004acde8` and table
`DAT_0042e1d0` [OPEN]. F1–F4 remain view keys and Tab remains TM-HOLD;
neither is a weapon/target-cycle binding in the oracle layout.

## Weapon-in-priority display

Lower-left HMD area. Cannon: the word `CANNON` plus a box containing
remaining rounds [MANUAL]. Cannon is the default weapon in priority at
mission start [MANUAL]. `004af313` byte-decode [DECOMP]:

- Position: x = `(screen_width * 3) >> 5` (3/32 across), y =
  `height - text_height - height/4` - the lower-left area.
- Per-slot state byte at `DAT_0046ed87 + slot*8`: low 3 bits select the
  weapon class branch 0-6 (cannon, rockets, Stinger, Hellfire, artillery,
  team handoff, GPS Hellfires); bit 0x40 gates the ammunition count in the
  trailing readout (copied from `DAT_004adb14 + slot*4`).
- Classes 0 and 4 (cannon, artillery) use readout helper `004b0771`
  (the boxed count); classes 1, 2, 3, 6 use numeric helper `004b0777`.
- `DAT_00490d80` is the stores/armed movement rail 0..0x40000000 - and
  the polarity is resolved: when the rail is BELOW 0x40000000 the count
  is drawn in the alternate color `DAT_004aee56` instead of the normal
  `DAT_004aee55` - i.e. a weapon still moving on its arm/safe rail shows
  a dimmed/warning count. Hellfire/GPS Hellfire (3, 6) additionally require
  `DAT_0043621f == 0` for the dimmed state. `DAT_0043621f` is the EFAMS
  configuration byte - written once from the configuration-file parse at
  `00436b24`/`00436c83` and never rewritten at runtime - so externally
  mounted EFAMS Hellfires show the primary/ready count regardless of the
  bay rail, matching their ability to fire with the bay doors closed
  [BYTES].
- Class 5 (team handoff) selects among three text states on
  `DAT_0043622d < 1` versus `DAT_004a7d80 < 0` - the Link Ready / Link
  Active / Not Responding trio, then shifts the text up one line
  (`y -= text_height + 1`).

## Weapon-specific sights and cues

`004b0800` dispatches on the low three bits of the weapon control byte. The
byte-exact geometry, envelope tests, colors, and draw order are in
`hud-geometry-spec.md` §2.

### Cannon
Helmet-slaved direct fire [MANUAL]. State 0 projects the gun-servo aim point
and draws an inclusive rectangle of half-size `(width+0x40)>>7` by
`(height+0x40)>>7`, with outward left/right horizontal ticks and one upward
vertical tick. There is no center pixel or downward tick [BYTES].

### Rockets
Selecting rockets displays an I-beam symbol - the **Rocket Steering Cue**
[MANUAL]. State 1 projects airframe attitude plus the vertical rocket servo
and draws horizontal top/bottom lines across a `(width+0x40)>>7` half-width,
with vertical half-size `(height+0x20)>>6` and one center vertical line. The
fixed airframe boresight reference is the separate `004afa16` pass; together
they form the two-piece rocket reticle [BYTES]. The I-beam is not gated by
target lock: after lock loss it chases back toward the fixed reference as the
servo returns to zero [BYTES].

### Hellfire
State 3 draws a dotted engagement rectangle centered on the fixed boresight
projection, not on the target, whenever the optical zoom/projection scalar
exceeds `0x20b60b40`. Its size is inversely proportional to that scalar. A
thick vertical bar at the right edge is conditionally drawn when the player's
launcher-side back-link `DAT_0049ed80[player]` identifies a live type-6
Hellfire missile and the player has a valid target. Its length is the
missile's current slant range divided by the initial launch-time range metric
(`DAT_00474d80 / (2*DAT_00484d80)`, with the byte-exact minus-one numerator),
so it is a range-to-go fraction of the original launch solution rather than a
direct timer [BYTES]. There are
no distinct Hellfire target-positioned crosshair arms in `004b0800`;
solid/bracket TD-box presentation belongs to `004b16cc`.

### Stinger / GPS Hellfire / other states
State 2 (Stingers) performs only envelope tests and draws no shape. States 4
(artillery), 5 (team handoff), 6 (`GPS HELLFIRES`), and 7 likewise fall
through `004b0800` without a reticle. No distinct Stinger, Sidewinder, or
GPS-Hellfire reticle exists in this renderer [BYTES].

### Artillery / team handoff
Command modes, no ballistic reticle documented; primary HUD evidence is the
weapon-in-priority text/state display [INFER/OPEN].

## Target designation symbology

TD box superimposed over the designated target [MANUAL]. Target slots below
10 use memorized positions; ordinary objects use live positions; visibility
and weapon-envelope state select corner brackets versus a full box; enemy
high-priority targets receive a diagonal X after the target-persistence
timer elapses; mission-tracked units in `DAT_00460b34` receive additional
outer corner brackets [BYTES]. The nominal TD box is a fixed screen-relative
size - half-extents `(width+0x20)>>6` horizontally and
`(framebuffer_pitch+0x20)>>6` vertically - not target-type or range scaled
[BYTES]. `004ae8db` iterates six target-memory slots, projects remembered
positions, draws four small corner ticks, and emits target ID text
[BYTES]. Corner TADS thumbnail in panel-less views: viewport w/8×h/8 at
x=w/32, y≈0.86h, decimal caption below almost certainly target range - NOT
the left MFD [DECOMP].

## Color and detail modes

Training manual describes HMD symbology as white [MANUAL], matching the
byte-proven default color mode: white primary with light-gray secondary
[BYTES]. Scan code `0x23` (`H`) cycles mode 0 white/light-gray, mode 1
green/dark-green, mode 2 amber/dark-amber, then mode 3 and back to 0. Mode
3's primary/secondary bytes have no discovered initialization beyond zero,
so its intended presentation remains open [BYTES/OPEN]. The full RGB table
and inactive/inset colors are in `hud-geometry-spec.md` §6.

Scan code `0x20` (`D`) cycles `DAT_00412633` through detail states
`0 -> 1 -> 2 -> 3 -> 0` [BYTES]. State 0 suppresses the entire cockpit HUD
cascade; state 1 is the minimal weapon/target/waypoint HUD plus standalone
off-scale waypoint arrows; state 2 adds airspeed, velocity/landing vector,
vertical scale, radar, torque, and the small text gauge; state 3 removes the
standalone arrow pass and adds the marker widget, pitch ladder, and full
compass tape. The exact routine groups are in `hud-geometry-spec.md` §9.
The cascade also requires positive player hull/health
`DAT_0046cd80[player] > 0` [DECOMP].

## Required oracle work

1. `004acde8` + `DAT_0042e1d0`: exact key bindings and cyclic weapon order.
2. Weapon fire branches: ammo decrement widths/units - rocket singles vs
   pods/salvos, cannon rounds per burst.
3. Locate any block/menu initialization of detail byte `DAT_00412633` and
   the intended presentation of HMD color mode 3.
4. Wire the already byte-decoded symbology in the reimplementation: detail
   states, weapon-status inputs, TD-box persistence/visibility state, and the
   launcher-to-missile back-link feeding the Hellfire side bar.
