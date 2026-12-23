# .AI object behaviour format and binder specification

Target audience: implementers writing a clean-room clone of the Comanche
Gold object system **without access to WC3.EXE**. Everything required to
parse the shipped plaintext `.AI` files and reproduce the load-time
binding is either specified here or explicitly marked open.

Addresses are Ghidra/image-base absolute (image base `0x400000`).
For the `_TEXT` section of WC3.EXE:

```
file_off = addr - 0x400c00
```

Evidence classes:

- **[BYTES]** - direct bytes read from WC3.EXE or CGOLD.PFF.
- **[DECOMP]** - Ghidra decompile; reliable for control/data flow here,
  but register use in the hand-written lexer is occasionally invisible.
- **[INFER]** - reasoned interpretation; verify against golden-master
  behaviour before depending on it.
- **[OPEN]** - unresolved, not guessed.

Primary loader/binder evidence addresses: `0043622e`, `004368f9`, `00436cdd`,
`00437108`, `00437122`, `00436930`, `00452e38`, `00452e90`, `00452ec5`, and
`00453091`.

---

## 1. Container and lexical format [BYTES+DECOMP]

`.AI` files are plaintext entries inside PFF2 archives. CGOLD.PFF stores
them uncompressed and contiguously as ordinary file data. They use CRLF
line endings. `;` begins a comment extending to end of line.

The mission lexer, not a streaming parser, is shared with `.MIS` files:

- `mission_next_line` (`00452e90`) skips blank lines, comment lines and
  control whitespace. It returns with `EDI` at the first significant
  byte of a line.
- Spaces and commas are separators for filenames and numbers.
- `mission_read_string` (`00452e38`) reads at most 12 non-delimiter
  bytes and zero-pads a 13-byte destination. Delimiters are space,
  comma, semicolon and control bytes.
- `mission_read_number` (`00452ec5`) accepts an optional leading `-`,
  decimal by default, hexadecimal if the digits end in `H`/`h`, at most
  10 significant digits. Letters `A`-`F` are accepted case-insensitively
  for hex. Bad numbers abort with a `MISMGR` error.
- Display names are read by `mission_read_text` (`00453091`): at most 11
  bytes for `.AI` object names, stopping at space/control/semicolon and
  NUL terminating. The exact way embedded spaces are handled is open;
  shipped examples are short single tokens such as `RAH-66`, `TREE` and
  `UNKNOWN`.

Case is not significant for plot/move verbs. Object-type names read from
the mission type list are uppercased and space-padded before `.AI` is
appended; PFF lookup itself is case-insensitive.

---

## 2. Overall `.AI` document grammar [BYTES+DECOMP]

The canonical layout, with logically required lines shown:

```
; arbitrary comments are ignored
>g      ; green-theater marker
<green part lines, possibly none>
<
>d      ; desert-theater marker
<desert part lines, possibly none>
<
>s      ; snow/common-theater marker
<snow/common part lines, possibly none>
<<
<verb>,<base-part>,<cutoff>       ; high/detail plot slot
<verb>,<base-part>,<cutoff>       ; medium plot slot
<verb>,<base-part>                ; low/far plot slot, no cutoff read
<move-verb>
[rate]
[control]
[frames]
<
<0/1>       ; capability bit: collidable
<0/1>       ; capability bit: projectile
<0/1>       ; capability bit: landable

<0/1>       ; target bit: friendly team / hostile target
<0/1>       ; target bit: hostile team / friendly target
<0/1>       ; target bit: high-priority friendly-fire target
<0/1>       ; domain bit: air or goal, depending on object family

<hit points>
<object class>
<display name>
[sound number]
[volume]
[pitch]
<
```

Important parser facts:

1. The blank/comment lines have no semantic meaning. The lexer skips
   them. The seven booleans are positional in the order above.
2. The move parameter triple is optional. If fewer than three are
   present, parsing stops at `<`. If a third is present, subsequent
   lines are skipped until `<`.
3. The post-display-name triple is optional. If present it is exactly
   sound number, volume, pitch. The parser treats extra non-`<` data
   after the triple as a mission-format error.
4. In the shipped corpus most objects omit both optional triples.
   Projectiles/effects use the move triple; trees use the sound triple.

### 2.1 Theater-variant part blocks [DECOMP]

`0043622e` selects only one theater block. The mission header parser at
`00436930` stores:

```
theater_key = first_significant_mission_header_byte & 0x1f
```

For each `.AI` part marker the binder compares:

```
(marker_letter & 0x1f) == theater_key
```

The useful low-bit values are `g/G=7`, `d/D=4`, `s/S=19`. Upper and
lower case therefore compare identically.

While reading the selected block, additional `>` marker lines are
ignored as lines; parts are consumed until the next `<`. This produces
the shipped shorthand:

```
>g
>d
>s
common_part.3do
<<
```

If the selected theater has no dedicated part lines, the marker lines
fall through and the common lines after the last marker are used. After
the selected block the binder scans forward to `<<` without interpreting
the skipped theater-specific blocks.

---

## 3. Shipped-file behavioral facts [BYTES]

This section records semantic facts needed for the clean-room implementation
without reproducing original `.AI` file text. Byte offsets are retained only
as provenance for maintainers who possess the retail archive; they are
zero-based offsets within the retail `CGOLD.PFF`.

### 3.1 PLAYER.AI - player aircraft

Evidence anchor: the high-detail plot record `coma,0,24` begins at decimal
`48462334` (`0x2e379fe`).

| Field | Shipped value |
|---|---|
| plot slots | `coma,0,24`; `1prt,23,999999`; `1prt,23` |
| move routine | `plyr`, with no parameter triple |
| capability bits | collidable; not projectile; not landable |
| target/team bits | good-team bad-target; high-priority target; airborne |
| hit points | 20 |
| object class | 3 (helicopter) |
| display name | `RAH-66` |

The green theater block has 24 numbered parts (`;0` through `;23`) with
`cmah_*` high-detail parts, articulated gun/gear/wing parts, rotor blur
states, and `coma_l.3do` as the far/low-detail fallback. Desert and snow
blocks substitute `cmbh_*`/`cmch_*` fuselage-family parts but retain the
same indices.

### 3.2 HELLFIRE.AI - guided missile

Evidence anchor: the first high-detail plot record `flr1,0,3` begins at
decimal `47713380` (`0x2d80c64`).

| Field | Shipped value |
|---|---|
| parts | `hell_h.3do`, `hell_l.3do` |
| plot slots | `flr1,0,3`; `flr1,1,999999`; `1prt,1` |
| move routine | `hell` |
| move triple | rate 4, control 1, frames 8 |
| capability bits | not collidable; projectile; not landable |
| target/team bits | all zero |
| hit points | 100 |
| object class | 0 |
| display name | `UNKNOWN` |

This is the clearest proof of the optional move-parameter triple.

### 3.3 TRACER.AI - bullet projectile

Evidence anchor: the medium-detail plot record `ndot,0,12` begins at decimal
`48959079` (`0x2e67a87`).

| Field | Shipped value |
|---|---|
| parts | `bullet.3do` |
| plot slots | `1prt,0,4`; `ndot,0,12`; `fdot,0` |
| move routine | `bull`, with no parameter triple |
| capability bits | not collidable; projectile; not landable |
| target/team bits | all zero |
| hit points | 1 |
| object class | 0 |
| display name | `UNKNOWN` |

### 3.4 Trail effect - GLUE/BOOM

Evidence anchor: the high-detail plot record `glue,0,999999` begins at
decimal `48959576` (`0x2eb1058`).

| Field | Shipped value |
|---|---|
| parts | `tra_h.3do`; a commented-out `trail.3do` reference is not a part |
| plot slots | `glue,0,999999`; `glue,0,0`; `glue,0` |
| move routine | `boom` |
| move triple | rate 4, control register 3, frames 8 |
| capability bits | all zero |
| target/team bits | all zero |
| hit points | 1 |
| object class | 0 |
| display name | `UNKNOWN` |

### 3.5 Pine tree - LOD plot plus sound triple

Evidence anchor: the high-detail plot record `tr17,0,30` begins at decimal
`48427773` (`0x2e2f2fd`).

| Field | Shipped value |
|---|---|
| relevant part indices | 15..19 map to `pin_ho`, `pin_hp`, `pin_hq`, `pin_m`, and `pin_l` models |
| plot slots | `tr17,0,30`; `face,18,60`; `1prt,19` |
| move routine | `tips`, with no parameter triple |
| capability bits | collidable; not projectile; not landable |
| target/team bits | all zero |
| hit points | 6 |
| object class | 0 |
| display name | `TREE` |
| sound triple | sound 23, volume 7, pitch `0x10000` |

This is the key evidence for the post-name sound triple and for hexadecimal
number parsing with an `h` suffix.

---

## 4. Object type table layout [BYTES+DECOMP]

### 4.1 Object type record stride [BYTES]

The object type records at `DAT_0042e204` are **256 bytes (`0x100`)
apart**.

A `0x40` multiplier in Ghidra C text is a scaling artefact: expressions
such as `&DAT_0042e204 + index * 0x40` are pointer arithmetic in
four-byte units. Direct bytes at `object_behavior_call` (`00437108`,
file offset `0x36508`) begin:

```
c1 f3 08                shl ebx, 8          ; type index << 8
81 c3 04 e2 42 00       add ebx, 0x42e204   ; + type table base
```

Independent corroboration:

- savegame serialization computes type index as
  `(template - 0x42e204) >> 8`;
- the mission parser allows `0x80` types. `0x80 * 0x100 = 0x8000`, and
  `0x42e204 + 0x8000 = 0x436204`, exactly where the loader's patched
  object filename scratch area begins;
- the binder zeroes 56 dwords starting at `record+8`, extending beyond
  a hypothetical 64-byte record.

### 4.2 Type record byte map

`base = 0x42e204 + type_index * 0x100`

