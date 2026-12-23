# Asset extraction observations

Structural facts extracted from the `.AI`, `.MIS/.POS`, `.3DO`, and texture resources in `CGOLD.PFF` and `RESOURCE.PFF`. Confidence: [EXTRACT] direct structural extraction, [INFER] interpretation supported by several independent facts, [OPEN] unresolved.

Observations are tied to the canonical retail-install archives. CD filesystem copies can include copy-protection directory-record inflation and should not be used as byte-length references.

Archive precedence used here is the runtime-style order: `CGOLD.PFF` first, then `RESOURCE.PFF`. Theater remapping is relevant to some model names; the C1M1 census uses the green-theater substitutions described in `docs/specs/3do-format.md`.

## Mission type-list slots [EXTRACT]

A mission `.MIS` file begins with a counted list of `.AI` type names. The zero-based position in that list is the type index used by `.POS` records and by hard-coded engine template slots.

C1M1 contains 60 type-list entries. Its first entries are:

| index | C1M1 name | engine significance |
|---:|---|---|
| 0 | `playbuff` | player type; mission-dependent variant |
| 1 | `stinger` | fixed low slot |
| 2 | `dirtboom` | land explosion template |
| 3 | `wetboom` | water explosion template |
| 4 | `smoke` | smoke/fire template family |
| 5 | `rocket` | fixed low slot |
| 6 | `hellfire` | fixed low slot |
| 7 | `tracer` | fixed low slot |
| 8 | `dirthit` | fixed low slot / small impact-effect target |
| 9 | `nukeboom` | large explosion effect |
| 10 | `startpos` | mission marker, not an effect |
| 0xb | `airboom` | air explosion effect |
| 0xc | `chunk` | debris fragment |
| 0xd | `fire` | flamelet/fire emitter visual |
| 0xe | `deadcopt` | crash-wreck template |
| 0xf | `trail` | smoke-trail ribbon |
| 0x10 | `deadefam` | aircraft crash-wreck variant |

Scanning the low 17 slots across the mission corpus shows 12 prefix variants, but the variation is narrow:

- Slots 1, 3, 4, 5, 6, 7, 8, 9, 0xb, 0xc, 0xd, 0xe, and 0xf have the same names in every scanned mission.
- Slot 0 varies among player types (`playxtrm`, `playbuff`, `player`).
- Slot 2 is either `dirtboom` or `dustboom`. Both are land-burst variants; the choice is theater/mission dependent.
- Slot 0x10 is either `deadefam` or `deadcoma`.
- Slot 0xa is always `startpos`.

This resolves the low-slot identities left open in the destruction and AI behavior specs: hard-coded type indexes 2/3 are the land and water explosion templates, 9 is `nukeboom`, 0xb is `airboom`, and 0xc is `chunk`. Slot 8's hard-coded target is the `dirthit` template in the mission type list.

## Effect `.AI` transcriptions [EXTRACT]

`plots` are shown as `near/medium/far` plot records in the form `verb,part,cutoff`. `move triple` is the raw three-value movement parameter tuple where present. `flags` is the raw seven-digit `.AI` flag field. A dash means no parameter/triple or no sound record.

