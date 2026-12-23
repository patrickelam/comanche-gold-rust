# Audio assets, sound numbers, and positional-audio tables

Confidence tags: **[BYTES]** direct executable/archive bytes, **[DECOMP]**
Ghidra-decompile control/data flow, **[INFER]** reasoned interpretation,
**[OPEN]** unresolved.

This document covers asset inventory and positional/numbered sound playback.
Trigger-voice serialization semantics are in `audio-spec.md`; music playback is
in `music-spec.md`.

## 1. Mounted archives and audio asset census [BYTES]

WC3.EXE contains archive strings for `CGOLD.PFF`, `RESOURCE.PFF`, and the CD
path `KDV.PFF`; it does not reference or mount `AUDIO.PFF`. `CGOLD.PFF` is the
operative sample/music archive for the Comanche Gold executable.

| archive | audio-relevant population | notes |
|---|---:|---|
| `CGOLD.PFF` | 994 `.WAV`, 101 `.MID`, 4 `.KDA`, 16 `.MPL` | canonical mounted asset source; sample and MIDI payloads inspected here are plaintext |
| `AUDIO.PFF` | 987 `.WAV`, 100 `.MID` | not referenced by the executable; spot-checked members have the same archived sizes as their `CGOLD.PFF` counterparts but do not start with plaintext RIFF magic (`INTROL.WAV`, `INTROR.WAV`, `INSIDE.WAV`, `WATEREXP.WAV`, `BEEP2.WAV`, `LOOPL.WAV`, `INST001.WAV` start `52 31 68 3a` / `R1h:`) |
| `RESOURCE.PFF` | no `.WAV`/`.MID`/`.KDA` members | missions, placements, models, images, text |
| `MISSIONS.PFF` | no audio members in the in-hand archive | models and `.AI` only |
| `KDV.PFF` | 12 `.KDV` streams | cinematic streams, not entries in the sound-number table |

Canonical plaintext magic in `CGOLD.PFF`:

- `.WAV`: `52 49 46 46` `RIFF`, then `WAVE`. Stock examples are PCM format 1,
  mono, 8-bit. `INSIDE.WAV`, `BEEP2.WAV`, `MISSILE.WAV`, and `LOOPL.WAV` use
  22050 Hz; instructor example `INST001.WAV` uses 11025 Hz. `WATEREXP.WAV` has
  an 18-byte `fmt ` chunk and an intervening `fact` chunk before `data`, so
  readers must walk RIFF chunks rather than assume a fixed 44-byte header.
- `.MID`: standard `4d 54 68 64` / `MThd` SMF header.
- `.KDA`: `53 41 4d 50` / `SAMP` native sample header, described below.

## 2. Sound-number-to-file table [BYTES+DECOMP]

The executable initializes the numbered sample table in the byte range
`0x004beaa1..0x004bed08`. Each entry is a repeated instruction triple:

```text
mov esi, <filename string>
mov edx, 0x00401f04 + 4*(number-1)
call 0x004016f3            ; sample loader/registrar
```

Ghidra's decompile of the host routine exposes the sequence of loader calls but
not the filename register setup. The filename strings are contiguous at
`0x004be8d7..0x004bea9f`. At playback, `sound_play` (`00401642`) treats an
`EAX` value below `0x41` as a sound number and loads the sample pointer from
`DAT_00401f00 + number*4`. Slot 0 at `0x00401f00` is never initialized by this
sequence; numbers 1–41 are the meaningful stock assignments.

| sound number | table slot | file | observed/inferred use |
|---:|---|---|---|
| 0 | `00401f00` | - | unassigned/null in stock initialization |
| 1 | `00401f04` | `thunk.kda` | very short mechanical click/thunk |
| 2 | `00401f08` | `inside.wav` | cockpit/internal helicopter loop |
| 3 | `00401f0c` | `rotor.kda` | external rotor loop |
| 4 | `00401f10` | `waterexp.wav` | water explosion; positional water impact uses AH=4 |
| 5 | `00401f14` | `alert.wav` | alert |
| 6 | `00401f18` | `explode.wav` | land explosion; positional land impact uses AH=6 |
| 7 | `00401f1c` | `gun.wav` | gun |
| 8 | `00401f20` | `gear.kda` | landing gear |
| 9 | `00401f24` | `door.kda` | door/canopy |
| 10 | `00401f28` | `tankboom.wav` | vehicle/tank explosion |
| 11 | `00401f2c` | `debris.wav` | debris impact |
| 12 | `00401f30` | `cannon.wav` | cannon fire |
| 13 | `00401f34` | `warntorq.wav` | torque warning |
| 14 | `00401f38` | `warnlock.wav` | lock warning |
| 15 | `00401f3c` | `debris2.wav` | debris variant |
| 16 | `00401f40` | `debris3.wav` | debris variant |
| 17 | `00401f44` | `hitbymis.wav` | hit-by-missile event |
| 18 | `00401f48` | `missile.wav` | rocket/missile flight loop; rocket and missile spawns hardcode `0x12` |
| 19 | `00401f4c` | `artil.wav` | artillery |
| 20 | `00401f50` | `cplt029.wav` | copilot voice line |
| 21 | `00401f54` | `base012.wav` | base/radio voice line |
| 22 | `00401f58` | `tranloop.wav` | transport/helicopter loop |
| 23 | `00401f5c` | `bird.wav` | tree/bird ambient sound; `.AI` pine-tree example uses sound number 23 |
| 24 | `00401f60` | `kill001.wav` | kill/voice line |
| 25 | `00401f64` | `kill002.wav` | kill/voice line |
| 26 | `00401f68` | `kill003.wav` | kill/voice line |
| 27 | `00401f6c` | `kill004.wav` | kill/voice line |
| 28 | `00401f70` | `ocv099.wav` | opposing-force/voice line |
| 29 | `00401f74` | `ocv035.wav` | opposing-force/voice line |
| 30 | `00401f78` | `ocv009.wav` | opposing-force/voice line |
| 31 | `00401f7c` | `ocv010.wav` | opposing-force/voice line |
| 32 | `00401f80` | `ocv002.wav` | opposing-force/voice line |
| 33 | `00401f84` | `ocv011.wav` | opposing-force/voice line |
| 34 | `00401f88` | `ocv006.wav` | opposing-force/voice line |
| 35 | `00401f8c` | `ocv005.wav` | opposing-force/voice line |
| 36 | `00401f90` | `fire.wav` | persistent fire loop |
| 37 | `00401f94` | `comanche.wav` | Comanche rotor/aircraft loop |
| 38 | `00401f98` | `wing061.wav` | wingman voice line |
| 39 | `00401f9c` | `scrape.wav` | ground/scrape contact |
| 40 | `00401fa0` | `tank.wav` | tank/vehicle loop |
| 41 | `00401fa4` | `beep2.wav` | cockpit beep |

