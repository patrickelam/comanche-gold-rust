use cg_asset::{
    parse_kdv_audio, parse_kdv_chunks, parse_kdv_palette, KdvHeader, KdvPixelFormat, KdvVideoDecoder,
};

const CHUNK_HEADER_MAGIC: [u8; 4] = *b"xVDK";
const CHUNK_PALETTE_MAGIC: [u8; 4] = *b"pVDK";
const CHUNK_VIDEO8_MAGIC: [u8; 4] = *b"iVDK";
const CHUNK_VIDEO24_MAGIC: [u8; 4] = *b"i42K";
const CHUNK_AUDIO_STREAM_MAGIC: [u8; 4] = *b"sVDK";
const CHUNK_AUDIO_ALT_MAGIC: [u8; 4] = *b"aVDK";

const CAMPAIGN_COMPLETION_ASSETS: [&str; 9] = [
    "H_AMC.KDV",
    "H_MSM.KDV",
    "H_AIR.KDV",
    "H_SLS.KDV",
    "H_DSC.KDV",
    "H_CAM.KDV",
    "H_KYR.KDV",
    "H_MON.KDV",
    "H_SAK.KDV",
];

/// Oracle mission-end cinematic selection at 004b7adc..004b7b62: a won,
/// alive, single-player `cxm8`, plus training `c1m5`, selects table entries
/// indexed by campaign digit minus one. The table base is 004b79f4, so c1
/// selects H_AMC and c2 selects H_MSM; c0 underflows the signed byte guard
/// and has no cinematic.
pub(crate) fn campaign_completion_asset(
    token: &str,
    won: bool,
    player_alive: bool,
    single_player: bool,
) -> Option<&'static str> {
    if !won || !player_alive || !single_player {
        return None;
    }
    let bytes = token.as_bytes();
    if bytes.len() != 4
        || !bytes[0].eq_ignore_ascii_case(&b'c')
        || !bytes[2].eq_ignore_ascii_case(&b'm')
        || !bytes[1].is_ascii_digit()
    {
        return None;
    }
    let campaign = bytes[1] - b'0';
    if campaign == 0 || (bytes[3] != b'8' && !(campaign == 1 && bytes[3] == b'5')) {
        return None;
    }
    CAMPAIGN_COMPLETION_ASSETS.get(campaign as usize - 1).copied()
}

#[derive(Debug, Clone, Copy)]
struct ChunkInfo {
    magic: [u8; 4],
    start: usize,
    end: usize,
}

fn chunk_info(data: &[u8]) -> Result<Vec<ChunkInfo>, String> {
    let chunks = parse_kdv_chunks(data).map_err(|error| error.to_string())?;
    Ok(chunks
        .iter()
        .map(|chunk| ChunkInfo {
            magic: chunk.magic,
            start: chunk.offset + cg_asset::kdv::KDV_CHUNK_HEADER_LEN,
            end: chunk.offset + chunk.length as usize,
        })
        .collect())
}

const QUANTIZED_CHANNEL_BITS: usize = 5;
const QUANTIZED_CHANNEL_LEVELS: usize = 1 << QUANTIZED_CHANNEL_BITS;
const QUANTIZED_BIN_COUNT: usize =
    QUANTIZED_CHANNEL_LEVELS * QUANTIZED_CHANNEL_LEVELS * QUANTIZED_CHANNEL_LEVELS;
const QUANTIZED_CHANNEL_SHIFT: usize = 8 - QUANTIZED_CHANNEL_BITS;

#[derive(Clone, Copy, Default)]
struct QuantizedColorBin {
    count: u32,
    sums: [u32; 3],
}

struct QuantizedColorBox {
    bins: Vec<usize>,
    population: u32,
}

fn quantized_rgb_key(rgb: [u8; 3]) -> usize {
    ((rgb[0] as usize >> QUANTIZED_CHANNEL_SHIFT) << (QUANTIZED_CHANNEL_BITS * 2))
        | ((rgb[1] as usize >> QUANTIZED_CHANNEL_SHIFT) << QUANTIZED_CHANNEL_BITS)
        | (rgb[2] as usize >> QUANTIZED_CHANNEL_SHIFT)
}

