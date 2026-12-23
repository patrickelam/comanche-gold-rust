# Miscellaneous systems spec - KDV cinematics, cheats, altimeter, font escapes,
# terrain attributes, mission-header gaps, Gold-vs-C3 deltas

Grab-bag decode of smaller systems. Evidence classes: [BYTES] machine-code or
asset byte-level, [DECOMP] Ghidra decompile, [DATA] game-data census,
[MANUAL] period documentation, [INFER] inference, [OPEN] unresolved.

---

## 1. KDV cinematics

### 1.1 Container inventory [DATA]

`KDV.PFF` (mounted only when the CD is present - `archive_init` 00401000
patches drive letters into `D:\C3G` paths and zeroes `g_pff_kdv` without a
CDFS check pass) holds exactly 12 files, all `.KDV`:

| file | size | header flags | format | u1 (frames) | u2 | derived fps |
|---|---|---|---|---|---|---|
| HINTRO.KDV | 51.6 MB | 0x80000022 | 24-bit | 119×?? - see note | 8 | 15 |
| HOVRVIEW.KDV | 71.5 MB | 0x80000022 | 24-bit | 1915 | 10 | 12 |
| H_AIR.KDV | 5.8 MB | 0x22 | 8-bit | 177 | 10 | 12 |
| H_DSC.KDV | 5.6 MB | 0x22 | 8-bit | 177 | 10 | 12 |
| H_SLS.KDV | 5.6 MB | 0x22 | 8-bit | 177 | 10 | 12 |
| H_AMC.KDV | 5.8 MB | 0x22 | 8-bit | 177 | 10 | 12 |
| H_MSM.KDV | 5.7 MB | 0x22 | 8-bit | 177 | 10 | 12 |
| H_SAK.KDV | 4.5 MB | 0x80000022 | 24-bit | 144 | 10 | 12 |
| H_IND.KDV | 4.7 MB | 0x80000022 | 24-bit | 144 | 10 | 12 |
| H_CAM.KDV | 4.8 MB | 0x80000022 | 24-bit | 144 | 10 | 12 |
| H_KYR.KDV | 4.7 MB | 0x80000022 | 24-bit | 144 | 10 | 12 |
| H_MON.KDV | 4.7 MB | 0x80000022 | 24-bit | 144 | 10 | 12 |

All are 640×480. NOTE on HINTRO's u1: the byte census reads u1=119 while
the file carries 1650 video chunks and three `KDVx` header chunks - HINTRO
is three concatenated segments, each re-issuing the header; per-segment u1
values sum to the total. All other files have exactly one header whose u1
matches the video-chunk count exactly [DATA].

### 1.2 Chunked stream format [DECOMP/BYTES]

Chunk layout: dword magic + dword length + payload. **The length INCLUDES
the 8-byte chunk header** - proven by the `KDVa`/`KDVs` copy using
`len − 8` as payload size in `kdv_token_dispatch` (00410169). File bytes of
magics are byte-reversed relative to the ASCII name: the dword read
little-endian is compared against e.g. 0x4b445678, whose little-endian
byte order is `xVDK` on disk.

Chunk types:

| magic (ascii) | dword LE | payload | consumer |
|---|---|---|---|
| `KDVx` | 0x4b445678 | 0x14 bytes: u32 width, u32 height, u32 frame_count (u1), u32 frame_period_units (u2), u32 flags | header; flags low 31 bits must be exactly 0x22 else "Mismatched Player and KDV file" fatal; bit 31 set = 24-bit BGR frames (`DAT_0040fb4c` = 0x18), clear = 8-bit palettized (= 8). A dimension change reallocates frame memory |
| `KDVp` | 0x4b445670 | 768 bytes = 256×RGB palette | copied to `DAT_004d07d0`, pushed through palette-set 004d73d0. Only in 8-bit files (3 occurrences per file - initial + scene-change re-sends) |
| `KDVi` | 0x4b445669 | compressed 8-bit sparse frame update | decoder `kdv_decode_frame_8bit` 0041059d |
| `K24i` | 0x4b323469 | compressed 24-bit sparse frame update | decoder 00410b55 (`image_data_decompress`) |
| `KDVs` | 0x4b445673 | stereo pair of embedded SAMP audio objects | audio stream queue (below) |
| `KDVa` | 0x4b445661 | mono embedded SAMP audio object form | same queue; sets mode byte `DAT_0040fbb4` = 0 (`KDVs` sets 1) |