| Offset | Size | Meaning |
|---:|---:|---|
| `+0x00` | 8 | object type/base filename, uppercase and space padded; used to construct `<name>.AI` |
| `+0x08` | 4 | plot slot 0 routine pointer |
| `+0x0c` | 4 | plot slot 0 second numeric parameter: cutoff distance |
| `+0x10` | 4 | plot slot 0 first numeric parameter: base part |
| `+0x14` | 4 | plot slot 1 routine pointer |
| `+0x18` | 4 | plot slot 1 cutoff distance |
| `+0x1c` | 4 | plot slot 1 base part |
| `+0x20` | 4 | plot slot 2 routine pointer |
| `+0x24` | 4 | plot slot 2 base part / first numeric parameter |
| `+0x28` | 4 | move/physics routine pointer, copied to per-object tick vector |
| `+0x2c` | 4 | secondary type routine pointer, invoked by object placement/spawn path |
| `+0x30`..`+0x8f` | 96 | up to 24 part pointers, one dword each |
| `+0x90` | 4 | computed model bounding radius/extent, fixed point |
| `+0x94` | 4 | computed combined half-extent/centre value |
| `+0x98` | 4 | computed x/z-ish extent, fixed point [OPEN exact axis] |
| `+0x9c` | 4 | computed vertical extent/height offset, fixed point |
| `+0xa0` | 4 | hit points from `.AI` |
| `+0xa4` | 4 | computed radius minus radius/8 (`radius * 7/8`) |
| `+0xa8` | 4 | computed visibility/spacing radius used by spawn initialization |
| `+0xac` | 1 | object class byte |
| `+0xad` | 1 | object flags bitfield |
| `+0xae` | 1 | move parameter 2 (`control`) |
| `+0xaf` | 1 | move parameter 3 (`frames`) |
| `+0xb0` | 1 | move parameter 1 (`rate`) |
| `+0xb1` | 1 | optional sound number |
| `+0xb2` | 1 | optional sound volume |
| `+0xb4` | 4 | optional sound pitch/frequency value |
| `+0xb8` | 12 | display name, inferred location [INFER] |
| `+0xc4`..`+0xff` | 60 | reserved/zero padding in the 256-byte record [OPEN exact use] |

The display-name offset is inferred because `mission_read_text` writes
through `ESI` in hand-written assembly and Ghidra does not expose the
register setup in the decompile. It is the only plausible 12-byte slot
after `+0xb4` in the fixed record, but it needs byte-level confirmation.

### 4.3 Flags byte at `+0xad` [DECOMP]

The binder initializes the byte to `1` and then ORs in one bit for each
nonzero `.AI` boolean:

| `.AI` line order | Bit | File comment / meaning |
|---:|---:|---|
| 1 | `0x02` | Collidable |
| 2 | `0x04` | Missile / Projectile |
| 3 | `0x08` | Landable |
| 4 | `0x80` | Good Team - Bad Target |
| 5 | `0x40` | Bad Team - Good Target |
| 6 | `0x20` | High Priority Target - Friendly Fire System |
| 7 | `0x10` | Air in some files, Goal in others |

Bit `0x01` is always set by the loader. Its precise independent meaning
is open; it at least marks the template as valid/initialized in several
consumers. The contradictory `Air`/`Goal` comments are source comments,
not distinct parser fields: both feed bit `0x10`.

### 4.4 Object class byte at `+0xac`

Shipped comments repeatedly document:

```
0=UNK, 1=TNK/TRK/TaNK, 2=AIR, 3=COP/COPter, 4=GUN, 5=MSL/MiSsiLe
```

Spelling varies in data files but the numeric values are consistent.
Engine code additionally tests class `6` in several places; its meaning
is **[OPEN]**.

---

## 5. Load-time binding pipeline - `ai_objects_load_bind` (`0043622e`) [DECOMP]

### 5.1 Type filename construction and record clearing

For each mission object type index `t`:

1. `record = 0x42e204 + t*0x100`.
2. The 8-byte uppercase type name at `record+0` is copied over the
   `XXXXXXXX` portion of a filename template.
3. The first space in that 8-byte field is replaced by `.AI`; if no
   space exists the extension is written after byte 8. PFF lookup is
   case-insensitive.
4. The file is loaded into the shared mission lexer buffer by
   `00452dc5`.
5. 56 dwords at `record+8` through `record+0xe3` are zeroed before
   parsing. This clears plot/move hooks, part pointers, computed values
   and stats but not the 8-byte type name.

### 5.2 Part list and model cache

For each part line in the selected theater block:

1. The base part name is read into scratch as text.
2. The first `.` (or the end of the base name) has `.3DO` written over
   it. Thus `.AI` files normally omit the extension even though examples
   visually write `.3do`; the loader normalises either form.
3. The first 8 bytes of the normalized basename are looked up in a
   global dedupe table at `DAT_0041e788` (8-byte key pairs), count
   `DAT_00421dac`.
4. On miss, the key is appended. More than 400 distinct object parts
   aborts with `Mission Error: Too many object parts`.
5. `record+0x30 + slot*4` initially receives the **address of the model
   cache slot**, not the model pointer. `DAT_0042e200` counts slots.
6. Newly encountered names since watermark `DAT_00421db0` are loaded as
   `.3DO` through `00425b06`; the watermark then advances.
7. After all `.AI` files are read, the binder performs a final pass over
   every type and all 24 possible slots. Each non-null slot is replaced
   by `*(slot)`, converting cache-slot addresses into direct model
   pointers.

Maximum live part slots per object type: 24. PLAYER.AI uses exactly 24.

### 5.3 Plot routine lines

Exactly three plot routine lines are consumed. For each line the binder
first reads and resolves the four-letter verb, then reads numeric
parameters in source order.

```
line 0: fn0 = plot_bind(); record+0x10 = num0; record+0x0c = num1
line 1: fn1 = plot_bind(); record+0x1c = num0; record+0x18 = num1
line 2: fn2 = plot_bind(); record+0x24 = num0
```

Given the file comments `routine, base part #, cut off distance`, the
first numeric parameter is base part and the second is cutoff. The third
line normally omits the second numeric parameter; no cutoff is read for
it. The triplet is therefore an LOD chain:

```
slot 0 = near/high-detail routine,    cutoff at +0x0c, base at +0x10
slot 1 = medium routine,              cutoff at +0x18, base at +0x1c
slot 2 = far/low-detail fallback,                          base at +0x24
```

The cutoff is not a raw world distance. The plot routines compare it with
`high32(DAT_0042988a × (camera_forward_depth + type_radius))`. DAT_0042988a
is `(DAT_00429882 >> 0x18) << (DAT_004299c9 + DAT_004299c8)`. DAT_004299c8
is statically initialized to 1. In the normal cockpit frame DAT_004299c9 is
4, so at the stock zoom scalar 0x40000000 the scale is 0x800, making one
cutoff unit 2^21 world units (four terrain cells). In files small integers
such as `3`, `10`, `24`, `60` and sentinel-like `999999` occur.

### 5.4 Move verb binding and parameters

After the third plot line the binder reads one move token, resolves it
through the move table and writes:

```
record+0x28 = move_tick_fn
record+0x2c = move_spawn_or_type_hook_fn
```

It then optionally reads up to three numbers:

```
record+0xb0 = first   ; "rate" in HELLFIRE/trail comments
record+0xae = second  ; "control" / "control register"
record+0xaf = third   ; "frames"
```

Note the non-ascending byte order: first is at `+0xb0`, second at
`+0xae`, third at `+0xaf`.

### 5.5 Stats and sound tail

After `<` following the move section the binder reads:

```
if nonzero line1: flags |= 0x02
if nonzero line2: flags |= 0x04
if nonzero line3: flags |= 0x08
if nonzero line4: flags |= 0x80
if nonzero line5: flags |= 0x40
if nonzero line6: flags |= 0x20
if nonzero line7: flags |= 0x10
hitpoints -> record+0xa0 (dword)
object class -> record+0xac (byte)
display name -> inferred record+0xb8, max 11 chars + NUL
optional sound number -> record+0xb1 (byte)
optional volume       -> record+0xb2 (byte)
optional pitch        -> record+0xb4 (dword)
```

The tree example in §3.5 proves the order and the hex parser for pitch.

### 5.6 Post-processing geometry

If part slot 0 is present, only that first part's cached 3DO header supplies
extents. The exact signed scaling operation is:

```
scale_extent(v) = low32((int64(v) * 0x15555) >> 16)
```

`0x15555 / 65536` is approximately `1.333328` (4/3). The exact derived
fields are:

```
r3do = max(-min(header+0x24, header+0x1c), header+0x20, header+0x28)
record+0x90 = scale_extent(r3do)                         ; horizontal radius
record+0x98 = scale_extent(header+0x14)                  ; lower z offset
record+0x9c = scale_extent(header+0x18)                  ; upper z offset
record+0x94 = (record+0x9c + record+0x98) sar 1          ; signed midpoint
record+0xa4 = record+0x90 - (record+0x90 >>> 3)          ; 7/8 radius
record+0xa8 = (scale_extent(header+0x10) + record+0x90) >>> 1
```

The header dword layout and collision/culling consequences are specified in
`collision-spec.md` §6.

---

## 6. Four-letter verb encoding and lookup [BYTES+DECOMP]

### 6.1 Token normalisation

The binder reads the first four bytes at the lexer cursor as a dword,
then calls `token4_normalise` (`00436cdd`). The first bytes of
`ai_plot_routine_bind` at file offset `0x35cf9` are direct evidence:

```
8b 07                   mov eax, [edi]          ; first four token bytes
8b 1d fc e1 42 00       mov ebx, [0x42e1fc]     ; current type record
e8 d7 03 00 00          call 0x436cdd           ; normalize
```

The resulting canonical dword is big-endian in character order:

```
token32 = upcase(b0)<<24 | upcase(b1)<<16 | upcase(b2)<<8 | upcase(b3)
```

Lowercase ASCII letters are uppercased. Control bytes below `0x20` are
converted to spaces. Table entries store this dword little-endian in the
executable, so the keys appear byte-reversed as ASCII. Example: the
canonical token `PLYR` is integer `0x504c5952`, whose little-endian file
bytes are `52 59 4c 50` and therefore display as `RYLP`.

All valid plot/move verbs in the engine table are exactly four bytes, so
short-token padding behaviour is not exercised by the stock data.

### 6.2 Table layout [BYTES]

All three verb tables are contiguous in `_TEXT` and use 8-byte entries:

```
+0  u32 canonical_token32, little endian on disk
+4  u32 implementation/hook address
```

Terminal entries are eight zero bytes.

| Table | VA | File offset | Entries | End/terminator |
|---|---:|---:|---:|---|
| plot routines | `0x00436d30` | `0x36130` | 30 + zero | zeros at `0x00436e20..27` |
| move tick routines | `0x00436e28` | `0x36228` | 45 + zero | zeros at `0x00436f90..97` |
| move secondary routines | `0x00436f98` | `0x36398` | 45 + zero | zeros at `0x00437100..07` |
| `object_behavior_call` | `0x00437108` | `0x36508` | - | immediately follows |

Byte witnesses:

```
file 0x36130: 4b 4e 41 54 94 73 43 00
              K N A T  -> TANK plot, ptr 0x00437394

file 0x36228: 4b 4e 41 54 60 e4 45 00
              K N A T  -> TANK move tick, ptr 0x0045e460

file 0x362e0: 52 59 4c 50 c0 7e 4a 00
              R Y L P  -> PLYR move tick, ptr 0x004a7ec0

file 0x36398: 4b 4e 41 54 19 e4 45 00
              K N A T  -> TANK secondary, ptr 0x0045e419

file 0x36450: 52 59 4c 50 65 7d 43 00
              R Y L P  -> PLYR secondary, ptr 0x00437d65
```

`004a7ec0` is independently identified as the player flight-model body,
validating the byte order and pointer decode.

Lookup is a linear scan from index zero. A zero key means no match. For
an unknown plot verb the loader patches the verb and filename into:

```
MISSION: Unknown AI plot routine - 1234 in 12345678\r\n   at 0x00436867
```

For an unknown move verb it patches:

```
MISSION: Unknown AI move routine - 1234 in 12345678\r\n   at 0x004368c3
```

and aborts the load through the mission error reporter.

---

## 7. Engine plot-routine table [BYTES]

Implementation addresses below are decoded directly from the 30 table
entries. Names in parentheses are interpretive, not engine symbols.

| Verb | Plot implementation | Status / inferred use |
|---|---:|---|
| `TANK` | `0x00437394` | tank/vehicle plot, not used by stock CGOLD `.AI` corpus |
| `WTNK` | `0x004392f6` | second tank plot variant |
| `HELO` | `0x00459ea1` | helicopter plot |
| `WOLF` | `0x00459fd9` | coaxial/center-rotor helicopter plot used by WEREWOLF |
| `1PRT` | `0x00437623` | draw one indexed part; dominant stock verb |
| `GLUE` | `0x00438bf5` | attach/trail-following plot |
| `TRE5` | `0x0045efd6` | tree, trunk plus 5 clumps |
| `TRE6` | `0x0045fc0e` | tree, trunk plus 6 clumps |
| `TR17` | `0x0045f2ec` | tree, trunk plus 17 clumps |
| `EDIT` | `0x004376bc` | editor-only placeholder display |
| `2PRT` | `0x0043775f` | two-part plot |
| `2PSC` | `0x00437835` | two-part scale/variant plot |
| `TIRE` | `0x004378be` | tire/wheel? [OPEN] |
| `PUMP` | `0x00438410` | pump/animated structure? [OPEN] |
| `COMA` | `0x00439530` | Comanche articulated plot: rotors, gun, gear and control surfaces |
| `FACE` | `0x004374e7` | camera-facing billboard |
| `SOCK` | `0x0043805d` | socket/attachment plot [OPEN] |
| `NDOT` | `0x0043832f` | near tracer dot |
| `MDOT` | `0x00438321` | middle tracer dot |
| `FDOT` | `0x00438309` | far tracer dot |
| `AIRP` | `0x0045d915` | aircraft plot variant [OPEN] |
| `1PR2` | `0x0043a085` | one-part variant 2 |
| `2SA6` | `0x0043a126` | unknown animated/scale variant [OPEN] |
| `NANU` | `0x0043a311` | unknown unit plot [OPEN] |
| `SHAL` | `0x0043a9f6` | shallow/watercraft? [OPEN] |
| `FLR1` | `0x00437594` | floor/altitude-following projectile plot |
| `PROP` | `0x0045da05` | propeller/rotor plot [OPEN] |
| `CHIN` | `0x0045af2f` | Chinook/helicopter plot? [OPEN] |
| `CHI2` | `0x0045bd76` | second CHIN plot |
| `NULL` | `0x004548a0` | no-op/null plot |

Verbs positively observed in the shipped CGOLD.PFF `.AI` corpus:
`1PRT`, `GLUE`, `TRE5`, `TRE6`, `TR17`, `EDIT`, `2PSC`, `COMA`, `FACE`,
`NDOT`, `FDOT`, `1PR2`, `FLR1`. `MDOT` is engine-supported but was not
observed in the stock lines inspected.

---

## 8. Engine move-routine tables [BYTES]

Each move verb has **two** bound addresses:

- **tick** - copied from `record+0x28` into per-object vector
  `DAT_0043b2e0[obj]` and called once per simulation tick for active
  objects.
- **secondary** - retained at `record+0x2c` and invoked through
  `object_behavior_call` by the object placement/spawn iterator
  `00437fb2`. Most stock secondary entries point into or near the common
  object initialization body `00437122`; specialised entries customise
  construction/placement. Calling this exactly “spawn init” is
  **[INFER]**, but “not the per-tick dispatcher” is certain.

| Verb | Tick implementation | Secondary hook | Observed/inferred meaning |
|---|---:|---:|---|
| `TANK` | `0x0045e460` | `0x0045e419` | tank/tracked ground unit |
| `TRAC` | `0x0045e476` | `0x0045e419` | tractor/tracked unit? [OPEN] |
| `TRCK` | `0x0045e048` | `0x0045e419` | truck |
| `TNK2` | `0x0045e46b` | `0x0045e419` | second tank variant |
| `WTNK` | `0x0045e434` | `0x0045e419` | weapon/light tank variant [OPEN] |
| `WMSL` | `0x0045e455` | `0x0045e419` | wheeled/mobile missile launcher? [OPEN] |
| `WGUN` | `0x0045e44a` | `0x0045e419` | wheeled gun? [OPEN] |
| `TGUN` | `0x0045e43f` | `0x0045e419` | towed/tracked gun? [OPEN] |
| `TOWR` | `0x00438b07` | `0x00437311` | tower structure; used by some trees in stock data |
| `TOSS` | `0x00438823` | `0x004386d1` | debris ballistic toss |
| `FUEL` | `0x004389de` | `0x0043711d` | flammable fuel structure |
| `PUFF` | `0x0043915c` | `0x0043711d` | smoke/dust puff - ported `tick_puff_emitter_verb` |
| `CPUF` | `0x00439229` | `0x0043711d` | puff variant - ported `tick_puff_emitter_verb` |
| `LOCO` | `0x00438eed` | `0x00438e28` | locomotive - ported `tick_loco_car_slot` (consist link `00438e99`: z-nearest car ahead) |
| `BOXC` | `0x00438eed` | `0x00438e28` | boxcar - shares LOCO tick; ported `tick_loco_car_slot` |
| `BUST` | `0x00438cb4` | `0x0043711d` | collapsing/breaking structure |
| `GUN1` | `0x0045a0e4` | `0x0045e419` | gun emplacement type 1 |
| `GUN2` | `0x0045a443` | `0x0045e419` | gun emplacement type 2 |
| `GUN3` | `0x0045a842` | `0x0045e419` | gun emplacement type 3 |
| `GUN4` | `0x0045abe2` | `0x0045e419` | gun emplacement type 4 |
| `HELO` | `0x00459288` | `0x00459262` | AI helicopter |
| `WING` | `0x0045be4f` | `0x00437c7b` | fixed-wing aircraft |
| `SPIN` | `0x00438669` | `0x0043711d` | spinning object/rotor effect |
| `PLYR` | `0x004a7ec0` | `0x00437d65` | player flight model |
| `BOOM` | `0x004a8796` | `0x0043711d` | explosion/effect lifecycle |
| `SOCK` | `0x004381f7` | `0x00437345` | socket/attached object [OPEN] |
| `BULL` | `0x004a8d19` | `0x0043711d` | bullet/tracer projectile |
| `ROCK` | `0x004a9ab5` | `0x0043711d` | unguided rocket ballistics (table bytes `b5 9a 4a 00`; see §9.5c) |
| `STGR` | `0x004a8f0e` | `0x0043711d` | Stinger missile |
| `HELL` | `0x004a92eb` | `0x0043711d` | Hellfire missile |
| `EDIT` | `0x0043839c` | `0x0043839d` | editor placeholder |
| `FIRE` | `0x004a9dfe` | `0x0043711d` | flame effect |
| `FALL` | `0x0045e908` | `0x0043711d` | falling wreck |
| `AIRP` | `0x0045cedf` | `0x0045d9a2` | aircraft AI variant [OPEN] |
| `COLL` | `0x00439de4` | `0x0043711d` | static collidable structure |
| `TIPS` | `0x00439f90` | `0x0043711d` | tips-over destructible vegetation/object |
| `NANU` | `0x0043a4fb` | `0x0045e419` | naval unit; prefix `0x00458e00` + chassis `0x0045e6d0` (ai-vehicles-spec §9) |
| `SHAL` | `0x0043ac7a` | `0x0045e419` | shallow-draft unit; prefix `0x0043ac85` + chassis `0x0045e6d0` |
| `DROP` | `0x0045ec3a` | `0x0043711d` | dropping object/ordnance? [OPEN] |
| `BUNS` | `0x0043a506` | `0x0043711d` | unknown effect/unit [OPEN] |
| `FUNS` | `0x0043a59f` | `0x0043711d` | collapsing structure with delayed dead-type activation |
| `GULL` | `0x0045db03` | `0x0045e037` | seagull/bird? [OPEN] |
| `LCAC` | `0x0043b087` | `0x0045e419` | LCAC hovercraft; own extended body `0x0043b0a6+`, not `0x0045e6d0` |
| `CHIN` | `0x0045b14a` | `0x00459262` | Chinook/heavy helicopter? [OPEN] |
| `NULL` | `0x004386b1` | `0x0043711d` | static/no movement |

Verbs positively observed in stock CGOLD.PFF `.AI` files:
`PLYR`, `HELL`, `STGR`, `ROCK`, `BULL`, `BOOM`, `COLL`, `FUEL`, `TIPS`,
`FALL`, `BUST`, `TOSS`, `FIRE`, `TOWR`, `EDIT`, `NULL`.

### LOCO/BOXC consist death cascade [BYTES]

Verb `00438eed` byte-decode of the death paths:

- A child car loads its parent slot from `DAT_0048ad80` and, before
  copying the parent speed lane, tests the parent's hitpoint lane
  `DAT_0046cd80[parent]` at `00438efa..00438f01`. A nonpositive parent
  lane jumps straight to the dead tail - killing any consist car cascades
  down every car behind it, so destroying the lead locomotive stops the
  whole train.