fn quantized_key_channel(key: usize, channel: usize) -> usize {
    (key >> ((2 - channel) * QUANTIZED_CHANNEL_BITS)) & (QUANTIZED_CHANNEL_LEVELS - 1)
}

fn color_box_stats(color_box: &QuantizedColorBox) -> ([usize; 3], [usize; 3]) {
    let mut minimums = [usize::MAX; 3];
    let mut maximums = [0usize; 3];
    for &key in &color_box.bins {
        for channel in 0..3 {
            let value = quantized_key_channel(key, channel);
            minimums[channel] = minimums[channel].min(value);
            maximums[channel] = maximums[channel].max(value);
        }
    }
    (minimums, maximums)
}

fn split_color_box(
    color_box: &mut QuantizedColorBox,
    histogram: &[QuantizedColorBin],
) -> Option<QuantizedColorBox> {
    if color_box.bins.len() < 2 {
        return None;
    }
    let (minimums, maximums) = color_box_stats(color_box);
    let channel = (0..3)
        .max_by_key(|channel| maximums[*channel] - minimums[*channel])?;
    let mut bins = std::mem::take(&mut color_box.bins);
    bins.sort_by_key(|key| (quantized_key_channel(*key, channel), *key));
    let population = color_box.population;
    let half = (population + 1) / 2;
    let mut cumulative = 0u32;
    let mut split_at = bins.len() / 2;
    for (index, key) in bins.iter().enumerate() {
        cumulative += histogram[*key].count;
        if cumulative >= half {
            split_at = (index + 1).clamp(1, bins.len() - 1);
            break;
        }
    }
    let right_bins = bins.split_off(split_at);
    let right_population = right_bins.iter().map(|key| histogram[*key].count).sum();
    color_box.population -= right_population;
    color_box.bins = bins;
    Some(QuantizedColorBox {
        bins: right_bins,
        population: right_population,
    })
}

/// Quantize one persistent BGR frame into the 256 indexed slots available to
/// the host shell. Median-cut allocation concentrates entries where the
/// current image actually uses them; unlike the menu's fixed truecolor cube,
/// dark cinematic gradients and small saturated accents share the palette
/// according to population rather than a uniform color-space lattice.
fn quantize_truecolor_frame(pixels: &[u8]) -> (Box<[[u8; 3]; 256]>, Vec<u8>) {
    let mut histogram = vec![QuantizedColorBin::default(); QUANTIZED_BIN_COUNT];
    let mut occupied = Vec::new();
    for bgr in pixels.chunks_exact(3) {
        let rgb = [bgr[2], bgr[1], bgr[0]];
        let key = quantized_rgb_key(rgb);
        let bin = &mut histogram[key];
        if bin.count == 0 {
            occupied.push(key);
        }
        bin.count += 1;
        for channel in 0..3 {
            bin.sums[channel] += u32::from(rgb[channel]);
        }
    }

    let mut palette = Box::new([[0u8; 3]; 256]);
    let mut indexed = vec![0u8; pixels.len() / 3];
    if occupied.is_empty() {
        return (palette, indexed);
    }

    let population = occupied.iter().map(|key| histogram[*key].count).sum();
    let mut boxes = vec![QuantizedColorBox {
        bins: occupied,
        population,
    }];
    while boxes.len() < 256 {
        let Some(split_index) = boxes
            .iter()
            .enumerate()
            .filter(|(_, color_box)| color_box.bins.len() > 1)
            .max_by_key(|(_, color_box)| color_box.population)
            .map(|(index, _)| index)
        else {
            break;
        };
        let Some(right) = split_color_box(&mut boxes[split_index], &histogram) else {
            break;
        };
        boxes.push(right);
    }

    let mut bin_palette_indices = vec![0u8; QUANTIZED_BIN_COUNT];
    for (palette_index, color_box) in boxes.iter().enumerate().take(256) {
        let mut count = 0u32;
        let mut sums = [0u32; 3];
        for &key in &color_box.bins {
            let bin = histogram[key];
            count += bin.count;
            for channel in 0..3 {
                sums[channel] += bin.sums[channel];
            }
            bin_palette_indices[key] = palette_index as u8;
        }
        if count != 0 {
            palette[palette_index] = [
                ((sums[0] + count / 2) / count) as u8,
                ((sums[1] + count / 2) / count) as u8,
                ((sums[2] + count / 2) / count) as u8,
            ];
        }
    }

    for (output, bgr) in indexed.iter_mut().zip(pixels.chunks_exact(3)) {
        let key = quantized_rgb_key([bgr[2], bgr[1], bgr[0]]);
        *output = bin_palette_indices[key];
    }
    (palette, indexed)
}

