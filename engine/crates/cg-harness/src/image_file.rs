//! Minimal image-container support for validation artifacts.
//!
//! These helpers intentionally cover the formats produced by the harness:
//! binary P6 PPM and non-interlaced 8-bit PNG grayscale/RGB/grayscale-alpha/
//! RGBA images. They are not a general image library.

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::{Read, Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub pixels: Vec<u8>,
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn png_chunk(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 12);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let mut crc_input = Vec::with_capacity(payload.len() + 4);
    crc_input.extend_from_slice(tag);
    crc_input.extend_from_slice(payload);
    out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
    out
}

pub fn encode_png_rgb(width: usize, height: usize, pixels: &[u8]) -> Result<Vec<u8>, String> {
    if pixels.len() != width * height * 3 {
        return Err(format!(
            "RGB pixel length {} does not match {}x{}x3",
            pixels.len(),
            width,
            height
        ));
    }
    let row_len = width * 3;
    let mut filtered = Vec::with_capacity((row_len + 1) * height);
    for y in 0..height {
        filtered.push(0);
        filtered.extend_from_slice(&pixels[y * row_len..(y + 1) * row_len]);
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);

    let compressed = {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
        encoder
            .write_all(&filtered)
            .map_err(|err| format!("PNG zlib compression failed: {err}"))?;
        encoder
            .finish()
            .map_err(|err| format!("PNG zlib compression failed: {err}"))?
    };

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&png_chunk(b"IDAT", &compressed));
    png.extend_from_slice(&png_chunk(b"IEND", &[]));
    Ok(png)
}

pub fn decode_ppm(bytes: &[u8]) -> Result<RasterImage, String> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while tokens.len() < 4 {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index < bytes.len() && bytes[index] == b'#' {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if start == index {
            return Err("truncated PPM header".to_string());
        }
        tokens.push(
            std::str::from_utf8(&bytes[start..index])
                .map_err(|_| "non-UTF-8 PPM header token".to_string())?
                .to_string(),
        );
    }
    if tokens[0] != "P6" {
        return Err("not a binary P6 PPM".to_string());
    }
    let width: usize = tokens[1]
        .parse()
        .map_err(|_| "invalid PPM width".to_string())?;
    let height: usize = tokens[2]
        .parse()
        .map_err(|_| "invalid PPM height".to_string())?;
    let max_value: usize = tokens[3]
        .parse()
        .map_err(|_| "invalid PPM max value".to_string())?;
    if max_value != 255 {
        return Err(format!("unsupported PPM max value {max_value}"));
    }
    index += 1;
    let len = width * height * 3;
    if bytes.len() < index + len {
        return Err(format!(
            "truncated PPM pixels: need {len}, have {}",
            bytes.len().saturating_sub(index)
        ));
    }
    Ok(RasterImage {
        width,
        height,
        channels: 3,
        pixels: bytes[index..index + len].to_vec(),
    })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

pub fn decode_png(bytes: &[u8]) -> Result<RasterImage, String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("not a PNG image".to_string());
    }
    let mut position = 8usize;
    let mut width = None;
    let mut height = None;
    let mut bit_depth = None;
    let mut color_type = None;
    let mut interlace = None;
    let mut idat = Vec::new();
    while position + 8 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap()) as usize;
        let tag = &bytes[position + 4..position + 8];
        position += 8;
        if position + length + 4 > bytes.len() {
            return Err("truncated PNG chunk".to_string());
        }
        let payload = &bytes[position..position + length];
        match tag {
            b"IHDR" => {
                if payload.len() != 13 {
                    return Err("invalid PNG IHDR length".to_string());
                }
                width = Some(u32::from_be_bytes(payload[0..4].try_into().unwrap()) as usize);
                height = Some(u32::from_be_bytes(payload[4..8].try_into().unwrap()) as usize);
                bit_depth = Some(payload[8]);
                color_type = Some(payload[9]);
                interlace = Some(payload[12]);
            }
            b"IDAT" => idat.extend_from_slice(payload),
            b"IEND" => break,
            _ => {}
        }
        position += length + 4;
    }
    let (Some(width), Some(height), Some(bit_depth), Some(color_type), Some(interlace)) =
        (width, height, bit_depth, color_type, interlace)
    else {
        return Err("PNG missing IHDR".to_string());
    };
    if bit_depth != 8 {
        return Err(format!("unsupported PNG bit depth {bit_depth}"));
    }
    if interlace != 0 {
        return Err("interlaced PNG is unsupported".to_string());
    }
    let channels = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        other => return Err(format!("unsupported PNG color type {other}")),
    };
    let mut compressed = ZlibDecoder::new(&idat[..]);
    let mut filtered = Vec::new();
    compressed
        .read_to_end(&mut filtered)
        .map_err(|err| format!("PNG zlib decompression failed: {err}"))?;
    let stride = width * channels;
    if filtered.len() < (stride + 1) * height {
        return Err("truncated PNG pixel rows".to_string());
    }
    let mut pixels = Vec::with_capacity(stride * height);
    let mut previous = vec![0u8; stride];
    let mut offset = 0usize;
    for _y in 0..height {
        let filter = filtered[offset];
        offset += 1;
        let mut line = filtered[offset..offset + stride].to_vec();
        offset += stride;
        for x in 0..stride {
            let left = if x >= channels { line[x - channels] } else { 0 };
            let up = previous[x];
            let up_left = if x >= channels {
                previous[x - channels]
            } else {
                0
            };
            let add = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, up_left),
                other => return Err(format!("unsupported PNG filter {other}")),
            };
            line[x] = line[x].wrapping_add(add);
        }
        pixels.extend_from_slice(&line);
        previous = line;
    }
    Ok(RasterImage {
        width,
        height,
        channels,
        pixels,
    })
}

