//! 2D tactical map renderer: decodes the retail `*_c.pcx`/`_d.pcx` terrain
//! pair through `cg-asset`, applies directional hillshading from the
//! elevation gradient, and encodes an RGB PNG for the Web UI canvas and
//! MCP previews. Optional unit/waypoint/route overlays draw in image
//! space.

use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::Write;

#[derive(Debug)]
pub enum TerrainMapError {
    Decode(String),
    DimensionMismatch,
    Empty,
}

impl std::fmt::Display for TerrainMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TerrainMapError::Decode(err) => write!(f, "terrain decode error: {err}"),
            TerrainMapError::DimensionMismatch => {
                write!(f, "color and elevation maps have different dimensions")
            }
            TerrainMapError::Empty => write!(f, "terrain map has zero pixels"),
        }
    }
}

impl std::error::Error for TerrainMapError {}

/// A unit marker drawn on the map (image-pixel coordinates).
#[derive(Debug, Clone)]
pub struct MapUnit {
    pub x: i32,
    pub y: i32,
    /// Heading in the oracle full-circle `u32` convention (0 = north,
    /// clockwise).
    pub yaw: u32,
    /// Fill color (editor category/team): suggested RGB.
    pub color: [u8; 3],
    /// Outline color (team accent).
    pub outline: [u8; 3],
    /// Tooltip label (rendered client-side; not rasterized here).
    pub label: String,
}

/// A route/waypoint polyline drawn on the map.
#[derive(Debug, Clone)]
pub struct MapPolyline {
    pub points: Vec<(i32, i32)>,
    pub color: [u8; 3],
}

/// A point marker (waypoint, objective, player start).
#[derive(Debug, Clone)]
pub struct MapMarker {
    pub x: i32,
    pub y: i32,
    pub color: [u8; 3],
    /// Filled square edge length in output pixels.
    pub size: i32,
}

/// Optional overlays composited over the shaded terrain.
#[derive(Debug, Clone, Default)]
pub struct MapOverlay {
    pub units: Vec<MapUnit>,
    pub polylines: Vec<MapPolyline>,
    pub markers: Vec<MapMarker>,
}

/// Base-image style: `Hillshade` (default, paletted terrain with
/// directional shading) or `Depth` — the retail editor's F3 depth map:
/// grayscale elevation, white highest, black lowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapStyle {
    #[default]
    Hillshade,
    Depth,
}

/// Renderer options.
#[derive(Debug, Clone)]
pub struct MapOptions {
    /// Integer downscale factor applied to the decoded image before
    /// overlay compositing (1 = native 1024, 2 = 512, 4 = 256).
    pub downscale: u32,
    /// Hillshade strength multiplier (1.0 = default shading; 0 disables).
    pub hillshade: f32,
    /// Light azimuth as `(dx, dy)` — default north-west sun `(-0.7, -0.7)`.
    pub light_dir: (f32, f32),
    /// Base-image style.
    pub style: MapStyle,
    /// Optional overlays.
    pub overlay: Option<MapOverlay>,
}

impl Default for MapOptions {
    fn default() -> Self {
        MapOptions {
            downscale: 1,
            hillshade: 1.0,
            light_dir: (-0.7, -0.7),
            style: MapStyle::Hillshade,
            overlay: None,
        }
    }
}

/// Decoded indexed image shared by the color/elevation loaders.
struct Indexed {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    palette: Option<[[u8; 3]; 256]>,
}

fn decode_indexed(raw: &[u8]) -> Result<Indexed, TerrainMapError> {
    if raw.starts_with(b"LZP1") {
        let image = cg_asset::lzp1::decode(raw).map_err(|err| TerrainMapError::Decode(err.to_string()))?;
        return Ok(Indexed {
            width: image.width,
            height: image.height,
            pixels: image.pixels,
            palette: Some(*image.palette),
        });
    }
    let image = cg_asset::pcx::decode(raw).map_err(|err| TerrainMapError::Decode(err.to_string()))?;
    Ok(Indexed {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
        palette: image.palette.map(|palette| *palette),
    })
}