No other chunk types appear in any shipped file [DATA]. Within a file all
`KDVs` chunks have a single identical length (distinct=1 per file) -
fixed samples-per-frame streaming audio.

`KDVa`/`KDVs` are audio chunks, not inter-frame video deltas: every payload
begins with a `SAMP` sound object header [BYTES], and the payloads are
uniform-size. The video chunks themselves are complete block-grid command
streams but use transparent skips and persistent repeat state, so they are
sparse frame updates rather than independent keyframes. The eight-way
circular buffer in the player is the audio stream queue.

### 1.3 Audio track format [BYTES/DECOMP]

Each retail `KDVs` payload is a stereo pair of concatenated internal SAMP
objects, not a single object. The second object starts immediately after the
first object's `sample_count` bytes; up to three bytes of dword-alignment slack
can follow the pair. Object layout:

```
+0   u32   'SAMP' (0x504d4153)
+4   u32   sample count         (HINTRO 1470; 12 fps files 1837 or 1838)
+8   u32   mixer rate step      0x10000000 (half of the 0x20000000 unity
                                 step - 22050 Hz source against the
                                 44100 Hz output rate)
+0xc byte  volume-shift exponent (voice volume is shifted right by this + 1)
+0xd byte  0
+0xe byte  downshift exponent   1
+0xf byte  format flag          0 (8-bit unsigned PCM, 0x80 = silence)
+0x10      sample data
```

`sound_voice_queue_flush` (0040fc55) proves channel order and the `KDVa` /
`KDVs` distinction: `KDVs` submits the first object with pan/control 0x40
(left) and the second, found at `base + 0x10 + first.sample_count`, with
pan/control 0xc0 (right); `KDVa` submits only the first object centered
(control 0). No shipped file uses `KDVa`.

Samples-per-chunk match the video cadence: 22050 Hz × (frame period). HINTRO:
1470 samples → 66.7 ms frames (15 fps). Others use a fixed 1837 or 1838
integer approximation of 1837.5 → 83.3 ms frames (12 fps). Frame period is
u2/120 seconds exactly (see §1.5).

Playback copies each payload into one of 8 circular queue slots
`(&DAT_0040fb8c)[idx]`, `idx = (idx+1) & 7`, counting in `DAT_0040fbb0`
[DECOMP]. The 8 slots pair with the streaming-voice management in
`sound_stream_table_release` (0040fd27, called on every `KDVx` header).
Initial audio chunks before the first video chunk are decode-ahead buffering,
not a logical timestamp offset.

### 1.4 Video codecs [DECOMP]

- 8-bit `KDVi` (0041059d): 4×4-pixel block grid over the frame
  (width/4 × height/4). Two-bit block opcodes are packed least-significant
  pair first, four blocks per control byte. Modes are four-color, two-color,
  raw escape, solid fill, and repeat. Palette index zero skips the pixel
  write (transparent), so frames are sparse updates rather than independent
  keyframes.
- 24-bit `K24i` (00410b55): same block-control structure, with color tokens
  referencing a 128-entry dictionary (`DAT_00410940`) reset each frame or
  encoding B,G,R literals whose compressed blue channel carries seven bits.
  The pixel packer family 004117ab/0041185f/004118bf is self-modifying:
  channel extraction order is patched per display mode (`DAT_004e8e90`
  byte-order or 15/16bpp switch). Oracle playback forces `DAT_0040fb4c`
  0x18 → 0x10 before mode-set, so retail playback normally converts the
  canonical 24-bit BGR pixels to the 16-bit display surface [DECOMP].
