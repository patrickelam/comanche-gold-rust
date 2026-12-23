# KDV cinematic stream format

Byte-exact specification of NovaLogic's KDV cinematic container, video block
codecs, audio payloads, and playback timing. Evidence comes from retail stream
bytes and the oracle decoder/playback functions `kdv_token_dispatch` (00410169),
`kdv_decode_frame_8bit` (0041059d), `image_data_decompress` (00410b55),
`sound_voice_queue_flush` (0040fc55), `cinematic_present_paced` (0040fbb6), and
the system timer initialization/callback (004dbd20/004dbc90).

## 1. Container layout

A KDV file is a sequence of chunks. Every integer is little-endian unless noted.

```
chunk:
  +0  byte magic[4]   bytes exactly as stored in the file
  +4  u32 length      total chunk length, INCLUDING these 8 header bytes
  +8  byte payload[length - 8]
```

The dword value of the magic read little-endian is the byte reversal of the
conventional four-character name. For example the header chunk is stored as
bytes `xVDK` but is conveniently written `KDVx` when naming the type.

Retail chunks are four-byte aligned: every chunk length is a multiple of four.
Video decoder output size is fixed by width and height, so a video bitstream can
finish zero to three bytes before the end of its payload. Those final bytes are
opaque alignment slack, are sometimes nonzero in retail files, and must not be
interpreted as bitstream data. They are still part of the chunk length and must
be skipped when iterating chunks.

| type name | file bytes | dword LE | payload |
|---|---:|---:|---|
| `KDVx` | `xVDK` | `0x4b445678` | stream header, 20 bytes |
| `KDVp` | `pVDK` | `0x4b445670` | 768-byte RGB palette |
| `KDVi` | `iVDK` | `0x4b445669` | compressed 8-bit sparse frame update |
| `K24i` | `i42K` | `0x4b323469` | compressed 24-bit sparse frame update |
| `KDVs` | `sVDK` | `0x4b445673` | stereo streaming-audio object pair |
| `KDVa` | `aVDK` | `0x4b445661` | mono streaming-audio object form |

No other chunk types occur in the retail cinematic streams.

## 2. `KDVx` stream header

Payload layout:

```
+0x00  u32  width
+0x04  u32  height
+0x08  u32  frame_count
+0x0c  u32  frame_period_units
+0x10  u32  flags
```

Validation and format bits exactly follow the oracle:

- `(flags & 0x7fffffff) == 0x22`; any other value is rejected as a mismatched
  player/file version.
- `flags & 0x80000000 != 0` selects 24-bit video chunks (`K24i`).
- Bit 31 clear selects 8-bit palettized video chunks (`KDVi`).
- `frame_period_units` is the frame period in units of 1/120 second.
  Frames therefore display for `frame_period_units / 120` seconds and the
  nominal rate is `120 / frame_period_units` fps.
- Retail dimensions are 640×480 and are multiples of four. The block decoders
  iterate `floor(width/4) × floor(height/4)` blocks; non-multiple-of-four edge
  pixels, if ever present, are outside the coded block grid.

Retail inventory:

| file | format | dimensions | segment frame counts | period units | fps |
|---|---|---:|---:|---:|---:|
| `HINTRO.KDV` | 24-bit | 640×480 | 119, 270, 1261 | 8 | 15 |
| `HOVRVIEW.KDV` | 24-bit | 640×480 | 1915 | 10 | 12 |
| `H_AIR/H_DSC/H_SLS/H_AMC/H_MSM.KDV` | 8-bit | 640×480 | 177 | 10 | 12 |
| `H_SAK/H_IND/H_CAM/H_KYR/H_MON.KDV` | 24-bit | 640×480 | 144 | 10 | 12 |

`HINTRO.KDV` is three concatenated segments. Each segment starts with a new
`KDVx`; the sum of the three `frame_count` fields is the file's 1650 video
chunks. In the oracle, a same-size repeated header does not clear the frame
surface or the persistent block-decoder state; it does release/restart the
streaming-audio handles. Segment boundaries therefore behave like stream
continuations unless a dimension change forces mode setup. Retail segments
nevertheless begin with scene-establishing sparse updates, so visibility of any
cross-boundary carryover is content-dependent.

## 3. `KDVp` palette

The payload is 768 bytes: 256 consecutive R,G,B triplets, eight bits per
channel. It occurs only in 8-bit streams. Retail 8-bit streams contain the
initial palette plus scene-change palette re-sends.