Cross-checks:

- Rocket spawn writes sound number `0x12`, range class 4, pitch `0x10000`;
  number 18 is `missile.wav` [BYTES].
- Land/water explosion setup uses packed `AX=0x0600` for land and `AX=0x0402`
  for water. In the positional-one-shot convention AH is the sound number and
  AL is the range class, so these are exactly sound 6/class 0 (`explode.wav`)
  and sound 4/class 2 (`waterexp.wav`) [BYTES].
- The `.AI` pine-tree sound triple uses number 23; number 23 is `bird.wav`,
  matching the asset semantics [BYTES].

## 3. `.KDA` sample assets [BYTES+DECOMP]

There are exactly four `.KDA` members in the operative `CGOLD.PFF` census. The
extension does not indicate a separate compressed codec in these files: all
four begin with the loader's native `SAMP` tag. `sample_load` (`004016f3`)
dispatches on the first dword in memory, not on the filename extension.

| file | archived size | payload length field | byte `+0xe` rate shift | nominal source rate | nominal payload duration |
|---|---:|---:|---:|---:|---:|
| `THUNK.KDA` | 51 | 35 (`0x23`) | 3 | 5512.5 Hz | 0.00635 s |
| `ROTOR.KDA` | 40,871 | 40,855 (`0x9f97`) | 1 | 22050 Hz | 1.853 s |
| `DOOR.KDA` | 37,427 | 37,411 (`0x9223`) | 1 | 22050 Hz | 1.697 s |
| `GEAR.KDA` | 34,140 | 34,124 (`0x854c`) | 1 | 22050 Hz | 1.548 s |

Observed 16-byte headers:

```text
THUNK.KDA  53 41 4d 50  23 00 00 00  00 00 00 10  00 00 03 00
ROTOR.KDA  53 41 4d 50  97 9f 00 00  00 00 00 10  00 00 01 00
DOOR.KDA   53 41 4d 50  23 92 00 00  00 00 00 10  00 00 01 00
GEAR.KDA   53 41 4d 50  4c 85 00 00  00 00 00 10  00 00 01 00
```

Header layout:

| offset | size | meaning |
|---:|---:|---|
| `+0x00` | 4 | ASCII magic `SAMP` (`0x504d4153` little-endian) [BYTES] |
| `+0x04` | 4 | unsigned little-endian payload length in bytes; in all four stock files exactly `archived_size - 16` [BYTES] |
| `+0x08` | 4 | stock bytes interpret as `0x10000000`; runtime loader overwrites the in-memory field with `0x20000000 >> rate_shift` after any quality downsample, so this is runtime step/state rather than a required asset-authored rate [DECOMP] |
| `+0x0c` | 1 | zero in all stock `.KDA` files; mixer reads this byte as part of its output scaling state [DECOMP, exact semantic open] |
| `+0x0d` | 1 | zero in stock files; loader clears it at runtime [DECOMP] |
| `+0x0e` | 1 | sample-rate downshift class. The WAV converter computes approximately `log2(round(44100 / source_rate))`; shift 1 corresponds to 22050 Hz, shift 3 to one eighth of 44100 Hz [DECOMP] |
| `+0x0f` | 1 | sample-format flag byte; zero in all stock `.KDA` files and in the 8-bit path [DECOMP] |
| `+0x10` | payload length | unsigned 8-bit mono PCM, silence/centre `0x80` [BYTES] |