| type | parts | plots | move | move triple | hp | flags | sound |
|---|---|---|---|---|---:|---|---|
| `ROCKET` | `rock_h.3do`, `rock_l.3do` | `FLR1,0,3` / `FLR1,1,999999` / `1PRT,1` | `ROCK` | - | 15 | `0100000` | - |
| `STINGER` | `stng_h.3do`, `stng_l.3do` | `FLR1,0,3` / `FLR1,1,999999` / `1PRT,1` | `STGR` | - | 15 | `0100000` | - |
| `SMOKE` | `smoke.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `5,7,32` | 1 | `0000000` | - |
| `FIRE` | `flames.3do` | `FACE,0,99999` / `FACE,0,0` / `FACE,0` | `FIRE` | `4,1,4` | 1 | `0000000` | `36,6,0x10000` |
| `CHUNK` | `deb01.3do`, `emb01.3do` | `1PR2,0,99999` / `1PR2,0,0` / `1PR2,0` | `TOSS` | - | 1 | `0100000` | - |
| `AIRBOOM` | `airboom.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `5,1,19` | 50 | `0000000` | - |
| `DIRTBOOM` | `dirtboom.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `4,2,23` | 2 | `0100000` | - |
| `WETBOOM` | `wetu.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `7,1,16` | 1 | `0000000` | - |
| `DUSTBOOM` | `dust.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `4,1,30` | 2 | `0100000` | - |
| `NUKEBOOM` | `nuke2.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `3,6,48` | 3 | `0100000` | - |
| `DIRTHIT` | `sparks.3do` | `FACE,0,999999` / `FACE,0,0` / `FACE,0` | `BOOM` | `5,1,7` | 1 | `0000000` | - |
| `TRAIL` | `tra_h.3do` | `GLUE,0,999999` / `GLUE,0,0` / `GLUE,0` | `BOOM` | `4,3,8` | 1 | `0000000` | - |
| `HELLFIRE` | `hell_h.3do`, `hell_l.3do` | `FLR1,0,3` / `FLR1,1,999999` / `1PRT,1` | `HELL` | `4,1,8` | 100 | `0100000` | - |
| `TRACER` | `bullet.3do` | `1PRT,0,4` / `NDOT,0,12` / `FDOT,0` | `BULL` | - | 1 | `0100000` | - |

Observations:

- `FIRE` is the only extracted effect type in this set with a sound triple: sound 36, volume 6, pitch scalar `0x10000`.
- For the flipbook explosion types, the third movement number equals the number of texture-frame face records in the corresponding model: 19 for `AIRBOOM`, 23 for `DIRTBOOM`, 16 for `WETBOOM`, 48 for `NUKEBOOM`, and 8 for `TRAIL`. This identifies it as the frame-count parameter [INFER].
- Projectile-like types carry the raw `0100000` flag pattern; pure visual effects generally carry `0000000`. `DIRTBOOM`, `DUSTBOOM`, and `NUKEBOOM` are exceptions and carry `0100000` despite being explosion visuals.
- Template hit points are not merely armor in every case. Explosion-spawning code copies template hit points into the spawned object, so values such as `AIRBOOM` hp 50 and `HELLFIRE` hp 100 are available to the damage/blast path as type-template data [INFER].

## Flipbook effect models [EXTRACT]

The major explosion effects are not mesh sequences. They are one static two-triangle quad plus consecutive face records, one face record per texture frame. The first face record carries the animation-frame count and animation register.

| model | face records | verts/tris | first animated face | texture frames | notable flags |
|---|---:|---:|---|---|---|
| `airboom.3do` | 19 | 4/2 | face 0, 19 frames, register 1 | `3EX_0000`..`3EX_0018` | all key byte `0x80`; all have z-mode `0x800`; some frames carry class bits `0x200`/`0x400` |
| `dirtboom.3do` | 23 | 4/2 | face 0, 23 frames, register 2 | `EXP01`..`EXP23` | all key byte `0x80`; bit-presence counts include `0x200` on 13 records and `0x400` on 11 |
| `wetu.3do` | 16 | 4/2 | face 0, 16 frames, register 1 | `WET01`..`WET16` | all key byte `0x80` and all hi-color flag `0x80` |
| `nuke2.3do` | 48 | 4/2 | face 0, 48 frames, register 6 | `NUKE2_01`..`NUKE2_48` | all key byte `0x80`; all double-sided; bit-presence counts include `0x200` on 26 records and `0x400` on 16 |
| `tra_h.3do` | 11 | 12/6 | face 0, 11 frames, register 3 | `STRAIL01`..`STRAIL05` with repeats | all key byte `0x80`, double-sided, hi-color |
| `hell_h.3do` | 12 | 68/60 | face 4, 8 frames, register 1 | `EX01`..`EX08` | flame flipbook faces use key byte `0x80` |

This is strong structural evidence for the consecutive-face flipbook mechanism decoded in the renderer: triangles reference the first face record, while the animation frame advances the effective face-record pointer through the consecutive texture-frame records [EXTRACT for layout; INFER for exact use of the register].