- The shared dead tail `00439130` consumes one master-RNG draw
  (`00450876`, return-stamp `00439135`), installs wreck verb `0043893d`
  into the object verb lane `DAT_0043b2e0` - the consist verb never runs
  again for that car, even though the destruction retemplate later
  restores positive hitpoints - clears the activity byte `DAT_00466d80`,
  adds `draw >> 4` into the yaw lane `DAT_0047ed80` as a derail spin,
  calls `004a82f1`, and jumps into the countdown destruction body
  `00438a60`.
- The car's own hitpoint test `00439124` sits at the END of the verb,
  after integration: a car whose lane went nonpositive this tick still
  completes one final speed integration before falling into the same
  dead tail.
- Wreck verb `0043893d` continues animation accumulation, integrates
  position by the stored velocity lanes `DAT_00498d80`/`DAT_00496d80`
  with strong damping (subtracting roughly velocity/32 per tick), and
  falls through to `00438a60` when hitpoints are spent. This friction
  coast is not yet ported - dead cars stop at the retemplate rather than
  sliding out their remaining speed [OPEN].
- `00438a60` runs the countdown lane `DAT_0049cd80` with the
  ground-contact byte `DAT_004a2d80`, repeated scatter/debris helper
  `004386d1` bursts, the `DAT_0043d2e0 + 0x100` dead-type morph, kill
  bookkeeping `0043a7c8`, and the final verb/visibility change.

The many ground/naval/aircraft verbs are still important: they are
compiled into the retail binary and available to user missions or data
files not present in the inspected stock `.AI` corpus.

---

## 9. Runtime dispatch contract [DECOMP]

### 9.1 Move tick dispatch

Object construction copies the type record fields into per-instance
arrays. The common initialisation body `00437122` performs the relevant
copies:

```
obj_flags[i]      = record+0xad
obj_hitpoints[i]  = record+0xa0
obj_tick_fn[i]    = record+0x28       ; DAT_0043b2e0[i]
obj_template[i]   = record            ; DAT_0043d2e0[i]
obj_visibility[i] = record+0xa8-derived value
```

`sim_frame_step` (`00450958`) then does, for up to `0x800` object slots:

```
for i in 0..0x7ff:
    if obj_flags_byte[i] != 0:
        tick_counter ^= i
        obj_tick_fn[i]()       ; indirect call through DAT_0043b2e0[i]
        tick_counter ^= i
```

The self-cancelling XOR is present in the original. Its purpose is open;
it may be reentrancy/tamper detection or simply obsolete instrumentation.

### 9.2 Secondary/spawn-hook dispatch

`object_behavior_call` (`00437108`) recomputes:

```
record = 0x42e204 + type_index*0x100
current_type_record = record
call record+0x2c
```

Its only caller in the export is the placement iterator `00437fb2`, which
prepares position/orientation scratch fields before the call. Therefore
`+0x2c` is a type-specific placement/construction hook. Do not confuse it
with `+0x28`, the actual per-tick move routine.

### 9.3 `PLYR` example [DECOMP]

The `PLYR` tick target `004a7ec0` is the player flight-model body.
Already-decoded properties relevant to reproducing its contract:

- consumes control bytes in the `DAT_004c23xx` input array;
- applies thrust/torque and translational drag approximately
  `v -= v >> 4` per tick;
- integrates position with fixed-point velocity;
- uses sin/cos tables indexed by angle `>> 0x17`;
- aligns/settles against terrain on ground contact;
- shares the AI steering target-bearing machinery with other aircraft in
  the large surrounding body.

This is not a complete flight-model specification; it is included only
to establish that the table binding really is the runtime physics entry
point.

### 9.4 Explosion damage pulse - `LAB_004acbce` [BYTES]

`LAB_004acbce` is a 78-byte leaf routine at `0x004acbce..0x004acc1b`
that auto-analysis never partitioned (it sits in the exact gap between
`FUN_004acbab` and `FUN_004acc1c`). It is installed as an object tick
vector by the delayed-ignition timer `FUN_004acbab` when that timer's
count expires, immediately after `FUN_004acbab` re-templates the object
through `spawn_structure` (`004a863a`), which picks the terrain-dependent
land/water explosion template. It is therefore the **active damage phase
of ground/water explosions** (blast warhead objects created by missile
impacts and artillery).

Complete hand decode from direct bytes (`file_off = addr - 0x400c00`):

```
004acbce  dec  dword [edi*4 + 0x49cd80]   ; per-object countdown--
004acbd5  jle  004acbd8                   ; expired (<=0, signed): enter pulse
004acbd7  ret                             ; still counting: done this tick
004acbd8  call 0044fccd                   ; object_neighbor_collision_scan
004acbdd  jae  004acbe4                   ; CF clear: skip damage application
004acbdf  call 004aa0ab                   ; apply blast damage to victim
004acbe4  xor  eax, eax
004acbe6  mov  ebx, [edi*4 + 0x43d2e0]    ; object template pointer
004acbed  mov  al, [ebx + 0xb0]           ; move param 1 ("rate")
004acbf3  mov  [edi*4 + 0x49cd80], eax    ; countdown := rate
004acbfa  mov  eax, [edi*4 + 0x492d80]    ; pulse counter
004acc01  inc  al
004acc03  cmp  al, [ebx + 0xaf]           ; move param 3 ("frames")
004acc09  jae  004acc13                   ; pulses exhausted: retire
004acc0b  mov  [edi*4 + 0x492d80], eax    ; store incremented pulse count
004acc12  ret
004acc13  xor  al, al
004acc15  mov  [edi + 0x4452e0], al       ; obj_flags[edi] = 0: object dies
004acc1b  ret
```

Note the first instruction is `FF /1` (dec), not a call - the countdown
table `DAT_0049cd80` is shared with `FUN_004acbab`/`FUN_004a8796`.

The control skeleton is identical to the `BOOM` move tick `004a8796`
(countdown reload from `template+0xb0`, pulse count against
`template+0xaf`, retirement via flags byte zeroed) - `LAB_004acbce` is
the same pulse timer with a blast scan and damage application inserted
at each expiry. The `.AI` move parameters therefore mean:

- `rate` (`+0xb0`): ticks between damage pulses;
- `frames` (`+0xaf`): total number of damage pulses before the explosion
  object retires;
- total blast lifetime is `rate * frames` ticks after ignition.

Damage pipeline per pulse:

1. **Broad phase** - `object_neighbor_collision_scan` (`0044fccd`) walks
   the x-sorted object index in both directions from the explosion's
   position, skipping self and requiring object flags bit `0x02`
   (Collidable), breaking each direction when the x-separation exceeds
   `0x18fff9c` (just under `0x1900000` = 400.0 in 16.16 fixed-point
   world units). This is a hard x-window broad phase, not the blast
   radius itself.
2. **Narrow phase** - `object_collision_cylinder_test` (`0044fda0`)
   accepts a victim when the x/y/z separations fit inside the sum of the
   two per-object radii (array `DAT_00445ae0`), refined by a cylindrical
   height-overlap test using template extent fields `+0x90/+0x98/+0x9c`.
3. **Damage application** - `004aa0ab` subtracts the explosion object's
   hitpoints-array value (`DAT_0046cd80[edi]`, reused as the damage
   magnitude) from the victim's hitpoints (`DAT_0046cd80[esi]`).
   **There is no distance falloff: damage is binary in/out of the
   cylinder.** It then:
   - sets `DAT_0049cd80[esi] = 1`, forcing the victim's own countdown
     timer to expire on the next tick (cascades victim death/ignite
     processing);
   - sets a per-class damage-event byte at `DAT_004623c8 + victim_flags`;
   - if the victim survives and occupies a low slot (`esi < 10`,
     aircraft), calls `004aaa49` (player/aircraft damage feedback);
   - if the victim dies, writes the explosion owner's object id
     (`DAT_0049ed80[edi]`, captured in `DAT_004a7d88`) into the victim's
     killer-attribution slot `DAT_0049ed80[esi]`, and sets
     `DAT_00462c19 = 1` when the owner is the local player
     (`DAT_004a7d8c`) - kill credit;
   - updates the AI threat/aggro link `DAT_0048ad80` when the victim
     flags have bit `0x80` (Good Team - Bad Target), the attacker flags
     have bit `0x40` (Bad Team - Good Target), and the victim has no
     current threat link.

Friendly-fire rules: the scan filters only on the Collidable bit
(`0x02`); there is **no team filtering anywhere in the blast pipeline**.
Any collidable object inside the cylinder - friendly, enemy or neutral -
takes full damage. The explosion object itself is the only exclusion.

Victim-selection caveat [INFER]: because these functions use the custom
register convention, Ghidra hides the victim hand-off. The decompile
shows the scan iterating multiple neighbours while the damage call
happens once per pulse with `esi` as victim. Either the scan breaks out
on the first cylinder hit (one victim damaged per pulse, successive
pulses chewing through clustered victims every `rate` ticks), or the
carry-flag result of the last narrow-phase test gates damage of the
final scanned neighbour. Per-instruction decode of `0044fccd`'s loop
tail is needed to resolve which; no other outcome is consistent with
the visible control flow.

### 9.5 Weapon spawn dispatch - hard-coded type indexes [BYTES]

The weapon-fire branches inside the `PLYR` tick (`004a7ec0`, decompile
lines ~920-945) select on the weapon-class byte `DAT_0042e1f0`. The
EBX immediates at the direct call sites prove fixed low type-table
slots (recall type records are 256 bytes at `0x42e204 + index*0x100`):

```
weapon class 1  ammo pool DAT_004a3d80  spawn via FUN_004a8df9   type index 5
weapon class 2  ammo pool DAT_004a4d80  FUN_004a846d ebx=1       type index 1
weapon class 3  ammo pool DAT_004a4580  FUN_004a846d ebx=6       type index 6
weapon class 6  ammo pool DAT_004a5d80  FUN_004a846d ebx=6       type index 6,
                then overrides tick vector to FUN_004a96f5
```

Byte witnesses for the EBX loads immediately preceding each call:

```
004abcd3  bb 01 00 00 00   mov ebx, 1     ; class 2 branch -> call 004a846d at 004abcd8
004abcf9  bb 06 00 00 00   mov ebx, 6     ; class 3 branch -> call 004a846d at 004abcfe
004abd1f  bb 06 00 00 00   mov ebx, 6     ; class 6 branch -> call 004a846d at 004abd24
```

Identification of the classes/pools (independent mission-trigger
evidence: `trig_cond_ROCKETS` reads ammo byte at `0x4a3d7f+n`,
`trig_cond_STINGERS` at `0x4a4d7f+n`, `trig_cond_HELLFIRES` at
`0x4a457f+n`):

