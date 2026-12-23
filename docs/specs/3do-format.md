# 3DO polygon model format - byte-level spec (WC3.EXE 3.51.11)

Oracle: `obj3do_load` (00425b06), `polymgr_object_render` (00424600),
`polymgr_object_parts_draw` logic inlined in 00424600, `texture_cache_load`
(0041e5d2), `polymgr_vertex_transform_scalar/mmx` (00428c50/00428dd0),
`polymgr_vertex_project` (00425aa0), `polymgr_triangle_near_clip` (0042477b),
`polymgr_triangle_backface_area` (00424be4), emitters 00424c4f/00424cb6,
subdivision raster 00424d3e, scanline rasteriser 0041e3a0,
`polymgr_vertex_lighting` (00428fb0), `polymgr_attachment_point_transform`
(00425744), `polymgr_depth_shellsort` (004263c0). Per-function evidence is in
`docs/fn-db/functions.jsonl`.

Real-file verification: hex dumps taken byte-exactly from `AIRBOOM` (3DO at
CGOLD.PFF offset 45168308) and `CMAH_BL1` (offset 45521253) - see hex
examples. CD filesystem copies can include copy-protection directory-record
inflation and must not be used as byte-length references.

Evidence tags: **[oracle]** = proven from decompiled code, **[file]** = proven
from real file bytes, **[inferred]** = consistent but not yet proven,
**[open]** = unknown.

## Container

3DO files are stored uncompressed inside PFF2 archives (docs/specs/pff-format.md).
CGOLD.PFF holds 204 of them. LOD is per-FILE, not in-file: models ship as
`<name>_H/_M/_L` (high/medium/low) plus occasional `_X` variants, selected by
the per-object LOD byte in the cull pass (DAT_00466d80). Comanche airframes
are part-assemblies: `CMAH_BOD/RTR/WPL/WPR/LGK/LGL/LGR/HED/INT/GUN...` are
separate 3DO files bound as parts via the .AI files (docs/specs/ai-behavior-spec.md)
and positioned through attachment points.

## Overall layout

```
+0x000  header, exactly 0x5c bytes (23 dwords)           [file]
+0x05c  face-attribute records (texture/surface section) [file]
...     further sections in file order: vertices, polygons, normals,
        attachments (order verified in AIRBOOM; all section offsets are
        stored in the header, so order is not load-bearing)
```

The file is loaded whole into memory and relocated IN PLACE: every section
offset in the header and every pointer inside polygon records is stored
file-relative and patched to absolute by adding the load base
(`obj3do_load` lines 26-44). **[oracle]**

## Header (0x5c bytes, all dwords little-endian)

| dword | byte  | meaning |
|-------|-------|---------|
| [0x00]| +0x00 | magic `3DO1` = 0x314f4433 - validated, loader error otherwise **[oracle]** |
| [0x01]| +0x04 | version 0x101 - validated **[oracle]** **[file]** |
| [0x02]| +0x08 | object name, 8 bytes ASCII, space/zero padded - copied into POLYMGR error messages (`*(obj+8)`, `*(obj+0xc)`) **[oracle]** **[file]** |
| [0x03]| +0x0c | second name dword (part of the 8-char name) |
| [0x04]..[0x0a] | +0x10..+0x2b | **[open]** seven dwords, nonzero high-byte values in real files - plausibly bounding sphere/box or scale data (floats or fixed-point). Not read by the load/render path decoded so far. |
| [0x0b]| +0x2c | face count - number of 0x1c-byte face-attribute records **[oracle]** (obj+0x2c in texture_cache_load) |
| [0x0c]| +0x30 | vertex count - number of 0x2c-byte vertex records **[oracle]** |
| [0x0d]| +0x34 | polygon count - number of 0x20-byte polygon records **[oracle]** |
| [0x0e]| +0x38 | normal-record count - number of 0x10-byte normal records **[oracle]** |
| [0x0f]| +0x3c | attachment-point count - bounds-checked at obj+0x3c in 00425744 **[oracle]** |
| [0x10]| +0x40 | **[open]** count of something - plausibly embedded-texture count. Not yet observed in use. |
| [0x11]| +0x44 | file offset of face-attribute array (count [0x0b], stride 0x1c) **[oracle]** (obj+0x44 in texture_cache_load) |
| [0x12]| +0x48 | file offset of vertex array (count [0x0c], stride 0x2c) **[oracle]** |
| [0x13]| +0x4c | file offset of polygon array (count [0x0d], stride 0x20) **[oracle]** |
| [0x14]| +0x50 | file offset of normal array (count [0x0e], stride 0x10) **[oracle]** |
| [0x15]| +0x54 | file offset of attachment-point array (count [0x0f], stride 0x0c) **[oracle]** (obj+0x54 in 00425744) |
| [0x16]| +0x58 | file offset of ??? section **[open]** - relocated by the loader like the others but no consumer decoded yet. In AIRBOOM it equals [0x15] (empty attachments), so it may be the end-of-data sentinel or an empty-section alias. |