- Average compressed frame-update sizes [DATA]: ~28 KB (24-bit, 640×480),
  ~28 KB (8-bit, 640×480 - includes palette-indexed art). Every chunk emits
  commands for the whole block grid, but zero transparency and opcode-3
  repeated color state make the stream sparse and stateful across frames;
  chunks are not independent keyframes.

The byte-exact bitstream layouts, color-token dictionary rules, persistence
rules, and slack handling are specified in `docs/specs/kdv-video-spec.md` and
implemented by `cg-asset::kdv`.

### 1.5 Playback loop and timing [DECOMP]

`cinematic_play` (004c1c6c): opens stream (`kdv_player_open` 0040fd87 -
validates `KDVx` then optional `KDVp`, primes the 8 audio queue buffers,
seeds `DAT_0040fb88` with the current timer), forces 24-bit→16-bit display
depth, mode-sets via 004d6d00 with the video dimensions, then loops:

```
FUN_0040ff46()   stream poll - chunk iterator feed/decode
FUN_0040fbb6()   frame present + pacing
FUN_004c26dd()   input/abort check
```

Pacing (0040fbb6): per presented frame `DAT_0040fb88 += DAT_0040fb6c`
where `DAT_0040fb6c` is the header u2 field. `DAT_004e8590` is the wall
clock. If the clock is behind the frame deadline the loop keeps filling
the stream buffer (decode-ahead); if more than 5 frames are dropped the
clock hard-resyncs to now (`DAT_0040fb68`/`DAT_0040fb5c` count drop/re-sync).
Frame period = u2/120 s exactly: u2=8 → 15 fps, u2=10 → 12 fps. The system
timer callback converts its 33 ms multimedia-timer period through
`120 × 2^24` fixed-point scaling, so `DAT_004e8590` is a nominal 120 Hz
clock, not a millisecond counter [DECOMP].

The input check (004c26dd) first polls the joystick-button edge source and
then pops the shared input-event queue after each decoded video frame. The
queue is fed by Windows keyboard presses and by joystick-button press edges;
the cinematic test only checks whether a queued event exists - not which
input it is - so either device interrupts playback. Mouse buttons are a
separate input channel and do not interrupt it. A natural end of stream or an
interrupt both exit through stream teardown via 0040fea8; the carry flag
returned to the frontend distinguishes interruption from natural completion.

### 1.6 Which cinematics play when [DECOMP/BYTES]

- **HINTRO.KDV** - game startup intro, referenced only in boot/menu shell
  `FUN_004be4e8` (refs at VAs 0x4bf1ca, 0x4c2198). The intro audio is NOT
  the KDV audio track alone: `intro_music_load` (0040e232) loads
  INTROL/INTROR/LOOPL/LOOPR.WAV - a left/right stereo intro+loop music
  pair played alongside.
- **HOVRVIEW.KDV** - the "Comanche Overview" attract/overview: menu entry
  `Comanche Overview ~OVER` in WC3.MNU, plus a second reference in the
  shell (attract-mode replay, 3 refs total).
- **h_\*.kdv campaign-completion cinematics** - a 10-entry pointer table at
  VA 0x4b79f4 whose entries point to the immediately following filenames in
  this order: amc, msm, air, sls, dsc, cam, kyr, mon, sak, ind. Selection
  logic in the game shell (004b7adc..004b7b62) [BYTES]: played at mission
  end when
  - the SWIN latch `DAT_00462c16` is nonzero (004b75f4 sets it for the
    trigger verb and 004b7703 clears it when the player hull is dead), AND
  - player hitpoints `> 0` (alive - victory, not defeat), AND
  - the mission is single-player (`DAT_0040eb48 < 2`), AND
  - mission token bytes are `CxMy` in either case, AND
  - the mission digit is **8** for any campaign, or **5** when the campaign
    digit is `1` (training graduation), AND
  - campaign digit `(ch & 0xf) − 1` is nonnegative.

  Index mapping (campaign digit − 1): c1 training → amc, c2 Gallant
  Venture → msm, c3 Frozen Friendship → air, c4 Firm Resolve → sls,
  c5 Desert Endeavor → dsc, c6 Swift Justice → cam, c7 Providence → kyr,
  c8 Far Reach → mon, c9 Kingpin → sak. **c0 Southern Star underflows the
  signed guard** (`'0' & 0xf − 1 = −1`) and therefore plays no cinematic;
  h_ind.kdv is not reachable through this table. The selected filename
  pointer is passed in ESI to the blocking KDV player at 004c1c6c. Natural
  completion and input interruption both then enter the service-record flow
  at 004bf5c2: career rank/badge inputs are recomputed, `SERV` is displayed,
  and after dismissal control returns to the main menu shell. The loss path
  (hp ≤ 0) plays no cinematic.