| Class | Pool | Type index | Weapon | Confidence |
|---:|---|---:|---|---|
| 1 | `0x4a3d80` | 5 | rockets (ROCK verb family) | high |
| 2 | `0x4a4d80` | 1 | Stinger (STGR) | high |
| 3 | `0x4a4580` | 6 | Hellfire (HELL) | high |
| 6 | `0x4a5d80` | 6 + tick override `004a96f5` | homing variant, see below | medium |

Because the EBX indexes are hard-coded immediates, type slots 1, 5 and
6 must hold the Stinger, rocket and Hellfire types in every mission -
the low end of the mission type list is engine-fixed, not
mission-defined [INFER: exact mandatory ordering of slots 0..N is not
yet pinned down].

`FUN_004a96f5` is a fully homing missile tick: it tracks the locked
target object in `DAT_0048ad80[obj]`, steers in bearing and elevation
toward it through the atan2-family helper `00453c63` with proportional
homing gains, requires the target's team flags (`& 0xe0`) for continued
track, and self-removes via `004aa0ba` after `0x5dc` (1500) ticks.
Class 6 is therefore a fire-and-forget homing weapon reusing the
Hellfire type template with a different guidance brain [INFER:
Sidewinder - consistent with the mission loadout ordering
"Stingers / Hellfire / Artillery / Wingmen / SideWinders", but not yet
proven by a trigger or string token].

`FUN_004a86dc` (wreck/fire spawner) is likewise template-indexed in EBX
at its call sites inside `004a7ec0`: `ebx = 9`, `0xb` or `0xc` depending
on context (death sequence and damage-effect spawns). These indexes are
additional engine-fixed low type slots for wreck/fire object types.

### 9.5c ROCK rocket ballistics - tick `004a9ab5` [BYTES]

The move-tick table entry for `ROCK` (file offset `0x436eff`, bytes
`4b 43 4f 52 b5 9a 4a 00`) binds tick implementation **`0x004a9ab5`**.
The neighboring region `0x004a8ab5..004a8bed` is unrelated hand-written
spawn/init-style code plus a tiny helper at `0x004a8aba` that copies the
terrain heightmap pointer `DAT_004291c4` into the self-modified sim
loop site `0x004507e2`. The ROCK tick body is
`0x004a9ab5..004a9ccf` inclusive, exactly preceding `FUN_004a9cd0`,
and decodes as a clean linear stream with no overlapping
instructions. Disassembly was done by direct byte extraction from the
PE `_TEXT` section (`file offset = va − 0x400c00`) and manual decode;
both shipped exe copies are byte-identical here.

Per-tick structure (`edi` = object index on entry, per the dispatcher
loop at `0x00450a08..00450a33`):

```
age = obj_age[edi] + 1                      ; DAT_0049cd80, dword
obj_age[edi] = age

if (age & 3) == 0:                          ; every 4th tick only
    if age > 0x384 (900): call 004aa0ba; ret        ; hard ttl
    call 0044fccd                                   ; neighbour collision scan
    if collision and hit_object(esi) != owner_link: ; DAT_0049ed80[edi]
        ; ---- impact on object ----
        hit.velx += rocket.velx sar 4       ; momentum transfer 1/16
        hit.velz += rocket.velz sar 4       ; per axis into DAT_00496d80/
        hit.vely += rocket.vely sar 4       ; 98d80/9ad80 of hit object
        ebx = 0xb; call 004a86dc            ; wreck/fire spawn, type 0xb
        jmp 004aa0fd                        ; despawn self, no return
    ; ---- motor + gravity + drag (falls into integration) ----
    acc_h DAT_004a7dc4 = 0;  acc_v DAT_004a7dcc = 0
    if age > 0x12c (300) and pitch > -0x31c71c40 (signed):
        pitch -= 0xb60b60                   ; nose-drop drift after burnout;
                                            ; cosmetic, no trajectory effect
    if age <= 0x78 (120):                   ; motor burn window
        if age >= 0xc (12): call 004a87d8   ; smoke-trail puff
        T = 0xc000                          ; thrust magnitude
        pi = pitch >> 0x17                  ; 512-entry table index
        acc_h -= 2*hi32(T * cos[pi])        ; signed horizontal magnitude
        acc_v += 2*hi32(T * sin[pi])
        yi = yaw >> 0x17                    ; DAT_0047ed80[edi] >> 0x17
        velx += 2*hi32(acc_h * sin[yi])     ; DAT_00496d80[edi]
        velz += 2*hi32(acc_h * cos[yi])     ; DAT_00498d80[edi]
        eax = 0                             ; suppresses gravity below
    g = 0
    if eax >= 0xf0 (240): g = gravity DAT_004a7dd8 * 8   ; lea ebx,[ebx*8]
    vely += g + acc_v                       ; DAT_0049ad80[edi]
    v -= v sar 7  for each of velx, velz, vely          ; drag, cl = 7

; ---- every tick (jnz target 0x004a9c3a) ----
newx = posx + velx;  newz = posz + velz;  newy = posy + vely
h = terrain_sample(newx, newz)            ; heightmap dword at
        ((newz+0x40000)>>7 & 0x3ff000) + ((newx+0x40000)>>0x11 & 0xffc)
        + DAT_004291c4, then al zeroed and >>3 (equivalent (h>>8)<<5)
if h < newy (signed):                     ; still airborne
    if newy > 0x7ffffff: newy = 0x7ffffff ; hard altitude cap
    store positions; ret
else:                                     ; terrain impact
    call 0044fccd
    if object hit (CF): jump back to object-impact path
    call 004a863a                         ; terrain-dependent explosion
    call 004aa0ba                         ; kill self
```

Constants and derived facts:

- **Thrust** `0xc000` (49152) applied every 4th tick during burn, so
  mean acceleration is one quarter of the per-application value.
- **Burn window** ages 12–120 inclusive of smoke; thrust itself
  applies for `age <= 0x78` (120). Smoke puffs start at age 12.
- **Gravity** is *not* continuous: zero during the burn (ages 1–120),
  zero while coasting (ages 121–239), and from age 240 (`0xf0`) onward
  `DAT_004a7dd8 * 8` per application tick - i.e. `−1552*8 = −12416`
  every 4th tick, averaging `−3104`/tick (twice the nominal global;
  compare bullets at `3/8` of the global per tick).
- **Drag** `v -= v sar 7` on all three axes, applied only on the
  every-4th-tick integration pass.
- **Position integration** is `pos += vel` with full velocity every
  tick, after the drag/thrust update on integration ticks.
- **ttl** hard kill at age > 900 (`0x384`) - checked only on
  integration ticks, so effective death ages are 901..904.
- **Nose-drop drift** `pitch -= 0xb60b60` per integration tick from
  age 300 down to a floor of `-0x31c71c40` (signed); purely visual
  since the motor is long dead.
- **Collision cadence**: object collision scan `0044fccd` runs only
  every 4th tick; terrain impact test runs every tick. No proximity
  fuze - endpoint-only collision, no mid-step sampling.
- **Launcher-protection**: a collision whose hit object index (`esi`)
  equals the owner link `DAT_0049ed80[edi]` is ignored for the tick.
- **Impact effects**: object hits transfer 1/16 of the rocket's
  velocity per axis to the victim and spawn the type-`0xb` wreck/fire
  effect (`004a86dc`), then despawn through `004aa0fd`; pure terrain
  impacts spawn the land/water explosion object `004a863a` and die
  through `004aa0ba`.
- **Altitude cap**: vertical position clamped to `0x7ffffff` maximum.

Rocket spawn side (`FUN_004a8df9`, weapon class 1, type index 5,
template record `0x42e704`): copies the spawn-position globals into
the position arrays, inherits launcher velocity **unhalved** (no
forward impulse - all acceleration comes from the tick thrust above),
inherits launcher attitude and angular-rate arrays, and initialises
the standard ordnance fields (`DAT_00447ae0 = 0x15555`,
mass/drag-class `0xaaaa8`, payload from template `+0xa0`, tick vector
from template `+0x28`). The initial pitch/yaw therefore aim the
thrust integration from the first integration tick.

Confidence: high on all constants and control flow above - every
instruction boundary is byte-verified and the body is linear except
the single backward jump (`jb 004a9aec`) and the forward
skip-integration jump (`jnz 004a9c3a`), both of which land exactly on
instruction boundaries. Open: which of `004531b0`/`004533b0` the
hardware treats as strictly sine vs cosine phase in this instance is
as documented in the flight-model spec; the sign convention of
`acc_h` (subtracted, then multiplied by the yaw sine/cosine) is
byte-exact but the compass orientation of the resulting horizontal
acceleration relative to world axes is inference from the table
documented ordering.

### 9.6 Plot dispatch [OPEN]

The exact render-side selection among plot slots 0/1/2 and use of the
cutoff fields has not yet been isolated byte-perfectly. The binder side
is exact as documented here. Likely render pseudocode, marked inference:

```
if distance < slot0.cutoff_scaled: call record+0x08 with base record+0x10
elif distance < slot1.cutoff_scaled: call record+0x14 with base record+0x1c
else: call record+0x20 with base record+0x24
```

Do not implement this as fact until the render call site is decoded.

---

## 10. Reimplementation checklist

A clone loader should implement these exactly before attempting physics:

1. Read mission type names in order, uppercase and space-pad to 8 bytes.
2. Construct `<type>.AI`, case-insensitive PFF lookup.
3. Parse CRLF text with semicolon comments, spaces/commas separators,
   decimal/optional-negative/trailing-H hex numbers.
4. Select the theater block using `letter & 0x1f`; reproduce the
   common-parts fall-through behaviour.
5. Dedupe part names globally by first 8 bytes of basename, max 400,
   load `.3DO` once, resolve final part slots to direct model pointers.
6. Parse exactly three plot lines and bind canonical verbs using the
   plot table.
7. Parse one move verb plus optional rate/control/frames triple.
8. Populate the 256-byte type record offsets and bit meanings exactly,
   including the odd ordering `+0xb0`, `+0xae`, `+0xaf`.
9. Parse flags, hit points, class, display name and optional sound
   triple.
10. Install `+0x28` into per-object tick vectors and reserve `+0x2c` for
    placement/spawn-time dispatch.

---

## 11. Open items, honestly stated

1. **Display-name offset.** `+0xb8` is inferred, not byte-proven. Decode
   the register setup around the `00453091(0xb)` call.
2. **Plot dispatch.** Which distance register/value is compared to the
   cutoff fields and how cutoffs are scaled is unresolved.
