//! KDV cinematic stream and video-frame decoder.
//!
//! KDV is a chunked NovaLogic cinematic format. The video codecs are sparse
//! 4×4-block update streams whose decoder state persists across frames; they
//! are not independent keyframes. See `docs/specs/kdv-video-spec.md`.

use std::fmt;

pub const KDV_CHUNK_HEADER_LEN: usize = 8;
pub const KDV_HEADER_PAYLOAD_LEN: usize = 20;
pub const KDV_PALETTE_PAYLOAD_LEN: usize = 768;
pub const KDV_FORMAT_FLAGS: u32 = (1 << 1) | (1 << 5);
pub const KDV_24BIT_FLAG: u32 = 1 << 31;

pub const CHUNK_HEADER_MAGIC: [u8; 4] = *b"xVDK";
pub const CHUNK_PALETTE_MAGIC: [u8; 4] = *b"pVDK";
pub const CHUNK_VIDEO8_MAGIC: [u8; 4] = *b"iVDK";
pub const CHUNK_VIDEO24_MAGIC: [u8; 4] = *b"i42K";
pub const CHUNK_AUDIO_STREAM_MAGIC: [u8; 4] = *b"sVDK";
pub const CHUNK_AUDIO_ALT_MAGIC: [u8; 4] = *b"aVDK";

// Sparse video updates are encoded in 4×4 pixel blocks.
const BLOCK_DIM: usize = 4;
const BLOCK_PIXELS: usize = BLOCK_DIM * BLOCK_DIM;

// Each control byte packs four 2-bit opcodes.
const PACKED_OPCODE_MASK: u8 = (1 << PACKED_OPCODE_BITS) - 1;
const PACKED_OPCODE_BITS: u8 = 2;
const CONTROL_OPCODES_PER_BYTE: u8 = 4;
const CONTROL_PHASE_MASK: u8 = CONTROL_OPCODES_PER_BYTE - 1;

const COLOR_SLOTS_FOUR: usize = 4;
const COLOR_SLOTS_TWO: usize = 2;
const FOUR_COLOR_SELECTOR_BITS_PER_PIXEL: usize = 2;
const FOUR_COLOR_SELECTOR_MASK: u32 = (1 << FOUR_COLOR_SELECTOR_BITS_PER_PIXEL) - 1;
const TWO_COLOR_SELECTOR_MASK: u16 = 1;
const FOUR_COLOR_BITMAP_LEN: usize = 4;
const TWO_COLOR_BITMAP_LEN: usize = 2;

const RAW_BLOCK_MARKER_LEN_8BIT: usize = 2;
const RAW_BLOCK_MARKER_LEN_24BIT: usize = 6;
const BGR_BYTES_PER_PIXEL: usize = 3;

// The oracle's per-frame BGR dictionary has 128 entries; references use the high bit.
const DICTIONARY_ENTRY_COUNT: usize = 128;
const DICTIONARY_REFERENCE_FLAG: u8 = 1 << 7;
const DICTIONARY_INDEX_MASK: u8 = (DICTIONARY_ENTRY_COUNT - 1) as u8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KdvError {
    TruncatedChunkHeader { offset: usize },
    BadChunkLength { offset: usize, length: u32 },
    TruncatedChunk { offset: usize, length: u32 },
    TruncatedHeaderPayload,
    TruncatedPalettePayload,
    BadHeaderFlags(u32),
    BadDimensions { width: u32, height: u32 },
    FormatMismatch,
    TruncatedVideoBitstream,
    TruncatedAudioPayload,
}

impl fmt::Display for KdvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KdvError::TruncatedChunkHeader { offset } => {
                write!(f, "truncated chunk header at byte offset {offset:#x}")
            }
            KdvError::BadChunkLength { offset, length } => write!(
                f,
                "bad chunk length {length} at byte offset {offset:#x} (length includes the 8-byte header)"
            ),
            KdvError::TruncatedChunk { offset, length } => write!(
                f,
                "chunk at byte offset {offset:#x} with length {length} extends past end of stream"
            ),
            KdvError::TruncatedHeaderPayload => write!(f, "KDVx payload shorter than 20 bytes"),
            KdvError::TruncatedPalettePayload => write!(f, "KDVp payload shorter than 768 bytes"),
            KdvError::BadHeaderFlags(flags) => write!(
                f,
                "bad KDVx flags {flags:#x}; low 31 bits must be {KDV_FORMAT_FLAGS:#x}"
            ),
            KdvError::BadDimensions { width, height } => {
                write!(f, "bad KDV dimensions {width}x{height}")
            }
            KdvError::FormatMismatch => write!(f, "video chunk does not match decoder pixel format"),
            KdvError::TruncatedVideoBitstream => write!(f, "video bitstream ends before all blocks decode"),
            KdvError::TruncatedAudioPayload => write!(f, "audio chunk payload shorter than the SAMP header"),
        }
    }
}

