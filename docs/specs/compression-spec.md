# Comanche Gold image compression formats

This is a byte-level implementer specification for the compressed image encodings
stored in `CGOLD.PFF` and decoded by the original executable. It is written to
be sufficient for a bit-exact clean-room implementation without reference to the
binary.

The formats described here are independent image encodings recognised by one
image loader:

| first bytes, as stored | little-endian dword | format |
|---|---:|---|
| `0a 05 01 08` | `0801050a` | PCX, with custom optional `CerP` extension |
| `4b 4c 43 31` (`KLC1`) | `31434c4b` | 4x4-block compressed indexed image |
| `4c 5a 50 31` (`LZP1`) | `31505a4c` | palette plus LZW-compressed indexed pixels |

`LZP1` is not a transparent file-level compression wrapper. The PFF reader
returns the stored bytes unchanged; the image loader recognises `LZP1` and
decodes it itself. Decompressing an `LZP1` stream produces raw 8-bit pixel
indices, not a PCX file, not a `KLC1` file and not a nested stream of another
format.

All integer fields are little endian unless explicitly stated otherwise.

## Common image model and `CerP`

All three formats decode to a row-major indexed image:

```text
output width  = width
output height = height
output size   = width * height bytes
pixel(x,y)    = output[y * width + x]      # one byte, a palette index
```

The active palette is 256 entries of three bytes each, in order red, green,
blue. It is stored as 768 contiguous bytes. No palette-entry size or scaling
information is present in these containers.

### `CerP` chunk

A `CerP` chunk is:

```text
+0  char[4]  "CerP"  (43 65 72 50 - byte order verified against real assets)
+4  u32[256] palette importance/frequency weights, little endian
```

Total size: 1028 bytes including the tag.

When a file omits this chunk, the runtime initialises the same 256-entry dword
table by counting occurrences of each pixel index in the decoded image. Thus
the table is histogram-shaped and is used as a palette-importance table.
However, a stored table should be treated as opaque weights: stored entries in
real assets are not guaranteed to sum to `width * height`, so an implementation
must not reject or normalise them on that basis. The expansion of the name
`CerP` is not needed for decoding.

The location of the optional chunk differs by format and is specified below.

## `LZP1`: palette plus 13-bit LZW pixels

### Container layout

```text
+0x000  char[4]    "LZP1"
+0x004  u32        width
+0x008  u32        height
+0x00c  u8[768]    palette: 256 x RGB

+0x30c  optional char[4] "CerP"
+0x310  optional u32[256] palette weights (present only when the tag is present)

compressed pixel stream:
  +0x30c  if no CerP chunk is present
  +0x710  if a CerP chunk is present
```

There are no compressed-size, uncompressed-size, checksum or bitstream-length
fields. The enclosing archive supplies the input extent. The expected output
size is `width * height`.

For example, a 1024x1024 image begins:

```text
4c 5a 50 31  00 04 00 00  00 04 00 00  ...
   "LZP1"    width=1024   height=1024
```

The two `0x400` values are dimensions. They are not window parameters and not
a compressed or uncompressed byte size.

### LZW bit packing

The pixel stream is a variable-width LZW bitstream. Bits are consumed least
significant bit first within each byte and in increasing byte order. Equivalently:

```rust
fn bit_at(input: &[u8], bit_index: usize) -> u16 {
    ((input[bit_index / 8] >> (bit_index % 8)) & 1) as u16
}

// A width-bit code consists of input bits bit_index .. bit_index+width-1.
// The first bit read is bit 0 (the least significant bit) of the code.
fn read_code(input: &[u8], state: &mut usize, width: u32) -> u16 {
    let mut code = 0u16;
    for i in 0..width {
        code |= bit_at(input, *state) << i;
        *state += 1;
    }
    code
}
```

The first implementation-visible consequence is that the nine-bit clear code
`0x100` is stored as eight zero bits followed by a one bit. In the real
1024x1024 terrain asset `MP01_C.PCX`, the first bytes of the LZW payload are:

```text
00 07 34 08 30 00 41 80 06 6b d8 c8 61 91 69 db
```

and their first ten nine-bit codes are:

```text
100 003 00d 001 003 008 001 00d 06b 06c   (hexadecimal)
```

Thus the first input code is a clear code. Codes below `0x100` are literals -
`06b` and `06c` are literal pixel bytes `6b 6c`, NOT dictionary references
(dictionary codes begin at `0x102`). The first eleven decoded pixel indices
are therefore:

```text
03 0d 01 03 08 01 0d 6b 6c 72 2c
```

This vector checks the payload offset, bit order and literal handling. It has
been verified by full-machine decode of the entire stream: all three MP01
terrain images decode to exactly 1024x1024 coherent pixels (visually
verified - continuous terrain texture and smooth heightfield), and golden
pixel positions are baked into the cg-asset test suite as regression vectors.

### Dictionary parameters

```text
literal codes       0x000 .. 0x0ff
clear code          0x100
end code            0x101
first emitted-value dictionary code 0x102
initial code width  9 bits
maximum code width  13 bits
dictionary entries  3 bytes each: u16 prefix + u8 suffix
```

Conceptually:

```rust
prefix: [u16; 8192]
suffix: [u8; 8192]
```

Entries below `0x100` are implicit literals and need no table storage. Entries
`0x100` and `0x101` are reserved. The first assignable entry is `0x102`.

The width-increase threshold is a power of two:

```text
width        9     10     11     12     13
threshold  0x200  0x400  0x800  0x1000  0x2000
```

After a new dictionary entry has been appended and `next_code` incremented,
the width is increased if `next_code >= threshold` and `width < 13`. The width
increase therefore applies to the next input code. At 13 bits there is no
further growth and the threshold is effectively irrelevant.

### Exact decode algorithm

The decoder state is:

```text
width       = 9
threshold   = 0x200
next_code   = 0x102
old_code    = 0        (zero-initialised in the original)
old_first   = 0        (zero-initialised in the original)
```

Valid streams begin with a clear code. The original decoder's behaviour for a
stream that does not begin with clear is an artefact of zero-initialised state
and is not a useful additional format feature.

The main loop is bounded either by the end code or by production of
`width * height` bytes. The original outer loop stops once the output byte
count has reached the requested image size even if no end code has been read.

The algorithm below is the exact control flow for valid streams, including the
slightly unusual clear-code path:

```rust
fn decode_lzp1_payload(input: &[u8], expected_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected_len);
    let mut bit_pos = 0usize;

    let mut width = 9u32;
    let mut threshold = 0x200u16;
    let mut next_code = 0x102u16;
    let mut old_code = 0u16;
    let mut old_first = 0u8;

    let mut prefix = [0u16; 8192];
    let mut suffix = [0u8; 8192];

    while out.len() < expected_len {
        let code = read_code(input, &mut bit_pos, width);

        if code == 0x101 {
            break;                         // end code
        }

        if code == 0x100 {
            // Clear resets the table and then unconditionally consumes and
            // emits the following code as one literal byte. Unlike a general-
            // purpose LZW decoder, this path does not re-test that code for
            // CLEAR or END. Valid streams do not put either control code here.
            width = 9;
            threshold = 0x200;
            next_code = 0x102;

            let first_code = read_code(input, &mut bit_pos, width);
            let value = first_code as u8;
            out.push(value);
            old_code = first_code;
            old_first = value;
            continue;
        }

        // Decode the current phrase into a reversal stack. If the input code
        // is next_code (the usual LZW KwKwK case), its phrase is the previous
        // phrase plus the first byte of the previous phrase. The original
        // comparison is >= rather than ==, so invalid larger codes take the
        // same path; rejecting them is safe for validation but is a slight
        // behavioural tightening.
        let original_code = code;
        let mut stack: Vec<u8> = Vec::new();
        let mut walk = code;

        if code >= next_code {
            stack.push(old_first);
            walk = old_code;
        }

        while walk > 0xff {
            stack.push(suffix[walk as usize]);
            walk = prefix[walk as usize];
        }

        let first = walk as u8;
        out.push(first);
        while let Some(v) = stack.pop() {
            out.push(v);
        }

        // Append previous_phrase + first_byte_of_current_phrase.
        prefix[next_code as usize] = old_code;
        suffix[next_code as usize] = first;
        next_code += 1;

        old_code = original_code;
        old_first = first;

        if next_code >= threshold && width < 13 {
            width += 1;
            threshold <<= 1;
        }
    }

    out
}
```

For strict byte-for-byte oracle behaviour, note these edge cases:

1. The decoder does not enforce output bounds inside a phrase. It checks the
   output length only before reading a code. Valid streams finish exactly at a
   phrase boundary; a Rust implementation may safely truncate or report an
   error for a phrase that crosses the expected length.