The RIFF loader walks up to four chunks looking for `fmt ` and `data`, accepts
PCM mono or stereo and 8/16-bit input, and converts the input into this native
`SAMP` representation. For 8-bit mono assets the payload bytes are copied
directly. For stereo input it selects a channel stride rather than preserving
interleaving; 16-bit input is either kept in a 16-bit runtime path or
normalized to 8-bit depending on the mixer depth state. Optional runtime
quality reduction repeatedly averages sample pairs, halves the length, and
increments the rate-shift byte. Thus `.KDA` is best treated as a serialized
native mono sample payload, not as a compressed audio stream [DECOMP].

## 4. Menu/frontend digitized-music volume bytes [BYTES+DECOMP]

The digitized frontend loop assets are the four strings at:

- `0040e200` `INTROL.WAV`
- `0040e20b` `INTROR.WAV`
- `0040e216` `LOOPL.WAV`
- `0040e220` `LOOPR.WAV`

Immediately after the final NUL, `DAT_0040e22a` is an eight-entry volume table:

```text
index:   0    1    2    3    4    5    6    7
bytes:  00   0e   14   1f   2d   40   5a   80
decim.:  0   14   20   31   45   64   90  128
```

`DAT_00412652` is the menu-music volume index and is initialized to 3, making
the default byte `0x1f` (decimal 31). `intro_music_load`/`update`
(`0040e232`/`0040e321`) pack it as the volume byte with hardcoded pan bytes:
`(volume << 8) | 0x40` for the left-named channel and
`(volume << 8) | 0xc0` for the right-named channel [DECOMP].

## 5. Positional sound input packing and attenuation [DECOMP+BYTES]

### 5.1 Input packing

One-shot positional sound service `0040db62` uses the packed input:

```text
AX low byte  AL = attenuation/range class C
AX high byte AH = sound number N
```

The service stores AH as the pending sound number and uses AL as the shift
class. The explosion immediates `0x0600` and `0x0402` are direct byte-level
confirmation of this order [BYTES]. Persistent positional loops instead read
the same triple from object state:

- `DAT_00466580[obj]` = sound number
- `DAT_00466d80[obj]` = attenuation/range class
- `DAT_00467580[obj*4]` = base pitch/rate, `0x10000` normal

`.AI` sound triples map to these fields as template bytes/dwords `+0xb1`,
`+0xb2`, `+0xb4`.

Weapon-fire immediates decoded so far:

- WING mode-0 fire calls `0040db7e` at `0045c973` with `AX=0x0c02`:
  sound 12 (`CANNON.WAV`), range class 2. The call follows the WING muzzle
  part-offset calculation and immediately precedes noise byte write
  `DAT_004a6d80[obj] = 4`.
- The player/caseD mode-0 cannon branch writes noise byte 4 and latch
  `DAT_004aa802[obj] = 1`, then calls `004a8bee`. That helper contains no
  `0040db62`/`0040db7e` or mixer submission call. `FUN_004aa970` later ORs
  the per-object latch into byte `DAT_004aa96c`, which is offset `+0x2c` in
  the contiguous telemetry packet at `DAT_004aa940`, and clears the
  per-object lane. Render-side thunk `004b829c` loads `ESI=0x004aa940` and
  invokes the optional `FORC` module `MOVE` callback registered through
  `004b8230..004b8266`; the cannon latch therefore feeds the external
  force-feedback/telemetry module's event byte, not the audio mixer
  (`FORC` expansion as force feedback is an inference from the module tag
  and telemetry contents). These facts do not prove that player cannon fire
  is silent in the retail mixer, but they do prove that the WING positional
  report must not be copied onto the player path without further evidence.

### 5.2 Range classes

The nominal octagonal attenuation radius is:

```text
R(C) = 0x394a9c58 >> C
```

in the same fixed-point position units as object/camera coordinates. The x86
shift count is effectively masked to five bits; stock classes are small enough
that this wrapping is irrelevant. Larger classes therefore halve range per
step and also add a constant volume-table offset, making them quieter even at
the same normalized distance.

| class C | radius in raw fixed-point units |
|---:|---:|
| 0 | 961,191,000 |
| 1 | 480,595,500 |
| 2 | 240,297,750 |
| 3 | 120,148,875 |
| 4 | 60,074,437 |
| 5 | 30,037,218 |
| 6 | 15,018,609 |
| 7 | 7,509,304 |
| 8 | 3,754,652 |
| 9 | 1,877,326 |
| 10 | 938,663 |

Observed class usage:

- 0: land explosion one-shot
- 2: water explosion one-shot and WING cannon fire
- 4: normal rocket/missile loop and normal `.AI` sounds
- 5: softer `.AI` sounds
- 7: pine-tree ambient example
- 4–10: persistent fire, dynamically recomputed as `10 - min(life >> 4, 6)`

### 5.3 Distance fold and volume index

For camera-relative coordinate differences `dx`, `dy`, `dz`, the positional
code first rejects when either horizontal absolute component exceeds `R(C)`.
It then uses an octagonal maximum-plus fraction approximation twice:

```text
horizontal = max(|dx|, |dy|) + 5 * (min(|dx|, |dy|) >> 4)
distance   = max(horizontal, |dz|) + 5 * (min(horizontal, |dz|) >> 4)
reject if either fold exceeds R(C)
```

The volume-table index is:

```text
volume_index = (distance >> ((0x16 - C) & 0x1f)) + C*5
reject if volume_index >= 0x100
volume_byte  = distance_volume_table[volume_index]
```