impl std::error::Error for KdvError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdvChunk<'a> {
    /// Absolute byte offset of the chunk header in the stream.
    pub offset: usize,
    /// Bytes exactly as stored in the file (`xVDK`, `i42K`, ...).
    pub magic: [u8; 4],
    /// Chunk length in bytes, including its own 8-byte header.
    pub length: u32,
    /// Payload bytes after the 8-byte chunk header.
    pub payload: &'a [u8],
}

/// Parse the chunk stream. Trailing bytes shorter than a chunk header are an
/// error; shipped streams end exactly on a chunk boundary.
pub fn parse_chunks(data: &[u8]) -> Result<Vec<KdvChunk<'_>>, KdvError> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        if offset + KDV_CHUNK_HEADER_LEN > data.len() {
            return Err(KdvError::TruncatedChunkHeader { offset });
        }
        let magic = [data[offset], data[offset + 1], data[offset + 2], data[offset + 3]];
        let length = u32::from_le_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]);
        if length < KDV_CHUNK_HEADER_LEN as u32 {
            return Err(KdvError::BadChunkLength { offset, length });
        }
        let end = offset
            .checked_add(length as usize)
            .ok_or(KdvError::TruncatedChunk { offset, length })?;
        if end > data.len() {
            return Err(KdvError::TruncatedChunk { offset, length });
        }
        out.push(KdvChunk {
            offset,
            magic,
            length,
            payload: &data[offset + KDV_CHUNK_HEADER_LEN..end],
        });
        offset = end;
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KdvPixelFormat {
    /// 8-bit palette indices; the accompanying KDVp chunk supplies RGB entries.
    Paletted8,
    /// 24-bit pixels in DirectDraw byte order: blue, green, red per triplet.
    Bgr24,
}

impl KdvPixelFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            KdvPixelFormat::Paletted8 => 1,
            KdvPixelFormat::Bgr24 => BGR_BYTES_PER_PIXEL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdvHeader {
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    /// Frame period in units of 1/120 second.
    pub frame_period_units: u32,
    pub flags: u32,
    pub format: KdvPixelFormat,
}

impl KdvHeader {
    pub fn parse(payload: &[u8]) -> Result<Self, KdvError> {
        if payload.len() < KDV_HEADER_PAYLOAD_LEN {
            return Err(KdvError::TruncatedHeaderPayload);
        }
        let u32le = |at: usize| {
            u32::from_le_bytes([payload[at], payload[at + 1], payload[at + 2], payload[at + 3]])
        };
        let width = u32le(0);
        let height = u32le(4);
        let frame_count = u32le(8);
        let frame_period_units = u32le(12);
        let flags = u32le(16);
        if flags & !KDV_24BIT_FLAG != KDV_FORMAT_FLAGS {
            return Err(KdvError::BadHeaderFlags(flags));
        }
        if width == 0 || height == 0 {
            return Err(KdvError::BadDimensions { width, height });
        }
        let format = if flags & KDV_24BIT_FLAG != 0 {
            KdvPixelFormat::Bgr24
        } else {
            KdvPixelFormat::Paletted8
        };
        Ok(Self {
            width,
            height,
            frame_count,
            frame_period_units,
            flags,
            format,
        })
    }

    pub fn frame_period_seconds(self) -> f64 {
        f64::from(self.frame_period_units) / 120.0
    }
}

/// Parse a 768-byte KDVp payload as 256 RGB triplets.
pub fn parse_palette(payload: &[u8]) -> Result<Box<[[u8; 3]; 256]>, KdvError> {
    if payload.len() < KDV_PALETTE_PAYLOAD_LEN {
        return Err(KdvError::TruncatedPalettePayload);
    }
    let mut palette = [[0u8; 3]; 256];
    for (i, entry) in palette.iter_mut().enumerate() {
        let base = i * 3;
        *entry = [payload[base], payload[base + 1], payload[base + 2]];
    }
    Ok(Box::new(palette))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdvSamp<'a> {
    pub sample_count: u32,
    /// Fixed-point mixer rate step. 0x10000000 is half-speed at the oracle's
    /// 44100 Hz output rate and therefore represents 22050 Hz source audio.
    pub rate_step: u32,
    /// Mixer volume attenuation exponent at SAMP offset +0x0c. The oracle
    /// right-shifts the voice volume by this value plus one.
    pub volume_shift: u8,
    pub reserved_0d: u8,
    pub downshift_exponent: u8,
    /// 0 = unsigned 8-bit PCM, 1 = signed 16-bit PCM in the oracle SAMP layout.
    pub format_flag: u8,
    pub samples: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdvAudio<'a> {
    /// First embedded SAMP object. In stereo KDVs chunks the oracle plays it
    /// with pan/control byte 0x40 (left).
    pub first: KdvSamp<'a>,
    /// Second concatenated SAMP object. In stereo KDVs chunks the oracle
    /// plays it with pan/control byte 0xc0 (right). KDVa is the mono alternate
    /// form and uses only the first object; no shipped stream uses KDVa.
    pub second: Option<KdvSamp<'a>>,
    /// Bytes left after the concatenated objects, normally zero to three bytes
    /// of dword-alignment slack.
    pub slack: &'a [u8],
}

