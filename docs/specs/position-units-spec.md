# Position units - the definitive byte-proven model

This spec resolves the long-open compressed/uncompressed position-units
question. Every claim below is byte-decoded from WC3.EXE. There is exactly
**one** position unit system in the oracle; the former "compressed host
representation vs uncompressed oracle units" split does not exist.

## 1. The one unit system

- Object positions (`DAT_0043f2e0` x / `DAT_004412e0` z / `DAT_004432e0`
  altitude arrays), waypoint tables (`DAT_0045ffb0`/`DAT_00460330`), the
  camera position (`DAT_0041be34/38/3c`), trigger distance operands, and
  scan/capture radius constants are all stored and compared in the **same
  units**: object-position units.
- Horizontal scale: **one terrain heightmap cell = 2^19 = 0x80000
  object-position units** at mip 0.
- Positions are signed 32-bit dwords; the object-position torus wraps at
  2^32, i.e. 8192 cells around. Terrain sampling masks to the low 29 bits,
  so the visual heightfield repeats every 1024 cells (2^29 units) - eight
  repeat segments per torus.
- Vertical positions (altitude) use the same object-position units. One
  foot is 0x15555 object-position units (trigger NEAR/FART operands are
  feet × 0x15555; ordnance and flight constants use the same conversion).
  Consequently one horizontal cell is exactly six feet
  (0x80000 / 0x15555 = 6) and the full torus spans 8192 × 6 ft.

## 2. Byte evidence chain

### 2.1 Waypoint parse - `mission_parse_waypoints` 0x00460946 [BYTES]

```text
0x004609aa  shl eax, 0x13          ; first script integer  -> DAT_0045ffb0[i]  (x)
0x004609c0  shl eax, 0x13          ; second script integer -> DAT_00460330[i]  (z)
```

The integer parser `00452ec5` is a plain decimal/hex integer parse (base
10, base 16 with `H` suffix, optional `-` sign, at most 10 digits) - no
fractional or fixed-point component. Therefore:

```text
waypoint_position = script_integer << 19
```

One script coordinate unit is exactly one terrain cell. Script coordinates
span 0..8191 - the full 8192-cell torus, not one terrain repeat segment.

### 2.2 Waypoint capture scan - 0x004ab094/0x004ab128 [BYTES]

```text
0x004ab0b1  mov eax, [edi*4+0x4412e0]   ; object z
0x004ab0b8  sub eax, [ebx*4+0x460330]   ; - waypoint z
0x004ab0bf  mov ecx, [edi*4+0x43f2e0]   ; object x
0x004ab0c6  sub ecx, [ebx*4+0x45ffb0]   ; - waypoint x
0x004ab0cd  call 0x00453c63             ; octagonal magnitude
0x004ab0d2  cmp ecx, 0x42aa9a0
0x004ab0d8  ja  skip                    ; capture when magnitude <= 0x42aa9a0
```

Raw dword subtraction, **no scaling of any kind** - object positions,
waypoint entries, and the capture radius share one unit system.
`0x42aa9a0`/`0x42aa9a1` ≈ 133.3 cells of 0x80000 units. The magnitude
helper `00453c63` halves both input deltas (`sar ecx,1` / `sar eax,1`)
before forming the octagonal approximation and doubles the result - net
effect the unhalved octagonal distance `max + 5·(min>>4)` in
object-position units with sar-rounding at the halving step.

### 2.3 Object visibility collect - `00450a71` [DECOMP]

Camera-relative deltas `object_pos - DAT_0041be34/38/3c` are compared
against per-type visibility radii (`type_vis × 0x50`) with **no shifts** -
confirming camera and object positions share the same units.

### 2.4 Waypoint stake terrain sampler - 0x004b12e2 [BYTES]

```text
0x004b12e2  mov ebx, [edi*4+0x45ffb0]   ; waypoint x
0x004b12e9  mov ecx, [edi*4+0x460330]   ; waypoint z
0x004b12f4  add eax, 0x40000            ; half-cell rounding offset
0x004b12f9  add edx, 0x40000
0x004b12ff  shr eax, 0x11               ; >> 17, then mask 0xffc (bits 2..11)
0x004b1302  shr edx, 0x7                ; >> 7,  then mask 0x3ff000 (bits 12..21)
0x004b1305  and eax, 0xffc
0x004b130a  and edx, 0x3ff000
0x004b1310  add eax, [0x4291c4]         ; mip-0 heightmap base
0x004b1316  mov eax, [edx+eax]          ; terrain dword
0x004b1319  xor al, al                  ; clear low byte
0x004b131b  shr eax, 0x3                ; height = (dword & 0xffffff00) >> 3
```

The byte-index decomposition gives the cell index directly:

```text
col = (x + 0x40000) >> 19   (mod 1024)
row = (z + 0x40000) >> 19   (mod 1024)
height = (dword[row<<10 | col] & 0xffffff00) >> 3
```