2. An end code before the expected byte count stops decoding without an error
   being propagated by this layer. The caller has already been told that the
   nominal image size is `width * height`.
3. There is no dictionary-full state in the control flow. Entries continue to
   be appended after all 8192 table entries are populated unless a clear or
   end code intervenes. Valid streams must clear or end before that situation
   is reached. A safe implementation should reject table overflow even though
   the original does not cleanly do so.
4. The special `code >= next_code` path uses `old_first` from the preceding
   phrase and `old_code` from the preceding input code. Updating those fields
   before decoding would be incorrect.
5. The dictionary entry appended for the current input code is not available
   until the next input code. This is the normal LZW rule and is visible in the
   KwKwK path above.

## `KLC1`: adaptive 4x4-block compression

`KLC1` is a parallel image format, not a wrapper for `LZP1` or PCX. It encodes
independent 4x4-pixel blocks using a small control-bit stream and one of four
representations: four-colour bitmap, two-colour bitmap, solid colour or literal
sixteen-byte block.

### Container layout

```text
+0x000  char[4]   "KLC1"
+0x004  u32       width
+0x008  u32       height
+0x00c  u8[768]   palette: 256 x RGB
+0x30c  block stream

after the final block's payload:
  optional "CerP" tag followed by u32[256] palette weights
```

There is no block-stream byte length. The number of blocks is derived from the
dimensions. Blocks are emitted left to right within each row of blocks and top
to bottom:

```text
blocks_x = width / 4    (integer floor)
blocks_y = height / 4   (integer floor)

for by in 0 .. blocks_y:
    for bx in 0 .. blocks_x:
        decode block into pixels x=bx*4..bx*4+3, y=by*4..by*4+3
```

Valid images have dimensions divisible by four. The original loops use only
the floor values; if either dimension has a remainder those edge pixels are
not written by the block decoder even though the nominal output allocation is
still `width * height`.

### Control bytes and command packing

The block stream begins with a control byte. Each control byte describes four
consecutive blocks as four two-bit commands. The least significant pair is the
first command:

```text
command0 = control_byte & 3
command1 = (control_byte >> 2) & 3
command2 = (control_byte >> 4) & 3
command3 = (control_byte >> 6) & 3
```

After four commands another control byte is read. The first block always causes
a control byte to be loaded. Equivalently, a decoder can keep `commands_left =
0`, reload when it is zero, consume `control & 3`, then shift the control byte
right by two. If the total block count is not a multiple of four, the unused
command pairs in the final already-consumed control byte are ignored; no padding
byte is inserted before the optional trailing `CerP` chunk.

The commands are:

| command | meaning |
|---:|---|
| 0 | new four-colour block |
| 1 | new two-colour block, or literal escape |
| 2 | new solid-colour block |
| 3 | repeat current colour mode with a new bitmap; for solid mode repeat with no payload |

The decoder preserves a current mode number and current colour list across
blocks and across control bytes. Command 0 sets mode 0, command 1 with nonzero
colours sets mode 1 and command 2 sets mode 2. A literal escape in command 1
does not change the current mode. A valid stream must not use command 3 before
a non-literal command has established a mode.

### Command 0: new four-colour block

Payload after the two-bit command:

```text
u8 colour0
u8 colour1
u8 colour2
u8 colour3
u32 bitmap
```

The bitmap is little endian. It contains sixteen two-bit selectors, starting
at bit 0. Selector values index `colour0..colour3`. Pixels are ordered
row-major inside the 4x4 block:

```rust
for n in 0..16 {
    let row = n / 4;
    let col = n % 4;
    let select = (bitmap >> (2 * n)) & 3;
    output[(block_y + row) * width + block_x + col] = colours[select];
}
```

Thus bits 0..7 select the four pixels of row 0, bits 8..15 row 1, bits 16..23
row 2 and bits 24..31 row 3.

### Command 1: new two-colour block or literal escape

The first payload item is a little-endian `u16`:

```text
u16 first_word
```

If `first_word != 0`, it is two colour bytes followed by a bitmap:

```text
first_word low byte   colour0
first_word high byte  colour1
u16 bitmap            follows immediately
```

The sixteen bitmap bits select `colour0` when clear and `colour1` when set.
Bit 0 is pixel (0,0), bit 1 pixel (1,0), ..., bit 15 pixel (3,3):

```rust
for n in 0..16 {
    let row = n / 4;
    let col = n % 4;
    let select = (bitmap >> n) & 1;
    output[(block_y + row) * width + block_x + col] = colours[select];
}
```