`obj3do_load` relocation pass, exact: **[oracle]**

```
validate magic/version, else FILEMGR loader error
[0x11] += base ; [0x12] += base ; [0x13] += base
[0x14] += base ; [0x15] += base ; [0x16] += base
for each of [0x0d] polygon records at [0x13] (stride 0x20):
    poly+0x04 += base + ORIGINAL[0x11]   ; stored face-array-relative
    poly+0x08 += vertexarray_abs         ; stored vertex-array-relative
    poly+0x0c += vertexarray_abs
    poly+0x10 += vertexarray_abs
    poly+0x14 += normalarray_abs
    poly+0x18 += normalarray_abs
    poly+0x1c += normalarray_abs
for each of [0x0c] vertex records at [0x12] (stride 0x2c):
    vtx.x <<= 7 ; vtx.y <<= 7 ; vtx.z <<= 7   (first 3 dwords only)
```

Notes:
- Polygon pointers are stored relative to their section start, NOT as byte
  offsets into the file: e.g. poly+0x08 in file = (vertex_index * 0x2c).
  **[inferred]** - the loader adds the section base without further scaling,
  so file values must already be byte offsets within the section.
- The vertex `<< 7` converts model coordinates to the fixed-point scale the
  transform matrix expects (matrix multiply extracts the high 32 bits of
  64-bit products - net effect is x/y/z in ~16.16-ish camera fixed point).
  **[oracle]**

## Vertex record (0x2c bytes / 11 dwords)

| byte  | in file            | at runtime |
|-------|--------------------|------------|
| +0x00 | model x (i32)      | x << 7, then overwritten? No - x stays; transform READS [0],[1],[2] each frame **[oracle]** |
| +0x04 | model y            | same |
| +0x08 | model z            | same |
| +0x0c | scratch            | camera-space x (written by transform 00428c50/00428dd0) **[oracle]** |
| +0x10 | scratch            | camera-space z - the depth tested against near plane DAT_0041e778 and used for sort keys **[oracle]** |
| +0x14 | scratch            | camera-space y **[oracle]** |
| +0x18 | scratch            | screen x fixed-point (projection 00425aa0: `(scale_x * camx)/camz + centre_x` plus camera-roll correction) **[oracle]** |
| +0x1c | scratch            | screen y fixed-point, same form **[oracle]** |
| +0x20 | texture u (i32)    | interpolated across clipping/subdivision; sampled as texture coordinate **[oracle]** |
| +0x24 | texture v (i32)    | same |
| +0x28 | shading/scratch    | per-corner light level copied in after vertex lighting; interpolated (gouraud) **[oracle]** |

- UV texture coordinates are per-VERTEX (not per-corner); the raster path
  reads them at vtx+0x20/+0x24 as fixed-point values shifted by the texture
  dimension bits (00424c4f lines 147-152). **[oracle]**