/// Render the terrain map to a PNG byte stream.
///
/// `color_raw` is the `*_c.pcx` color map (LZP1 or PCX container — the
/// engine accepts both); `elev_raw` the matching `*_d.pcx` elevation map.
/// Hillshading applies a subtle directional light over the elevation
/// gradient on top of the paletted base colors.
pub fn render_terrain_map_png(
    color_raw: &[u8],
    elev_raw: &[u8],
    opts: &MapOptions,
) -> Result<Vec<u8>, TerrainMapError> {
    let color = decode_indexed(color_raw)?;
    let elev = decode_indexed(elev_raw)?;
    if color.width != elev.width || color.height != elev.height {
        return Err(TerrainMapError::DimensionMismatch);
    }
    if color.width == 0 || color.height == 0 {
        return Err(TerrainMapError::Empty);
    }
    let (map_width, map_height) = (color.width, color.height);
    let palette = color.palette.unwrap_or_else(|| {
        let mut palette = [[0u8; 3]; 256];
        for (index, entry) in palette.iter_mut().enumerate() {
            *entry = [index as u8; 3];
        }
        palette
    });

    // Hillshade: light along opts.light_dir, strength scaled by the
    // elevation gradient. Wrapped sampling keeps edges artifact-free on
    // the tiling terrain torus.
    let elev_at = |x: i64, y: i64| -> f32 {
        let wrapped_x = x.rem_euclid(map_width as i64) as usize;
        let wrapped_y = y.rem_euclid(map_height as i64) as usize;
        elev.pixels[wrapped_y * map_width + wrapped_x] as f32
    };
    let (light_x, light_y) = opts.light_dir;
    let inv_len = 1.0 / (light_x * light_x + light_y * light_y + 1.0f32).sqrt();
    let mut rgb = vec![0u8; map_width * map_height * 3];
    if opts.style == MapStyle::Depth {
        // Retail F3 depth map: pure elevation grayscale, high = white.
        for y in 0..map_height {
            for x in 0..map_width {
                let elevation_byte = elev.pixels[y * map_width + x];
                let base = (y * map_width + x) * 3;
                rgb[base] = elevation_byte;
                rgb[base + 1] = elevation_byte;
                rgb[base + 2] = elevation_byte;
            }
        }
    } else {
        for y in 0..map_height as i64 {
            for x in 0..map_width as i64 {
                let dzdx = elev_at(x + 1, y) - elev_at(x - 1, y);
                let dzdy = elev_at(x, y + 1) - elev_at(x, y - 1);
                // Surface normal ~ (-dz/dx, -dz/dy, 1); light z is 1.
                let shade_dot = (dzdx * light_x + dzdy * light_y + 1.0) * inv_len;
                let shade = (0.62 + 0.55 * shade_dot).clamp(0.45, 1.3);
                let palette_index = color.pixels[(y as usize) * map_width + x as usize];
                let rgb_entry = palette[palette_index as usize];
                let mix_amt = opts.hillshade.clamp(0.0, 1.0);
                let factor = 1.0 + (shade - 1.0) * mix_amt;
                let base = (y as usize) * map_width * 3 + (x as usize) * 3;
                for ch in 0..3 {
                    rgb[base + ch] = (rgb_entry[ch] as f32 * factor).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    // Downscale by box average when requested.
    let (mut out_w, mut out_h, mut pixels) = (map_width, map_height, rgb);
    let ds = opts.downscale.max(1) as usize;
    if ds > 1 {
        out_w = (map_width + ds - 1) / ds;
        out_h = (map_height + ds - 1) / ds;
        let mut down = vec![0u8; out_w * out_h * 3];
        for oy in 0..out_h {
            for ox in 0..out_w {
                let mut channel_sums = [0u32; 3];
                let mut count = 0u32;
                for sy in 0..ds {
                    for sx in 0..ds {
                        let (ix, iy) = (ox * ds + sx, oy * ds + sy);
                        if ix < map_width && iy < map_height {
                            let base = (iy * map_width + ix) * 3;
                            for ch in 0..3 {
                                channel_sums[ch] += pixels[base + ch] as u32;
                            }
                            count += 1;
                        }
                    }
                }
                let base = (oy * out_w + ox) * 3;
                for ch in 0..3 {
                    down[base + ch] = (channel_sums[ch] / count.max(1)) as u8;
                }
            }
        }
        pixels = down;
    }

    if let Some(overlay) = &opts.overlay {
        for line in &overlay.polylines {
            for seg in line.points.windows(2) {
                draw_line(&mut pixels, out_w, out_h, seg[0].0, seg[0].1, seg[1].0, seg[1].1, line.color);
            }
        }
        for unit in &overlay.units {
            draw_unit(&mut pixels, out_w, out_h, unit);
        }
        for marker in &overlay.markers {
            draw_marker(&mut pixels, out_w, out_h, marker);
        }
    }

    Ok(encode_png_rgb(out_w, out_h, &pixels))
}

fn put(pixels: &mut [u8], width: usize, height: usize, x: i32, y: i32, color: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
        let base = (y as usize) * width * 3 + (x as usize) * 3;
        pixels[base..base + 3].copy_from_slice(&color);
    }
}

fn draw_line(pixels: &mut [u8], width: usize, height: usize, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 3]) {
    let mut x = x0;
    let mut y = y0;
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error_term = dx + dy;
    loop {
        put(pixels, width, height, x, y, color);
        if x == x1 && y == y1 {
            break;
        }
        let doubled_error = 2 * error_term;
        if doubled_error >= dy {
            error_term += dy;
            x += sx;
        }
        if doubled_error <= dx {
            error_term += dx;
            y += sy;
        }
    }
}

fn draw_marker(pixels: &mut [u8], width: usize, height: usize, marker: &MapMarker) {
    let half = (marker.size.max(3)) / 2;
    for dy in -half..=half {
        for dx in -half..=half {
            let edge = dx.abs() == half || dy.abs() == half;
            put(
                pixels,
                width,
                height,
                marker.x + dx,
                marker.y + dy,
                if edge { [0, 0, 0] } else { marker.color },
            );
        }
    }
}

fn draw_unit(pixels: &mut [u8], width: usize, height: usize, unit: &MapUnit) {
    // Diamond body with a heading tick from the center — readable at both
    // 1024 and downscaled sizes.
    for dy in -3i32..=3 {
        for dx in -3i32..=3 {
            if dx.abs() + dy.abs() <= 3 {
                let edge = dx.abs() + dy.abs() == 3;
                put(pixels, width, height, unit.x + dx, unit.y + dy, if edge { unit.outline } else { unit.color });
            }
        }
    }
    // Heading tick: oracle yaw 0 points north (negative z on the map) and
    // the nose vector is (−sin yaw, −cos yaw) in world (x, z); map space is
    // cx = +x right, cy = +z down, so the tick offset is (−sin, −cos).
    let angle = (unit.yaw as f64 / 4_294_967_296.0) * std::f64::consts::TAU;
    let (dx, dz) = (-angle.sin(), -angle.cos());
    for step in 0..6 {
        put(
            pixels,
            width,
            height,
            unit.x + (dx * step as f64).round() as i32,
            unit.y + (dz * step as f64).round() as i32,
            unit.outline,
        );
    }
}

/// Convert a `.POS`/object position coordinate to image-pixel space:
/// `pos >> 19` cells, wrapped at the map size.
pub fn cell_from_object_pos(pos: i32, map_size: usize) -> i32 {
    ((i64::from(pos) >> 19).rem_euclid(map_size as i64)) as i32
}

/// Convert a script waypoint coordinate (0..8191) to image-pixel space.
pub fn cell_from_script(script: i32, map_size: usize) -> i32 {
    (script as i64).rem_euclid(map_size as i64) as i32
}

/// Encode RGB8 pixels as a PNG byte stream (zlib-compressed IDAT).
pub fn encode_png_rgb(width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
    encode_png(width, height, 3, 2, rgb)
}

/// Encode RGBA8 pixels as a PNG byte stream (zlib-compressed IDAT).
pub fn encode_png_rgba(width: usize, height: usize, rgba: &[u8]) -> Vec<u8> {
    encode_png(width, height, 4, 6, rgba)
}

fn encode_png(width: usize, height: usize, channels: usize, color_type: u8, pixels: &[u8]) -> Vec<u8> {
    let row_len = width * channels;
    let mut scanlines = Vec::with_capacity((row_len + 1) * height);
    for y in 0..height {
        scanlines.push(0u8);
        scanlines.extend_from_slice(&pixels[y * row_len..(y + 1) * row_len]);
    }
    let mut zlib_data = Vec::new();
    {
        let mut encoder = ZlibEncoder::new(&mut zlib_data, Compression::fast());
        let _ = encoder.write_all(&scanlines);
        let _ = encoder.finish();
    }

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib_data);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_chunk(buffer: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    buffer.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = buffer.len();
    buffer.extend_from_slice(name);
    buffer.extend_from_slice(data);
    let crc = crate::zip::crc32(&buffer[start..]);
    buffer.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_unit(yaw: u32) -> MapUnit {
        MapUnit {
            x: 50,
            y: 50,
            yaw,
            color: [200, 0, 0],
            outline: [255, 255, 255],
            label: String::new(),
        }
    }

    fn pixel(pixels: &[u8], width: usize, x: i32, y: i32) -> [u8; 3] {
        let base = (y as usize) * width * 3 + (x as usize) * 3;
        [pixels[base], pixels[base + 1], pixels[base + 2]]
    }

    #[test]
    fn heading_tick_yaw_zero_points_north() {
        let mut pixels = vec![0u8; 100 * 100 * 3];
        draw_unit(&mut pixels, 100, 100, &map_unit(0));
        // Tick extends past the diamond body (radius 3) toward −y (north).
        assert_eq!(pixel(&pixels, 100, 50, 45), [255, 255, 255]);
        // And not toward +y (south).
        assert_eq!(pixel(&pixels, 100, 50, 55), [0, 0, 0]);
    }

    #[test]
    fn heading_tick_quarter_turn_points_west_not_east() {
        let mut pixels = vec![0u8; 100 * 100 * 3];
        // yaw = 2^30 → angle = π/2 → oracle nose (−sin, −cos) = (−1, 0),
        // which is −x on the map (west/left). Regression: the sin term was
        // previously unsigned, mirroring headings left↔right.
        draw_unit(&mut pixels, 100, 100, &map_unit(0x4000_0000));
        assert_eq!(pixel(&pixels, 100, 45, 50), [255, 255, 255]);
        assert_eq!(pixel(&pixels, 100, 55, 50), [0, 0, 0]);
    }
}