- There are no per-mission-win/lose cinematics besides campaign
  completion, and no multiplayer use.

Theater abbreviations [INFER from campaign themes]: cam/kyr/mon/sak/ind
are the 24-bit (newer, Gold-era) campaigns - consistent with
Cambodia/Kyrgyzstan/Mongolia/Sakhalin/Indonesia-style theater naming;
msm/air/sls/dsc are the 8-bit (C3-carryover) set.

---

## 2. Cheat and debug keys [BYTES]

The cheat matcher (004c1fa1) walks a table at `DAT_004c1dde` comparing
the multiplayer chat/type-in line buffer (`DAT_004be611`, length
`DAT_004be60c`) against each entry. Table entry layout:

```
code-string  NUL
message-string NUL
byte b1      cheat-effect selector → written to DAT_004acd24 if nonzero
             (also increments DAT_004be5fc)
byte b2      second selector → written to DAT_00449b38 if nonzero
```

On match the message string replaces the input buffer (user-visible
feedback). Extracted table, in order:

| typed code | feedback message | b1 | b2 |
|---|---|---|---|
| `fixme` | Cheat - Fix Damage! | 1 | 0 |
| `loadme` | Cheat - Reload! | 2 | 0 |
| `pigsoink` | Cheat - Maximum Overkill! | 3 | 0 |
| `imacow` | Cheat - Freeze Time! | 4 | 0 |
| `ubbercow` | Cheat - Freeze Time! | 4 | 0 |
| `übbercow` (high-bit first char, byte 0xFC-ish) | Cheat - Freeze Time! | 4 | 0 |
| `imarat` | Cheat - Invisible! | 5 | 0 |
| `ubberrat` | Cheat - Invisible! | 5 | 0 |
| `übberrat` (high-bit variant) | Cheat - Invisible! | 5 | 0 |
| `harmony` | Cheat - GPS Hellfires! | 6 | 0 |
| `6969` | Cheat - Mercenary! | 7 | 0 |
| `cheat=mercenary` | Cheat - Mercenary! | 7 | 0 |
| `x666` | Die Team Mate! | 0 | 9 |
| `die team mate!` | die team mate! | 0 | 9 |
| `die wingman!` | die wingman! | 0 | 9 |

Semantics **[BYTES]**:

- This is a fixed phrase table, not a general console. Enter replaces the
  input line with the entry's feedback string; entries with nonzero b1 also
  increment `DAT_004be5fc`, and a nonzero counter zeroes mission scoring.
  The three wingman-kill records have b1=0/b2=9 and therefore do not
  invalidate the score.
- Scan code 0x13 (R) opens the multiplayer-chat/type-in line only while
  BIOS keyboard flag bit 2 (Ctrl) is clear. Shift and Alt chords still open
  it. Byte zero of the line buffer is the local player slot, the length
  lane starts at one, and the editor accepts at most 0x3e bytes total.
  Escape cancels; Enter submits.
- The whole matcher is gated on mission-header byte `DAT_00436221 != 1`.
  Value one is the melee mission type; it is not a runtime count of
  connected players.
- Tag 1 copies the object's initial hitpoint dword over its current hull
  lane and writes ten to six subsystem health lanes. It does not clear the
  accumulated-damage cell consumed by INTACT-style state.
- Tag 2 copies the cannon mission count through a dword lane, but rockets,
  Stingers, Hellfires, artillery, and Sidewinders are byte lanes. There is
  no wingman ammunition lane in this block.