pub fn decode_png_or_ppm(bytes: &[u8]) -> Result<RasterImage, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(bytes)
    } else {
        decode_ppm(bytes)
    }
}

pub fn rgb_image(image: &RasterImage) -> Result<RasterImage, String> {
    if image.channels == 3 {
        return Ok(image.clone());
    }
    let (src_channels, alpha) = match image.channels {
        1 => (1, false),
        2 => (2, true),
        4 => (4, true),
        other => return Err(format!("unsupported channel count {other}")),
    };
    let _ = alpha;
    let mut pixels = Vec::with_capacity(image.width * image.height * 3);
    for px in image.pixels.chunks_exact(src_channels) {
        if image.channels == 1 {
            pixels.extend_from_slice(&[px[0], px[0], px[0]]);
        } else if image.channels == 2 {
            pixels.extend_from_slice(&[px[0], px[0], px[0]]);
        } else {
            pixels.extend_from_slice(&px[..3]);
        }
    }
    Ok(RasterImage {
        width: image.width,
        height: image.height,
        channels: 3,
        pixels,
    })
}

pub fn crop_scale_rgb(
    image: &RasterImage,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    scale: usize,
) -> Result<RasterImage, String> {
    let image = rgb_image(image)?;
    if image.width == 0 || image.height == 0 || scale == 0 {
        return Err("image dimensions and scale must be nonzero".to_string());
    }
    let x = x.min(image.width - 1);
    let y = y.min(image.height - 1);
    let width = width.min(image.width - x);
    let height = height.min(image.height - y);
    let out_width = width * scale;
    let out_height = height * scale;
    let mut pixels = vec![0u8; out_width * out_height * 3];
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let src_x = x + out_x / scale;
            let src_y = y + out_y / scale;
            let src = (src_y * image.width + src_x) * 3;
            let dst = (out_y * out_width + out_x) * 3;
            pixels[dst..dst + 3].copy_from_slice(&image.pixels[src..src + 3]);
        }
    }
    Ok(RasterImage {
        width: out_width,
        height: out_height,
        channels: 3,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_rgb_round_trip() {
        let pixels = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let png = encode_png_rgb(2, 2, &pixels).unwrap();
        let decoded = decode_png(&png).unwrap();
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(decoded.channels, 3);
        assert_eq!(decoded.pixels, pixels);
    }

    #[test]
    fn ppm_decode_accepts_comments_and_pixels() {
        let ppm = b"P6\n# comment\n2 1\n255\n\x01\x02\x03\x04\x05\x06";
        let decoded = decode_ppm(ppm).unwrap();
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.pixels, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn crop_scale_replicates_nearest_pixels() {
        let image = RasterImage {
            width: 2,
            height: 1,
            channels: 3,
            pixels: vec![1, 2, 3, 4, 5, 6],
        };
        let cropped = crop_scale_rgb(&image, 1, 0, 1, 1, 2).unwrap();
        assert_eq!(cropped.width, 2);
        assert_eq!(cropped.height, 2);
        assert_eq!(cropped.pixels, vec![4, 5, 6, 4, 5, 6, 4, 5, 6, 4, 5, 6]);
    }
}