3. **Plot routine semantics.** Only names/addresses are exact here. The
   implementation bodies, especially `COMA`, `TRE5/6/TR17`, `FLR1`,
   `FACE`, `NDOT/FDOT`, need independent per-instruction decode.
4. **Move routine bodies.** `PLYR`, `ROCK`, `BULL`, `HELL`, `STGR`,
   `BOOM`, `FIRE`, `NULL`, `EDIT`, `SOCK`, `FUEL`, `TIPS`, `FUNS`,
   `TOWR`, `BUST`, `TRCK` and the tracked `TRAC` chassis now have
   byte-level decode notes here or in the referenced specialized specs.
   The remaining high-priority open bodies/branches are the `HELO`
   terrain-avoidance decision ordering, the overlapping scan helper
   `0045a259`, and the less-used naval/unit verbs.
5. **Secondary hook contract.** It is clearly invoked from placement and
   clearly distinct from tick dispatch, but exact register inputs/outputs
   for specialised constructors are not yet documented.
6. **Move parameters.** File comments say rate/control/frames. Their
   exact consumers and scaling are open. `control register` may index a
   control/animation channel rather than being a simple scalar.
7. **Class 6.** Engine code tests object class 6 but shipped comments
   document only classes 0..5.
8. **Reserved record tail.** `+0xc4..+0xff` may be unused padding or may
   hold fields written by code outside the `.AI` binder.
9. **Corpus coverage.** The observed verb census is from CGOLD.PFF.
   MISSIONS.PFF/RESOURCE.PFF/KDV.PFF may contain additional `.AI` files
   using presently unused engine verbs.

---

## 12. Object placement and spawn-chain byte decode

### 12.1 Type-record stride is definitively `0x100` [BYTES]

Every spawn-side type-record resolution inspected in direct bytes uses:

```
shl ebx, 8                  ; type index * 0x100
add ebx, 0x42e204           ; type table base
```

The complete 9-byte witness `c1 e3 08 81 c3 04 e2 42 00` occurs at
`00437108` (`object_behavior_call`), `00437baf` (the `.POS` object
loader), `00437f78`, `004a846d` (`spawn_dynamic_vehicle`),
`004a86dc` (`spawn_wreck_or_fire`), and the other specialized spawn
bodies. There is no `0x40`-byte record stride anywhere in this chain.
The `*0x40` form in decompile output is dword-pointer scaling:
`0x40` dwords are `0x100` bytes.

`object_behavior_call` itself is exactly:

```
record = 0x42e204 + (type_index << 8)
DAT_0042e1fc = record
call dword [record + 0x2c]
```

The stale fn-db note describing `spawn_dynamic_vehicle` as using
64-byte type records is therefore wrong; its first two instructions are
the same `shl ebx,8; add ebx,0x42e204` pair.

### 12.2 `.POS` record layout and placement loop [BYTES+DECOMP]

The real serialized placement loader is `00437b19`, not `00437fb2`.
It consumes a byte stream of 28-byte records interspersed with 4-byte
separator dwords `ff ff ff ff`. A record is:

| Offset | Size | Meaning |
|---:|---:|---|
| `+0x00` | 1 | object type index |
| `+0x01` | 1 | packed unit byte: low 6 bits unit id, high 2 bits flag overrides |
| `+0x02` | 1 | initial route waypoint index |
| `+0x03` | 1 | initial object control/state byte |
| `+0x04` | 4 | world x, little-endian dword |
| `+0x08` | 4 | world z, little-endian dword |
| `+0x0c` | 4 | initial altitude; zero requests terrain snapping |
| `+0x10` | 4 | initial yaw, copied to `DAT_0047ed80` |
| `+0x14` | 4 | initial pitch, copied to `DAT_00480d80` |
| `+0x18` | 4 | initial roll, copied to `DAT_00482d80` |

The placement loop is:

```
ptr = pos_base
end = pos_base + pos_byte_count
separator_count = 0

while ptr < end:
    if dword[ptr] == 0xffffffff:
        separator_count += 1
        threshold = DAT_0040eb48              ; multiplayer player count
        if DAT_0040cae4 != -1 and threshold < 2:
            threshold = 10                    ; solo/mission-file default
        if threshold <= separator_count:
            break                             ; all later tiers ignored
        ptr += 4
        continue

    type_index = byte[ptr + 0]
    spawn_x   = dword[ptr + 4]  -> DAT_004242b4
    spawn_z   = dword[ptr + 8]  -> DAT_004242b8
    spawn_alt = dword[ptr + 12] -> DAT_004242bc
    yaw       = dword[ptr + 16] -> DAT_0042e1c0
    pitch     = dword[ptr + 20] -> DAT_0042e1c4
    roll      = dword[ptr + 24] -> DAT_0042e1c8

    type_record = 0x42e204 + (type_index << 8)
    hook = dword[type_record + 0x2c]

    ; WING/player-aircraft placements are suppressed in multiplayer.
    if hook != 0x00437c7b or DAT_0040eb48 < 2:
        call hook                           ; returns object slot in EDI

        unit = byte[ptr + 1] & 0x3f
        hi   = byte[ptr + 1] & 0xc0
        obj_unit_byte[EDI] = unit
        if obj_flags[EDI] & 0x02:
            obj_flags[EDI] |= hi
        unit_instance_count[unit] += 1
        obj_route_waypoint[EDI] = byte[ptr + 2]   ; DAT_0046bd80
        obj_control_state[EDI]  = byte[ptr + 3]   ; DAT_0046c580

    ptr += 28
```

Separators are player-count gates, not record alignment padding. The
count is incremented before the threshold test, so reaching the gate
terminates the entire load and ignores all later bytes. Stock missions
commonly place larger object sets in earlier tiers and additional
multiplayer objects behind successive separators.

The savegame writer `00437a18` round-trips the same 28-byte record:
byte 1 is reconstructed as `(obj_flags & 0xc0) | obj_unit_byte`; bytes
2 and 3 are copied back verbatim from `DAT_0046bd80` and
`DAT_0046c580`.

### 12.3 Bytes 2 and 3 - waypoint hypothesis resolved [BYTES]

The “byte 2 = waygroup, byte 3 = start waypoint” hypothesis is false.
Byte 2 alone is the route waypoint index; byte 3 is not a waypoint.

Byte 2 is tested for zero and then used directly as a dword index into
the mission waypoint coordinate arrays. A representative byte witness in
the LCAC/ground movement body at `00438f4c` is:

```
33 db                         xor ebx, ebx
8a 9f 80 bd 46 00             mov bl, [edi + 0x46bd80]   ; POS byte 2
84 db                         test bl, bl
74 7c                         jz no_waypoint_steering
8b 04 bd e0 12 44 00          mov eax, [edi*4 + 0x4412e0] ; object z
2b 04 9d 30 03 46 00          sub eax, [ebx*4 + 0x460330] ; waypoint z
8b 0c bd e0 f2 43 00          mov ecx, [edi*4 + 0x43f2e0] ; object x
2b 0c 9d b0 ff 45 00          sub ecx, [ebx*4 + 0x45ffb0] ; waypoint x
```

`DAT_0045ffb0` and `DAT_00460330` are the parallel mission waypoint x/z
arrays. Mission waypoints are stored as up to ten points per group, so a
valid nonzero byte-2 value is a global zero-based waypoint index; group
and point-within-group are packed arithmetically as `index / 10` and
`index % 10`, not split across bytes 2 and 3. Zero is the no-route
sentinel in movement code. Group A waypoint zero belongs to the player
route namespace in the mission parser, so stock AI routes do not need
the ambiguous zero value [INFER].

`DAT_0046bd80` is mutable runtime state: movement code advances it
through the waypoint-chain table after arrival. Savegames therefore
preserve the object's current route position, not only the original
spawn value.

Byte 3 is the initial value of `DAT_0046c580`, a mutable object
control/state bitfield. Proven consumers include bit `0x01` selecting
omnidirectional rather than front-hemisphere threat scanning; several
vehicle bodies test or mutate bits `0x02`, `0x04`, `0x08`, `0x10`,
`0x20`, `0x40`, and `0x80` as behavior state. It is not a waypoint
number. Only bit `0x01` has a firm semantic assignment; the others are
behavior-specific and remain open.

### 12.4 `00437fb2` is the STARTPOS/player spawn iterator, not `.POS` parsing [BYTES]

`00437fb2` iterates the start-position object table produced by the
`EDIT` secondary hook `0043839d`. That hook registers up to ten object
slots in `DAT_00438374` and increments `DAT_00438370`. The iterator is:

```
n = DAT_0043836c
if n < DAT_00438370:
    EDI = startpos_object_slot[n]             ; DAT_00438374[n]
    copy object position arrays into spawn scratch:
        x   DAT_0043f2e0[EDI] -> DAT_004242b4
        z   DAT_004412e0[EDI] -> DAT_004242b8
        alt DAT_004432e0[EDI] -> DAT_004242bc
    copy attitude arrays:
        yaw   DAT_0047ed80[EDI] -> DAT_0042e1c0
        pitch DAT_00480d80[EDI] -> DAT_0042e1c4
        roll  DAT_00482d80[EDI] -> DAT_0042e1c8
else:
    spawn_x = spawn_z = yaw = pitch = roll = 0
    spawn_alt = terrain_height(0, 0)

EBX = 0                                       ; type index zero
object_behavior_call()
DAT_004a7d94[DAT_0043836c] = EDI
DAT_0043836c += 1
```

Thus it consumes already-spawned STARTPOS objects and invokes the type-0
placement hook once per player/start slot. It does not read `.POS`
records, does not handle separators, and does not decode type indices
from the placement file.

### 12.5 Terrain snapping order in placement [DECOMP+BYTES]

The common construction body beginning at `00437122` performs the first
terrain snap. After copying spawn x/z/altitude into the object arrays:

```
if object_altitude == 0:
    object_altitude = terrain_height(object_x, object_z)
```

Only after that does a type-specific hook decide whether to slope-align.
For example, the ground-unit secondary hook `0045e419` is:

```
call 0043711d          ; object-slot claim + common initialization
call 004a82f1          ; ground_contact_align
zero two misc per-object fields
```

Therefore the exact ground-vehicle order is:

1. copy `.POS` position and attitude into scratch;
2. common init copies them into object arrays;
3. if `.POS` altitude is zero, scalar terrain height replaces it;
4. `ground_contact_align` probes the terrain again and overwrites pitch,
   roll and altitude from slope samples.