fn pcm_scaled(samples: &[u8], format_flag: u8, volume_shift: u8, out: &mut Vec<f32>) {
    let scale = 0.5f32 / (1u32 << volume_shift.min(15)) as f32;
    if format_flag == 0 {
        out.extend(
            samples
                .iter()
                .map(|sample| (*sample as f32 - 128.0) * scale / 128.0),
        );
    } else {
        out.extend(samples.chunks_exact(2).map(|bytes| {
            i16::from_le_bytes([bytes[0], bytes[1]]) as f32 * scale / 32768.0
        }));
    }
}

fn sample_rate(rate_step: u32) -> u32 {
    ((u64::from(rate_step) * 44_100 + (1 << 28)) / (1 << 29)).max(1) as u32
}

fn collect_audio(data: &[u8], chunks: &[ChunkInfo]) -> Option<(Vec<f32>, u32)> {
    let mut interleaved = Vec::new();
    let mut rate = 0u32;
    for chunk in chunks
        .iter()
        .filter(|chunk| matches!(chunk.magic, CHUNK_AUDIO_STREAM_MAGIC | CHUNK_AUDIO_ALT_MAGIC))
    {
        let audio = parse_kdv_audio(&data[chunk.start..chunk.end]).ok()?;
        if rate == 0 {
            rate = sample_rate(audio.first.rate_step);
        }
        let mut left = Vec::new();
        pcm_scaled(
            audio.first.samples,
            audio.first.format_flag,
            audio.first.volume_shift,
            &mut left,
        );
        let second = audio.second.unwrap_or(audio.first);
        let mut right = Vec::new();
        pcm_scaled(
            second.samples,
            second.format_flag,
            second.volume_shift,
            &mut right,
        );
        for index in 0..left.len().min(right.len()) {
            interleaved.push(left[index]);
            interleaved.push(right[index]);
        }
    }
    if interleaved.is_empty() || rate == 0 {
        None
    } else {
        Some((interleaved, rate))
    }
}

pub(crate) struct CinematicPlayback {
    data: Vec<u8>,
    chunks: Vec<ChunkInfo>,
    next_chunk: usize,
    decoder: Option<KdvVideoDecoder>,
    palette: Box<[[u8; 3]; 256]>,
    indexed: Vec<u8>,
    frame_period_units: u32,
    clock_units: u32,
    finished: bool,
    audio: Option<(Vec<f32>, u32)>,
    sink: Option<rodio::Sink>,
}

impl CinematicPlayback {
    pub(crate) fn new(data: Vec<u8>) -> Result<Self, String> {
        let chunks = chunk_info(&data)?;
        let audio = collect_audio(&data, &chunks);
        let mut player = Self {
            data,
            chunks,
            next_chunk: 0,
            decoder: None,
            palette: Box::new([[0u8; 3]; 256]),
            indexed: Vec::new(),
            frame_period_units: 10,
            clock_units: 0,
            finished: false,
            audio,
            sink: None,
        };
        if !player.advance_video_chunk()? {
            return Err("KDV stream contains no video frames".to_string());
        }
        Ok(player)
    }