- Tag 3 writes cannon dword 5000 and byte 99 to the same five non-cannon
  ammunition lanes.
- Tag 4 writes `DAT_00449b34 = 0xe10`. The object-phase entry decrements
  that count before use; a nonzero post-decrement value truncates the
  behavior-vector loop to slots 0..10, while reaching zero resumes the full
  loop in that same tick.
- Tag 5 writes the owner object's `DAT_004aa2d0` lane to 900.
- Tag 6 writes ten through the Sidewinder byte lane and ten into mission
  Sidewinder count `DAT_0042e1e8`. The retail feedback string says
  “GPS Hellfires!”, but the byte-exact stores are Sidewinder lanes.
- Tag 7 scans object flag bytes and ORs bit 0x80 into entries that already
  have bit 0x40 set.
- `cheat=mercenary` doubles as a typed code and a config-file token.

Debug facilities elsewhere: the editor menu (`>BAR5` in WC3.MNU - "Edit"
menu) exposes `Set Win Flag ~SWIN`, `Clear All Objects ~ECLR`,
`Freeze Universe |B.0`, `Take No Damage |B.1`, recording save/load -
these are menu-variable driven, not cheat-table entries. The memory
statistics strings (`Memory usage stats`, `####,### bytes of flat stack
used`…) belong to a MEMMGR debug dump. Screenshot writer (00451c0c)
writes sequential `0000.PCX`…`9999.PCX` gated on `DAT_0040cb10` or key
bit `DAT_0041263b & 8` [DECOMP].

---

## 3. Altimeter and vertical instruments [DECOMP]

The cockpit/HUD vertical instruments are **radar altitude (AGL)** and
vertical speed - no barometric/MSL altimeter exists in the HUD evidence:

- **Radar altimeter** - `hud_text_gauge_draw` (004b0330) reads the player
  object's terrain-clearance value `(&DAT_004aa640)[obj]` - the same AGL
  clearance the flight model's ground-effect/collective controller uses -
  and converts to feet:
  ```
  feet = (agl_units * 0xc003) >> 32    // ÷ 0x15555 world-units-per-foot
  feet -= 8                            // gear/underside offset
  clamp 0..500                         // display range 0–500 ft
  ```
  The 500 ft cap matches the radar-altimeter behavior expected of a
  nap-of-earth helicopter. Because it is derived from `aa640`, the
  instrument reads height above the terrain directly below - AGL, not
  MSL. (Above the clearance saturating cap 0x42aa9a the instrument simply
  pins at its 500 ceiling anyway.)
- **Vertical speed indicator** - `hud_vertical_scale_draw` (004b0132)
  reads vertical velocity `(&DAT_0049ad80)[obj]` (vel_y), clamps to
  ±0x14000, and drives a needle offset scaled by `(vel * row_scale) >>
  0xe` from screen center. Not an altitude instrument at all.
- **Airspeed** - `hud_airspeed_readout_draw` (004afbb9) uses the octant
  magnitude of x/z velocities only (groundspeed-ish, no vertical
  component).

Implementation guidance: the HUD vertical scale is VSI; altitude text
readouts should compute AGL feet per the formula above. Any "MSL
altitude" display would have to be separately evidenced - none found
[OPEN if a period source contradicts].

---

## 4. FNT pipe-escape semantics [DECOMP/BYTES]

FONTMGR implements a markup language inside text strings, interpreted
identically by the measure pass (`font_escape_measure` 0041302f) and the
render pass (`font_escape_render` 00412985), driven from
`font_text_layout_render` 00413312. Escape introducer is `|` (0x7c);
`||` is a literal pipe.

### 4.1 Color escapes

Two forms, both verified against live data in WC3.MNU:

- **Direct color letter** - `|g`, `|w`, `|r`, `|y`, `|o`, `|b`, `|l`,
  `|x`, `|d`. Real usage: `|.|gHellfires` in HUD strings, `|w Game`,
  `|oSilver Operations` in the menu. Each letter selects a 24-byte
  palette-index ramp record (runtime-built per mission palette by
  `color_ramp_build` 0041b8f7 - 15-step blend toward the tint color then
  padding; the static table bytes in the exe are zero because they are
  filled at runtime):

  | letter | record VA | inferred hue |
  |---|---|---|
  | w | 0x41b7c0 | white |
  | r | 0x41b7d8 | red |
  | g | 0x41b7f0 | green |
  | x | 0x41b7f8 | (extra/grey?) |
  | b | 0x41b808 | blue |
  | y | 0x41b820 | yellow |
  | o | 0x41b838 | orange |
  | l | 0x41b850 | light/pale |
  | d | 0x41b854 | dark/dim |

  The ramp supplies four brightness levels (4 dwords copied into the text
  state at `DAT_00412530` in hi-detail; only bytes +1/+9 used when
  `DAT_00412629 < 4`). Glyph pixels are 2-bit control values in
  `font_glyph_blit` (00413d60) - nonzero glyph pixels index the active
  ramp, giving anti-aliased multi-level text in the current color.
- **Indexed color** - `|cNN` where N are ASCII digits: index =
  `(d1 & 0xf) * 10 + (d2 & 0xf)` into a 100-byte matrix at 0x41286c whose
  entries are the color letters above. Byte-extracted matrix (10 rows of
  10): every row is `ggggggggog` - i.e. all two-digit combinations map to
  green EXCEPT column 8 → orange. Real usage in WC3.MNU mission lists:
  `|c11  Fort Rucker`, `|c21`, … `|c91` - the digits encode
  campaign+mission position for the menu but resolve through the matrix
  to ordinary green (or orange for x8 entries). In effect `|cNN` is a
  data-driven color indirection that ships degenerate; implement the
  matrix lookup faithfully regardless.

### 4.2 Escape inventory (render-side dispatch in 00412985)

| escape | effect |
|---|---|
| `|` + letter/digit above | color / font select |
| `|0`–`|9` | select font slot `(digit + DAT_00412627) & 0xf` from the loaded-font table `DAT_004124fc` (repatches the SMC glyph renderer via 00412913) |
| `|{name}` | inline PCX: reads a filename up to `}`, loads via 004d2ad4, blits at the pen position (mono blit 004140a2 at ≥0x141 stride, outline/shadow blit 00414141 at low res), advances pen by image width (halved in low-res) |
| `|#` forms | numeric output: `|##` = mission clock hh:mm:ss (`format_hms_time_blankpad` 00413f8e); `|#` + operand = fixed-width decimal (`format_decimal_field` 00413f13, width from operand nibble). Live usage `|#a0` `|#b0` `|#t0` `|#s0` in the service-record menu - letter selects WHICH variable (statistic), digit the width [INFER for the variable binding] |
| `|$x` | insert string variable: operand char & 0x1f selects one of 32 dword slots at `DAT_0041266c`; the inserted text is itself escape-interpreted recursively (`|$@` pilot name, `|$z` remote player, `|$a` DirectSound status in live data) |
| `|-` | newline/paragraph reset: line height 6, resets line metrics, calls layout hook `PTR_FUN_00411e30`; also a blank-text separator in menus |
| `|&` | center pen horizontally in the clip rect |
| `|;X` | tab stop: `X` is a hex-ish digit (letters A+ get +9 adjust), pen x = nibble × (clipwidth/16) + clip left |
| `|,` | advance to next eighth-width tab stop after current pen |
| `|/` | vertical advance 5 × line height; if past clip bottom, terminate the text (pagination) |
| `|.` | center-justify the line (mode 1) |
| `|<` | left-justify (mode 2) |
| `|>` | right-justify (mode 0) |
| `|=` | set flag `DAT_00412621` (affects carriage-return handling - menu item text mode) |
| `|@`–`|]` (0x40–0x5d) | variable/conditional expressions - `font_variable_parse` 00412d16: operators `= . : ! < > +` against variable state `DAT_0041262b`, conditional skip/alternation. Live usage: `|Y.2g` `|B:7!` `|Z=0` `|Q.3` etc. - menu enable/disable, checkmarks, value-dependent recoloring |
| `~XXXX` | action token (not a pipe escape - scanned in the main loop): up to 8 printable chars skipped during rendering - invisible in output; this is the menu command/hotkey binding (`~MIS2`, `~_ESC`, `~EXIT`) |