Because step 4 ignores the incoming altitude, ground vehicles are
re-settled even when a `.POS` record supplies a nonzero altitude. The
helicopter secondary hook `00459262` also calls common init and
`ground_contact_align`, then subtracts the type extent field at
`type+0x98` from the resulting altitude. Static types whose secondary
hook is only the common initialization path receive the zero-altitude
terrain snap but no slope alignment.

### 12.6 `ground_contact_align` exact probe and clamp order - `004a82f1` [BYTES]

Register `EDI` is the object slot. `T0` below is the 512-entry sine
table at `004531b0`; `T1` is the cosine-phase alias at `004533b0`,
exactly 128 dword entries (a quarter turn) later in the same table.

```
ti = yaw[obj] >> 0x17                         ; logical shift
a  = T0[ti]                                   ; table 004531b0
b  = T1[ti]                                   ; table 004533b0
ax = hi32_signed(0x260000 * a)                ; EDX after IMUL
az = hi32_signed(0x260000 * b)

; probe 1: negative longitudinal end
h_neg_long = terrain_height(x - ax, z - az)
sum = h_neg_long

; probe 2: positive longitudinal end, reached by adding 2*ax/2*az
h_pos_long = terrain_height(x + ax, z + az)
sum += h_pos_long

slope_long = signed32(h_neg_long - h_pos_long)
slope_long = clamp_signed32(slope_long, -0x355555, +0x355555)
pitch[obj] = slope_long << 8                  ; DAT_00480d80

; probe 3: first lateral end, axes swapped and signs crossed
h_side0 = terrain_height(x + az, z - ax)
sum += h_side0

; probe 4: opposite lateral end
h_side1 = terrain_height(x - az, z + ax)
sum += h_side1

slope_lat = signed32(h_side0 - h_side1)
slope_lat = clamp_signed32(slope_lat, -0x355555, +0x355555)
roll[obj] = slope_lat << 8                    ; DAT_00482d80

; the centre sample is last, after all four off-centre probes
mean = sum >>> 2                              ; SHR, not SAR
altitude[obj] = mean                          ; DAT_004432e0
h_centre = terrain_height(x, z)
if unsigned32(h_centre) > unsigned32(mean):   ; CMP + JBE gate
    altitude[obj] = h_centre
```

Exact properties often lost in higher-level descriptions:

- there are five terrain calls, in the order negative-longitudinal,
  positive-longitudinal, side0, side1, centre;
- the immediate `0x260000` is multiplied by the trig-table value with a
  signed 64-bit `IMUL` and only the high 32 bits are used. The probe arm
  is therefore not a raw world-space `±0x260000` unless the table value
  is at full scale;
- pitch is the longitudinal difference and is written to
  `DAT_00480d80`; roll is the lateral difference and is written to
  `DAT_00482d80`;
- the clamp is signed and occurs **before** the `<<8`. Positive overflow
  becomes `+0x35555500`; negative overflow becomes the 32-bit wrapping
  value of `(-0x355555) << 8`, namely `0xcaaaab00`;
- the altitude mean uses logical `shr eax,2`, not arithmetic division;
- the centre-height comparison is unsigned (`jbe` skips the store), so
  the final altitude is the unsigned maximum of the four-probe mean and
  the centre sample. It is not simply “terrain height” and no altitude
  field is zeroed.

`ground_contact_align` is used by spawn/respawn hooks after common
object initialization, by player flight when vertical motion reaches the
terrain floor and the mode flag `DAT_004a7ed4` is nonzero, and by AI or
falling-wreck ground-contact paths. Its presence in a type hook, not the
`.POS` loader itself, determines whether a placed object slope-aligns.

---

## 13. AI steering and sensory-memory implementation skeleton [DECOMP]

The shared vehicle/AI body inside `004a7ec0`/`004aaaef` uses the
following implementable structure. Angle values use the wrapping 32-bit
full-circle format; subtraction of angles must wrap in 32 bits before
signed comparison.

### 13.1 Bearing helper contract

`fixed_atan2_bearing` (`00453c63`) is the only bearing primitive. It:

- halves both signed inputs arithmetically before magnitude folding;
- folds the signs into a quadrant index and adds bit 0 when the first
  magnitude dominates;
- divides the smaller magnitude by the larger using the fixed-scale
  constant `0xb5040000` on the overflow-resistant path;
- indexes atan table `DAT_00453d1c` and XORs with quadrant-base table
  `DAT_00453cfc`;
- returns the bearing in `EAX` and an octagonal horizontal-range value
  in `ECX`.

Do not substitute host `atan2` for bit-exact simulation. Extract the two
tables and reproduce the integer folding/division; use host `atan2` only
as a clearly marked prototype.

### 13.2 Squad awareness latch

When the behavior body's awareness scan runs ((`tick & 0x31`) == 0 in
the decompiled cadence), each scanner tests mission-unit positions by
range only. There is no FOV or LOS test in this latch:

```
if octagonal_range(scanner_pos, observed_unit_pos) < 0x42aa9a1:
    bit = obj_unit_byte[scanner] * 0x100 + observed_unit
    DAT_00462408[bit >> 3] |= 1 << (bit & 7)
```

The bit is sticky until mission reset. Trigger `SEES` therefore means
“has been within awareness range at least once”, not “currently
visible”.

### 13.3 Target memory and LOS gate

Target-memory reset initializes twelve target-memory slots/lanes to
`-1` and resets the memory counters. Acquisition and update use object
validity plus line of sight:

```
for slot in target_memory[obj]:
    target = slot.target_id
    if target == -1:
        continue
    if hp[target] < 1 or (obj_flags[target] & 0xe0) == 0:
        slot.target_id = -1
        slot.seen = 0
        continue

    if line_of_sight(obj, target):
        slot.x = pos_x[target]
        slot.z = pos_z[target]
        slot.y = pos_y[target]
        slot.seen = 1
    ; if LOS fails, retain the stale position and id
```

`line_of_sight_check` (`004506e7`) is a terrain-occlusion ray test. It
performs an octagonal range precheck, halves the delta vector in its
bisection setup, ray-steps with the resulting scaled step, and adds the
target type's vertical extent field `type+0x9c` before comparing against
terrain. Target memory is therefore last-known-position memory, not a
live tracking feed.

### 13.4 Steering-rate request

The steering code computes target bearing/elevation errors through
`fixed_atan2_bearing`, wraps them as signed 32-bit angle differences,
clamps them, and writes desired angular rates:

```
bearing, range = fixed_atan2_bearing(target_dx, target_dz)
yaw_error   = wrap_i32(bearing - yaw[obj])
pitch_error = elevation_error_from_target_dy(range, target_dy)

desired_yaw_rate[obj]   = clamp(yaw_error,
                                -0x0fa4fa40, +0x0fa4fa40)  ; DAT_0047cd80
desired_pitch_rate[obj] = clamp(pitch_error,
                                -0x15555540, +0x15555540)  ; DAT_00474d80
```

The desired roll-rate channel is `DAT_0047ad80`; it is zeroed when the
steering target is absent and is otherwise driven by the surrounding
attitude/coordination logic. The exact sign orientation of the two
trig-table axes and the exact elevation-error input ordering belong to
the larger flight-model decode and should not be guessed from the
bearing helper alone.

### 13.5 Angular-rate dynamics, byte-verified shape [BYTES]

For each axis the angular velocity chases its desired rate with a large
error slew limit and a small error proportional convergence. The first
channel uses max delta `0xfedcb9`; the following two use `0x7f6e5c`
because ECX is reloaded only once for them.

```
def chase_rate(av, desired, max_delta, proportional_limit):
    diff = int32(av - desired)
    if diff >= 0:
        if diff < proportional_limit:
            av -= sar_i32(diff, 1)       ; arithmetic shift
        else:
            av -= max_delta
    else:
        if diff > -proportional_limit:
            av -= sar_i32(diff, 1)
        else:
            av += max_delta
    return int32(av)

yaw_rate   = chase_rate(DAT_00478d80[obj], desired_yaw_rate,
                        0xfedcb9, 0x016c16c0)
pitch_rate = chase_rate(DAT_00476d80[obj], desired_pitch_rate,
                        0x7f6e5c, 0x00b60b60)
roll_rate  = chase_rate(DAT_00472d80[obj], desired_roll_rate,
                        0x7f6e5c, 0x016c16c0)
```

The `diff >> 1` operation is arithmetic `sar`, so negative residuals
round toward negative infinity rather than truncating toward zero.

### 13.6 Attitude spring [BYTES]

Pitch and roll both receive the same attitude spring after their control
input contribution:

```
angle -= sar_i32(angle, 8) * 5
```

The multiply-by-5 is the x86 `lea angle_delta,[angle_delta +
angle_delta*4]` form. This is applied independently to roll
(`DAT_00482d80`) and pitch (`DAT_00480d80`); yaw is not spring-damped by
this sequence.

---

## 14. Byte-decoded move bodies used by C1M1 [BYTES]

This section is the authoritative move-body summary for the static,
destructible, effect, and projectile verbs bound by the C1M1 object
roster. `edi` is the object slot in the oracle register convention.
`obj[...]` below means the parallel array entry indexed by that slot.
All countdown comparisons are signed except where unsigned comparison is
explicitly noted.

### 14.1 Shared animation prologue and death-count contract

`FUEL`, `TIPS`, `FUNS`, `TOWR`, `BUST`, `COLL`, `SPIN`, `BUNS` and
several related structure/effect verbs share this prologue:

```c
spin_state[obj] += zeroextend(template->move_rate_b0) << 0x13;  // DAT_00484d80
if ((mission_tick & 3) == 0) {
    frame = frame_state[obj];                                   // DAT_00492d80
    frame_lowbyte++;
    if (frame_lowbyte >= template->move_frames_af)
        frame_lowbyte = 0;
    frame_state[obj] = frame;
}
```

The increment, comparison and wrap are byte operations on `al`; the
surrounding dword is otherwise preserved. With no optional move triple,
rate and frames are zero, so the spin term is zero and the frame byte is
rewritten to zero every fourth tick.

The destructible bodies then test hitpoints. Living objects return.
Dead objects decrement `death_countdown` (`DAT_0049cd80`) once per tick
and use the sign of the decremented value:

```c
countdown--;
if (countdown > 0)  return;       // fuse/delay still running
if (countdown == 0) initial_death_event();
else                negative_count_phase();
```

Damage and kill systems normally write a positive countdown when they
fatalize an object. If hitpoints are nonpositive while the countdown is
already zero, the first dead tick decrements directly to `-1` and the
initial zero-count event is skipped. Later blast damage can rewrite the
countdown to one even after death, so one-shot re-template gates remain
meaningful.