The oracle's palette-install path copies entries 1 through 254 and explicitly
forces entry 255 to white. Entry zero remains black in the initialized palette
surface. That is a presentation-side quirk; the file payload itself contains all
256 entries.

Palette index zero in video pixels is not a writable color: the video decoder
treats zero as transparent/no-op in every indexed block mode.

## 4. Audio payloads

### 4.1 SAMP object layout

`KDVs` and `KDVa` payloads are built from concatenated internal `SAMP` objects:

```
+0x00  byte  "SAMP"
+0x04  u32   sample_count
+0x08  u32   mixer_rate_step
+0x0c  u8    volume_shift
+0x0d  u8    zero in retail KDV streams
+0x0e  u8    downshift_exponent (1 in retail KDV streams)
+0x0f  u8    format_flag (0 in retail KDV streams)
+0x10  byte  sample_data[]
```

For `format_flag == 0`, `sample_data` is `sample_count` unsigned 8-bit PCM
samples with 0x80 as silence. The internal SAMP format also has a 16-bit form
(`format_flag == 1`), but retail KDV audio uses unsigned 8-bit form.

`mixer_rate_step == 0x10000000` in retail KDV. The mixer unity step is
`0x20000000` at a 44100 Hz output rate, so the encoded source rate is 22050 Hz.
`volume_shift` is a playback attenuation exponent: voice volume is shifted right
by `volume_shift + 1` in the oracle mixer patch path. Retail encoders use larger
values on near-silent/silent chunks and small values on normal program audio.

### 4.2 Stereo `KDVs` packing

Every retail `KDVs` payload contains two complete `SAMP` objects concatenated
with no per-object chunk header:

```
first SAMP:  header (16 bytes) + sample_count bytes
second SAMP: header (16 bytes) + sample_count bytes
optional     0..3 alignment slack bytes
```

The second object is located by parsing the first object's `sample_count`; there
is no outer object count or object-length field. The two objects represent the
left and right channels for the same time interval. The oracle submits the first
object with pan/control byte 0x40 and the second with 0xc0, both at volume byte
0xff. Consequently the first object is the left channel and the second is the
right channel.

Retail streams use matching sample counts in the two objects:

- period 8 (15 fps): 1470 samples per channel per video-frame interval,
  exactly `22050 × 8/120`;
- period 10 (12 fps): 1837 or 1838 samples per channel per chunk, approximating
  `22050 × 10/120 = 1837.5`. Each retail file uses one fixed count rather than
  alternating the fractional remainder.

Because the audio hardware/mixer consumes a continuous 22050 Hz stream while
video is paced independently, the small fixed-rounding error in 12 fps files is
not corrected by the file format. A clean implementation should queue the audio
as continuous PCM in stream order and pace video frames by their own deadlines;
do not resample solely to force a chunk-per-frame exact integer.

`KDVa` selects the alternate mono path in the oracle: only the first SAMP object
is submitted, with pan/control byte zero. `KDVs` selects the stereo pair path.
No retail stream uses `KDVa`.

### 4.3 Stream order and buffering

Audio chunks are interleaved ahead of video chunks as a decode-ahead buffer. In
retail 24-bit segment starts, four audio chunks precede the first video chunk;
after that the dominant pattern is one audio chunk before each video chunk. A
segment with N video chunks therefore contains N+3 audio chunks. This byte-order
lead is buffering, not a four-frame timestamp shift: the logical audio stream is
the concatenation of audio chunks in file order and starts at cinematic start.

The oracle copies each audio payload into an eight-entry circular queue. If the
mixer voice ring cannot accept more queued samples, pending unflushed audio is
dropped as an overload recovery behavior; normal playback flushes continuously.

## 5. Common video block-bitstream structure

Both video codecs divide the frame into independent 4×4-pixel blocks. Blocks are
processed row-major in units of blocks: left-to-right, then top-to-bottom. Pixel
bits inside a block are also row-major.

Every control byte carries the opcodes for four consecutive blocks, two bits per
block, least-significant pair first:

```
bits 1..0  opcode for block 0
bits 3..2  opcode for block 1
bits 5..4  opcode for block 2
bits 7..6  opcode for block 3
```

The decoder shifts the control byte right by two after every block and reloads a
new byte every fourth block. Control state is reset at the start of each video
chunk. For retail dimensions the block count is divisible by four, so no control
pair is partially used.

