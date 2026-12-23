//! Parallel-renderer flight benchmark over real mission terrain.
//!
//! Renders repeatable, deterministic camera paths - ordinary forward flight,
//! low-altitude flight, banked roll, and a horizon view - through the
//! production parallel renderer at stock and enhanced terrain-distance
//! mip-quality scales. Reports mean/worst frame times per scene and writes
//! per-frame pixel+depth digests so optimization work can prove bit-exact
//! output preservation across runs:
//!
//!   cargo run --release --example bench_flight -- [frames] [digest-file]
//!
//! The digest file lists one line per frame: `scene quality frame digest`.
//! Two runs with identical files prove pixel- and depth-identical output.

use cg_asset::vfs::Vfs;
use cg_asset::AssetSource;
use cg_render::world_load::{load_atmosphere, load_terrain_request, TerrainAssetRequest};
use cg_render::{
    render_full_profiled, Camera, CloudLayer, Frame, RenderParams, SkyGradient,
};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is engine/crates/cg-render.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
}

fn deg(degrees: f64) -> u32 {
    (degrees / 360.0 * 4294967296.0) as i64 as u32
}

fn digest(frame: &Frame) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &byte in &frame.pixels {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for &word in &frame.depth {
        hash ^= word as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct View {
    name: &'static str,
    width: usize,
    height: usize,
    /// Camera altitude in world units (2^19 per cell horizontally, altitude
    /// in the same object units - one elevation byte step is 1<<17 here).
    alt: i64,
    pitch_deg: f64,
    /// Forward speed in world units per frame.
    speed: i64,
    /// Bank target in degrees; zero means wings-level the whole path.
    roll_deg: f64,
}

fn main() {
    let frames: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(40);
    let digest_path = std::env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("work").join("bench-flight-digests.txt"));

    let install = repo_root().join("game").join("install");
    let mut vfs = Vfs::new();
    vfs.mount_pff(&install.join("Cgold.pff")).expect("mount Cgold.pff");
    vfs.mount_pff(&install.join("Resource.pff")).expect("mount Resource.pff");

    let stem = "C1M1";
    let mission_raw = vfs
        .extract(&format!("{stem}.MIS"))
        .expect("mission extract")
        .expect("C1M1.MIS present");
    let mission = cg_mission::mis::parse(&String::from_utf8_lossy(&mission_raw))
        .expect("parse C1M1.MIS");
    let h = &mission.header;
    let (terrain, palette) = load_terrain_request(
        &mut vfs,
        TerrainAssetRequest {
            color_map: h.color_map.trim(),
            elevation_map: h.elevation_map.trim(),
            character_map: h.character_map.trim(),
            char_displacement: h.char_displacement.trim(),
            char_shader: h.char_shader.trim(),
            char_color: h.char_color.trim(),
            sky_gradient: h.sky_gradient.trim(),
            palette_map: &format!("{stem}_PAL.PCX"),
            scale_bits: h.terrain_scale_bits as u8,
            sun_slope: h.sun_slope,
            palette_adaptation: (
                h.gamma as u8,
                h.saturation as u8,
                [h.rgb[0] as u8, h.rgb[1] as u8, h.rgb[2] as u8],
            ),
        },
    )
    .expect("terrain load");

    let cloud_alt = (h.cloud_layer_feet - h.lowest_elevation) * 87_381;
    let atmo = load_atmosphere(&mut vfs, h.cloud_layer.trim(), h.sky_gradient.trim(), &palette)
        .expect("atmosphere load");

    // One terrain cell horizontally is 2^19 world units; one elevation byte
    // is 2^17 at scale 20.
    let cell = 1i64 << 19;
    let views = [
        View {
            name: "cruise-640",
            width: 640,
            height: 480,
            alt: 70 << 17,
            pitch_deg: -5.0,
            speed: cell / 6,
            roll_deg: 0.0,
        },
        View {
            name: "low-640",
            width: 640,
            height: 480,
            alt: 30 << 17,
            pitch_deg: -9.0,
            speed: cell / 10,
            roll_deg: 0.0,
        },
        View {
            name: "roll-640",
            width: 640,
            height: 480,
            alt: 55 << 17,
            pitch_deg: -4.0,
            speed: cell / 8,
            roll_deg: 32.0,
        },
        View {
            name: "horizon-640",
            width: 640,
            height: 480,
            alt: 150 << 17,
            pitch_deg: 0.5,
            speed: cell / 4,
            roll_deg: 0.0,
        },
        View {
            name: "cruise-1900",
            width: 1900,
            height: 1200,
            alt: 70 << 17,
            pitch_deg: -5.0,
            speed: cell / 6,
            roll_deg: 0.0,
        },
        View {
            name: "roll-1900",
            width: 1900,
            height: 1200,
            alt: 55 << 17,
            pitch_deg: -4.0,
            speed: cell / 8,
            roll_deg: 32.0,
        },
        View {
            name: "horizon-1900",
            width: 1900,
            height: 1200,
            alt: 150 << 17,
            pitch_deg: 0.5,
            speed: cell / 4,
            roll_deg: 0.0,
        },
    ];
    // Quality ladder: stock oracle detail-2 scalar, then the enhanced
    // terrain-distance multipliers used by the host preset table
    // (1,1),(5/4),(3/2),(2,1),(3,1). Level 4 triples every ray-mip distance.
    // `enh-lod` reruns the enhanced level with the negative-mip cap at the
    // stock quality scalar, the phase-2 screen-space LOD candidate: sub-cell
    // refinement then reaches exactly as far as stock while the positive-mip
    // ladder keeps the enhanced range. Pixel differences against `enhanced`
    // are counted per frame as the visual trade-off measurement.
    let qualities: [(&str, u32, u32); 3] = [
        ("stock", 0xb000, 0),
        ("enhanced", 0xb000 * 3, 0),
        ("enh-lod", 0xb000 * 3, 0xb000),
    ];

    let mut digest_lines = String::new();
    for view in &views {
        let sky = SkyGradient::from_strip(atmo.sky_strip_height, &atmo.sky_strip, view.height);
        let clouds = CloudLayer::new(
            atmo.cloud_size,
            cloud_alt,
            &atmo.cloud_texels,
            atmo.cloud_dark_inversion,
            atmo.shade_table.clone(),
        );
        let mut reference_frames: Vec<(Vec<u8>, Vec<u32>)> = Vec::new();
        for (quality_name, mip_quality, negative_mip_cap_quality) in qualities {
            let mut frame = Frame::new(view.width, view.height);
            let base_x = 400 * cell;
            let base_z = 400 * cell;
            let mut times = Vec::with_capacity(frames);
            let mut setup_acc = std::time::Duration::ZERO;
            let mut march_acc = std::time::Duration::ZERO;
            let mut cloud_acc = std::time::Duration::ZERO;
            let mut hits0 = 0usize;
            let mut misses0 = 0usize;
            let mut diff_pixels_acc = 0usize;
            let mut diff_depth_acc = 0usize;
            let mut diff_total_acc = 0usize;
            let mut diff_small_acc = 0usize;
            let mut diff_mid_acc = 0usize;
            let mut diff_large_acc = 0usize;
            for frame_index in 0..frames {
                let t = frame_index as f64 / frames as f64;
                // Bank in smoothly toward the target roll and hold; wings-level
                // views keep exact zero roll so both paths are exercised.
                let roll = if view.roll_deg == 0.0 {
                    0
                } else {
                    deg(view.roll_deg * (t * 4.0).min(1.0))
                };
                let cam = Camera {
                    x: base_x + (frame_index as i64) * view.speed,
                    z: base_z + (frame_index as i64) * view.speed / 2,
                    alt: view.alt,
                    angle: deg(35.0),
                    roll,
                    horizon: view.height as i32 / 2,
                };
                let params = RenderParams {
                    camera_pitch: deg(view.pitch_deg),
                    mip_quality,
                    negative_mip_cap_quality,
                    ..RenderParams::default()
                };
                if frame_index == 0 || frame_index == frames - 1 {
                    cg_render::voxel::reset_negative_mip_cache_stats();
                    cg_render::voxel::reset_march_counters();
                }
                let start = std::time::Instant::now();
                let timing = render_full_profiled(
                    &mut frame,
                    &terrain,
                    &cam,
                    &params,
                    Some(&sky),
                    Some(&clouds),
                );
                let elapsed = start.elapsed();
                times.push(elapsed);
                setup_acc += timing.setup_sky;
                march_acc += timing.terrain_march;
                cloud_acc += timing.cloud_plane;
                let (hits, misses) = cg_render::voxel::negative_mip_cache_stats();
                if frame_index == 0 || frame_index == frames - 1 {
                    hits0 = hits;
                    misses0 = misses;
                }
                if quality_name == "enhanced" {
                    reference_frames.push((frame.pixels.clone(), frame.depth.clone()));
                } else if quality_name == "enh-lod" {
                    let (ref_pixels, ref_depth) = &reference_frames[frame_index];
                    let total = frame.pixels.len();
                    let pix_diff = frame
                        .pixels
                        .iter()
                        .zip(ref_pixels.iter())
                        .filter(|(a, b)| a != b)
                        .count();
                    let depth_diff = frame
                        .depth
                        .iter()
                        .zip(ref_depth.iter())
                        .filter(|(a, b)| a != b)
                        .count();
                    diff_pixels_acc += pix_diff;
                    diff_depth_acc += depth_diff;
                    diff_total_acc += total;
                    // Palette-index delta histogram: distant terrain grades
                    // into dense haze rows where a delta of one or two
                    // indices is imperceptible; large jumps are the visible
                    // degradation signal.
                    for (a, b) in frame.pixels.iter().zip(ref_pixels.iter()) {
                        let delta = (*a as i32 - *b as i32).abs();
                        if delta == 0 {
                        } else if delta <= 2 {
                            diff_small_acc += 1;
                        } else if delta <= 8 {
                            diff_mid_acc += 1;
                        } else {
                            diff_large_acc += 1;
                        }
                    }
                }
                digest_lines.push_str(&format!(
                    "{} {} {} {:016x}\n",
                    view.name,
                    quality_name,
                    frame_index,
                    digest(&frame)
                ));
                let _ = timing;
            }
            let total: std::time::Duration = times.iter().sum();
            let mean = total.as_secs_f64() * 1e3 / frames as f64;
            let mut sorted: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1e3).collect();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let worst = sorted[sorted.len() - 1];
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            let counters = cg_render::voxel::march_counters();
            println!(
                "{:14} {:8}: mean {:6.2} ms  p95 {:6.2} ms  worst {:6.2} ms  [setup {:5.2} march {:5.2} cloud {:5.2}]  steady-frame mip-cache hits={} misses={}  march: coarse={} dsteps={} negsamp={} possamp={} probes={} fillrows={}",
                view.name, quality_name, mean, p95, worst,
                setup_acc.as_secs_f64() * 1e3 / frames as f64,
                march_acc.as_secs_f64() * 1e3 / frames as f64,
                cloud_acc.as_secs_f64() * 1e3 / frames as f64,
                hits0, misses0,
                counters[0], counters[1], counters[2], counters[3], counters[4], counters[5]
            );
            if diff_total_acc > 0 {
                println!(
                    "{:14} enh-lod diff vs enhanced: pixels {:5.2}%  depth {:5.2}%  [delta1-2 {:5.2}%  delta3-8 {:5.2}%  delta9+ {:5.2}%]",
                    view.name,
                    diff_pixels_acc as f64 * 100.0 / diff_total_acc as f64,
                    diff_depth_acc as f64 * 100.0 / diff_total_acc as f64,
                    diff_small_acc as f64 * 100.0 / diff_total_acc as f64,
                    diff_mid_acc as f64 * 100.0 / diff_total_acc as f64,
                    diff_large_acc as f64 * 100.0 / diff_total_acc as f64,
                );
            }
        }
    }
    if let Some(parent) = digest_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(&digest_path, digest_lines).expect("write digest file");
    println!("digests written to {}", digest_path.display());
}