Justification is applied per-line at layout time: pen x = clip-left /
center−width/2 / clip-right−width per mode. `DAT_00412628` nonzero
suppresses re-layout (menu-mode line splitting).

---

## 5. Mission header field gaps - status

Cross-checking `mission-format.md` against the environment spec and oracle
evidence:

| field | status |
|---|---|
| Weather/time-of-day | RESOLVED by environment-spec.md: no dedicated header field exists. Time-of-day is baked per mission from SKYGRAD variant + Sun Slope + celestial bindings. Precipitation mode byte `DAT_00436228` provenance still [OPEN] - candidates: a mission-file section (like Wind) or campaign default; NOT a header line |
| Music | RESOLVED - header letter → `X.MPL` playlist (`mpl_playlist_parse` patches `A.MPL` template with mission letter `DAT_00436220`) |
| Wind | RESOLVED - environment-spec §5: `W,start,stop,heading,speed` timeline segments in the Wind section; `mission_parse_w_entries` (0045598b) is the parser (3–4 ints per entry, max 0x20, heading `<<0x18`) |
| `Show EFAMS` | [OPEN] - no string or consumer positively identified. Leads: acronym consistent with an electronic-warfare/countermeasures display element (the copilot warning voice lines `cplt*.wav`/`warn*.wav` exist); check consumers of the header parse slot near the Line-Of-Sight flag |
| `COPILOT (0=YES 1=NO)` | RESOLVED - header line 29 is byte-truncated into `DAT_00436222`; zero enables copilot voice reports, nonzero suppresses them. The executable contains exactly two consumers: artillery launch reporting in `004ac9f8` and player kill reporting in `0043a7c8`. No targeting or flight-behavior consumer exists |
| `Ideal Altitude` (40) | [OPEN] - leads: AI wingmen/convoy altitude-keeping hint, or the autopilot/cruise reference. No consumer pinned |
| `Magic Pal Number` (425) | [OPEN] - almost certainly a palette-system parameter (PALMGR): candidate semantics are a master-palette select or the base index for object texture palette merging (`autoimage_register` histogram/quantize system, max 0x400 slots - note 425 < 1024). Unpinned |
| `Obj Weight` (19) | [OPEN] - candidates: object-detail density scaling for the auto-place/vegetation system, or mass scaling. Unpinned |
| `Mission Type (0=COop 1=Melee)` | RESOLVED semantically - multiplayer mission mode select |
| `Line Of Sight` | RESOLVED in visibility-targeting-spec |
| `Future Use x2` | genuinely unused |

---

## 6. Terrain character map and teramap atlas [DECOMP]

The terrain-attribute pipeline as it stands (consolidating the fn-db
evidence; gaps marked):

1. **Inputs per mission** [mission-format]: `<name>_m.pcx` 1024² character
   map (one terrain-type byte per cell) plus three atlas images
   `teramapd.pcx` (displacement), `teramaps.pcx` (shader),
   `teramapc.pcx` (color, index 0 = transparent) - each documented in the
   header comments as "16x16x256", i.e. an atlas of 256 character types ×
   16×16-pixel detail tiles.
2. **Load chain**:
   - `terrain_char_expand` (00454de5) unpacks the character bytes into
     dword slots (low byte) with a border-row copy.
   - `terrain_displacement_apply` (004557f0) - one-shot load-time
     transform: per texel, byte 1 of the packed dword indexes a word
     table `DAT_00454d59` adjusting the texel, conditional remap through
     shade tables, then the table is zeroed. Exact semantics [OPEN].
   - `terrain_texture_maps_load` (0045549f) loads the displacement and
     shader PCXs, allocates 4 dword planes, packs texels through
     `terrain_texel_pack` (00455467): triples of source bytes
     (character/height/displacement) packed into dword texels with
     slope-normal bits - `(src+4)>>2` and a high bit set when the
     neighbour byte is zero.
   - mip pyramids: `mip_downsample_avg` (0045571b) 2×2 box average with
     transparent-zero handling (count of zero texels × 0x80 + 2 rounding;
     output 0 when all four zero) for character/color maps;
     `terrain_mip_chain_build` (00455393) builds the 9-level pyramid for
     the heightfield side.
