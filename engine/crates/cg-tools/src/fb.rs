use cg_harness::framebuffer::{
    compare_indexed_framebuffers, indexed_capture_to_rgb, measure_contact_region,
    FramebufferComparison,
};
use cg_harness::image_file::{crop_scale_rgb, decode_png_or_ppm, decode_ppm, encode_png_rgb};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
}

fn metadata_files(directory: &Path, frame: Option<u32>) -> Result<Vec<PathBuf>, String> {
    let mut matches = Vec::new();
    for entry in fs::read_dir(directory).map_err(|err| format!("{}: {err}", directory.display()))? {
        let entry = entry.map_err(|err| format!("{}: {err}", directory.display()))?;
        let name = entry.file_name().to_string_lossy().to_string();
        let frame_matches = frame
            .map(|frame| name.contains(&format!("_frame_{frame:06}.json")))
            .unwrap_or(true);
        if frame_matches && name.contains("_frame_") && name.ends_with(".json") {
            matches.push(entry.path());
        }
    }
    matches.sort();
    Ok(matches)
}

fn resolve_metadata_path(path: &str, frame: Option<u32>) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if !path.is_dir() {
        return Ok(path);
    }
    let matches = metadata_files(&path, frame)?;
    matches.first().cloned().ok_or_else(|| match frame {
        Some(frame) => format!(
            "no capture metadata for frame {frame} in {}",
            path.display()
        ),
        None => format!("no canonical capture metadata files in {}", path.display()),
    })
}

fn load_capture_meta(path: &Path) -> Result<Value, String> {
    let meta = read_json(path)?;
    if meta.get("format").and_then(Value::as_str) != Some("comanche-gold-framebuffer-capture-v1") {
        return Err(format!(
            "{}: unsupported capture format {:?}",
            path.display(),
            meta.get("format")
        ));
    }
    Ok(meta)
}

fn capture_file(meta: &Value, meta_path: &Path, key: &str) -> Result<Vec<u8>, String> {
    let name = meta
        .get("files")
        .and_then(|files| files.get(key))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{}: metadata has no {key} file entry", meta_path.display()))?;
    let path = meta_path.parent().unwrap_or(Path::new(".")).join(name);
    fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))
}