- Transform oddity **[open]**: 00428c50 picks between the primary matrix/translation
  (DAT_004242cc/DAT_004243cc) and an alternate set (DAT_004242f0, or alternate
  translation DAT_004243c0) based on bit 0x80 of the POST-SHIFT x and y
  coordinates. Since x/y are shifted << 7 at load, bit 0x80 = original bit 0
  of the model coordinate - i.e. the low bits of model-space coordinates are
  semantically significant (vertex tagging for alternate transform spaces,
  plausibly part-articulation). Needs confirmation against a file with odd
  coordinate low bits.

## Normal record (0x10 bytes)

| byte  | meaning |
|-------|---------|
| +0x00 | normal x fixed-point **[oracle]** |
| +0x04 | normal y |
| +0x08 | normal z |
| +0x0c | byte: zeroed in file/each frame; diffuse light level computed per frame by 00428fb0 (dot with light vector, scaled by ambient/shadow terms, clamped 0xff). Zero byte = "not yet lit this frame" sentinel. **[oracle]** |
| +0x0d | byte: specular level (only if face byte +0x14 != 0) **[oracle]** |
| +0x0e | byte: specular²/256 (i*i >> 8) **[oracle]** |
| +0x0f | byte: specular⁴-ish ((i*i)² >> 24) - specular power curve **[oracle]** |

Normals are shared between polygons - the per-corner pointers in polygon
records mean smooth shading groups. The lighting result is XORed with the
triangle winding flag so double-sided faces light correctly. **[oracle]**

## Polygon record (0x20 bytes) - triangles only

| byte  | meaning |
|-------|---------|
| +0x00 | flags/type dword - never relocated or read in the decoded render path **[open]** |
| +0x04 | ptr → face-attribute record (in file: byte offset within face section) **[oracle]** |
| +0x08 | ptr → vertex 0 (in file: byte offset within vertex section) **[oracle]** |
| +0x0c | ptr → vertex 1 |
| +0x10 | ptr → vertex 2 |
| +0x14 | ptr → normal/lighting record for corner 0 (in file: offset within normal section) **[oracle]** |
| +0x18 | same, corner 1 |
| +0x1c | same, corner 2 |

## Face-attribute record (0x1c bytes)

The surface/texture section. Iterated by `texture_cache_load` (0041e5d2) at
object+0x44 with count object+0x2c, `piVar8 += 7` dwords per record. **[oracle]**

| byte  | meaning |
|-------|---------|
| +0x00 | texture identity part 1 (dword). In file: start of null-terminated PCX texture name embedded inline, e.g. `3EX_0000.PCX` **[file]**. Zero (`*piVar8 == 0`) = flat-coloured face **[oracle]** |
| +0x04 | texture identity part 2 (dword) - the pair (+0,+4) is the dedup key in the texture cache **[oracle]**. Also inside the embedded name string bytes |
| +0x08 | (name bytes) |
| +0x0c | (name bytes / end of 12-13 char name + padding) |
| +0x0d | byte: texture width log2 shift - written/rewritten by texture_cache_load from the image header bitscan; present in file (08 08 = 256×256 in AIRBOOM) **[file]** **[oracle]** |
| +0x0e | byte: texture height log2 shift, same |
| +0x0f | byte: transparency key - compared against 0x80 (-0x80) in the deferred-transparent test; also gates diffuse lighting (00428fb0 tests face+0xf == 0) **[oracle]** |
| +0x10 | dword: in FILE for flat faces: RGB colour bytes at +0x10/+0x11/+0x12 (converted in place to master-palette indices by autoimage quantize). For textured faces: overwritten at cache time with a pointer to the texture-cache slot; the raster path double-dereferences it (`**(face+0x10)`) to reach texture pixel memory **[oracle]** |
| +0x14 | byte: specular-enable flag and shift count (gates the specular half of vertex lighting; contribution is `cache << byte >> 8`) **[oracle]** |
| +0x15 | byte: specular cache selector. Vertex lighting uses it as a byte offset into normal-record cache lanes +0x0c..+0x0f (diffuse, level, level²/256, fourth-power-ish curve) **[oracle]** |
| +0x16 | ushort flags **[oracle]**: |
|       | 0x0040 double-sided (negative-area triangles not culled) |
|       | 0x0080 hi-color (24-bit) texture - triggers the RGB→6-bit conversion pass in texture ingest |
|       | 0x0008 textured-and-mip/gradient bit (part of the 0x88 mask gating texture lookup) |
|       | 0x0100 transparent - poly is depth-sorted into the deferred queue instead of drawn immediately |
|       | 0x0780 special/alpha-class bits - polys with any of these set are deferred/reordered |
|       | 0x0800 nearest-z raster mode select (changes depth key handed to the rasteriser) |
|       | 0x1000 specular environment term (adds DAT_00424548 into the lighting base) |
| +0x18 | byte: flat colour palette index (copied to the rasteriser's colour register; for textured faces it's the fallback/flat shade) **[oracle]** |
| +0x19 | byte: animation frame count/index - compared against the frame-register table DAT_00421ca8; copied into DAT_00421ca9[reg*2] at cache time **[oracle]** |
| +0x1a | byte: animation frame register number, 0 = static. When nonzero, the render loop advances the face pointer by `table[reg*2] * 0x1c` - i.e. CONSECUTIVE face records are animation frames of the same surface. Special: in the double-sided flip path, a value of 0x7f advances the face record by one (mirrored/decal faces) **[oracle]** |
| +0x1b | padding |