The +0x40000 is exact half-cell rounding in units of 2^19 per cell. This
sampler reads the **mip-0** heightmap (the dword at `0x4291c4` is the first
entry of the per-mip pointer array), so the mip-0 cell size is 2^19
object-position units - not 2^22.

### 2.5 Bilinear terrain sampler - `terrain_height` 0x0042caf6 [DECOMP]

```text
col = (x & 0x1fffffff) >> 0x13
row = (z & 0x1fffffff) >> 0x13
```

The 29-bit mask both confirms the cell size (2^19) and the 1024-cell
visual repeat, and truncates (no rounding) because the in-cell fractions
are consumed by the bilinear interpolation itself.

### 2.6 Object ground-contact sampler - 0x004507a5 [BYTES]

```text
0x004507a5  shl ebx, 3          ; x into x8 raycaster fixed point
0x004507b2  shl edx, 3          ; z likewise
0x004507b5  shl ebp, 3          ; altitude likewise
0x004507b8  add ebx, 0x200000   ; half-cell rounding in x8 units (= 0x40000 << 3)
0x004507be  add edx, 0x200000
0x004507d8  shr eax, 0x16       ; >> 22 in x8 units == >> 19 in position units
            shld ...            ; row/column cell index composition
0x004507df  mov eax, [eax*4 + heightmap_base]   ; heightmap dword
0x004507e6  xor al, al
0x004507e8  cmp eax, ebp        ; terrain height vs object altitude, both x8
```

Ground contact therefore uses the identical rounded cell indexing as the
waypoint stake, and the raw heightmap dword is a height in ×8 fixed-point
units - dividing by 8 yields object-position units, matching the bilinear
reader's final `>> 3`.

### 2.7 The ×8 raycaster fixed point - internal only [DECOMP+BYTES]

`camera_ray_setup` 0x0042c489 writes `DAT_0041be40/44/48 = camera x/z/alt
<< 3` each frame. The voxel marcher accumulates ray positions in this ×8
fixed-point format (three extra fractional bits for DDA step precision)
and extracts the mip-0 cell index with shift 22:

```text
idx = ((z8 >> 22) << 10) | (x8 >> 22)      ; x8/z8 = position << 3
```

which is exactly `(pos >> 19)` in object-position units. The ×8 format
never leaves the raycaster: the polygon object pipeline, the projection
`0042ca84`, the waypoint stake, the visibility scan, and both physics
terrain readers all consume unshifted object-position units. There is no
consumer anywhere of a "2^22 per cell" uncompressed position.

## 3. Resolved contradictions

- The former hypothesis "positions are uncompressed oracle units with
  2^22 per cell" is **refuted**: it conflated the raycaster's ×8 internal
  fixed point with the position representation. 2^22 appears only as the
  mip-0 cell size in the raycaster's ×8 units.
- The +0x40000 rounding offset in the direct samplers is not evidence of
  compressed units; it is ordinary round-to-nearest-cell in units of
  2^19 per cell.
- Scan/capture/trigger radii need **no <<3 expansion** and positions need
  no compression: the oracle compares them raw.
- Corollary for the reimplementation: positions must flow verbatim
  end-to-end - POS dwords unmodified, script waypoints `<< 19`, radii in
  object-position units, terrain indexed `>> 19` (rounded for direct
  readers, truncated for the bilinear reader), and the ×8 conversion only
  inside the voxel marcher's fixed-point accumulator.

## 4. Corroborating mission data

C1M1: NPC waypoint J1 script (5824, 3490) shifted `<< 19` gives
(0xb6000000, 0x6d100000); the POS STARTPOS placement dword is
(0xb600fffb, 0x6d15fffd). The hover-training waypoint sits within a
fraction of a cell of the pad the player spawns on - exact agreement
under `<< 19` in 2^19-per-cell units, and inconsistent with any
eighth-cell (script `<< 16`) or uncompressed-2^22 reading. Script x maps
to POS x directly and script y maps to POS z; there is no axis swap.

## 5. Units quick reference

| quantity | value |
|---|---|
| object-position units per terrain cell (mip 0) | 2^19 = 0x80000 |
| object-position units per foot | 0x15555 |
| feet per cell | exactly 6 |
| position torus | 2^32 (8192 cells) |
| heightfield repeat | 2^29 (1024 cells) - low 29 bits of position |
| script waypoint conversion | `script << 19` (1 script unit = 1 cell) |
| POS placement conversion | verbatim signed dword |
| direct terrain sampling cell | `(pos + 0x40000) >> 19` mod 1024 |
| bilinear terrain sampling cell | `(pos & 0x1fffffff) >> 19` |
| heightmap dword → height | `(dword & 0xffffff00) >> 3` |
| raycaster internal units | position << 3, cell `>> 22` - internal only |
| waypoint capture radius | 0x42aa9a0/1 object-position units |
| octagonal distance | `max(|dx|,|dz|) + 5·(min(|dx|,|dz|) >> 4)` |