fn capture_geometry(meta: &Value) -> Result<(usize, usize), String> {
    let geometry = meta
        .get("geometry")
        .ok_or_else(|| "capture metadata has no geometry".to_string())?;
    let width = geometry
        .get("pitch")
        .or_else(|| geometry.get("width"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "capture metadata has no width/pitch".to_string())? as usize;
    let height = geometry
        .get("height")
        .and_then(Value::as_u64)
        .ok_or_else(|| "capture metadata has no height".to_string())? as usize;
    Ok((width, height))
}

fn comparison_json(
    comparison: &FramebufferComparison,
    left_meta: &Value,
    left_path: &Path,
    right_meta: &Value,
    right_path: &Path,
    left_width: usize,
    left_height: usize,
    right_width: usize,
    right_height: usize,
) -> String {
    let side = |meta: &Value, path: &Path, width: usize, height: usize| {
        json!({
            "path": path.display().to_string(),
            "source": meta.get("source"),
            "recording_frame": meta.get("recording_frame"),
            "mission_tick": meta.get("mission_tick"),
            "width": width,
            "height": height,
            "sha256": meta.get("hashes").and_then(|hashes| hashes.get("framebuffer_sha256")),
        })
    };
    serde_json::to_string(&json!({
        "same_geometry": comparison.same_geometry,
        "compared_width": comparison.compared_width,
        "compared_height": comparison.compared_height,
        "compared_pixels": comparison.compared_pixels,
        "mismatch_count": comparison.mismatch_count,
        "match_count": comparison.match_count,
        "mismatch_percent": comparison.mismatch_percent,
        "first_mismatches": comparison.first_mismatches.iter().map(|item| json!({
            "x": item.x,
            "y": item.y,
            "a": item.left,
            "b": item.right,
        })).collect::<Vec<_>>(),
        "bounding_box": comparison.bounding_box.as_ref().map(|bounds| json!({
            "x0": bounds.x0,
            "y0": bounds.y0,
            "x1": bounds.x1,
            "y1": bounds.y1,
        })),
        "row_bands": comparison.row_bands.iter().map(|band| json!({
            "y0": band.y0,
            "y1": band.y1,
            "mismatches": band.mismatches,
        })).collect::<Vec<_>>(),
        "largest_connected_regions": comparison.largest_connected_regions.iter().map(|region| json!({
            "pixels": region.pixels,
            "bounds": {
                "x0": region.bounds.x0,
                "y0": region.bounds.y0,
                "x1": region.bounds.x1,
                "y1": region.bounds.y1,
            },
        })).collect::<Vec<_>>(),
        "connected_region_count": comparison.connected_region_count,
        "left": side(left_meta, left_path, left_width, left_height),
        "right": side(right_meta, right_path, right_width, right_height),
    }))
    .expect("framebuffer comparison JSON serialization cannot fail")
}

pub fn compare_command(args: &[&str]) -> Result<String, String> {
    if args.len() < 2 {
        return Err(
            "usage: cg-tools fb compare <left> <right> [--frame N] [--json OUT]".to_string(),
        );
    }
    let mut frame = None;
    let mut json_out = None;
    let mut index = 2usize;
    while index < args.len() {
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {}", args[index]))?;
        match args[index] {
            "--frame" => {
                frame = Some(
                    value
                        .parse::<u32>()
                        .map_err(|_| format!("invalid --frame: {value}"))?,
                );
            }
            "--json" => json_out = Some((*value).to_string()),
            other => return Err(format!("unknown fb compare argument: {other}")),
        }
        index += 2;
    }
    let left_path = resolve_metadata_path(args[0], frame)?;
    let right_path = resolve_metadata_path(args[1], frame)?;
    let left_meta = load_capture_meta(&left_path)?;
    let right_meta = load_capture_meta(&right_path)?;
    let left_pixels = capture_file(&left_meta, &left_path, "framebuffer")?;
    let right_pixels = capture_file(&right_meta, &right_path, "framebuffer")?;
    let (left_width, left_height) = capture_geometry(&left_meta)?;
    let (right_width, right_height) = capture_geometry(&right_meta)?;
    let comparison = compare_indexed_framebuffers(
        &left_pixels,
        &right_pixels,
        left_width,
        left_height,
        right_width,
        right_height,
    )?;
    let json = comparison_json(
        &comparison,
        &left_meta,
        &left_path,
        &right_meta,
        &right_path,
        left_width,
        left_height,
        right_width,
        right_height,
    );
    if let Some(path) = json_out {
        fs::write(&path, format!("{json}\n")).map_err(|err| format!("{path}: {err}"))?;
    }
    Ok(json)
}

pub fn capture_to_png_command(meta_path: &str, output_path: &str) -> Result<String, String> {
    let meta_path = PathBuf::from(meta_path);
    let meta = load_capture_meta(&meta_path)?;
    let (width, height) = capture_geometry(&meta)?;
    let framebuffer = capture_file(&meta, &meta_path, "framebuffer")?;
    let palette = capture_file(&meta, &meta_path, "palette")?;
    let rgb = indexed_capture_to_rgb(&framebuffer, &palette, width * height)?;
    let png = encode_png_rgb(width, height, &rgb)?;
    fs::write(output_path, &png).map_err(|err| format!("{output_path}: {err}"))?;
    Ok(json!({
        "input": meta_path.display().to_string(),
        "output": output_path,
        "width": width,
        "height": height,
        "bytes_written": png.len(),
    })
    .to_string())
}

pub fn contact_measure_command(args: &[&str]) -> Result<String, String> {
    if args.is_empty() {
        return Err(
            "usage: cg-tools fb contact-measure <capture.json> --region x0,x1,y0,y1 [--json OUT]"
                .to_string(),
        );
    }
    let meta_path = PathBuf::from(args[0]);
    let mut region = None;
    let mut json_out = None;
    let mut index = 1usize;
    while index < args.len() {
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {}", args[index]))?;
        match args[index] {
            "--region" => region = Some((*value).to_string()),
            "--json" => json_out = Some((*value).to_string()),
            other => return Err(format!("unknown fb contact-measure argument: {other}")),
        }
        index += 2;
    }
    let region = region.ok_or_else(|| "missing required --region x0,x1,y0,y1".to_string())?;
    let numbers: Result<Vec<usize>, _> = region.split(',').map(str::parse).collect();
    let numbers = numbers.map_err(|_| format!("invalid --region: {region}"))?;
    if numbers.len() != 4 {
        return Err(format!("invalid --region: {region}"));
    }
    let (x0, x1, y0, y1) = (numbers[0], numbers[1], numbers[2], numbers[3]);
    let meta = load_capture_meta(&meta_path)?;
    let (width, _height) = capture_geometry(&meta)?;
    let depth = capture_file(&meta, &meta_path, "depth")?;
    let report = measure_contact_region(&depth, width, x0, x1, y0, y1)?;
    let json = serde_json::to_string(&json!({
        "meta": meta_path.display().to_string(),
        "source": meta.get("source"),
        "region": {"x0": report.x0, "x1": report.x1, "y0": report.y0, "y1": report.y1},
        "depth_value_histogram_top": report.depth_value_histogram_top.iter().map(|(value, count)| json!([
            format!("0x{value:x}"), count,
        ])).collect::<Vec<_>>(),
        "columns": report.columns.iter().map(|column| (
            column.x.to_string(),
            json!({"events": column.events.iter().map(|event| json!({
                "row": event.row,
                "type": event.event_type,
                "from": format!("0x{:x}", event.from),
                "to": format!("0x{:x}", event.to),
                "delta": format!("0x{:x}", event.delta),
            })).collect::<Vec<_>>()})
        )).collect::<serde_json::Map<_, _>>(),
    }))
    .expect("contact report JSON serialization cannot fail");
    if let Some(path) = json_out {
        fs::write(&path, format!("{json}\n")).map_err(|err| format!("{path}: {err}"))?;
    }
    Ok(json)
}

pub fn ppm_to_png_command(input: &str, output: &str) -> Result<String, String> {
    let bytes = fs::read(input).map_err(|err| format!("{input}: {err}"))?;
    let image = decode_ppm(&bytes)?;
    let png = encode_png_rgb(image.width, image.height, &image.pixels)?;
    fs::write(output, &png).map_err(|err| format!("{output}: {err}"))?;
    Ok(json!({
        "input": input,
        "output": output,
        "width": image.width,
        "height": image.height,
        "bytes_written": png.len(),
    })
    .to_string())
}

pub fn crop_png_command(args: &[&str]) -> Result<String, String> {
    if args.len() < 6 || args.len() > 7 {
        return Err(
            "usage: cg-tools image crop-png <in> <out> <x> <y> <w> <h> [scale]".to_string(),
        );
    }
    let input = args[0];
    let output = args[1];
    let parse = |index: usize| {
        args[index]
            .parse::<usize>()
            .map_err(|_| format!("invalid numeric argument: {}", args[index]))
    };
    let (x, y, width, height) = (parse(2)?, parse(3)?, parse(4)?, parse(5)?);
    let scale = if args.len() == 7 { parse(6)? } else { 3 };
    let bytes = fs::read(input).map_err(|err| format!("{input}: {err}"))?;
    let image = decode_png_or_ppm(&bytes)?;
    let cropped = crop_scale_rgb(&image, x, y, width, height, scale)?;
    let png = encode_png_rgb(cropped.width, cropped.height, &cropped.pixels)?;
    fs::write(output, &png).map_err(|err| format!("{output}: {err}"))?;
    Ok(json!({
        "input": input,
        "output": output,
        "x": x,
        "y": y,
        "width": cropped.width,
        "height": cropped.height,
        "scale": scale,
        "bytes_written": png.len(),
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_command_writes_png() {
        let root =
            std::env::temp_dir().join(format!("cg-tools-fb-test-{}-{}", std::process::id(), 1));
        fs::create_dir_all(&root).unwrap();
        let input = root.join("in.ppm");
        let output = root.join("out.png");
        fs::write(&input, b"P6\n1 1\n255\n\x01\x02\x03").unwrap();
        let json = ppm_to_png_command(input.to_str().unwrap(), output.to_str().unwrap()).unwrap();
        assert!(json.contains("\"width\":1"));
        assert!(fs::read(&output).unwrap().starts_with(b"\x89PNG"));
        let _ = fs::remove_dir_all(&root);
    }
}