## `tra_h.3do` smoke-trail ribbon [EXTRACT]

`tra_h.3do` has 11 face records, 12 vertices, 6 triangles, and 3 normals. All six triangles reference face 0. It contains three independent two-triangle ribbon quads:

- Head/base vertices are indices 0, 1, 4, 5, 8, and 9. Their packed y values are even.
- Tail vertices are indices 2, 3, 6, 7, 10, and 11. Their packed y values are odd.
- The exact repeated coordinate groups are `[0,4,8]` for the shared head/start point and `[2,6,10]` for the shared tail/start point.
- Each ribbon segment uses two triangles: `(0,1,3)/(0,3,2)`, `(4,5,7)/(4,7,6)`, `(8,9,11)/(8,11,10)`.

This confirms the GLUE tagging mechanism: the odd low bit survives the model loader's y-right-shift as a tail-vertex marker, while even-y vertices are treated as head/base vertices. The geometry supplies three independent ribbon segments whose shared endpoints can be re-glued to the moving emitter [EXTRACT].

The texture frames are consecutive face records using `STRAIL01` once, `STRAIL02` twice, `STRAIL03` twice, `STRAIL04` three times, and `STRAIL05` three times. Face 0 carries 11 animation frames in register 3; all face records have flags `0xc8` and key byte `0x80`.

## `flare.3do` lens-flare card [EXTRACT]

`flare.3do` has 8 face records, 4 vertices, 2 triangles, and 1 normal. Its geometry is a flat square/diamond in the x/z plane:

- vertices at x/z corners `±32768`, y=0;
- two triangles covering the quad;
- no center vertex and no ring of outer vertices;
- both triangles reference face 0;
- face 0 is `LF00.PCX`, 8 frames, animation register 1;
- faces 0..7 use `LF00`..`LF07`, one texture frame per face record;
- all face records have flags `0xc8` and key byte `0x80`.

Therefore the flare asset itself is a single textured quad. It does not encode the center-plus-outer-vertex fan hypothesized in the ordnance spec. If the final lens flare is drawn as a fan or multi-billboard shape, the additional center/outer vertices are generated procedurally rather than stored in this `.3DO` [EXTRACT].

## Hellfire and tracer models [EXTRACT]

### `hell_h.3do`

- 12 face records, 68 vertices, 60 triangles, 33 normals, no attachments.
- Triangle face usage: face 0 has 16 triangles, face 1 has 16, face 2 has 16, face 3 has 8, and face 4 has 4.
- The body uses ordinary flat/untextured records plus `MSL01.PCX`; face records 4..11 are the consecutive flame frames `EX01`..`EX08`.
- Face 4 carries 8 animation frames in register 1 and flags `0xc8`; flame faces use key byte `0x80`.
- This confirms an animated exhaust/flame flipbook embedded after the static missile-body faces.

### `hell_l.3do`

- 3 face records, 12 vertices, 6 triangles, 3 normals, 1 attachment.
- Textures: `MSL03.PCX` on two faces and `MSL02.PCX` on one.
- No animation-register-bearing face.
- All key bytes are zero; flags are `0x48`.

### `bullet.3do`

- 1 face record, 4 vertices, 4 triangles, 4 normals.
- A small untextured tetrahedron-like elongated solid; every triangle references face 0.
- Face flags are zero, but face key byte +0x0f is `0x80`. In renderer terms this is an unlit/emissive key value, not the hi-color texture bit [INFER].

## USFLAG `.AI` and model evidence [EXTRACT]

`USFLAG.AI`:

| field | value |
|---|---|
| parts | `usflg_h.3do`, `usflg_m.3do`, `usflg_l.3do` |
| plots | `1PRT,0,10` / `1PRT,1,25` / `1PRT,2` |
| move | `TOWR` |
| move triple | `0,1,5` |
| hit points | 5 |
| flags | `1000000` |
| sound | none |

### High and medium flag models

`usflg_h.3do`:

- 7 face records, 87 vertices, 128 triangles, 87 normals.
- Textures: one untextured face, one `SAND03.PCX`, and consecutive `FLG0`..`FLG4` records.
- Face 2 (`FLG0.PCX`) carries 5 animation frames in animation register 1.
- Triangle usage is concentrated in faces 0/1, while face 2 has two triangles; faces 3..6 are consecutive flipbook frame records rather than independently referenced mesh groups.
- All face key bytes are zero; flags are only combinations of `0x8` and `0x40`. No `0x100`, `0x200`, `0x400`, `0x800`, or hi-color `0x80` flags.
- There are duplicate coordinate groups, but no odd-y GLUE tagging.

`usflg_m.3do` has the same structure with 80 vertices and 114 triangles. It also uses face 2 (`FLG0.PCX`) as a 5-frame animation-register-1 flipbook.

This confirms the flag-wave flipbook hypothesis for high/medium detail: wave motion is represented by stepping through `FLG0`..`FLG4` texture frames, not by CPU vertex deformation [EXTRACT for structure; INFER for visual intent].

### Low flag model

`usflg_l.3do`:

- 2 face records, 8 vertices, 4 triangles, 2 normals.
- Face 0 uses `FLG7.PCX`; face 1 uses `FLG8.PCX`.
- No animation-register-bearing face.
- Both faces use flags `0x48` and key byte 0.

The low-detail flag is therefore static geometry with two textured faces. No flipbook control is present in the low model [EXTRACT].

### Texture zero coverage

Measured plain PCX zero-index coverage:

| texture | dimensions | zero-index texels |
|---|---:|---:|
| `FLG0.PCX` | 32×32 | 532/1024 (52.0%) |
| `FLG1.PCX` | 32×32 | 501/1024 (48.9%) |
| `FLG7.PCX` | 16×64 | 863/1024 (84.3%) |

Since the flag faces have key byte 0 and no hi-color/deferred-class flags, these zero texels are ordinary palette-zero cutout areas rather than renderer alpha blending [INFER].

## C1M1 roster and transparency-class census [EXTRACT]

The C1M1 `.POS` spawn roster, after ignoring separator/empty records, is:

| type | type index | spawn count |
|---|---:|---:|
| `FUELTANK` | 17 | 9 |
| `OILTANK` | 19 | 4 |
| `GASPLNT1` | 21 | 1 |
| `GSPLNT14` | 23 | 1 |
| `HANGAR_D` | 25 | 3 |
| `HUMVEE` | 27 | 3 |
| `M35R` | 29 | 3 |
| `OAK4` | 31 | 230 |
| `OILTWR` | 33 | 1 |
| `PUMP` | 35 | 5 |
| `SCOBRA` | 37 | 1 |
| `SOCK` | 38 | 1 |
| `BRIDGE1` | 39 | 2 |
| `BRIDGE2` | 41 | 1 |
| `WTWR` | 42 | 1 |
| `M3` | 44 | 1 |
| `COMTWR` | 46 | 2 |
| `GDTOWER` | 48 | 2 |
| `BLDG2` | 50 | 1 |
| `DRUM` | 52 | 1 |
| `WAREHSE2` | 53 | 2 |
| `USFLAG` | 55 | 1 |
| `HELOPAD` | 56 | 1 |
| `SCUD` | 58 | 2 |

The face census below counts face records in every part slot selected for the green theater, including repeated use of the same rotor/model file in multiple slots. `0x200` and `0x400` are bit-presence counts, so combined class `0x600` is counted in both columns.