The `C*5` term is deliberate: high classes are both shorter-ranged and quieter.
For low classes the far edge reaches indices near 229–254; high classes can hit
the `>=0x100` rejection before the nominal radius edge.

### 5.4 Bearing/pan calculation

The horizontal bearing is computed by the oracle angle helper (`00453c63`),
subtracted from camera yaw `DAT_0041be4c`, and reduced to the top byte:

```text
pan_byte = (object_bearing - camera_yaw) >> 24
```

The mixer parameter word passed to voice allocation is:

```text
mixer_param = (volume_byte << 8) | pan_byte
```

This matches the mixer packing already established for non-positional voices:
low byte pan/control index, next byte volume scalar.

### 5.5 Distance playback-rate table

One-shot positional sounds also use a 256-entry dword table at
`0x0040ddb4..0x0040e1b3`, indexed by:

```text
rate_index = distance >> 0x16
```

and pass the result as the playback-rate argument. The extracted entries match:

```text
rate[0] = 0x10000                              ; normal pitch/rate
rate[i] = round(327680 / (10*i + 1)), 1<=i<=255
```

Endpoint/spot values:

| index | rate hex | rate decimal |
|---:|---:|---:|
| 0 | `0x10000` | 65,536 |
| 1 | `0x745d` | 29,789 |
| 2 | `0x3cf4` | 15,604 |
| 3 | `0x294a` | 10,570 |
| 4 | `0x1f38` | 7,992 |
| 20 | `0x065e` | 1,630 |
| 100 | `0x0147` | 327 |
| 255 | `0x0080` | 128 |

The oracle performs **no bounds check** on the index
(`0040dc20 shr ecx,0x16` → `0040dc25 mov eax,[ecx*4+0x40ddb4]`). Index 256
corresponds to a distance of ~16.7M world units ≈ 192 ft (`0x15555`
units/ft), so every ordinary class-1/2 engagement reads past the table end
`0x0040e1b3` into the self-modifying `_TEXT` region - post-table dwords are
code bytes, zeros, ASCII strings, and pointers, overwhelmingly large values.
The reimplementation substitutes `POSITIONAL_RATE_BEYOND_TABLE = 0x800000`
(128× rate → ~10 ms tick) for indices ≥256, matching the oracle's dominant
OOB outcome; clamping to index 255 (`0x80`) instead produces degenerate
~11-minute sub-bass drones for 22050 Hz samples and instant-complete
silence for 11025/5512 Hz samples **[BYTES]**.

Thus distance is not only a gain control in the one-shot positional path: it
also lowers playback rate sharply. Persistent positional loops do **not** use
this table; they use their object base pitch plus a radial-velocity/Doppler
term in `004b2978`.

`0040db62` also generates `(rng >> 0x11) + 0x10000` and calls the mixer
continuation/queue entry `00401bbc` with that randomized rate after a
successful allocation. The exact musical/acoustic purpose of that continuation
call depends on the partially self-modifying mixer queue path and remains
[OPEN]; the distance-table rate, volume, and pan assignments themselves are
decompile-visible.

## 6. Exact positional volume table [BYTES]

`DAT_0040dcb4` is the 256-byte distance-volume lookup. Rows below are 16
consecutive table entries each, in hex:

```text
000: ff ef df d2 c7 bd b4 ac a5 9e 98 93 8e 89 84 80
010: 7c 78 75 71 6e 6b 68 66 63 61 5e 5c 5a 58 56 54
020: 52 50 4e 4d 4b 4a 48 47 45 44 42 41 40 3f 3d 3c
030: 3b 3a 39 38 37 36 35 34 33 32 32 31 30 2f 2e 2d
040: 2d 2c 2b 2b 2a 29 29 28 27 27 26 25 25 24 24 23
050: 23 22 22 21 21 20 20 1f 1f 1e 1e 1d 1d 1c 1c 1c
060: 1b 1b 1a 1a 1a 19 19 18 18 18 17 17 17 16 16 16
070: 15 15 15 15 14 14 14 13 13 13 13 12 12 12 12 11
080: 11 11 11 10 10 10 10 0f 0f 0f 0f 0f 0e 0e 0e 0e
090: 0d 0d 0d 0d 0d 0d 0c 0c 0c 0c 0c 0b 0b 0b 0b 0b
0a0: 0b 0a 0a 0a 0a 0a 0a 0a 09 09 09 09 09 09 09 08
0b0: 08 08 08 08 08 08 08 07 07 07 07 07 07 07 07 07
0c0: 06 06 06 06 06 06 06 06 06 06 05 05 05 05 05 05
0d0: 05 05 05 05 05 05 04 04 04 04 04 04 04 04 04 04
0e0: 04 04 04 04 03 03 03 03 03 03 03 03 03 03 03 03
0f0: 03 03 03 03 02 02 02 02 02 02 02 02 02 02 02 02
```

The mixer further scales the volume byte by the sample/runtime state before
multiplying by signed pan coefficients; this table is therefore a control
value, not directly a linear output amplitude.

### 6.1 Mixer amplitude and output saturation [DECOMP+BYTES]

