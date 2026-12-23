use cg_asset::{decode_lzp1, decode_pcx};
use cg_harness::image_file::encode_png_rgb;

pub fn pcx_info_json(data: &[u8]) -> Result<String, String> {
    if data.len() >= 4 && &data[..4] == b"LZP1" {
        lzp1_info_json(data)
    } else {
        raw_pcx_info_json(data)
    }
}

fn lzp1_info_json(data: &[u8]) -> Result<String, String> {
    let image = decode_lzp1(data).map_err(|e| e.to_string())?;
    Ok(format!(
        "{{\"container\":\"lzp1\",\"width\":{},\"height\":{},\"pixel_count\":{},\"palette_present\":true,\"rle_consumed\":null,\"palette_weights_present\":{}}}",
        image.width,
        image.height,
        image.pixels.len(),
        image.palette_weights.is_some()
    ))
}

fn raw_pcx_info_json(data: &[u8]) -> Result<String, String> {
    let image = decode_pcx(data).map_err(|e| e.to_string())?;
    Ok(format!(
        "{{\"container\":\"pcx\",\"width\":{},\"height\":{},\"pixel_count\":{},\"palette_present\":{},\"rle_consumed\":{},\"palette_weights_present\":null}}",
        image.width,
        image.height,
        image.pixels.len(),
        image.palette.is_some(),
        image.rle_consumed
    ))
}

fn expand_indexed_pixels(pixels: &[u8], palette: &[[u8; 3]; 256]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for &index in pixels {
        rgb.extend_from_slice(&palette[usize::from(index)]);
    }
    rgb
}

/// Decode a PCX-variant or LZP1 image by magic and encode it as PNG RGB.
/// Raw PCX files without a palette cannot be expanded truthfully and are
/// rejected rather than emitting misleading grayscale output.
pub fn pcx_png_bytes(data: &[u8]) -> Result<(String, usize, usize, Vec<u8>), String> {
    if data.len() >= 4 && &data[..4] == b"LZP1" {
        let image = decode_lzp1(data).map_err(|e| e.to_string())?;
        let rgb = expand_indexed_pixels(&image.pixels, &image.palette);
        let png = encode_png_rgb(image.width, image.height, &rgb)?;
        Ok(("lzp1".to_string(), image.width, image.height, png))
    } else {
        let image = decode_pcx(data).map_err(|e| e.to_string())?;
        let palette = image
            .palette
            .as_ref()
            .ok_or_else(|| "raw PCX image has no trailing RGB palette".to_string())?;
        let rgb = expand_indexed_pixels(&image.pixels, palette);
        let png = encode_png_rgb(image.width, image.height, &rgb)?;
        Ok(("pcx".to_string(), image.width, image.height, png))
    }
}

pub fn pcx_histogram_json(data: &[u8]) -> Result<String, String> {
    let (container, pixels) = if data.len() >= 4 && &data[..4] == b"LZP1" {
        let image = decode_lzp1(data).map_err(|e| e.to_string())?;
        ("lzp1", image.pixels)
    } else {
        let image = decode_pcx(data).map_err(|e| e.to_string())?;
        ("pcx", image.pixels)
    };
    let mut counts = [0usize; 256];
    for pixel in &pixels {
        counts[usize::from(*pixel)] += 1;
    }
    let entries: Vec<String> = counts
        .iter()
        .enumerate()
        .filter(|(_, count)| **count != 0)
        .map(|(index, count)| format!("{{\"index\":{index},\"count\":{count}}}"))
        .collect();
    Ok(format!(
        "{{\"container\":\"{container}\",\"pixel_count\":{},\"used_palette_entries\":{},\"histogram\":[{}]}}",
        pixels.len(),
        counts.iter().filter(|&&count| count != 0).count(),
        entries.join(",")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_pcx(width: usize, height: usize, rle: &[u8], palette: bool) -> Vec<u8> {
        let mut data = vec![0u8; 128];
        data[0] = 0x0a;
        data[1] = 5;
        data[2] = 1;
        data[3] = 8;
        data[8..10].copy_from_slice(&(width as u16 - 1).to_le_bytes());
        data[10..12].copy_from_slice(&(height as u16 - 1).to_le_bytes());
        data.extend_from_slice(rle);
        if palette {
            data.push(0x0c);
            data.extend(std::iter::repeat(0u8).take(768));
        }
        data
    }

    fn pack_9_bit_codes(codes: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut bit_pos = 0usize;
        for &code in codes {
            for bit in 0..9 {
                if bit_pos / 8 == out.len() {
                    out.push(0u8);
                }
                if (code >> bit) & 1 != 0 {
                    let last = out.len() - 1;
                    out[last] |= 1 << (bit_pos % 8);
                }
                bit_pos += 1;
            }
        }
        out
    }

    fn build_lzp1(with_weights: bool) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"LZP1");
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend(std::iter::repeat(0u8).take(768));
        if with_weights {
            data.extend_from_slice(b"CerP");
            data.extend(std::iter::repeat(0u8).take(1024));
        }
        data.extend_from_slice(&pack_9_bit_codes(&[0x100, 7, 0x101]));
        data
    }

    #[test]
    fn pcx_info_reports_dimensions_pixels_palette_and_rle() {
        let pcx = build_pcx(4, 2, &[1, 2, 3, 4, 5, 6, 7, 8], true);
        assert_eq!(
            pcx_info_json(&pcx).unwrap(),
            "{\"container\":\"pcx\",\"width\":4,\"height\":2,\"pixel_count\":8,\"palette_present\":true,\"rle_consumed\":8,\"palette_weights_present\":null}"
        );
    }

    #[test]
    fn pcx_info_detects_lzp1_container() {
        assert_eq!(
            pcx_info_json(&build_lzp1(false)).unwrap(),
            "{\"container\":\"lzp1\",\"width\":1,\"height\":1,\"pixel_count\":1,\"palette_present\":true,\"rle_consumed\":null,\"palette_weights_present\":false}"
        );
        assert!(pcx_info_json(&build_lzp1(true))
            .unwrap()
            .contains("\"palette_weights_present\":true"));
    }
}