fn parse_samp(payload: &[u8]) -> Result<(KdvSamp<'_>, usize), KdvError> {
    if payload.len() < 16 || payload[0..4] != *b"SAMP" {
        return Err(KdvError::TruncatedAudioPayload);
    }
    let u32le = |at: usize| {
        u32::from_le_bytes([payload[at], payload[at + 1], payload[at + 2], payload[at + 3]])
    };
    let sample_count = u32le(4);
    let format_flag = payload[15];
    let bytes_per_sample = if format_flag == 0 { 1usize } else { 2 };
    let sample_bytes = sample_count as usize * bytes_per_sample;
    let end = 16usize
        .checked_add(sample_bytes)
        .ok_or(KdvError::TruncatedAudioPayload)?;
    if end > payload.len() {
        return Err(KdvError::TruncatedAudioPayload);
    }
    Ok((
        KdvSamp {
            sample_count,
            rate_step: u32le(8),
            volume_shift: payload[12],
            reserved_0d: payload[13],
            downshift_exponent: payload[14],
            format_flag,
            samples: &payload[16..end],
        },
        end,
    ))
}

/// Parse one KDVs/KDVa payload. Shipped KDVs payloads contain two complete
/// concatenated SAMP objects: left and right channels for the same time span.
pub fn parse_audio(payload: &[u8]) -> Result<KdvAudio<'_>, KdvError> {
    let (first, used) = parse_samp(payload)?;
    let rest = &payload[used..];
    let second = if rest.len() >= 4 && rest[0..4] == *b"SAMP" {
        let (second, second_used) = parse_samp(rest)?;
        return Ok(KdvAudio {
            first,
            second: Some(second),
            slack: &rest[second_used..],
        });
    } else {
        None
    };
    Ok(KdvAudio { first, second, slack: rest })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockMode {
    FourColor,
    TwoColor,
    Solid,
}

/// Stateful sparse-frame decoder. One instance must be reused for every video
/// chunk in stream order because zero-valued pixels are transparency/skips and
/// opcode-3 block state intentionally carries across frame boundaries.
#[derive(Debug, Clone)]
pub struct KdvVideoDecoder {
    width: usize,
    height: usize,
    format: KdvPixelFormat,
    /// Palette indices for Paletted8, or packed B-G-R triplets for Bgr24.
    pixels: Vec<u8>,
    mode: BlockMode,
    colors8: [u8; COLOR_SLOTS_FOUR],
    colors24: [[u8; BGR_BYTES_PER_PIXEL]; COLOR_SLOTS_FOUR],
}