Voice commit `00401ded` first shifts the packed volume byte right by the
sample scaling byte at sample header `+0x0c` plus one. Stock `.KDA` files and
the stock WAV conversion path have scaling byte zero, so control volume
`0xff` enters the pan multiply as `0x7f`. Each signed pan-table coefficient
is multiplied by that shifted volume with signed 8×8 multiplication. The
16-bit product is rounded by adding `0x7f`, doubled with wrapping 16-bit
arithmetic, and its high byte selects one of the synthesized integer-multiply
instruction templates at `0040ba10`. Negative products invert the high-byte
magnitude before selection, so rear/negative coefficients have a deliberate
one-unit rounding asymmetry.

The per-voice integer contributions accumulate independently into left and
right mixer accumulators. At the end of each output frame the accumulators
are arithmetic-shifted right by one and saturated to the signed range
`-0x1fff..=0x1fff` before being packed for output. Consequently a full-volume
hard-panned voice has normalized amplitude approximately `127/256`, a
full-volume front-centre voice contributes `76/256` per channel, and the
rear-centre negative side is exactly `-75/256` rather than `-76/256` after
the wrapping/rounding chain. Treating the distance-volume byte itself as a
linear `0..1` output gain therefore makes positional one-shots about twice
as loud as the oracle and materially increases host output clipping.

## 7. Exact pan coefficient table [BYTES]

`DAT_0040b810` contains 256 entries of two signed bytes. Rows below are raw
memory bytes; each pair is one pan index. Rows cover eight pan indices each:

```text
00-07: 4c 4c 4b 4c 4a 4d 49 4e 48 4f 47 50 46 51 45 52
08-0f: 44 53 43 54 42 55 41 55 40 56 3f 57 3e 58 3d 59
10-17: 3c 5a 3b 5b 3a 5b 39 5c 38 5d 37 5e 36 5f 35 5f
18-1f: 33 60 32 61 31 62 30 63 2f 63 2e 64 2d 65 2c 66
20-27: 2b 67 29 67 28 68 27 69 26 6a 25 6b 23 6b 22 6c
28-2f: 21 6d 20 6e 1f 6e 1d 6f 1c 70 1b 71 19 71 18 72
30-37: 17 73 16 74 14 74 13 75 11 76 10 77 0f 77 0d 78
38-3f: 0c 79 0a 7a 09 7a 08 7b 06 7c 05 7d 03 7d 02 7e
40-47: 00 7f fe 7e fd 7d fb 7d fa 7c f8 7b f7 7a f6 7a
48-4f: f4 79 f3 78 f1 77 f0 77 ef 76 ed 75 ec 74 ea 74
50-57: e9 73 e8 72 e7 71 e5 71 e4 70 e3 6f e1 6e e0 6e
58-5f: df 6d de 6c dd 6b db 6b da 6a d9 69 d8 68 d7 67
60-67: d5 67 d4 66 d3 65 d2 64 d1 63 d0 63 cf 62 ce 61
68-6f: cd 60 cb 5f ca 5f c9 5e c8 5d c7 5c c6 5b c5 5b
70-77: c4 5a c3 59 c2 58 c1 57 c0 56 bf 55 be 55 bd 54
78-7f: bc 53 bb 52 ba 51 b9 50 b8 4f b7 4e b6 4d b5 4c
80-87: b4 4c 4c b5 4d b6 4e b7 4f b8 50 b9 51 ba 52 bb
88-8f: 53 bc 54 bd 55 be 55 bf 56 c0 57 c1 58 c2 59 c3
90-97: 5a c4 5b c5 5b c6 5c c7 5d c8 5e c9 5f ca 5f cb
98-9f: 60 cd 61 ce 62 cf 63 d0 63 d1 64 d2 65 d3 66 d4
a0-a7: 67 d5 67 d7 68 d8 69 d9 6a da 6b db 6b dd 6c de
a8-af: 6d df 6e e0 6e e1 6f e3 70 e4 71 e5 71 e7 72 e8
b0-b7: 73 e9 74 ea 74 ec 75 ed 76 ef 77 f0 77 f1 78 f3
b8-bf: 79 f4 7a f6 7a f7 7b f8 7c fa 7d fb 7d fd 7e fe
c0-c7: 7f 00 7e 02 7d 03 7d 05 7c 06 7b 08 7a 09 7a 0a
c8-cf: 79 0c 78 0d 77 0f 77 10 76 11 75 13 74 14 74 16
d0-d7: 73 17 72 18 71 19 71 1b 70 1c 6f 1d 6e 1f 6e 20
d8-df: 6d 21 6c 22 6b 23 6b 25 6a 26 69 27 68 28 67 29
e0-e7: 67 2b 66 2c 65 2d 64 2e 63 2f 63 30 62 31 61 32
e8-ef: 60 33 5f 35 5f 36 5e 37 5d 38 5c 39 5b 3a 5b 3b
f0-f7: 5a 3c 59 3d 58 3e 57 3f 56 40 55 41 55 42 54 43
f8-ff: 53 44 52 45 51 46 50 47 4f 48 4e 49 4d 4a 4c 4b
```

Mixer interpretation [DECOMP]:

- The mixer loads each pair as a little-endian u16. In normal orientation it
  uses the high byte (the second byte shown in a pair) for one stereo output
  and the low byte (the first byte shown) for the other. If stereo-reverse
  state `DAT_0041ba6c` is nonzero, those bytes are swapped before use.