Opcodes:

| opcode | meaning |
|---:|---|
| 0 | set four-color block state and emit a 16-pixel two-bit index bitmap |
| 1 | raw escape, or set two-color block state and emit a 16-pixel one-bit bitmap |
| 2 | set solid-color block state |
| 3 | repeat the most recently established block kind with new bitmap data, or with no additional data for solid blocks |

The block-mode state and color table are not local to one chunk. Opcode 3 may
refer to state established by an earlier video chunk. The raw escape in opcode 1
does not replace the previously established repeat state. A conforming decoder
must therefore be stateful across the whole cinematic stream. Well-formed retail
streams establish a mode before relying on it, but the format semantics are
stateful rather than keyframe-local.

Zero is a transparency/no-write key. Pixels skipped by a sparse update retain
the previous frame contents. Consequently `KDVi` and `K24i` are not independent
keyframes even though each chunk encodes a complete block-grid command stream.
Initialize a clean-room frame surface to zero/black before the first chunk.

Video bitstream bytes are byte-aligned; there is no bit-level byte packing other
than the documented control pairs and bitmap fields.

## 6. `KDVi` 8-bit codec

The output framebuffer is `width × height` bytes of palette indices. Row stride
is `width` bytes. Color-table entries are single palette-index bytes. In all
non-raw indexed modes, selecting palette index zero leaves the existing pixel
unchanged.

### Opcode 0 - four-color block

Payload after the opcode:

```
byte colors[4]
u32  index_bits
```

For pixel `i` in row-major order 0..15:

```
index = (index_bits >> (2*i)) & 3
color = colors[index]
if color != 0: write pixel i
```

Pixel offsets within the 4×4 block are `x = i & 3`, `y = i >> 2`.

### Opcode 1 - raw escape or two-color block

The first two payload bytes determine the form:

```
if byte0 == byte1:
    # raw escape; total 18 bytes including byte0/byte1
    byte byte0, byte1
    byte raw_pixels[16]
else:
    byte colors[2]
    u16  bitmap
```

Raw escape: consume the two equal marker bytes and then sixteen pixel bytes in
row-major order. Each byte is written only if nonzero; zero remains transparent.
The escape does not alter the repeat mode/color state.

Two-color form: for pixel `i` in row-major order:

```
index = (bitmap >> i) & 1
color = colors[index]
if color != 0: write pixel i
```

The two marker/color bytes are unequal in this form.

### Opcode 2 - solid block

```
byte color
```

If `color != 0`, write it to all sixteen pixels. If zero, write nothing.

### Opcode 3 - repeat block kind

Use the most recently established non-raw block kind and its color bytes:

- repeat four-color: consume a new `u32 index_bits` and apply opcode-0 bitmap
  semantics without consuming new colors;
- repeat two-color: consume a new `u16 bitmap` and apply opcode-1 bitmap
  semantics without consuming new colors;
- repeat solid: consume no additional bytes and rewrite the solid color.

The raw escape cannot itself be repeated as a distinct mode; it leaves the prior
repeat state intact.

## 7. `K24i` 24-bit codec

### 7.1 Output surface and color tokens

The canonical output surface is `width × height × 3` bytes in DirectDraw-style
byte order: blue, green, red for each pixel. Row stride is `width × 3` bytes.

Colors in color-table modes are encoded as variable-length tokens:

```
lead = next byte
if lead & 0x80:
    consume 1 byte total
    color = dictionary[lead & 0x7f]
else:
    consume 3 bytes total: lead, green_byte, red_byte
    color = [lead * 2, green_byte, red_byte]
```

The high bit of the first byte is therefore a dictionary-reference marker. A
literal first/blue channel carries only seven significant bits in the stream and
is materialized as `lead × 2` (even-valued blue channel). Green and red are
full-range literal bytes.

The dictionary has 128 entries of three bytes each. It is cleared to zero at the
start of every `K24i` chunk, and its insertion cursor resets to zero. Literal
colors read while setting opcode-1 or opcode-2 colors are appended at the cursor
and the cursor advances modulo 128. Literal colors read for opcode-0 four-color
tables are not inserted. Dictionary references never insert. Within one frame,
references can reuse earlier opcode-1/opcode-2 literals. The color table used by
repeat blocks persists across frames even though the dictionary does not.