If `first_word == 0`, the block is instead a literal escape. Sixteen bytes
immediately follow the zero word and are copied row-major into the 4x4 block:

```text
u16 0
u8 pixel[16]   row 0 bytes 0..3, row 1 bytes 4..7,
               row 2 bytes 8..11, row 3 bytes 12..15
```

The literal form consumes eighteen bytes in total after the command. It does
not alter the current repeat mode or colour list.

### Command 2: new solid-colour block

Payload:

```text
u8 colour
```

All sixteen pixels of the block are set to `colour`. The current mode becomes
solid mode (mode 2) and the colour is retained for later command-3 repeats.

### Command 3: repeat mode

No new colours are read. The action depends on the current retained mode:

```text
mode 0 (four-colour): read u32 bitmap, reuse retained four colours
mode 1 (two-colour):  read u16 bitmap, reuse retained two colours
mode 2 (solid):       read nothing, reuse retained solid colour
```

The bitmap layout is identical to commands 0 and 1 respectively. In solid mode
command 3 occupies only its two control bits and has no byte payload.

## PCX variant accepted by the image loader

Small palette files and other images in the archive may be raw PCX files. The
loader recognises the first four bytes as a dword and accepts the common
8-bit single-plane PCX variant:

```text
+0x00  u8   manufacturer  0x0a
+0x01  u8   version       0x05
+0x02  u8   encoding      0x01 (RLE)
+0x03  u8   bits/plane    0x08
```

Because these four bytes are read together, the required little-endian dword
is `0x0801050a`.

The loader then requires:

```text
+0x04  u16 x_min
+0x06  u16 y_min
+0x08  u16 x_max
+0x0a  u16 y_max
...
+0x41  u8  plane_count     must be 1
+0x42  u16 bytes_per_line  must be >= decoded width
+0x80  compressed scanline data
```

Dimensions are inclusive bounding-box dimensions:

```text
width  = x_max + 1 - x_min
height = y_max + 1 - y_min
```

### PCX scanline RLE

The scanline data is byte-oriented PackBits-style PCX RLE:

```text
read byte b
if b <= 0xbf:
    append b literally
else:
    count = b & 0x3f
    value = read next byte
    append value count times
```

A run control byte with count zero consumes its value byte and emits nothing.
The decoder does not use the remaining PCX header colour-plane or palette
information to alter this rule.

For each output row the original decodes `bytes_per_line` uncompressed bytes,
then advances only `width` bytes in the destination. Consequently padding at
the end of a scanline is discarded/overlapped by the next row. A safe
implementation can decode each row into a temporary `bytes_per_line` buffer
and copy its first `width` bytes to the output; this is equivalent for all
well-formed streams and avoids the original's possible final-row overrun.

### PCX trailer and optional `CerP`

After the compressed scanlines for all rows, the decoder first tests for an
optional `CerP` chunk. If present, it has the common layout documented above:
four tag bytes followed by 1024 bytes of dword palette weights.

Whether or not that chunk is present, the next byte must be the standard PCX
palette marker `0x0c`, followed by exactly 768 palette bytes in RGB order.
The custom ordering is therefore:

```text
scanline RLE data
optional "CerP" + 1024 bytes
0x0c
768-byte palette
```

This differs from a strictly standard PCX only when the optional `CerP` block
has been inserted before the palette marker.

## Practical implementation checklist

1. Identify the format by the first dword; do not attempt layer-transparent
   decompression in the PFF reader.
2. For `LZP1`, use width/height as dimensions, consume the mandatory 768-byte
   palette at `+0x0c`, optionally consume `CerP`, then start the LZW bitstream
   at `+0x30c` or `+0x710`.
3. Use LSB-first bit order and initial width 9. The clear code is `0x100`,
   end is `0x101`, first dictionary entry is `0x102` and maximum width is 13.
4. Increase the width only after appending a dictionary entry, when
   `next_code >= threshold`, and never beyond 13 bits.
5. `LZP1` output is exactly raw palette-index bytes in row-major order. Do not
   expect a PCX signature or `KLC1` header after decompression.
6. For `KLC1`, process four two-bit commands per control byte, least
   significant pair first. Preserve the colour mode across blocks so command 3
   can repeat it.
7. Treat stored `CerP` entries as opaque dword weights. If absent, they can be
   reconstructed as a decoded-pixel histogram for compatibility with the
   runtime's later palette-importance logic, but decompression itself does not
   depend on them.