- The frontend names `INTROL`/`INTROR` and their hardcoded pan indices `0x40`
  and `0xc0` identify the intended normal orientation: pan `0x40` is left and
  pan `0xc0` is right. Under that orientation the second byte in each pair is
  the left coefficient and the first byte is the right coefficient.
- Coefficients are signed bytes. Negative values invert phase; they are not
  zero or clamped volume.

Cardinal points in normal orientation:

| pan index | stored pair | left coefficient (second byte) | right coefficient (first byte) | semantic |
|---:|---|---:|---:|---|
| `0x00` | `4c 4c` | +76 | +76 | front/centre mono |
| `0x40` | `00 7f` | +127 | 0 | left |
| `0x80` | `b4 4c` | +76 | -76 | rear/centre, right channel phase-inverted |
| `0xc0` | `7f 00` | 0 | +127 | right |

## 8. Persistent positional loops [DECOMP]

`004b2978` scans object slots each tick for active objects with a nonzero
range class. It applies the same radius, octagonal-distance, volume-index, and
bearing/pan calculation as the one-shot service, then:

1. computes a Doppler/radial-motion adjustment from object-relative velocity,
   bearing sine/cosine tables, and the object's base pitch;
2. rejects nonpositive/too-small rates (`<=0x7ff`);
3. looks for an existing voice already bound to the same object and sample;
4. updates that voice in place when found;
5. otherwise allocates/reuses a mixer voice and binds the object id in
   `DAT_0040b6dd[voice]`;
6. after the scan, stops voices whose object no longer produces a positional
   loop.

This is the mechanism for rotor, fire, tank, bird, missile, and other looping
object sounds. Range class 0 disables the positional loop even if a sound
number is present.

### 8.1 Comanche aircraft loop selection [BYTES+DECOMP]

The Comanche object tails rewrite the three persistent-loop fields used by
scanner `004b2978`. In the WING tail at `0045c883..0045c88f` and the caseD
tail at `004ab6ec..004ab6f8`, the object sound number is selected by camera
tracked-object override `DAT_00449af8`:

```text
sound_number = if object_index == DAT_00449af8 { 0x02 } else { 0x25 }
```

Sound number 2 is `INSIDE.WAV`; sound number `0x25` (37) is `COMANCHE.WAV`.
Thus `COMANCHE.WAV`, not generic rotor-loop entry `ROTOR.KDA` (sound 3), is
the exterior Comanche aircraft loop in these object tails. Interior camera
mode-table rows use aux5 to make `DAT_00449af8` the tracked aircraft object;
the valid missile-view handler resets the override to -1, so riding a missile
selects the exterior Comanche loop for the aircraft even though the missile
camera row carries aux5=1. See `camera-system-spec.md` for the camera-side
override writes.

Immediately after the sound-number write, the caseD tail derives the loop
base pitch and range class from rotor rail `DAT_0048ed80`:

```text
base_pitch  = (rotor_rail >> 0x0e) + 1
range_class = max(4, 0x0a - (rotor_rail >> 0x1b))
```

The range-class clamp is unsigned byte arithmetic after `neg`/`add` in the
oracle; for the physical nonnegative rail domain it is the simpler `max(4,
...)` form above. A full rail therefore uses normal pitch plus one and range
class 4, while a stopped/slow rail retains base pitch near 1 and expands the
positional radius toward class 10. The scanner consumes these mutable fields;
there is no separate flat cockpit rotor voice in the oracle object-audio path.

## 9. C1M1 instructor sound inventory [BYTES]

All C1M1-referenced instructor files exist as `.WAV` members. Sizes below are
archived byte sizes; because the payload includes the RIFF wrapper, payload
lengths are smaller.

| file | size |
|---|---:|
| `INST001.WAV` | 18,204 |
| `INST002.WAV` | 46,060 |
| `INST003.WAV` | 40,748 |
| `INST004.WAV` | 8,364 |
| `INST005.WAV` | 20,396 |
| `INST006.WAV` | 19,820 |
| `INST007.WAV` | 6,828 |
| `INST009.WAV` | 20,268 |
| `INST010.WAV` | 7,852 |
| `INST011.WAV` | 28,012 |
| `INST012.WAV` | 37,996 |
| `INST014.WAV` | 15,660 |
| `INST015.WAV` | 18,092 |
| `INST016.WAV` | 9,068 |
| `INST017.WAV` | 22,444 |
| `INST018.WAV` | 14,892 |
| `INST019.WAV` | 15,660 |
| `INST020.WAV` | 20,332 |
| `INST021.WAV` | 26,732 |
| `INST022.WAV` | 23,084 |
| `INST023.WAV` | 27,116 |
| `INST024.WAV` | 29,420 |
| `INST025.WAV` | 18,412 |
| `INST026.WAV` | 16,428 |
| `INST027.WAV` | 7,596 |
| `INST104.WAV` | 38,700 |
| `INST106.WAV` | 31,468 |
| `INST107.WAV` | 17,580 |
| `INST112.WAV` | 38,700 |
| `INST113.WAV` | 22,060 |
| `INST114.WAV` | 20,844 |
| `INST116.WAV` | 38,700 |
| `INST118.WAV` | 49,726 |
| `INST119.WAV` | 44,172 |
| `INST120.WAV` | 44,204 |
| `INST121.WAV` | 55,340 |
| `INST123.WAV` | 38,700 |
| `INST126.WAV` | 25,388 |
| `INST127.WAV` | 16,812 |
| `INST128.WAV` | 13,676 |
| `INST129.WAV` | 9,388 |
| `INST131.WAV` | 10,732 |
| `INST132.WAV` | 11,372 |
| `INST134.WAV` | 36,524 |
| `INST135.WAV` | 21,164 |
| `INST136.WAV` | 9,196 |
| `INST137.WAV` | 24,812 |
| `INST138.WAV` | 37,868 |
| `INST139.WAV` | 8,108 |
| `INST161.WAV` | 18,796 |
| `INST169.WAV` | 14,828 |