| type | move/hp | parts | face records | `0x100` | `0x200` | `0x400` | hi-color `0x80` |
|---|---|---:|---:|---:|---:|---:|---:|
| `FUELTANK` | `FUEL`/3 | 3 | 8 | 0 | 0 | 0 | 0 |
| `OILTANK` | `FUEL`/3 | 3 | 8 | 0 | 0 | 0 | 0 |
| `GASPLNT1` | `COLL`/50 | 3 | 14 | 0 | 0 | 0 | 0 |
| `GSPLNT14` | `COLL`/50 | 3 | 11 | 0 | 0 | 0 | 0 |
| `HANGAR_D` | `COLL`/30 | 3 | 17 | 0 | 0 | 0 | 0 |
| `HUMVEE` | `TRCK`/15 | 5 | 25 | 0 | 0 | 0 | 2 |
| `M35R` | `TRCK`/15 | 6 | 35 | 0 | 0 | 0 | 2 |
| `OAK4` | `TIPS`/6 | 7 | 8 | 0 | 0 | 0 | 0 |
| `OILTWR` | `FUEL`/15 | 3 | 8 | 0 | 0 | 0 | 0 |
| `PUMP` | `FUEL`/15 | 15 | 36 | 0 | 0 | 0 | 0 |
| `SCOBRA` | `HELO`/20 | 11 | 61 | 5 | 0 | 0 | 4 |
| `SOCK` | `SOCK`/1 | 4 | 4 | 0 | 0 | 0 | 0 |
| `BRIDGE1` | `FUNS`/45 | 3 | 13 | 0 | 0 | 0 | 0 |
| `BRIDGE2` | `DROP`/30 | 3 | 12 | 0 | 0 | 0 | 0 |
| `WTWR` | `FUEL`/15 | 3 | 11 | 0 | 0 | 0 | 0 |
| `M3` | `TNK2`/50 | 9 | 60 | 4 | 16 | 20 | 2 |
| `COMTWR` | `FUEL`/15 | 3 | 10 | 0 | 0 | 0 | 0 |
| `GDTOWER` | `FUEL`/15 | 3 | 13 | 0 | 0 | 0 | 0 |
| `BLDG2` | `COLL`/65 | 3 | 22 | 0 | 0 | 0 | 0 |
| `DRUM` | `BUST`/1 | 3 | 7 | 0 | 0 | 0 | 0 |
| `WAREHSE2` | `FUEL`/10 | 3 | 13 | 0 | 0 | 0 | 0 |
| `USFLAG` | `TOWR`/5 | 3 | 16 | 0 | 0 | 0 | 0 |
| `HELOPAD` | `NULL`/65 | 3 | 46 | 0 | 0 | 0 | 0 |
| `SCUD` | `FUEL`/25 | 5 | 32 | 0 | 0 | 0 | 2 |

### Census interpretation

1. `WTWR` has no deferred-class (`0x100`/`0x200`/`0x400`) or hi-color faces in any LOD. Its high model `wtr_h.3do` has only four face records: `DOM08`, `WTR01`, `WTR02`, and `DOM01`. The strut lattice is `WTR01.PCX`, a normal 128×128 paletted texture with 72.3% zero-index texels. Thus the water-tower lattice is ordinary palette-zero cutout, not deferred transparency [EXTRACT].
2. `OAK4` likewise has no special class or hi-color face records. Its foliage transparency is consistent with ordinary palette-zero cutout cards [INFER].
3. `SCOBRA` is the only C1M1 roster type with a plausible translucent canopy-like panel: high-detail `coah_bod.3do` face 17 is untextured, has 20 triangles, flags `0x900`, key byte `0x13`, and specular value 10. Because its key byte is not `0x80`, the renderer does not treat it as the always-invisible placeholder case. This is the strongest canopy-glass candidate in the roster [INFER].
4. The other `0x100` faces in `SCOBRA` are invisible animation placeholders, not canopy glass. In both body LODs, untextured faces 7 and 12 have flags `0x100`, key byte `0x80`, 5 animation frames, and register 5. Their following consecutive faces are `FLAM02A`..`FLAM02D` and `FLAM01A`..`FLAM01D`, respectively. Frame zero is invisible; subsequent frames are flame textures [EXTRACT].
5. `M3` uses `0x200`, `0x400`, and combined `0x600` faces in two 8-frame flipbook sequences. In each of the high and medium detailed turret/effect models, an untextured `0x100`+key-`0x80` placeholder face starts the sequence, followed by `MZS01`..`MZS07` or `MZF01`..`MZF07`. Across both sequences the exact class combination counts are four `0x100` placeholders, eight `0x200`, twelve `0x400`, and eight `0x600` textured frames. The `0x200`/`0x400` census columns count the `0x600` frames in both places [EXTRACT].
6. The MZS/MZF progression is structured, not random: the first two textured frames in each sequence use class `0x200`, the next three use `0x400`, and the final two use `0x600`. This ties the deferred classes to an animated effect sequence rather than general-purpose mesh transparency [EXTRACT].
7. Hi-color `0x80` is separate from deferred transparency. In this roster it occurs on `M1S01.PCX` special faces in `HUMVEE`, `M35R`, `M3`, and `SCUD` (`flags 0x888`) and on `COM13.PCX` rotor-blur faces in `SCOBRA` (`flags 0xc8`). These are not evidence of `0x100`/`0x200`/`0x400` alpha use [EXTRACT]. Their transparency mechanism is instead the byte-decoded hi-color filter filler: transformed texels are primary-shade-table rows applied to the existing framebuffer pixel, so `COM13.PCX` is a rotor-blur density mask rather than ordinary color art [BYTES].