    pub(crate) fn frame_size(&self) -> (usize, usize) {
        self.decoder
            .as_ref()
            .map(|decoder| (decoder.width(), decoder.height()))
            .unwrap_or((640, 480))
    }

    pub(crate) fn palette(&self) -> &[[u8; 3]; 256] {
        &self.palette
    }

    /// Current truecolor frame in RGB byte order for validation captures.
    /// Paletted KDVs already have an indexed presentation path and return None.
    pub(crate) fn truecolor_rgb(&self) -> Option<Vec<u8>> {
        let decoder = self.decoder.as_ref()?;
        if decoder.format() != KdvPixelFormat::Bgr24 {
            return None;
        }
        Some(
            decoder
                .pixels()
                .chunks_exact(3)
                .flat_map(|bgr| [bgr[2], bgr[1], bgr[0]])
                .collect(),
        )
    }

    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn start_audio(&mut self, handle: &rodio::OutputStreamHandle, volume: f32) {
        if self.sink.is_some() {
            return;
        }
        let Some((samples, rate)) = self.audio.as_ref() else {
            return;
        };
        let Ok(sink) = rodio::Sink::try_new(handle) else {
            return;
        };
        sink.append(rodio::buffer::SamplesBuffer::new(2, *rate, samples.clone()));
        sink.set_volume(volume);
        sink.play();
        self.sink = Some(sink);
    }

    /// Restart a retained KDV stream in place. The oracle overview player
    /// loops HOVRVIEW.KDV by re-entering its playback setup after the stream
    /// end (004c1d78 jumps back to 004c1cc5); keeping the bytes in the player
    /// avoids another archive read while preserving the same first-frame state.
    pub(crate) fn restart(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.next_chunk = 0;
        self.decoder = None;
        self.palette = Box::new([[0u8; 3]; 256]);
        self.indexed.clear();
        self.frame_period_units = 10;
        self.clock_units = 0;
        self.finished = false;
        if !matches!(self.advance_video_chunk(), Ok(true)) {
            self.finished = true;
        }
    }