3. **Semantic model** [INFER]: the character byte per terrain cell
   selects a 16×16 detail tile in the atlases; displacement perturbs
   texel positions/height for near-field texture, shader modulates
   shading, color supplies the detail color multiplied/blended over the
   base color-map texel (index 0 = transparent → fall back to base
   color). This is the near-field detail-texture mechanism of the voxel
   renderer - its application site in the renderer inner loop is the
   undecoded piece (voxel-renderer-spec §10 items).
4. **Type byte ≥ 0xf0** is the special/water class: suppresses normal
   ground-contact handling, selects water explosions/wreck-sinking
   (environment-spec §4). The type byte ALSO contributes numerically to
   height probes at a tiny scale - an oracle quirk, not semantics.

---

## 7. Comanche Gold vs Comanche 3 deltas

Evidence for what Gold added over DOS Comanche 3:

- **Port/tech**: Win32 + DirectX5/DirectSound + DirectMusic (vs DOS4GW),
  resolutions 320×240–1280×1024 plus stereo modes (VFX1, 3D-Max/LCD-Bios)
  in the Video menu [DATA - WC3.MNU]. 640×480 menu system. Exe name
  `WC3.EXE` = "Windows Comanche 3". Version VER=3.51.11.
- **Content**: campaigns split in WC3.MNU into **Silver Operations**
  (Gallant Venture, Frozen Friendship, Firm Resolve, Desert Endeavor -
  the C3 carryovers) and **Gold Operations** (Swift Justice, Providence,
  Far Reach, Kingpin, Southern Star - new in Gold) [DATA]. Matching
  split in the cinematics: the silver-campaign completion videos are
  8-bit palettized `KDVi` (C3-era encoder), the gold-campaign ones are
  24-bit `K24i` [DATA]. Training campaign (Fort Rucker…) separate.
- **Format continuity**: mission files self-describe as
  `;File format: Comanche III` - CG is a superset of the C3 mission
  format [mission-format]. New-in-Gold header ordnance fields: Artillery
  and SideWinders (the C3 header had none; the `ARTI` trigger verb and
  weapon class 6 homing override are Gold additions) [INFER - consistent
  across mission-format, hud-spec, trigger evidence].
- **Assets**: DOS C3 used `RESOURCE.RES` + loose files; Gold uses PFF2
  archives [README]. `RESOURCE.PFF` and `CGOLD.PFF` in the Gold install
  carry identical copies of WC3.MNU (12610 bytes, byte-identical content)
  [DATA] - asset overlap/duplication across archives is real; the CGOLD
  archive is the mission/campaign content, RESOURCE the shared
  shell/core art [INFER].
- **Multiplayer**: NovaWorld lobby integration (browser or NovaWorld
  client select `|BA=0/1` in WC3.MNU) is a Gold addition; IPX/modem/
  serial are C3-era carries [INFER].
- Music: standard MIDI + DirectMusic dynamic playlist - the DOS C3 used
  different music tech [INFER].

---

## 8. Open items consolidated

1. Southern Star (`c0`) campaign-completion cinematic guard - off-by-one
   verification at byte level.
2. Cheat-effect consumers of `DAT_004acd24` / `DAT_00449b38`; gate global
   `DAT_00436221` positive identification.
3. EFAMS / Ideal Altitude / Magic Pal Number / Obj Weight consumers.
4. Teramap detail application site in the voxel inner loop;
   `terrain_displacement_apply` exact semantics.
5. `|#x`-family numeric variable bindings (which letters map to which
   statistics) - table near `DAT_0041266c` / format helpers.
9. Whether any MSL/barometric altitude readout exists anywhere (MFD?);
   none found in HUD passes examined.