In indexed color-table output modes (opcodes 0 and 1), the transparency test is
specifically the third byte of the color triplet - red in B,G,R order. If red is
zero, the pixel write is skipped even when blue or green is nonzero. Retail
encoders avoid meaningful red-zero colors in these modes; near-black is encoded
with red at least one. The solid path has the different oracle quirk of testing
the whole triplet, and the raw path writes bytes unconditionally.

### 7.2 Opcode 0 - four-color block

```
color_token colors[4]   # variable length; literals are not dictionary-inserted
u32 index_bits
```

For pixel `i` row-major:

```
index = (index_bits >> (2*i)) & 3
color = colors[index]
if color.red != 0: write pixel i
```

### 7.3 Opcode 1 - raw escape or two-color block

The first six bytes are examined before decoding color operands. Six zero bytes
select the raw escape:

```
if next[0..6] == 00 00 00 00 00 00:
    consume those 6 marker bytes
    byte raw_bgr[48]  # 16 pixels × 3 bytes, row-major
else:
    color_token colors[2]  # literals are dictionary-inserted
    u16 bitmap
```

Raw escape total size is 54 bytes (6 marker + 48 pixel bytes). Raw bytes are
copied unconditionally, including zero bytes. The escape does not alter repeat
state or insert dictionary entries.

Two-color bitmap semantics:

```
index = (bitmap >> i) & 1
color = colors[index]
if color.red != 0: write pixel i
```

### 7.4 Opcode 2 - solid block

```
color_token color   # literal is dictionary-inserted
```

If any byte in the B,G,R triplet is nonzero, replicate it to all sixteen
pixels. A completely zero triplet writes nothing. The oracle's replication is a
twelve-byte repeating BGR pattern per row.

### 7.5 Opcode 3 - repeat block kind

As in the 8-bit codec:

- repeat four-color: consume only a new `u32 index_bits`;
- repeat two-color: consume only a new `u16 bitmap`;
- repeat solid: consume no additional bytes.

Color-table entries and mode persist across chunk boundaries. Raw blocks do not
replace the repeat state.

## 8. Frame timing and dropout behavior

The oracle master clock `DAT_004e8590` is in nominal 1/120-second units. The
timer initialization programs a 33 ms periodic multimedia timer and converts
that interval with the fixed-point constant `0x78000000` (`120 × 2^24`) into a
64-bit fractional accumulator. The integer clock therefore advances at a nominal
120 units per second.

For each video frame the player adds `frame_period_units` to the next frame
deadline. While the deadline is in the future it pumps messages and decodes
ahead; presentation occurs slightly before the exact deadline using the oracle's
quarter-period lead `(3*period + 3) >> 2`. If the deadline has already passed,
the player skips presentation and increments a dropout counter. After six
consecutive late frames it hard-resynchronizes the deadline to the current
clock and presents again.

Implementation timing rules:

1. Assign frame zero the start time of cinematic playback.
2. Advance deadlines by exactly `frame_period_units / 120` seconds.
3. Decode sparse video chunks in stream order into the persistent frame surface.
4. Queue audio continuously at 22050 Hz independently of the compressed chunk
   boundaries; startup decode-ahead in the file is buffering, not an offset.
5. If host scheduling is late, skip video presentations rather than rewriting
   compressed history; after sustained lateness resynchronize the deadline as
   the oracle does.

## 9. Decoder implementation checklist

A conforming decoder must:

- iterate chunks using inclusive lengths rather than payload lengths;
- tolerate and ignore up to three opaque trailing bytes after the compressed
  block bitstream inside a video payload;
- keep the video framebuffer and repeat mode/color state across frames;
- reset only the control-bit state and (for `K24i`) the color dictionary at
  each frame boundary;
- preserve sparse writes exactly; never clear the framebuffer between frames;
- implement the 8-bit equal-byte raw escape and the 24-bit six-zero-byte raw
  escape as distinct non-mode-changing forms;
- apply the 24-bit literal blue doubling and dictionary insertion rules;
- parse the two concatenated SAMP objects in a stereo audio payload by using
  the first object's sample count;
- expose time as exact rational units of 1/120 second rather than rounding to
  integral milliseconds.

The Rust implementation in `engine/crates/cg-asset/src/kdv.rs` follows this
specification. Its tests use synthetic bitstreams plus structural validation
against locally present retail cinematics without embedding copyrighted frame
or audio data.