    fn advance_video_chunk(&mut self) -> Result<bool, String> {
        while self.next_chunk < self.chunks.len() {
            let chunk = self.chunks[self.next_chunk];
            self.next_chunk += 1;
            let payload = &self.data[chunk.start..chunk.end];
            match chunk.magic {
                CHUNK_HEADER_MAGIC => {
                    let header = KdvHeader::parse(payload).map_err(|error| error.to_string())?;
                    self.frame_period_units = header.frame_period_units.max(1);
                    let replace = self.decoder.as_ref().is_none_or(|decoder| {
                        decoder.width() != header.width as usize
                            || decoder.height() != header.height as usize
                            || decoder.format() != header.format
                    });
                    if replace {
                        self.decoder = Some(KdvVideoDecoder::new(header));
                        if header.format == KdvPixelFormat::Bgr24 {
                            self.palette = Box::new([[0u8; 3]; 256]);
                            self.indexed.clear();
                        }
                    }
                }
                CHUNK_PALETTE_MAGIC => {
                    if self.decoder.as_ref().map(KdvVideoDecoder::format)
                        == Some(KdvPixelFormat::Paletted8)
                    {
                        let parsed =
                            parse_kdv_palette(payload).map_err(|error| error.to_string())?;
                        // KDVp replaces all 256 DAC entries verbatim; black
                        // palettes at stream edges are the oracle's fade-out.
                        self.palette.copy_from_slice(parsed.as_ref());
                    }
                }
                CHUNK_VIDEO8_MAGIC | CHUNK_VIDEO24_MAGIC => {
                    let Some(decoder) = self.decoder.as_mut() else {
                        continue;
                    };
                    let expected = match decoder.format() {
                        KdvPixelFormat::Paletted8 => CHUNK_VIDEO8_MAGIC,
                        KdvPixelFormat::Bgr24 => CHUNK_VIDEO24_MAGIC,
                    };
                    if chunk.magic == expected {
                        decoder.decode_frame(payload).map_err(|error| error.to_string())?;
                        if decoder.format() == KdvPixelFormat::Bgr24 {
                            let (palette, indexed) = quantize_truecolor_frame(decoder.pixels());
                            self.palette = palette;
                            self.indexed = indexed;
                        }
                        return Ok(true);
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }

    pub(crate) fn advance(&mut self) {
        if self.finished {
            return;
        }
        self.clock_units += 2;
        while self.clock_units >= self.frame_period_units {
            self.clock_units -= self.frame_period_units;
            match self.advance_video_chunk() {
                Ok(true) => {}
                Ok(false) | Err(_) => {
                    self.finished = true;
                    break;
                }
            }
        }
    }

    pub(crate) fn render(&self, out: &mut [u8]) {
        let Some(decoder) = self.decoder.as_ref() else {
            out.fill(0);
            return;
        };
        let pixels = decoder.pixels();
        match decoder.format() {
            KdvPixelFormat::Paletted8 => {
                let count = out.len().min(pixels.len());
                out[..count].copy_from_slice(&pixels[..count]);
                if count < out.len() {
                    out[count..].fill(0);
                }
            }
            KdvPixelFormat::Bgr24 => {
                let count = out.len().min(self.indexed.len());
                out[..count].copy_from_slice(&self.indexed[..count]);
                if count < out.len() {
                    out[count..].fill(0);
                }
            }
        }
    }
}

impl Drop for CinematicPlayback {
    fn drop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
    }
}

#[cfg(test)]
fn push_test_chunk(stream: &mut Vec<u8>, magic: &[u8; 4], payload: &[u8]) {
    stream.extend_from_slice(magic);
    stream.extend_from_slice(&(payload.len() as u32 + 8).to_le_bytes());
    stream.extend_from_slice(payload);
}

#[cfg(test)]
pub(crate) fn synthetic_paletted_stream() -> Vec<u8> {
    let mut stream = Vec::new();
    let mut header = Vec::new();
    header.extend_from_slice(&4u32.to_le_bytes());
    header.extend_from_slice(&4u32.to_le_bytes());
    header.extend_from_slice(&2u32.to_le_bytes());
    header.extend_from_slice(&10u32.to_le_bytes());
    header.extend_from_slice(&0x22u32.to_le_bytes());
    push_test_chunk(&mut stream, b"xVDK", &header);
    let mut palette = vec![0u8; 768];
    palette[0..3].copy_from_slice(&[1, 2, 3]);
    palette[765..768].copy_from_slice(&[4, 5, 6]);
    push_test_chunk(&mut stream, b"pVDK", &palette);
    push_test_chunk(&mut stream, b"iVDK", &[0x02, 7]);
    push_test_chunk(&mut stream, b"iVDK", &[0x02, 8]);
    stream
}

#[cfg(test)]
pub(crate) fn synthetic_truecolor_stream() -> Vec<u8> {
    let mut stream = Vec::new();
    let mut header = Vec::new();
    header.extend_from_slice(&4u32.to_le_bytes());
    header.extend_from_slice(&4u32.to_le_bytes());
    header.extend_from_slice(&1u32.to_le_bytes());
    header.extend_from_slice(&10u32.to_le_bytes());
    header.extend_from_slice(&(0x22u32 | 0x8000_0000).to_le_bytes());
    push_test_chunk(&mut stream, b"xVDK", &header);
    push_test_chunk(&mut stream, b"i42K", &[0x02, 0x20, 0x40, 0x60]);
    stream
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_uses_the_120hz_frame_period_and_verbatim_palette() {
        let mut playback = CinematicPlayback::new(synthetic_paletted_stream()).unwrap();
        assert_eq!(playback.frame_size(), (4, 4));
        assert_eq!(playback.palette()[0], [1, 2, 3]);
        assert_eq!(playback.palette()[255], [4, 5, 6]);
        let mut frame = [0u8; 16];
        playback.render(&mut frame);
        assert!(frame.iter().all(|px| *px == 7));
        for _ in 0..4 {
            playback.advance();
        }
        playback.render(&mut frame);
        assert!(frame.iter().all(|px| *px == 7));
        playback.advance();
        playback.render(&mut frame);
        assert!(frame.iter().all(|px| *px == 8));
        for _ in 0..5 {
            playback.advance();
        }
        assert!(playback.finished());
    }

    #[test]
    fn truecolor_playback_quantizes_the_decoded_frame_adaptively() {
        let playback = CinematicPlayback::new(synthetic_truecolor_stream()).unwrap();
        let mut frame = [0u8; 16];
        playback.render(&mut frame);
        assert!(frame.iter().all(|index| *index == frame[0]));
        // The encoded token is BGR [0x20,0x40,0x60]; blue is a seven-bit
        // literal doubled by the decoder, so the adaptive palette receives
        // RGB [0x60,0x40,0x40].
        assert_eq!(playback.palette()[frame[0] as usize], [0x60, 0x40, 0x40]);
    }

    #[test]
    fn campaign_completion_asset_matches_oracle_table() {
        assert_eq!(
            campaign_completion_asset("c1m5", true, true, true),
            Some("H_AMC.KDV")
        );
        assert_eq!(
            campaign_completion_asset("c1m8", true, true, true),
            Some("H_AMC.KDV")
        );
        assert_eq!(campaign_completion_asset("C2M5", true, true, true), None);
        assert_eq!(
            campaign_completion_asset("C2M8", true, true, true),
            Some("H_MSM.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C3M8", true, true, true),
            Some("H_AIR.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C4M8", true, true, true),
            Some("H_SLS.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C5M8", true, true, true),
            Some("H_DSC.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C6M8", true, true, true),
            Some("H_CAM.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C7M8", true, true, true),
            Some("H_KYR.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C8M8", true, true, true),
            Some("H_MON.KDV")
        );
        assert_eq!(
            campaign_completion_asset("C9M8", true, true, true),
            Some("H_SAK.KDV")
        );
        assert_eq!(campaign_completion_asset("C0M8", true, true, true), None);
        assert_eq!(campaign_completion_asset("C2M6", true, true, true), None);
        assert_eq!(campaign_completion_asset("C2M8", false, true, true), None);
        assert_eq!(campaign_completion_asset("C2M8", true, false, true), None);
        assert_eq!(campaign_completion_asset("C2M8", true, true, false), None);
    }

    #[test]
    fn truecolor_quantizer_preserves_sparse_primary_colors() {
        // BGR memory order: black, blue, green, red. With fewer than 256
        // occupied colors every color receives its own median-cut box.
        let pixels = [
            0, 0, 0, // black
            255, 0, 0, // blue
            0, 255, 0, // green
            0, 0, 255, // red
        ];
        let (palette, indexed) = quantize_truecolor_frame(&pixels);
        let colors: Vec<[u8; 3]> = indexed.iter().map(|index| palette[*index as usize]).collect();
        assert_eq!(
            colors,
            vec![[0, 0, 0], [0, 0, 255], [0, 255, 0], [255, 0, 0]]
        );
        let mut unique = indexed.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn installed_campaign_kdv_streams_decode_video_and_collect_audio() {
        for name in ["H_MSM.KDV", "H_CAM.KDV", "HOVRVIEW.KDV"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../game/install")
                .join(name);
            if !path.exists() {
                eprintln!("skipping: {} not present", path.display());
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            let mut player = CinematicPlayback::new(data).unwrap();
            assert_eq!(player.frame_size(), (640, 480));
            assert!(!player.finished());
            assert_eq!(player.audio.as_ref().map(|(_, rate)| *rate), Some(22_050));
            let mut frame = vec![0u8; 640 * 480];
            player.render(&mut frame);
            player.advance();
            assert!(!player.finished());
        }
    }
}
