use cg_harness::framebuffer::{
    compare_indexed_framebuffers, indexed_capture_to_rgb, measure_contact_region,
    FramebufferComparison,
};
use cg_harness::image_file::{
    crop_scale_rgb, decode_png_or_ppm, decode_ppm, encode_png_rgb, rgb_image,
};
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

/// Probe a capture's 256-entry palette against target RGB colors. For each
/// target the report lists the palette entries the oracle matcher would
/// consider closest, so cockpit theme colors can be tuned toward hues the
/// mission palettes can actually represent instead of iterating blind
/// through full capture renders.
pub fn palette_probe_command(args: &[&str]) -> Result<String, String> {
    if args.len() < 2 {
        return Err(
            "usage: cg-tools fb palette-probe <capture.json> <r,g,b>... [--count N]".to_string(),
        );
    }
    let meta_path = PathBuf::from(args[0]);
    let meta = load_capture_meta(&meta_path)?;
    let palette_bytes = capture_file(&meta, &meta_path, "palette")?;
    if palette_bytes.len() < 256 * 3 {
        return Err(format!(
            "{}: palette shorter than 768 bytes",
            meta_path.display()
        ));
    }
    let mut palette = [[0u8; 3]; 256];
    for (index, entry) in palette.iter_mut().enumerate() {
        entry.copy_from_slice(&palette_bytes[index * 3..index * 3 + 3]);
    }
    let mut targets = Vec::new();
    let mut count = 6usize;
    let mut index = 1usize;
    while index < args.len() {
        if args[index] == "--count" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "missing value for --count".to_string())?;
            count = value
                .parse::<usize>()
                .map_err(|_| format!("invalid --count: {value}"))?;
            index += 2;
            continue;
        }
        let channels: Result<Vec<u8>, _> = args[index].split(',').map(str::parse).collect();
        let channels = channels.map_err(|_| format!("invalid target color: {}", args[index]))?;
        let &[r, g, b] = channels.as_slice() else {
            return Err(format!("invalid target color: {}", args[index]));
        };
        targets.push([r, g, b]);
        index += 1;
    }
    // The same perceptual weighting the oracle matcher applies: red,
    // green, and blue weights 30², 45², 25² over halved channels.
    let distance = |a: [u8; 3], b: [u8; 3]| {
        let dr = (a[0] as i64 / 2) - (b[0] as i64 / 2);
        let dg = (a[1] as i64 / 2) - (b[1] as i64 / 2);
        let db = (a[2] as i64 / 2) - (b[2] as i64 / 2);
        30 * 30 * dr * dr + 45 * 45 * dg * dg + 25 * 25 * db * db
    };
    let results: Vec<Value> = targets
        .iter()
        .map(|target| {
            let mut ranked: Vec<(usize, i64)> = palette
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, entry)| (index, distance(*target, *entry)))
                .collect();
            ranked.sort_by_key(|&(_, dist)| dist);
            let nearest: Vec<Value> = ranked
                .iter()
                .take(count)
                .map(|&(index, dist)| {
                    json!({
                        "index": index,
                        "rgb": palette[index],
                        "distance": dist,
                    })
                })
                .collect();
            json!({
                "target": target,
                "nearest": nearest,
            })
        })
        .collect();
    Ok(json!({
        "meta": meta_path.display().to_string(),
        "probes": results,
    })
    .to_string())
}

