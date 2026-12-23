use cg_asset::fnt::{parse as parse_fnt, FntFont, FntGlyph};

use crate::json;

fn font_summary_json(font: &FntFont, byte_size: usize) -> String {
    let mut max_width = 0u8;
    let mut max_rows = 0u8;
    let mut bitmap_glyph_count = 0usize;
    let mut blank_glyph_count = 0usize;
    for code in 0..=u8::MAX {
        if let Some(glyph) = font.glyph(code) {
            max_width = max_width.max(glyph.width);
            max_rows = max_rows.max(glyph.rows);
            if glyph.rows == 0 {
                blank_glyph_count += 1;
            } else {
                bitmap_glyph_count += 1;
            }
        }
    }
    format!(
        "{{\"byte_size\":{byte_size},\"font_type\":{},\"bits_per_pixel\":{},\"cell_height\":{},\"horizontal_spacing\":{},\"baseline_offset\":{},\"line_advance\":{},\"defined_glyph_count\":{},\"bitmap_glyph_count\":{bitmap_glyph_count},\"blank_glyph_count\":{blank_glyph_count},\"max_width\":{max_width},\"max_rows\":{max_rows}}}",
        font.font_type,
        font.bits_per_pixel(),
        font.cell_height,
        font.horizontal_spacing,
        font.baseline_offset,
        font.line_advance(),
        font.defined_glyph_count()
    )
}

fn push_pixel_rows(out: &mut String, glyph: &FntGlyph) {
    out.push('[');
    for y in 0..glyph.rows as usize {
        if y != 0 {
            out.push(',');
        }
        out.push('[');
        for x in 0..glyph.width as usize {
            if x != 0 {
                out.push(',');
            }
            out.push_str(&glyph.pixel(x, y).to_string());
        }
        out.push(']');
    }
    out.push(']');
}

fn push_glyph_json(out: &mut String, font: &FntFont, code: u8) {
    let Some(glyph) = font.glyph(code) else {
        out.push_str("{\"defined\":false}");
        return;
    };
    out.push_str("{\"defined\":true,\"width\":");
    out.push_str(&glyph.width.to_string());
    out.push_str(",\"data_offset\":");
    out.push_str(&glyph.data_offset.to_string());
    out.push_str(",\"bitmap_len\":");
    out.push_str(&glyph.bitmap_len.to_string());
    out.push_str(",\"y_offset\":");
    out.push_str(&glyph.y_offset.to_string());
    out.push_str(",\"rows\":");
    out.push_str(&glyph.rows.to_string());
    out.push_str(",\"advance_width\":");
    out.push_str(&font.advance_width(code).to_string());
    out.push_str(",\"pixels\":");
    push_pixel_rows(out, glyph);
    out.push('}');
}

pub fn fnt_info_json(data: &[u8]) -> Result<String, String> {
    let font = parse_fnt(data).map_err(|e| e.to_string())?;
    Ok(font_summary_json(&font, data.len()))
}

pub fn fnt_glyph_json(data: &[u8], code_text: &str) -> Result<String, String> {
    let code = parse_code(code_text)?;
    let font = parse_fnt(data).map_err(|e| e.to_string())?;
    let character = char::from_u32(u32::from(code)).unwrap_or('\u{fffd}');
    let mut out = format!(
        "{{\"code\":{code},\"character\":{},\"glyph\":",
        json::string(&character.to_string())
    );
    push_glyph_json(&mut out, &font, code);
    out.push('}');
    Ok(out)
}

pub fn fnt_export_json(data: &[u8]) -> Result<String, String> {
    let font = parse_fnt(data).map_err(|e| e.to_string())?;
    let mut out = String::from("{\"font\":");
    out.push_str(&font_summary_json(&font, data.len()));
    out.push_str(",\"glyphs\":[");
    let mut first = true;
    for code in 0..=u8::MAX {
        if font.glyph(code).is_none() {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"code\":");
        out.push_str(&code.to_string());
        out.push_str(",\"glyph\":");
        push_glyph_json(&mut out, &font, code);
        out.push('}');
    }
    out.push_str("]}");
    Ok(out)
}

fn parse_code(text: &str) -> Result<u8, String> {
    let value = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16)
    } else {
        text.parse::<u32>()
    }
    .map_err(|_| format!("invalid glyph code: {text}"))?;
    u8::try_from(value).map_err(|_| format!("glyph code out of range 0..255: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_mono_font() -> Vec<u8> {
        let mut data = vec![0u8; 8 + 256 * 4];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 7;
        data[6] = 1;
        data[7] = 3;
        let entry_at = 8 + b'1' as usize * 4;
        let offset = (8 + 256 * 4) as u32;
        data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 3).to_le_bytes());
        data.extend_from_slice(&[1, 3, 0b1011_1010, 0]);
        data
    }

    #[test]
    fn info_reports_font_metrics_and_glyph_counts() {
        assert_eq!(
            fnt_info_json(&synthetic_mono_font()).unwrap(),
            "{\"byte_size\":1036,\"font_type\":1,\"bits_per_pixel\":1,\"cell_height\":7,\"horizontal_spacing\":1,\"baseline_offset\":3,\"line_advance\":8,\"defined_glyph_count\":1,\"bitmap_glyph_count\":1,\"blank_glyph_count\":0,\"max_width\":3,\"max_rows\":3}"
        );
    }

    #[test]
    fn glyph_reports_decoded_rows_and_format_offsets() {
        let json = fnt_glyph_json(&synthetic_mono_font(), "0x31").unwrap();
        assert!(json.contains("\"code\":49"));
        assert!(json.contains("\"data_offset\":1032"));
        assert!(json.contains("\"advance_width\":4"));
        assert!(json.contains("\"pixels\":[[0,1,0],[1,1,1],[0,1,0]]"));
    }

    #[test]
    fn export_includes_only_defined_glyphs() {
        let json = fnt_export_json(&synthetic_mono_font()).unwrap();
        assert!(json.contains("\"defined_glyph_count\":1"));
        assert_eq!(json.matches("\"code\":").count(), 1);
        assert!(json.contains("\"bitmap_len\":2"));
    }

    #[test]
    fn glyph_reports_undefined_entries() {
        let json = fnt_glyph_json(&synthetic_mono_font(), "50").unwrap();
        assert!(json.contains("\"glyph\":{\"defined\":false}"));
        assert!(fnt_glyph_json(&synthetic_mono_font(), "256").is_err());
    }
}