This is the LOD-independent animation system: AIRBOOM (an explosion) is 4
vertices + 2 triangles + 19 face records that are consecutive animation
frames of textures `3EX_0000.PCX`..`3EX_NNNN.PCX`. **[file]**

Textures themselves are EXTERNAL PCX files referenced by name
(`3EX_0000.PCX` etc. - also visible in CMAH files), deduplicated across all
loaded objects in a global cache (limit 0x514 entries, "POLYMGR: To many
textures"), palette-merged per object type via autoimage_register. **[oracle]**

## Attachment points

`count [0x0f]` records of 0x0c bytes at `[0x15]`: three i32 (x,y,z fixed
point). Indexed by letter in error messages ("Attachment point A not found" -
index 0 = 'A'). Used to position guns, rotors and child objects: scaled by
the object scale and rotated through the frame transform chain (00425744 /
00428b71). **[oracle]**

## Hex examples (real files, byte-exact)

cat -v notation: `^@`=0x00, `^A`=0x01, `^O`=0x0f, `M-^U`=0x95, `M-q`=0xf1,
`M-^?`=0xff etc.

### AIRBOOM (CGOLD.PFF offset 45168308) header +0x00..+0x5f

```
3DO1^A^A^@^@AIRBOOM M-^U6^U^@^@^@M-qM-^?^@^@^O^@^@^@^@^@^@^@^@^@^@^@
M-qM-^?^@^@^O^@^S^@^@^@^D^@^@^@^B^@^@^@^A^@^@^@^@^@^@^@^@^@^@^@
\^@^@^@p^B^@^@ ^C^@^@`^C^@^@p^C^@^@p^C^@^@
```

Decoded:
```
+0x00 33 44 4f 31  "3DO1"
+0x04 01 01 00 00  version 0x101
+0x08 "AIRBOOM "   name[8]
+0x10 95 36 15 00 00 00 f1 ff 0f 00 00 00 ...   [open] fields
+0x2c 13 00 00 00  face count 19            (0x270-0x5c)/0x1c = 19 ✓
+0x30 04 00 00 00  vertex count 4           (0x320-0x270)/0x2c = 4 ✓
+0x34 02 00 00 00  polygon count 2          (0x360-0x320)/0x20 = 2 ✓
+0x38 01 00 00 00  normal count 1           (0x370-0x360)/0x10 = 1 ✓
+0x3c 00 00 00 00  attachment count 0       (0x370-0x370) ✓
+0x44 5c 00 00 00  faces at 0x5c   (immediately after header)
+0x48 70 02 00 00  vertices at 0x270
+0x4c 20 03 00 00  polygons at 0x320
+0x50 60 03 00 00  normals at 0x360
+0x54 70 03 00 00  attachments at 0x370 (empty)
+0x58 70 03 00 00  [0x16] = 0x370 (== attachments here)
```
The full +0x2c..+0x5b range was re-dumped byte-exactly as a standalone
48-byte window and matches the table above exactly - every count and offset
position is **[file]**-verified in AIRBOOM, and the arithmetic cross-checks
close: (0x270-0x5c)/0x1c = 19 faces, (0x320-0x270)/0x2c = 4 vertices,
(0x360-0x320)/0x20 = 2 polygons, (0x370-0x360)/0x10 = 1 normal,
(0x370-0x370) = 0 attachments, [0x10] = 0.

### AIRBOOM face records at file+0x5c (stride 0x1c)

```
3EX_0000.PCX^@^H^HM-^@^@^@^@^@^@^@^H^H^@^S^A^@   then 3EX_0001.PCX ...
```
- consecutive records 28 (0x1c) bytes apart, verified by grep anchors
  (45168400 / 45168428 / 45168456 for 3EX_0000/0001/0002)
- embedded texture name, then bytes `08 08` = width/height log2 (256×256),
  byte 0x80 at +0x0f region, animation bytes - explosion texture flipbook

### CMAH_BL1 (offset 45521253) header start

```
3DO1^A^A^@^@CMAH_BL1<high bytes>...</l^@^@^@ M-^T^@^@^@...^O^@^@P^S^@^@L^T^@^@
```
```
+0x08 "CMAH_BL1"   name - Comanche variant A high-LOD blade/part 1
counts visible: vertices 0x29(41)? polys 0x3c(60)? normals 0x43(67)? attach 2
offsets: 0x5c faces, then sections ascending to 0x1350/0x144c
```
(exact count positions in CMAH blurred by high-byte transcription loss;
use AIRBOOM as the byte-exact reference)

## How the renderer consumes it (per frame, per object instance)

`polymgr_object_render` 00424600: **[oracle]**

1. Validate magic. Zero the lighting-sentinel byte (+0xc) of every normal
   record (count [0x0e], stride 0x10).
2. Compute camera lighting environment (00425200/00428a73 - sun direction,
   ambient/shadow terms from terrain colour under the camera).
3. Transform every vertex (count [0x0c]): 3×3 fixed-point matrix multiply +
   translation (scalar 00428c50 or MMX 00428dd0 selected by CPU flag
   DAT_0041ba54) writing camera-space xyz at vtx+0xc/+0x10/+0x14, then
   project (00425aa0): `sx = scalex*camx/camz + centrex` plus roll
   correction, written as fixed-point screen coordinates at vtx+0x18/+0x1c.
   Vertices with camz below the near plane skip projection (clip handles).
4. Walk polygons (count [0x0d], stride 0x20):
   - resolve face pointer poly+4; if face anim register (+0x1a) nonzero,
     advance face pointer by frame*0x1c from table DAT_00421ca8 (bounds-checked
     against +0x19; violation patches and raises "POLYMGR: Bad Frame 000
     Register 000" with the object name).
   - flags & 0x780 == 0 → process immediately; transparent/special polys are
     instead queued (cap 0x100) with a depth key = sum of corner camz, then
     shell-sorted far-to-near (004263c0) and drawn deferred - painter's
     algorithm for transparency.
5. Per triangle (0042477b): count corners behind near plane.
   - 0 behind → emit unclipped (00424c4f)
   - 1 or 2 behind → copy verts to clip workspace (11-dword copies),
     interpolate camx/camy and uv/light fields to the near plane with
     fixed-point edge fractions, reproject, emit as one or two triangles
     (00424cb6)
   - 3 behind → discard
6. Backface/area (00424be4): signed screen-space area from the fixed-point
   screen coords. Negative area culls unless face flag 0x40 (double-sided);
   winding flag remembered for lighting orientation. Scaled area drives all
   subsequent quality decisions.
7. Emit (00424c4f/00424cb6): light the three corners (00428fb0 per corner
   normal - flat ambient+diffuse and optional specular bytes), then a
   size-dependent ladder:
   - large textured triangles: recursive longest-edge subdivision (00424d3e)
     - affine texture correction by subdividing until edges are small enough;
     midpoint vertex averages position/uv/light - then rasterise leaves
   - mid-size: mip/flat decision by area thresholds from quality table
     (0042459d - four parallel tables selected by a quality byte); small
     triangles drop to flat shading using the weighted average of corner
     light levels `(2*a+b+c)>>2`
   - tiny triangles (area < 0x20): single-pixel plot with 16-bit z-test
     against the zbuffer (DAT_00451884) into the 8-bit framebuffer
     (DAT_00451888) - no rasteriser involvement
8. Rasteriser 0041e3a0 (`triangle_rasterize`): classic scanline triangle
   setup - vertex sort, winding flip, two-band (top/bottom half) edge walking
   with interpolant steppers; textured/gouraud gradient setup 0041cb78 when
   flagged. Inner loops are in the self-modifying `0041dxxx` painter-template
   family - same recovery caveat as the voxel renderer: byte-exact behaviour
   requires decoding the patch sites; the fn-db entries for 0041c444-0041cd40
   carry what is known.
9. Texture sampling: pixel = texture_mem[(v >> vshift << ushift) | (u >>
   ushiftish)] - dimension shifts come from face+0xd/+0xe; palette-indexed
   8-bit output; transparency colour-key 0 handling visible in the flat/mip
   path.

## Reimplementation notes

- Loader: trivial - read sections per header offsets/counts; no relocation
  needed in a clean implementation, just index. Apply the << 7 vertex scale
  or fold it into the transform constant.
- Renderer: a faithful software port needs: fixed-point matrix transform,
  division projection, near-plane clip (1→2 triangle splitting), backface
  cull with double-sided flag, subdivision affine texturing, gouraud/flat
  shading from per-corner normal lighting, painter-sorted transparent pass,
  16-bit zbuffer. All arithmetic integer fixed-point; no FPU in hot paths.
- The screen coordinates are fixed-point - pixel precision decisions (edge
  walking rounding) live in the self-modifying painters and are the least
  certain part. Golden-master image comparison is the practical verification.
- .AI part lines bind multiple 3DO files into articulated objects; attachment
  points are the joints (docs/specs/ai-behavior-spec.md).

## Open items (honest)

1. Header fields +0x10..+0x2b (7 dwords): bounding volume/scale data -
   nonzero in all files examined, exact meaning undecoded. The `0x80`-bit
   transform-path selection in 00428c50 may relate.
2. Header [0x10] count and section [0x16]: no consumer decoded. Possibly an
   embedded-texture or collision/extent section. In AIRBOOM [0x16] aliases
   the (empty) attachment section offset.
3. Polygon record +0x00 dword: never read in decoded paths - possibly
   editor/authoring residue or a plane-equation cache.
4. Vertex low-bit transform tagging (bit 0x80 post-shift selecting alternate
   matrix/translation): semantics unconfirmed - needs a file with crafted
   coordinate low bits and/or the part-transform caller chain.
5. The FILEMGR schema layer (`FUN_004cd1f7`/`004cd786`, schema string
   `LLUNLLUN...` at 004ca994) suggests a generic struct-serialization loader
   underneath obj3do_load - the `| 2` flag OR-ed into schema state may mark
   the object as relocated/dirty. Not load-bearing for the format itself.
6. Hi-color texture bit 0x80 and the 24-bit conversion path are decoded but
   no file using them has been byte-verified.
7. Exact fixed-point bit widths of file-format x/y/z and u/v (the << 7 shift
   constrains them but the total fractional precision depends on the matrix
   scale convention) - derive from a measured model when the Rust loader
   lands.
8. cat -v transcription of high-bit bytes in CMAH headers was partially
   lossy; AIRBOOM is the byte-exact reference. Re-verify against a clean
   CGOLD.PFF (current rip is corrupt-suspect).