## 10. C1M1 trigger-audio rules [BYTES]

The extracted `C1M1.MIS` trigger section contains **57 `play` actions naming
51 distinct instructor files**. It contains **no `pend` actions and no `squa`
actions**. Conditions below preserve the source order and connectives; commas
inside the source are rendered as comma-separated operands. `andN`/`or` are
significant trigger connectives, not prose.

| # | exact condition chain | action |
|---:|---|---|
| 1 | `time, 0` | `play, INST001.wav` |
| 2 | `time, 3` | `play, INST002.wav` |
| 3 | `time, 8` | `play, INST003.wav` |
| 4 | `time, 12` | `play, INST004.wav` |
| 5 | `time, 14` | `play, INST104.wav` |
| 6 | `time, 18; and nearer, 800, J1; andN time, 20; and below, 5` | `play, INST106.wav` |
| 7 | `time, 22; and nearer, 800, J1; andN time, 25; and below, 5` | `play, INST107.wav` |
| 8 | `time, 25; and below, 5; and nearer, 250, J1; andN time, 75` | `play, INST005.wav` |
| 9 | `counter, 0; and nearer, 800, J1; andN time, 75; and above, 5; and time, 29` | `play, INST119.wav` |
| 10 | `counter, 6; and nearer, 800, J1; andN time, 75; and above, 5; and time, 35` | `play, INST120.wav` |
| 11 | `counter, 11; and above, 5; and time, 40; or farther, 800, J1; and counter, 0` | `play, INST121.wav` |
| 12 | `counter, 30; and nearer, 800, J1; andN time, 75; and above, 5; and time, 59` | `play, INST123.wav` |
| 13 | `counter, 18; and nearer, 650, J1; andN time, 75; and above, 5; and time, 43` | `play, INST113.wav` |
| 14 | `counter, 23; and above, 5; and time, 52; or farther, 800, J1; and counter, 5` | `play, INST112.wav` |
| 15 | `waypoint, P, A1; and damage, 40; and time, 53` | `play, INST007.wav` |
| 16 | `waypoint, P, A1` | `play, INST116.wav` |
| 17 | `waypoint, P, A1; and counter, 5; and faces, A4; or waypoint, P, A1; and counter, 5; and faces, A3` | `play, INST118.wav` |
| 18 | `nearer, 800, J5` | `play, INST114.wav` |
| 19 | `nearer, 800, J5; and weapon, 0` | `play, INST009.wav` |
| 20 | `killed, Z, 5` | `play, INST010.wav` |
| 21 | `waypoint, P, J3; or waypoint, P, J4` | `play, INST011.wav` |
| 22 | `waypoint, P, J3; or waypoint, P, J4` | `play, INST012.wav` |
| 23 | `nearer, 1000, WW; and intact, W` | `play, INST014.wav` |
| 24 | `nearer, 900, WW; and intact, W` | `play, INST015.wav` |
| 25 | `nearer, 100, J6; and below, 55; and damage, 30; and intact, W` | `play, INST016.wav` |
| 26 | `nearer, 1200, WC` | `play, INST134.wav` |
| 27 | `nearer, 1200, WC; and counter, 4` | `play, INST135.wav` |
| 28 | `nearer, 1200, WC; and counter, 8` | `play, INST136.wav` |
| 29 | `nearer, 950, WC; and counter, 9` | `play, INST137.wav` |
| 30 | `nearer, 450, WC; and counter, 13` | `play, INST138.wav` |
| 31 | `nearer, 30, J:; and damage, 30; and below, 3` | `play, INST139.wav` |
| 32 | `nearer, 1, WC; and alive, P; and below, 3; and counter, 1; or nearer, 1800, A8` | `play, INST018.wav` |
| 33 | `nearer, 1800, A8; and counter, 4; and faces, A8; and farther, 400, A8; andN counter, 5` | `play, INST019.wav` |
| 34 | `nearer, 1800, A8; and counter, 7` | `play, INST020.wav` |
| 35 | `nearer, 1800, A8; and counter, 8` | `play, INST021.wav` |
| 36 | `nearer, 1100, A8; and counter, 12` | `play, INST022.wav` |
| 37 | `nearer, 1100, A8; and counter, 15` | `play, INST023.wav` |
| 38 | `nearer, 1100, A8; and counter, 18` | `play, INST024.wav` |
| 39 | `nearer, 1100, A8; and counter, 18; and killed, Y, 3` | `play, INST025.wav` |
| 40 | `waypoint, P, A9` | `play, INST026.wav` |
| 41 | `time, 900; and nearer, 300, J1; and below, 5` | `play, INST129.wav` |
| 42 | `farther, 5000, A1; and farther, 5000, A2; and farther, 5000, A3; and farther, 5000, A4; and farther, 5000, A5; and farther, 5000, A6; and farther, 5000, A7; and farther, 5000, A8` | `play, INST126.wav` |
| 43 | `alive, P; andN below, 555` | `play, INST132.wav` |
| 44 | `alive, P; andN below, 555; and counter, 1` | `play, INST131.wav` |
| 45 | `killed, B, 1` | `play, INST161.wav` |
| 46 | `nearer, 1050, A3; andN weapon, 0` | `play, INST169.wav` |
| 47 | `time, 48; and nearer, 200, J1; and below, 5` | `play, INST027.wav` |
| 48 | `time, 75; and nearer, 200, J1; and below, 5` | `play, INST004.wav` |
| 49 | `time, 480; and nearer, 60, J1; and below, 5; andN waypoint, P, A1; andN waypoint, P, A8` | `play, INST129.wav` |
| 50 | `time, 481; and nearer, 60, J1; and below, 5; andN waypoint, P, A1; andN waypoint, P, A8` | `play, INST027.wav` |
| 51 | `time, 90; and nearer, 200, J1; and below, 5` | `play, INST128.wav` |
| 52 | `farther, 5200, A1; and farther, 5200, A2; and farther, 5200, A3; and farther, 5200, A4; and farther, 5200, A5; and farther, 5200, A6; and farther, 5200, A7; and farther, 5200, A8` | `play, INST127.wav` |
| 53 | `farther, 5200, A1; and farther, 5200, A2; and farther, 5200, A3; and farther, 5200, A4; and farther, 5200, A5; and farther, 5200, A6; and farther, 5200, A7; and farther, 5200, A8` | `play, INST128.wav` |
| 54 | `time, 903; and nearer, 300, J1; and below, 5` | `play, INST006.wav` |
| 55 | `time, 78; and nearer, 200, J1; and below, 5` | `play, INST006.wav` |
| 56 | `killed, B, 11` | `play, INST129.wav` |
| 57 | `nearer, 750, WO` | `play, INST017.wav` |

