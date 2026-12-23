//! Single-threaded render benchmark: representative cockpit-view scenes at
//! 320x200 and 640x480, zero and banked roll. Prints per-scene ns/frame,
//! the pass-level timing breakdown, and a deterministic FNV-1a digest of
//! pixels+depth so optimization passes can prove bit-exactness quickly.
//!
//! Usage: bench [frames_per_scene]  (default enough for stable timings)

use cg_render::{
    render_full_serial_profiled, Camera, CloudLayer, Frame, RenderParams, SkyGradient, Terrain,
    TerrainDetailTables,
};

fn build_terrain(size: usize) -> Terrain {
    let mut heights = vec![0u8; size * size];
    let mut colors = vec![0u8; size * size];
    let mut characters = vec![0u8; size * size];
    for z in 0..size {
        for x in 0..size {
            let fx = x as f64 / size as f64;
            let fz = z as f64 / size as f64;
            let hills = 10.0 * (fx * 6.28318 * 3.0).sin() * (fz * 6.28318 * 2.0).cos()
                + 6.0 * (fx * 6.28318 * 7.0 + 1.7).sin() * (fz * 6.28318 * 5.0 + 0.4).cos()
                + 3.0 * (fx * 6.28318 * 23.0 + 0.9).sin() * (fz * 6.28318 * 19.0 + 2.1).cos();
            heights[z * size + x] = (34.0 + hills).clamp(2.0, 250.0) as u8;
            colors[z * size + x] = 20 + (heights[z * size + x] / 4);
            characters[z * size + x] = ((x * 7 + z * 13) & 31) as u8;
        }
    }
    let mut terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
    // Mission-shaped detail atlas tables: the negative ray-mip expansion
    // cache path only activates when these are attached. Zeroed entries
    // execute the identical instruction mix with mission-representative cost.
    let mut primary = vec![0u8; 64 * 256];
    for row in 0..64usize {
        for index in 0..256usize {
            primary[(row << 8) | index] = index as u8;
        }
    }
    let mut blend = vec![0u8; 256 * 256];
    for source in 0..256usize {
        for destination in 0..256usize {
            blend[(source << 8) | destination] = ((source + destination) / 2) as u8;
        }
    }
    terrain.detail_tables = Some(TerrainDetailTables {
        level16: vec![0u32; 256 * 256],
        level4: vec![0u32; 256 * 16],
        level2: vec![0u32; 256 * 4],
        final_zeroed: vec![0u32; 256],
        primary_shade_table: std::sync::Arc::new(primary),
        blend_table: std::sync::Arc::new(blend),
    });
    terrain
}

fn build_clouds() -> CloudLayer {
    let size = 256usize;
    let mut texels = vec![0u8; size * size];
    for z in 0..size {
        for x in 0..size {
            let fx = x as f64 / size as f64;
            let fz = z as f64 / size as f64;
            let noise = (fx * 6.28318 * 9.0).sin() * (fz * 6.28318 * 7.0).cos()
                + (fx * 6.28318 * 21.0 + 1.3).sin() * (fz * 6.28318 * 17.0 + 0.7).cos();
            texels[z * size + x] = if noise > 0.9 { 0x60 + ((noise * 8.0) as u8 & 0x1f) } else { 0 };
        }
    }
    let mut shade = vec![0u8; 64 * 256];
    for row in 0..64usize {
        for index in 0..256usize {
            shade[(row << 8) | index] = index as u8;
        }
    }
    CloudLayer::new(size, 96 << 17, &texels, false, shade)
}

fn digest(frame: &Frame) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &byte in &frame.pixels {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for &word in &frame.depth {
        hash ^= (word & 0xff) as u64;
        hash = hash.wrapping_mul(0x100000001b3);
        hash ^= (word >> 8) as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct Scene {
    name: &'static str,
    width: usize,
    height: usize,
    roll: u32,
}

fn deg(degrees: f64) -> u32 {
    (degrees / 360.0 * 4294967296.0) as i64 as u32
}

fn main() {
    let frames: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(30);
    let terrain = build_terrain(1024);
    let sky = SkyGradient::oracle_literal();
    let clouds = build_clouds();
    let scenes = [
        Scene { name: "320x200 roll0", width: 320, height: 200, roll: 0 },
        Scene { name: "320x200 roll25", width: 320, height: 200, roll: deg(25.0) },
        Scene { name: "320x200 roll45", width: 320, height: 200, roll: deg(45.0) },
        Scene { name: "640x480 roll0", width: 640, height: 480, roll: 0 },
        Scene { name: "640x480 roll25", width: 640, height: 480, roll: deg(25.0) },
    ];
    // Low-and-fast flight attitude: terrain-heavy forward cockpit view,
    // slight nose-down pitch.
    let cell_world = 1i64 << 19;
    let base_x = 512 * cell_world;
    let base_z = 512 * cell_world;
    let alt = 52i64 << 17;
    for scene in &scenes {
        // Two RenderParams variants per scene: stock oracle mip_quality and
        // the Enhanced Render Distance preset's doubled scalar, which
        // stretches every ray-mip transition ~2x outward. Reporting both
        // proves the range extension's frame-time cost directly.
        for (label, mip_quality) in [("stock", 0xb000u32), ("enhanced", 0x16000u32)] {
        let cam = Camera {
            x: base_x,
            z: base_z,
            alt,
            angle: deg(30.0),
            roll: scene.roll,
            horizon: scene.height as i32 / 2,
        };
        let params = RenderParams {
            camera_pitch: deg(-6.0),
            mip_quality,
            ..RenderParams::default()
        };
        let mut frame = Frame::new(scene.width, scene.height);
        // Warmup: fill caches and the mip pyramid paths.
        cg_render::voxel::reset_negative_mip_cache_stats();
        render_full_serial_profiled(&mut frame, &terrain, &cam, &params, Some(&sky), Some(&clouds));
        let (hits, misses) = cg_render::voxel::negative_mip_cache_stats();
        println!("  {} negative-mip cache: hits={} misses={}", scene.name, hits, misses);
        let reference_digest = digest(&frame);
        let mut setup = std::time::Duration::ZERO;
        let mut march = std::time::Duration::ZERO;
        let mut cloud = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        let mut digest_acc = 0u64;
        for _ in 0..frames {
            let timing = render_full_serial_profiled(
                &mut frame, &terrain, &cam, &params, Some(&sky), Some(&clouds),
            );
            setup += timing.setup_sky;
            march += timing.terrain_march;
            cloud += timing.cloud_plane;
            digest_acc = digest_acc.wrapping_add(digest(&frame));
        }
        let total = start.elapsed();
        let ns = total.as_nanos() as f64 / frames as f64;
        println!(
            "{:16} {:8}: {:8.2} ms/frame ({:6.1} fps)  setup {:5.2}ms  march {:5.2}ms  cloud {:5.2}ms  digest {:016x} acc {:016x}",
            scene.name,
            label,
            ns / 1.0e6,
            1.0e9 / ns,
            setup.as_secs_f64() * 1e3 / frames as f64,
            march.as_secs_f64() * 1e3 / frames as f64,
            cloud.as_secs_f64() * 1e3 / frames as f64,
            reference_digest,
            digest_acc,
        );
        }
    }
}