## Hangar `.AI` family [EXTRACT]

All live hangar variants use move verb `COLL`, hp 30, no sound, and three `1PRT` LOD plot records. There is no hangar-specific `BUST` type.

| type | models | plot cutoffs |
|---|---|---|
| `HANGAR2` | `hnga_h/m/l.3do` | 20 / 60 / far |
| `HANGAR2G` | `hnga_h/m/l.3do` | 20 / 60 / far |
| `HANGAR2D` | `hngb_h/m/l.3do` | 20 / 60 / far |
| `HANGAR2S` | `hngc_h/m/l.3do` | 20 / 60 / far |
| `HANGAR_D` | `hgrb_h/m/l.3do` | 30 / 80 / far |
| `HANGAR_G` | `hgra_h/m/l.3do` | 30 / 80 / far |
| `HANGAR_V` | `hgrc_h/m/l.3do` | 30 / 80 / far |

`HANGAR2` and `HANGAR2G` both resolve to the green `hnga` models; `HANGAR2D` is the desert `hngb` set and `HANGAR2S` is the snow `hngc` set. The larger `HANGAR_D/G/V` family uses `hgrb/hgra/hgrc` respectively.

## Dead-variant `.AI` assignments [EXTRACT]

Archive scan of all `DEAD*` `.AI` names gives these move/hp groups:

| move | hp | count | type names |
|---|---:|---:|---|
| `BUST` | 1 | 2 | `DEADDCK2`, `DEADDOCK` |
| `BUST` | 6 | 1 | `DEADWTWR` |
| `BUST` | 10 | 3 | `DEADBRIK`, `DEADCTWR`, `DEADOILT` |
| `FALL` | 0 | 3 | `DEADCOMA`, `DEADCOPT`, `DEADEFAM` |
| `FALL` | 1 | 18 | `DEADAC13`, `DEADCAR1`, `DEADCAR2`, `DEADCAR3`, `DEADCAR4`, `DEADCHIN`, `DEADHOG`, `DEADLCA2`, `DEADLCAC`, `DEADNANU`, `DEADNEUS`, `DEADSAT2`, `DEADSHAL`, `DEADSU25`, `DEADYNK1`, `DEADYNK2`, `DEADYNK3`, `DEADYNK4` |
| `NULL` | 1 | 86 | `DEAD2S6M`, `DEADARTI`, `DEADBAG`, `DEADBAND`, `DEADBLD2`, `DEADBLD3`, `DEADBLD4`, `DEADBLD5`, `DEADBLDG`, `DEADBMP2`, `DEADBOX`, `DEADBRCH`, `DEADBRDM`, `DEADBRI2`, `DEADBRI3`, `DEADBRIG`, `DEADBUNK`, `DEADCTRL`, `DEADDOME`, `DEADDSH2`, `DEADEU3`, `DEADEU4`, `DEADFACE`, `DEADFIR`, `DEADFIR2`, `DEADFLAT`, `DEADFLT1`, `DEADFLT3`, `DEADFTRK`, `DEADFUEL`, `DEADGANT`, `DEADGAS`, `DEADGDTW`, `DEADGS11`, `DEADGS14`, `DEADGSP8`, `DEADGTNK`, `DEADHUM`, `DEADHUT`, `DEADHUT4`, `DEADHUT5`, `DEADIRA1`, `DEADIRA2`, `DEADLNG1`, `DEADLOCO`, `DEADM109`, `DEADM3`, `DEADM35`, `DEADM977`, `DEADM978`, `DEADMINE`, `DEADMLRS`, `DEADNTNK`, `DEADOAK`, `DEADOAK4`, `DEADOIL`, `DEADPINE`, `DEADPUMP`, `DEADRDRT`, `DEADRIG1`, `DEADRIG2`, `DEADRIG3`, `DEADRIG4`, `DEADRTWR`, `DEADRUIN`, `DEADSA2`, `DEADSA6`, `DEADSA9`, `DEADSAT1`, `DEADSCUD`, `DEADSHK4`, `DEADSHK5`, `DEADSHK6`, `DEADSHK7`, `DEADSILK`, `DEADSPLV`, `DEADSTK1`, `DEADSTK2`, `DEADSTPL`, `DEADT80`, `DEADTANK`, `DEADTRLR`, `DEADVULC`, `DEADW504`, `DEADW551`, `DEADWARE` |
| `NULL` | 5 | 1 | `DEADFISH` |
| `NULL` | 6 | 1 | `DEADPALM` |
| `NULL` | 30 | 1 | `DEADSWCH` |