impl KdvVideoDecoder {
    pub fn new(header: KdvHeader) -> Self {
        let width = header.width as usize;
        let height = header.height as usize;
        let bytes = width * height * header.format.bytes_per_pixel();
        Self {
            width,
            height,
            format: header.format,
            pixels: vec![0; bytes],
            mode: BlockMode::FourColor,
            colors8: [0; COLOR_SLOTS_FOUR],
            colors24: [[0; BGR_BYTES_PER_PIXEL]; COLOR_SLOTS_FOUR],
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn format(&self) -> KdvPixelFormat {
        self.format
    }

    /// Current reconstructed sparse-update framebuffer. Pixels never written
    /// by any frame remain zero (palette index zero or BGR black).
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Decode one video chunk payload into the persistent framebuffer and
    /// return the number of bitstream bytes consumed. Chunk payloads are
    /// aligned to four bytes and can contain up to three ignored slack bytes;
    /// those slack bytes are unspecified and are not part of the bitstream.
    pub fn decode_frame(&mut self, payload: &[u8]) -> Result<usize, KdvError> {
        match self.format {
            KdvPixelFormat::Paletted8 => self.decode_frame_8bit(payload),
            KdvPixelFormat::Bgr24 => self.decode_frame_24bit(payload),
        }
    }

    pub fn decode_video_chunk(&mut self, chunk: &KdvChunk<'_>) -> Result<usize, KdvError> {
        let expected = match self.format {
            KdvPixelFormat::Paletted8 => CHUNK_VIDEO8_MAGIC,
            KdvPixelFormat::Bgr24 => CHUNK_VIDEO24_MAGIC,
        };
        if chunk.magic != expected {
            return Err(KdvError::FormatMismatch);
        }
        self.decode_frame(chunk.payload)
    }

    fn decode_frame_8bit(&mut self, payload: &[u8]) -> Result<usize, KdvError> {
        let mut pos = 0usize;
        let mut control = 0u8;
        let mut control_phase = 0u8;

        for block_y in (0..self.height / BLOCK_DIM * BLOCK_DIM).step_by(BLOCK_DIM) {
            for block_x in (0..self.width / BLOCK_DIM * BLOCK_DIM).step_by(BLOCK_DIM) {
                if control_phase == 0 {
                    control = *payload.get(pos).ok_or(KdvError::TruncatedVideoBitstream)?;
                    pos += 1;
                }
                let op = take_packed_opcode(&mut control, &mut control_phase);

                match op {
                    0 => {
                        self.mode = BlockMode::FourColor;
                        self.colors8.copy_from_slice(
                            payload
                                .get(pos..pos + COLOR_SLOTS_FOUR)
                                .ok_or(KdvError::TruncatedVideoBitstream)?,
                        );
                        pos += COLOR_SLOTS_FOUR;
                        let bits = self.read_u32(payload, &mut pos)?;
                        self.write_8bit_four_color(block_x, block_y, bits);
                    }
                    1 => {
                        let marker = *payload
                            .get(pos..pos + RAW_BLOCK_MARKER_LEN_8BIT)
                            .ok_or(KdvError::TruncatedVideoBitstream)?
                            .first()
                            .unwrap();
                        if marker == payload[pos + 1] {
                            pos += RAW_BLOCK_MARKER_LEN_8BIT;
                            for dy in 0..BLOCK_DIM {
                                for dx in 0..BLOCK_DIM {
                                    let color = *payload
                                        .get(pos)
                                        .ok_or(KdvError::TruncatedVideoBitstream)?;
                                    pos += 1;
                                    self.put8(block_x + dx, block_y + dy, color);
                                }
                            }
                        } else {
                            self.mode = BlockMode::TwoColor;
                            self.colors8[..COLOR_SLOTS_TWO].copy_from_slice(
                                payload
                                    .get(pos..pos + COLOR_SLOTS_TWO)
                                    .ok_or(KdvError::TruncatedVideoBitstream)?,
                            );
                            pos += COLOR_SLOTS_TWO;
                            let bits = self.read_u16(payload, &mut pos)?;
                            self.write_8bit_two_color(block_x, block_y, bits);
                        }
                    }
                    2 => {
                        self.mode = BlockMode::Solid;
                        self.colors8[0] = *payload
                            .get(pos)
                            .ok_or(KdvError::TruncatedVideoBitstream)?;
                        pos += 1;
                        self.write_8bit_solid(block_x, block_y);
                    }
                    _ => match self.mode {
                        BlockMode::FourColor => {
                            let bits = self.read_u32(payload, &mut pos)?;
                            self.write_8bit_four_color(block_x, block_y, bits);
                        }
                        BlockMode::TwoColor => {
                            let bits = self.read_u16(payload, &mut pos)?;
                            self.write_8bit_two_color(block_x, block_y, bits);
                        }
                        BlockMode::Solid => self.write_8bit_solid(block_x, block_y),
                    },
                }
            }
        }
        Ok(pos)
    }

    fn decode_frame_24bit(&mut self, payload: &[u8]) -> Result<usize, KdvError> {
        let mut pos = 0usize;
        let mut control = 0u8;
        let mut control_phase = 0u8;
        // The oracle clears this dictionary at the start of every frame.
        let mut dictionary = [[0u8; BGR_BYTES_PER_PIXEL]; DICTIONARY_ENTRY_COUNT];
        let mut dictionary_pos = 0usize;

        for block_y in (0..self.height / BLOCK_DIM * BLOCK_DIM).step_by(BLOCK_DIM) {
            for block_x in (0..self.width / BLOCK_DIM * BLOCK_DIM).step_by(BLOCK_DIM) {
                if control_phase == 0 {
                    control = *payload.get(pos).ok_or(KdvError::TruncatedVideoBitstream)?;
                    pos += 1;
                }
                let op = take_packed_opcode(&mut control, &mut control_phase);

                match op {
                    0 => {
                        self.mode = BlockMode::FourColor;
                        for slot in 0..COLOR_SLOTS_FOUR {
                            self.colors24[slot] = read_bgr_token(
                                payload,
                                &mut pos,
                                &mut dictionary,
                                &mut dictionary_pos,
                                false,
                            )?;
                        }
                        let bits = self.read_u32(payload, &mut pos)?;
                        self.write_24bit_four_color(block_x, block_y, bits);
                    }
                    1 => {
                        if payload
                            .get(pos..pos + RAW_BLOCK_MARKER_LEN_24BIT)
                            .is_some_and(|marker| marker == [0u8; RAW_BLOCK_MARKER_LEN_24BIT])
                        {
                            pos += RAW_BLOCK_MARKER_LEN_24BIT;
                            for dy in 0..BLOCK_DIM {
                                for dx in 0..BLOCK_DIM {
                                    let color = payload
                                        .get(pos..pos + BGR_BYTES_PER_PIXEL)
                                        .ok_or(KdvError::TruncatedVideoBitstream)?;
                                    self.put24(
                                        block_x + dx,
                                        block_y + dy,
                                        [color[0], color[1], color[2]],
                                    );
                                    pos += BGR_BYTES_PER_PIXEL;
                                }
                            }
                        } else {
                            self.mode = BlockMode::TwoColor;
                            for slot in 0..COLOR_SLOTS_TWO {
                                self.colors24[slot] = read_bgr_token(
                                    payload,
                                    &mut pos,
                                    &mut dictionary,
                                    &mut dictionary_pos,
                                    true,
                                )?;
                            }
                            let bits = self.read_u16(payload, &mut pos)?;
                            self.write_24bit_two_color(block_x, block_y, bits);
                        }
                    }
                    2 => {
                        self.mode = BlockMode::Solid;
                        self.colors24[0] = read_bgr_token(
                            payload,
                            &mut pos,
                            &mut dictionary,
                            &mut dictionary_pos,
                            true,
                        )?;
                        self.write_24bit_solid(block_x, block_y);
                    }
                    _ => match self.mode {
                        BlockMode::FourColor => {
                            let bits = self.read_u32(payload, &mut pos)?;
                            self.write_24bit_four_color(block_x, block_y, bits);
                        }
                        BlockMode::TwoColor => {
                            let bits = self.read_u16(payload, &mut pos)?;
                            self.write_24bit_two_color(block_x, block_y, bits);
                        }
                        BlockMode::Solid => self.write_24bit_solid(block_x, block_y),
                    },
                }
            }
        }
        Ok(pos)
    }

    fn read_u16(&self, payload: &[u8], pos: &mut usize) -> Result<u16, KdvError> {
        let bytes = payload
            .get(*pos..*pos + TWO_COLOR_BITMAP_LEN)
            .ok_or(KdvError::TruncatedVideoBitstream)?;
        *pos += TWO_COLOR_BITMAP_LEN;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&self, payload: &[u8], pos: &mut usize) -> Result<u32, KdvError> {
        let bytes = payload
            .get(*pos..*pos + FOUR_COLOR_BITMAP_LEN)
            .ok_or(KdvError::TruncatedVideoBitstream)?;
        *pos += FOUR_COLOR_BITMAP_LEN;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn put8(&mut self, x: usize, y: usize, color: u8) {
        if color != 0 && x < self.width && y < self.height {
            self.pixels[y * self.width + x] = color;
        }
    }

    fn write_8bit_four_color(&mut self, x: usize, y: usize, bits: u32) {
        for i in 0..BLOCK_PIXELS {
            let selector = ((bits >> (i * FOUR_COLOR_SELECTOR_BITS_PER_PIXEL))
                & FOUR_COLOR_SELECTOR_MASK) as usize;
            let color = self.colors8[selector];
            let (dx, dy) = block_pixel_offset(i);
            self.put8(x + dx, y + dy, color);
        }
    }

    fn write_8bit_two_color(&mut self, x: usize, y: usize, bits: u16) {
        for i in 0..BLOCK_PIXELS {
            let color = self.colors8[((bits >> i) & TWO_COLOR_SELECTOR_MASK) as usize];
            let (dx, dy) = block_pixel_offset(i);
            self.put8(x + dx, y + dy, color);
        }
    }

    fn write_8bit_solid(&mut self, x: usize, y: usize) {
        let color = self.colors8[0];
        for dy in 0..BLOCK_DIM {
            for dx in 0..BLOCK_DIM {
                self.put8(x + dx, y + dy, color);
            }
        }
    }

    fn put24(&mut self, x: usize, y: usize, color: [u8; BGR_BYTES_PER_PIXEL]) {
        if x < self.width && y < self.height {
            let at = (y * self.width + x) * BGR_BYTES_PER_PIXEL;
            self.pixels[at..at + BGR_BYTES_PER_PIXEL].copy_from_slice(&color);
        }
    }

    /// Indexed-color-table writes use the third byte (red in BGR memory
    /// order) as the nonzero transparency key.
    fn put24_indexed(&mut self, x: usize, y: usize, color: [u8; BGR_BYTES_PER_PIXEL]) {
        if color[2] != 0 {
            self.put24(x, y, color);
        }
    }

    fn write_24bit_four_color(&mut self, x: usize, y: usize, bits: u32) {
        for i in 0..BLOCK_PIXELS {
            let selector = ((bits >> (i * FOUR_COLOR_SELECTOR_BITS_PER_PIXEL))
                & FOUR_COLOR_SELECTOR_MASK) as usize;
            let color = self.colors24[selector];
            let (dx, dy) = block_pixel_offset(i);
            self.put24_indexed(x + dx, y + dy, color);
        }
    }

    fn write_24bit_two_color(&mut self, x: usize, y: usize, bits: u16) {
        for i in 0..BLOCK_PIXELS {
            let color = self.colors24[((bits >> i) & TWO_COLOR_SELECTOR_MASK) as usize];
            let (dx, dy) = block_pixel_offset(i);
            self.put24_indexed(x + dx, y + dy, color);
        }
    }

    fn write_24bit_solid(&mut self, x: usize, y: usize) {
        let color = self.colors24[0];
        if color.iter().all(|v| *v == 0) {
            return;
        }
        for dy in 0..BLOCK_DIM {
            for dx in 0..BLOCK_DIM {
                self.put24(x + dx, y + dy, color);
            }
        }
    }
}

fn take_packed_opcode(control: &mut u8, control_phase: &mut u8) -> u8 {
    let op = *control & PACKED_OPCODE_MASK;
    *control >>= PACKED_OPCODE_BITS;
    *control_phase = (*control_phase + 1) & CONTROL_PHASE_MASK;
    op
}

fn block_pixel_offset(index: usize) -> (usize, usize) {
    (index % BLOCK_DIM, index / BLOCK_DIM)
}

fn read_bgr_token(
    payload: &[u8],
    pos: &mut usize,
    dictionary: &mut [[u8; BGR_BYTES_PER_PIXEL]; DICTIONARY_ENTRY_COUNT],
    dictionary_pos: &mut usize,
    insert_literal: bool,
) -> Result<[u8; BGR_BYTES_PER_PIXEL], KdvError> {
    let token = *payload.get(*pos).ok_or(KdvError::TruncatedVideoBitstream)?;
    if token & DICTIONARY_REFERENCE_FLAG != 0 {
        *pos += 1;
        Ok(dictionary[(token & DICTIONARY_INDEX_MASK) as usize])
    } else {
        let bytes = payload
            .get(*pos..*pos + BGR_BYTES_PER_PIXEL)
            .ok_or(KdvError::TruncatedVideoBitstream)?;
        // The first stream byte is both literal marker and a 7-bit blue
        // sample; the oracle materializes it as token×2. Green and red are
        // full-range bytes.
        let color = [bytes[0].wrapping_mul(2), bytes[1], bytes[2]];
        *pos += BGR_BYTES_PER_PIXEL;
        if insert_literal {
            dictionary[*dictionary_pos] = color;
            *dictionary_pos = (*dictionary_pos + 1) & DICTIONARY_INDEX_MASK as usize;
        }
        Ok(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(format: KdvPixelFormat) -> KdvHeader {
        KdvHeader {
            width: 4,
            height: 4,
            frame_count: 1,
            frame_period_units: 10,
            flags: KDV_FORMAT_FLAGS
                | if format == KdvPixelFormat::Bgr24 { KDV_24BIT_FLAG } else { 0 },
            format,
        }
    }

    #[test]
    fn parses_inclusive_length_chunks() {
        let mut stream = Vec::new();
        stream.extend_from_slice(b"xVDK");
        stream.extend_from_slice(&28u32.to_le_bytes());
        stream.extend_from_slice(&640u32.to_le_bytes());
        stream.extend_from_slice(&480u32.to_le_bytes());
        stream.extend_from_slice(&1u32.to_le_bytes());
        stream.extend_from_slice(&10u32.to_le_bytes());
        stream.extend_from_slice(&KDV_FORMAT_FLAGS.to_le_bytes());
        let chunks = parse_chunks(&stream).unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].magic, *b"xVDK");
        assert_eq!(chunks[0].payload.len(), 20);
        let header = KdvHeader::parse(chunks[0].payload).unwrap();
        assert_eq!((header.width, header.height), (640, 480));
        assert_eq!(header.format, KdvPixelFormat::Paletted8);
        assert!((header.frame_period_seconds() - 1.0 / 12.0).abs() < 1e-12);
    }

    #[test]
    fn decodes_8bit_solid_and_repeat_across_frames() {
        // One 4×4 block: opcode 2 in the first control pair, then color 7.
        // The second frame is opcode 3 and reuses both the solid mode and color
        // without carrying any color bytes.
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Paletted8));
        assert_eq!(dec.decode_frame(&[0x02, 7]).unwrap(), 2);
        assert!(dec.pixels().iter().all(|px| *px == 7));
        assert_eq!(dec.decode_frame(&[0x03]).unwrap(), 1);
        assert!(dec.pixels().iter().all(|px| *px == 7));
    }

    #[test]
    fn decodes_8bit_two_color_sparse_bitmap() {
        // Opcode 1, colors [0,5], bitmap bit 0 set. A set bit selects color
        // slot 1; only pixel (0,0) changes. Color zero is transparent even
        // when selected by a clear bit.
        let bits = 1u16.to_le_bytes();
        let payload = [0x01, 0, 5, bits[0], bits[1]];
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Paletted8));
        assert_eq!(dec.decode_frame(&payload).unwrap(), payload.len());
        assert_eq!(dec.pixels()[0], 5);
        assert!(dec.pixels()[1..].iter().all(|px| *px == 0));
    }

    #[test]
    fn decodes_8bit_raw_escape_without_updating_repeat_state() {
        // First establish solid color 9, then use the raw-block escape. The
        // next repeat opcode still uses solid mode because raw does not alter it.
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Paletted8));
        assert_eq!(dec.decode_frame(&[0x02, 9]).unwrap(), 2);
        let mut raw = vec![0x01, 0xaa, 0xaa];
        raw.extend(1u8..=16);
        assert_eq!(dec.decode_frame(&raw).unwrap(), raw.len());
        assert_eq!(dec.pixels()[0], 1);
        assert_eq!(dec.pixels()[15], 16);
    }

    #[test]
    fn decodes_24bit_solid_literal_and_repeat_across_frames() {
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Bgr24));
        // Opcode 2; literal first channel 0x20 is doubled to 0x40. The byte
        // order in the reconstructed surface is B,G,R.
        assert_eq!(dec.decode_frame(&[0x02, 0x20, 0x40, 0x60]).unwrap(), 4);
        assert_eq!(&dec.pixels()[0..3], &[0x40, 0x40, 0x60]);
        assert!(dec.pixels().chunks_exact(3).all(|px| px == [0x40, 0x40, 0x60]));
        // Opcode 3 consumes no color data in solid mode and reuses it across
        // the frame boundary.
        assert_eq!(dec.decode_frame(&[0x03]).unwrap(), 1);
        assert!(dec.pixels().chunks_exact(3).all(|px| px == [0x40, 0x40, 0x60]));
    }

    #[test]
    fn decodes_24bit_two_color_dictionary_reference() {
        let mut h = header(KdvPixelFormat::Bgr24);
        h.width = 8;
        let mut dec = KdvVideoDecoder::new(h);
        // Two horizontally adjacent blocks in one control byte: opcode 2 then
        // opcode 1. The solid literal enters dictionary slot 0; the second
        // block references it with token 0x80 and pairs it with a literal.
        let bits = 1u16.to_le_bytes();
        let payload = [
            0x06, 0x20, 0x40, 0x60, 0x80, 0x01, 0x02, 0x03, bits[0], bits[1],
        ];
        assert_eq!(dec.decode_frame(&payload).unwrap(), payload.len());
        let at = |x: usize| (x * 3)..(x * 3 + 3);
        assert_eq!(&dec.pixels()[at(0)], &[0x40, 0x40, 0x60]);
        // Bitmap bit 0 selects color slot 1 for the left pixel of block 1.
        assert_eq!(&dec.pixels()[at(4)], &[0x02, 0x02, 0x03]);
        // Clear bitmap bits select color slot 0, proving that token 0x80
        // retrieved the literal inserted by the preceding solid block.
        assert_eq!(&dec.pixels()[at(5)], &[0x40, 0x40, 0x60]);
    }

    #[test]
    fn decodes_24bit_raw_escape_with_exact_marker_consumption() {
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Bgr24));
        let mut raw = vec![0x01];
        raw.extend_from_slice(&[0; RAW_BLOCK_MARKER_LEN_24BIT]);
        for index in 0u8..BLOCK_PIXELS as u8 {
            raw.extend_from_slice(&[index, index + 16, index + 32]);
        }
        assert_eq!(dec.decode_frame(&raw).unwrap(), raw.len());
        assert_eq!(&dec.pixels()[0..3], &[0, 16, 32]);
        let last = (BLOCK_PIXELS - 1) * BGR_BYTES_PER_PIXEL;
        assert_eq!(&dec.pixels()[last..last + 3], &[15, 31, 47]);
    }

    #[test]
    fn decodes_24bit_red_zero_sparse_key() {
        let mut dec = KdvVideoDecoder::new(header(KdvPixelFormat::Bgr24));
        // Establish a gray base frame, then overlay a sparse two-color block.
        // Bitmap bit 0 selects the pure-blue red-zero color; the clear bits
        // select black. Both leave the base image intact because the oracle's
        // indexed 24-bit transparency key is specifically red zero.
        assert_eq!(dec.decode_frame(&[0x02, 0x20, 0x40, 0x40]).unwrap(), 4);
        let bits = 1u16.to_le_bytes();
        let payload = [
            0x01, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, bits[0], bits[1],
        ];
        assert_eq!(dec.decode_frame(&payload).unwrap(), payload.len());
        assert_eq!(&dec.pixels()[0..3], &[0x40, 0x40, 0x40]);
        assert_eq!(&dec.pixels()[3..6], &[0x40, 0x40, 0x40]);
    }

    #[test]
    fn parses_stereo_audio_object_pair() {
        let samp = |samples: &[u8]| {
            let mut out = Vec::new();
            out.extend_from_slice(b"SAMP");
            out.extend_from_slice(&(samples.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x1000_0000u32.to_le_bytes());
            out.extend_from_slice(&[1, 0, 1, 0]);
            out.extend_from_slice(samples);
            out
        };
        let mut payload = samp(&[0x80, 0x81, 0x82]);
        payload.extend_from_slice(&samp(&[0x90, 0x91, 0x92]));
        payload.extend_from_slice(&[0, 0]);
        let audio = parse_audio(&payload).unwrap();
        assert_eq!(audio.first.samples, &[0x80, 0x81, 0x82]);
        assert_eq!(audio.second.unwrap().samples, &[0x90, 0x91, 0x92]);
        assert_eq!(audio.slack, &[0, 0]);
    }

    /// Structural validation against retail cinematics when the copyrighted
    /// game files are present locally. No asset bytes are embedded in tests.
    #[test]
    fn real_kdv_video_streams_decode_with_only_alignment_slack() {
        for name in [
            "HOVRVIEW.KDV",
            "HINTRO.KDV",
            "H_AIR.KDV",
            "H_AMC.KDV",
            "H_CAM.KDV",
            "H_DSC.KDV",
            "H_IND.KDV",
            "H_KYR.KDV",
            "H_MON.KDV",
            "H_MSM.KDV",
            "H_SAK.KDV",
            "H_SLS.KDV",
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../game/install")
                .join(name);
            let Ok(data) = std::fs::read(&path) else {
                eprintln!("skipping: {} not present", path.display());
                continue;
            };
            let chunks = parse_chunks(&data).unwrap();
            let header_chunk = chunks.iter().find(|c| c.magic == CHUNK_HEADER_MAGIC).unwrap();
            let header = KdvHeader::parse(header_chunk.payload).unwrap();
            let video_magic = match header.format {
                KdvPixelFormat::Paletted8 => CHUNK_VIDEO8_MAGIC,
                KdvPixelFormat::Bgr24 => CHUNK_VIDEO24_MAGIC,
            };
            let total_frame_count: u32 = chunks
                .iter()
                .filter(|c| c.magic == CHUNK_HEADER_MAGIC)
                .map(|c| KdvHeader::parse(c.payload).unwrap().frame_count)
                .sum();
            let mut decoder = KdvVideoDecoder::new(header);
            let mut frames = 0u32;
            for chunk in chunks.iter().filter(|c| c.magic == video_magic) {
                let used = decoder.decode_video_chunk(chunk).unwrap_or_else(|error| {
                    panic!(
                        "{name} frame {frames}: decode failed at chunk offset {:#x}: {error}",
                        chunk.offset
                    )
                });
                assert!(
                    chunk.payload.len() - used <= 3,
                    "{name} frame {frames}: consumed {used} of {} payload bytes",
                    chunk.payload.len()
                );
                frames += 1;
            }
            assert_eq!(frames, total_frame_count);
            let audio_chunk = chunks
                .iter()
                .find(|c| c.magic == CHUNK_AUDIO_STREAM_MAGIC)
                .unwrap();
            let audio = parse_audio(audio_chunk.payload).unwrap();
            assert_eq!(audio.first.rate_step, 0x1000_0000);
            assert_eq!(audio.first.format_flag, 0);
            let second = audio.second.unwrap();
            assert_eq!(second.sample_count, audio.first.sample_count);
            assert!(audio.slack.len() <= 3);
        }
    }

    #[test]
    fn rejects_bad_flags() {
        let mut payload = [0u8; 20];
        payload[16..20].copy_from_slice(&0x23u32.to_le_bytes());
        payload[0..4].copy_from_slice(&4u32.to_le_bytes());
        payload[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert!(matches!(
            KdvHeader::parse(&payload),
            Err(KdvError::BadHeaderFlags(0x23))
        ));
    }
}