Repeated files are deliberate distinct rules, not extraction duplicates:

- `INST004.WAV`: rules 4 and 48
- `INST006.WAV`: rules 54 and 55
- `INST027.WAV`: rules 47 and 50
- `INST128.WAV`: rules 51 and 53
- `INST129.WAV`: rules 41, 49, and 56

### Destruction-trigger target groups [BYTES]

The C1M1 `.POS` group assignments separate visually related oil objects:

- group 0 contains one `COMTWR` and all five objects of type `PUMP`;
- group 1 (`B` in the zero-based group decoder) contains the four `OILTANK`
  objects among twenty total objects;
- group 14 contains the single `OILTWR`;
- group 25 (`Z`) contains nine `FUELTANK` objects.

The only destruction-threshold rules relevant to these objects are
`killed, Z, 5` (rule 20), `killed, B, 1` (rule 45), and `killed, B, 11`
(rule 56). No C1M1 KILL rule addresses group 0 or group 14. Destroying the
literal `PUMP` objects or the `OILTWR` therefore has no instructor
destruction acknowledgement in the stock oracle data. `WO` in rule 57 is a
positional reference to the group-14 oil tower and produces the approach
line `INST017.WAV`; it is not a destruction condition. Destroying five
group-`Z` fuel tanks or one group-`B` oil complex object is the path that
produces `INST010.WAV` or `INST161.WAV` respectively.

## 11. C1M1 timing implications [DECOMP+INFER]

1. Since C1M1 has no PEND/SQUA actions, the global PEND arming timer and SQUA
   cooldown cannot affect this mission. Only the shared PLAY trigger voice
   serializes instructor audio.
2. `TIME` conditions become true after their deadline rather than only at one
   exact tick. Plain scheduled lines such as rules 1–5 therefore remain
   eligible while the trigger voice is busy; PLAY's pre-latch retry behavior
   delays them rather than inherently dropping them.
3. Several conditions deliberately create time windows with `andN time, N`.
   The narrowest are rules 6 and 7: nominal two- and three-second windows
   (`18..20` and `22..25`) further constrained by proximity and altitude.
   Because the trigger interpreter runs every 32 ticks (about 0.533 s at the
   nominal 60 Hz tick), those windows contain only a few evaluations. A busy
   trigger voice can consume the entire window; if the other conditions then
   fail, the oracle can drop that line permanently. This is a secondary
   dropout/timing behavior, not an overlap mechanism.
4. Rules 47–51, 54–56, and the repeated use of `INST004/006/027/128/129` are
   remedial or fallback repetitions for the landing/hover instruction sequence.
   They reduce the effect of missed windows but do not remove the fundamental
   no-FIFO behavior.
5. Early timed lines are spaced approximately to their WAV durations, all at
   11025 Hz: `INST001` about 1.65 s, `INST002` about 4.17 s, `INST003` about
   3.69 s, `INST004` about 0.75 s, then `INST104` about 3.51 s. The mission
   script already assumes serialized playback; voice overlap is not required
   to explain the training briefing cadence.