Relevant structural assignments:

- `DEADBLDG` and `DEADBLD2` are `NULL` hp 1 generic rubble types using `deb3_h.3do` and `deb2_h.3do`. They are not collapsing `BUST` types.
- No `DEADHANG*` type exists in the scanned archives. Hangar destruction is therefore the live `COLL` behavior plus whatever replacement/rubble mechanism the mission or destruction path installs; it is not a hangar-specific dead `BUST` template [EXTRACT].
- `DEADWTWR` (`wtr_x.3do`) is `BUST` hp 6; `DEADCTWR` (`comtr_hk.3do`) and `DEADOILT` (`oiltr_x.3do`) are `BUST` hp 10. These tower husks retain collapse behavior after becoming dead variants.
- `DEADBRIK` is also `BUST` hp 10 and uses the two-piece `bwa_x01/bwa_x02` rubble pair.
- `DEADDOCK` and `DEADDCK2` are `BUST` hp 1.
- `DEADCOPT` (`hel3x_h.3do`), `DEADEFAM` (`comax_h/m.3do`), and `DEADCOMA` (`comax0_h/m.3do`) are `FALL` hp 0. They are crash templates rather than damageable static wrecks.
- Most ground-vehicle and building hulks are `NULL` hp 1, so they are inert persistent scenery once spawned.
- `DEADFUEL`, `DEADOIL`, and `DEADGAS` share the two-part `ota_x01.3do`/`ota_x02.3do` wreck pair and use `2PSC` in the near plot slot.
- `DEADBRIG` uses `rail-a_x.3do`; it is a static `NULL` wreck rather than a second collapsing bridge object.

## Consequences for existing specs

- The destruction spec's low-type-slot uncertainty is resolved for the mission format: index 2 is `dirtboom` or theater-variant `dustboom`, index 3 is `wetboom`, index 8 is `dirthit`, index 9 is `nukeboom`, index 0xb is `airboom`, and index 0xc is `chunk`.
- The ordnance spec's flare geometry should not assume a stored center-plus-outer fan in `flare.3do`; the asset is a two-triangle quad.
- The GLUE smoke-trail mechanism is confirmed at asset level by odd-y tail vertices in `tra_h.3do`.
- The 3DO renderer's consecutive-face animation mechanism is directly reflected in effect assets: one referenced base face followed by one face record per texture frame.
- The C1M1 census separates three different phenomena that should not be conflated in the renderer: ordinary palette-zero cutout (`WTWR`, trees, flags), hi-color/unlit surfaces (`0x80` key or hi-color flag), and deferred face classes (`0x100`/`0x200`/`0x400`) used by animated effect panels and possibly canopy glass.
- Remaining unresolved work is the runtime side rather than asset enumeration: exactly how animation registers are driven for flags/effects, how the TOWR live-to-dead transition selects replacement types, and the exact filler/blend semantics of classes `0x100`, `0x200`, `0x400`, and `0x600` [OPEN].