/// Histogram the palette indices inside a capture region, reporting the
/// top indices with their resolved RGBs. Cockpit iteration uses this to
/// answer "what color did that surface actually render as" without guessing
/// from the PNG, where noise dithering and scaling blur the answer.
pub fn palette_histogram_command(args: &[&str]) -> Result<String, String> {
    if args.is_empty() {
        return Err(
            "usage: cg-tools fb palette-histogram <capture.json> --region x0,x1,y0,y1 [--count N]"
                .to_string(),
        );
    }
    let meta_path = PathBuf::from(args[0]);
    let mut region = None;
    let mut count = 8usize;
    let mut index = 1usize;
    while index < args.len() {
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {}", args[index]))?;
        match args[index] {
            "--region" => region = Some((*value).to_string()),
            "--count" => {
                count = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --count: {value}"))?
            }
            other => return Err(format!("unknown fb palette-histogram argument: {other}")),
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
    let (width, height) = capture_geometry(&meta)?;
    let framebuffer = capture_file(&meta, &meta_path, "framebuffer")?;
    let palette_bytes = capture_file(&meta, &meta_path, "palette")?;
    if x1 > width || y1 > height || x0 >= x1 || y0 >= y1 {
        return Err(format!(
            "region {x0},{x1},{y0},{y1} outside {width}x{height} capture"
        ));
    }
    let mut histogram = [0u64; 256];
    for y in y0..y1 {
        for x in x0..x1 {
            histogram[usize::from(framebuffer[y * width + x])] += 1;
        }
    }
    let mut ranked: Vec<(usize, u64)> = histogram
        .iter()
        .enumerate()
        .map(|(index, &count)| (index, count))
        .filter(|&(_, count)| count > 0)
        .collect();
    ranked.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let entries: Vec<Value> = ranked
        .iter()
        .take(count)
        .map(|&(index, count)| {
            let at = index * 3;
            json!({
                "index": index,
                "count": count,
                "rgb": [palette_bytes[at], palette_bytes[at + 1], palette_bytes[at + 2]],
            })
        })
        .collect();
    Ok(json!({
        "meta": meta_path.display().to_string(),
        "region": {"x0": x0, "x1": x1, "y0": y0, "y1": y1},
        "top": entries,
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

fn read_rgb(path: &str) -> Result<cg_harness::image_file::RasterImage, String> {
    let bytes = fs::read(path).map_err(|err| format!("{path}: {err}"))?;
    let image = decode_png_or_ppm(&bytes)?;
    rgb_image(&image)
}

fn parse_hole(value: &str) -> Result<(usize, usize, usize, usize), String> {
    let numbers: Result<Vec<usize>, _> = value.split(',').map(str::parse).collect();
    let numbers = numbers.map_err(|_| format!("invalid --hole rectangle: {value}"))?;
    let &[x, y, width, height] = numbers.as_slice() else {
        return Err(format!("invalid --hole rectangle: {value}"));
    };
    Ok((x, y, width, height))
}

/// Composite an equally sized cockpit-reference image over a rendered frame.
/// Saturated green-dominant NVIS/HUD pixels are treated as transparent. This
/// is deliberately simple image-iteration tooling, not production compositing:
/// it gives cockpit profiles a fast visual comparison against reference photos.
pub fn composite_green_cutout_command(args: &[&str]) -> Result<String, String> {
    if args.len() < 3 {
        return Err(
            "usage: cg-tools image composite-green-cutout <base> <overlay> <out> [--hole x,y,w,h]..."
                .to_string(),
        );
    }
    let (base_path, overlay_path, output) = (args[0], args[1], args[2]);
    let mut holes = Vec::new();
    let mut index = 3usize;
    while index < args.len() {
        if args[index] != "--hole" {
            return Err(format!("unknown composite argument: {}", args[index]));
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| "missing value for --hole".to_string())?;
        holes.push(parse_hole(value)?);
        index += 2;
    }
    let base = read_rgb(base_path)?;
    let overlay = read_rgb(overlay_path)?;
    if base.width != overlay.width || base.height != overlay.height {
        return Err(format!(
            "dimension mismatch: base {}x{}, overlay {}x{}",
            base.width, base.height, overlay.width, overlay.height
        ));
    }
    let mut pixels = base.pixels.clone();
    let mut initial_key = vec![false; overlay.width * overlay.height];
    let mut keyed = 0usize;
    let mut holed = 0usize;
    // The NVIS reference uses green for the outside sensor image, HUD, and
    // most display symbology. Display openings are additionally transparent
    // through --hole rectangles so live rendered MFDs remain visible. A
    // one-pixel dilation removes JPEG chroma fringes around keyed strokes.
    let key_bottom = overlay.height;
    for y in 0..key_bottom {
        for x in 0..overlay.width {
            let offset = (y * overlay.width + x) * 3;
            let r = overlay.pixels[offset];
            let g = overlay.pixels[offset + 1];
            let b = overlay.pixels[offset + 2];
            // Apache windshield geometry reaches farther down at the outer
            // edges than at the glareshield center. Preserve the dense center
            // panel band so saturated green radio/legend pixels survive as
            // reference artwork; the live displays are cut out separately.
            let in_windscreen_region = y < 242 || x < 72 || x + 72 >= overlay.width || y >= 300;
            if in_windscreen_region
                && g >= 24
                && g >= r.saturating_add(8)
                && g >= b.saturating_add(4)
            {
                initial_key[y * overlay.width + x] = true;
            }
        }
    }
    for y in 0..overlay.height {
        for x in 0..overlay.width {
            let offset = (y * overlay.width + x) * 3;
            let green_keyed = initial_key[y * overlay.width + x] || (y < key_bottom && {
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(overlay.width - 1);
                let y0 = y.saturating_sub(1);
                let y1 = (y + 1).min(key_bottom - 1);
                (y0..=y1).any(|ny| (x0..=x1).any(|nx| initial_key[ny * overlay.width + nx]))
            });
            let in_hole = holes.iter().any(|&(hx, hy, hw, hh)| {
                x >= hx && x < hx + hw && y >= hy && y < hy + hh
            });
            if green_keyed {
                keyed += 1;
            }
            if in_hole {
                holed += 1;
            }
            if !green_keyed && !in_hole {
                pixels[offset..offset + 3].copy_from_slice(&overlay.pixels[offset..offset + 3]);
            }
        }
    }
    let png = encode_png_rgb(base.width, base.height, &pixels)?;
    fs::write(output, &png).map_err(|err| format!("{output}: {err}"))?;
    Ok(json!({
        "base": base_path,
        "overlay": overlay_path,
        "output": output,
        "width": base.width,
        "height": base.height,
        "green_keyed_pixels": keyed,
        "display_hole_pixels": holed,
        "holes": holes.len(),
        "bytes_written": png.len(),
    })
    .to_string())
}

/// Horizontally stack equally high comparison images with narrow black seams.
pub fn hstack_command(args: &[&str]) -> Result<String, String> {
    if args.len() < 3 {
        return Err("usage: cg-tools image hstack <out> <input>...".to_string());
    }
    let output = args[0];
    let mut images = Vec::new();
    for path in &args[1..] {
        images.push(read_rgb(path)?);
    }
    let height = images.iter().map(|image| image.height).max().unwrap_or(0);
    let seam = 4usize;
    let width = images.iter().map(|image| image.width).sum::<usize>() + seam * (images.len() - 1);
    let mut pixels = vec![0u8; width * height * 3];
    let mut x_offset = 0usize;
    for image in &images {
        for y in 0..image.height {
            let source = y * image.width * 3;
            let destination = (y * width + x_offset) * 3;
            pixels[destination..destination + image.width * 3]
                .copy_from_slice(&image.pixels[source..source + image.width * 3]);
        }
        x_offset += image.width + seam;
    }
    let png = encode_png_rgb(width, height, &pixels)?;
    fs::write(output, &png).map_err(|err| format!("{output}: {err}"))?;
    Ok(json!({
        "output": output,
        "inputs": args[1..],
        "width": width,
        "height": height,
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