### 14.2 Common construction RNG and debris cost

The common secondary hook is `0x0043711d`. It first calls the slot
allocator and then enters common initialization at `0x00437122`; the
mid-body byte `0x0043715d` is not the bound entry point. The object-slot
allocator consumes no master RNG.

Common initialization consumes exactly two master-RNG values:

1. sound pitch/rate: `DAT_00467580[obj] = (rng >> 0x13) + template+0xb4`;
2. animation/articulation phase: the same raw rng is written to both
   `DAT_00486d80[obj]` and `DAT_00484d80[obj]`.

It also copies type flags, hitpoints, tick vector, visibility radius and
sound bytes; zeroes velocity/control/steering/countdown state; writes
`-1` to owner/target/related links; and writes default ammunition bytes
6, 10 and 32.

The debris constructor `0x004386d1` spawns fixed type index 12 and
consumes exactly six master-RNG calls per debris object, in this order:
angular spin, roll, yaw, pitch, scale/radius randomization, frame/variant
low bit. Its vector helpers contain no RNG calls. Typed effect spawn
`0x004a86dc` and terrain-dependent structure spawn `0x004a863a` consume
one master-RNG value before allocation: positional-sound helper
`0x0040db62` unconditionally calls the RNG and uses `(rng >> 0x11) +
0x10000` as its pitch/range variation. Persistent-fire spawn
`0x004a9cd0` consumes two: one for sound pitch variation and one for
lifetime `(rng & 0xff) + 0xf0`.

Replacement constructor `0x004accae` spawns a separate object of the
type record supplied in `ebx`, copies source x/z/altitude/yaw,
ground-aligns it, enters the initialization tail at `0x00437191`, and
returns with the original object in `edi` and the replacement in `esi`.
It consumes the same two initialization RNG values but is not an
in-place re-template.

### 14.3 FUEL - tick `0x004389de`

Every tick:

1. halve `vx`, `vz` and `vy` with signed `sar 1` and store them back;
2. run the shared animation prologue;
3. living objects return;
4. dead objects decrement the countdown.

The zero-count event is gated by byte `DAT_004a2d80[obj] == 0`:

```text
DAT_004a2d80[obj] = 1
call kill_bookkeeping 0x0043a7c8
template[obj] += 0x100
obj_flags[obj] = new_template->flags_ad
spawn 25 debris through 0x004386d1
tail-call effect spawn 0x004a86dc with ebx = 9
```

The byte gate prevents repeating that first re-template/burst if blast
damage later rewrites the countdown to one while the object is already
dead.

Exactly when the negative countdown reaches `-0x5a` (-90):

```text
spawn persistent fire type 0xd through 0x004a9cd0
call simple-effect spawn 0x004a88d2
hitpoints[obj] = current_template->hitpoints_a0
tick_vector[obj] = current_template->tick_28
DAT_00466d80[obj] = 0
```

FUEL therefore re-templates in place immediately but activates the dead
template's hitpoints and move behavior only after 90 further ticks. Its
living tick consumes no RNG; death consumes RNG through child debris and
fire construction.

### 14.4 TIPS - tick `0x00439f90`

Every tick the body zeroes all three velocity arrays, runs the shared
animation prologue, and returns while hitpoints are positive.

At countdown zero:

```text
ebx = template[obj] + 0x100
call replacement_spawn 0x004accae      // separate terrain-aligned object
spawn 4 debris
tail-call effect spawn 0x004a86dc with ebx = 0xb
```

In the negative-count phase pitch increases by `0x00b60b60` per tick
until it reaches `0x3c71c6e0`. At the cap the body spawns 10 debris,
spawns effect type `0xb`, calls kill bookkeeping, and clears the object
flags byte. TIPS does not re-template the original object in place; the
replacement object created at countdown zero persists independently.
Kill bookkeeping is deferred until final removal.

### 14.5 FUNS - tick `0x0043a59f`

FUNS halves all three velocities every tick, runs the shared animation
prologue, and uses the same dead-countdown structure as FUEL.

At countdown zero:

```text
call kill_bookkeeping 0x0043a7c8
template[obj] += 0x100
obj_flags[obj] = new_template->flags_ad
spawn 25 debris
tail-call effect spawn 0x004a86dc with ebx = 9
```

Exactly at countdown `-0x1e` (-30):

```text
hitpoints[obj] = current_template->hitpoints_a0
tick_vector[obj] = current_template->tick_28
```

The object is not cleared and `DAT_00466d80` is not cleared. This is a
30-tick delayed dead-type activation after an immediate in-place visual
re-template. `BRIDGE1` uses this verb in C1M1.

### 14.6 TOWR - tick `0x00438b07`

TOWR runs the shared animation prologue. While hitpoints are positive it
writes byte `DAT_00466d80` from template byte `+0xb2` when
`DAT_00466580[obj]` is nonzero and control bit `0x08` is clear;
otherwise it writes zero.

At countdown zero it spawns 4 debris and tail-spawns effect type `0xb`.
In the negative-count phase pitch increases by `0x00b60b60` per tick
until `0x3c71c6e0`. At the cap it spawns 10 debris, calls
`0x004a863a` for the terrain-dependent type-2/type-3 replacement or
effect, calls kill bookkeeping `0x0043a7c8`, and clears object flags.

The bytes do not directly call `ground_contact_align` after
`0x004a863a`; the second call is kill bookkeeping. TOWR has no direct
in-place BUST transition. Any BUST behavior after collapse must come
from the runtime-populated replacement template, not from TOWR itself.

### 14.7 BUST - tick `0x00438cb4`

BUST runs only the shared animation prologue while alive. At countdown
zero it spawns 25 debris and tail-spawns effect type 9. It does not run
kill bookkeeping or re-template at that point.

Exactly at countdown `-0x0a` (-10) it spawns persistent fire type `0xd`
through `0x004a9cd0`, calls simple-effect spawn `0x004a88d2`, calls kill
bookkeeping, and clears object flags. BUST therefore disappears ten
ticks after the initial burst and does not leave an in-place hulk.

### 14.8 SOCK - tick `0x004381f7`

`SOCK` is the segmented windsock move behavior. For live objects:

```c
wind_dir = DAT_00455c34;
gust = DAT_00455c38 << 24;

yaw[obj] += sar32(wind_dir - yaw[obj], 6);

target1 = gust - 0x40000000;
if (target1 >= 0) target1 = 0;
joint1[obj] += sar32(target1 - joint1[obj], 5);

d = gust - 0x40000000;
if (d < 0) d = -d;
c = sar32(0x40000000 - d, 2);
c = -c;
if (c >= 0) c = sar32(c, 2);       // exact sign-branch artifact
joint2[obj] = c;
joint3[obj] = c;
```

The fields are yaw `DAT_0047ed80`, joint1 `DAT_00484d80`, joint2
`DAT_00486d80`, and joint3 `DAT_00488d80`. When hitpoints are
nonpositive the tick jumps directly into the TOWR death body at
`0x00438b7e`, so a destroyed windsock uses the tower toppling/removal
sequence. SOCK consumes no RNG itself; wind-state generation owns gust
randomness.

### 14.9 NULL - tick `0x004386b1`

The complete body is:

```c
vx[obj] = 0;
vz[obj] = 0;
vy[obj] = 0;
DAT_00488d80[obj] = 0;
```

There is no hitpoint test, death transition, animation, integration or
RNG consumption.

### 14.10 BOOM - tick `0x004a8796`

```c
countdown[obj]--;
if (countdown[obj] > 0) return;
countdown[obj] = zeroextend(template->move_rate_b0);
frame = frame_state[obj];
frame_lowbyte++;
if (frame_lowbyte >= template->move_frames_af) {
    obj_flags[obj] = 0;
    return;
}
frame_state[obj] = frame;
```

BOOM does not integrate position, inflict damage or consume RNG. Blast
damage is the separate pulse body documented in §9.4.

### 14.11 FIRE - tick `0x004a9dfe`

FIRE acts only when `(mission_tick & 3) == 0`. On such ticks it
subtracts 4 from life `DAT_0049cd80`. A nonpositive result clears object
flags and byte `DAT_00466d80`. Otherwise it stores the reduced life,
writes:

```text
DAT_00466d80 = 10 - min(life >> 4, 6)
```

and advances the frame byte modulo template `+0xaf`, wrapping to zero.
The FIRE tick consumes no RNG; lifetime randomization occurs in its
spawn constructor.

### 14.12 BULL - tick `0x004a8d19`

BULL increments age every tick. On even ages it applies the hard TTL at
age greater than `0x12c` (300), scans object neighbours, ignores hits
against the owner-link object, and on a valid object hit spawns the
fixed type-8 impact effect through `0x004a8693` before killing itself
through `0x004aa0fd`.

Every tick it adds `(global_gravity * 3) >> 3` to vertical velocity,
integrates x/z/y by full velocity, and samples terrain at the new
position. If terrain is below the new altitude under the signed branch
used by the oracle, the new position is stored and the tick returns. On
terrain contact it scans objects once more; a non-owner object hit uses
the same type-8 impact path. Otherwise it spawns the type-8 effect and
kills itself through `0x004aa0ba`.

There is no drag, no swept collision and no direct RNG consumption.
`TRACER.AI` binds this `BULL` verb; there is no separate tracer move
verb in the engine table.

### 14.13 EDIT - tick `0x0043839c`, secondary `0x0043839d`

The EDIT tick is a single return. Its secondary hook is the STARTPOS
registration path: it performs common initialization, registers up to
ten object slots in the start-position table, ground-aligns the object,
and then writes altitude as terrain height minus template extent
`+0x98`.

### 14.14 TRCK/TRAC integration corrections

The detailed ground-vehicle specification owns the full route and weapon
composition. Two byte facts are central enough to repeat here because
they affect every composite verb:

- TRCK curved motion is circular-arc integration using type field
  `+0xa4` as the radius scale, not simple rotate-then-forward movement.
  Its exact signed division uses a 64-bit numerator
  `(int64)mul31(speed,SIN[turn_index]) * 0x20000000` divided by
  `2 * type+0xa4`, with x86 truncating `idiv` semantics.
- TRAC applies yaw control by subtracting it from yaw, doubles the speed
  rail at integration time when control bit `0x80` is set, shifts the
  rail by `0x10`, and uses only signed multiply-high trig products (no
  final doubling) for x/z displacement.

Neither movement body consumes master RNG directly.
