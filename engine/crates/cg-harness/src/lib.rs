//! Headless harness: frame capture, PPM output, deterministic validation.
//!
//! Runs the engine without a window - golden-master comparison and
//! oracle-truth validation infrastructure. First consumer is the flyover
//! prototype: PFF → terrain → render → image file.

pub mod aircraft_report;
pub mod framebuffer;
pub mod image_file;
pub mod oracle_bridge;
pub mod rec_artifact;
pub mod replay_compare;
pub mod replay_session;
pub mod rng;
pub mod rng_ledger_compare;
pub mod rng_stream;
pub mod trace_compare;

// Production terrain/atmosphere loaders live in cg-render (`world_load`) so
// host code does not depend on this validation crate. These re-exports keep
// the historical `cg_harness::` paths working for cg-tools and harness tests.
pub use cg_render::{
    build_character_detail_entries, build_character_detail_entry_levels, load_atmosphere,
    load_terrain, load_terrain_request, palette_remap_table, remap_pixels, AtmosphereAssets,
    CharacterDetailEntries, TerrainAssetRequest,
};

/// Build the oracle 256×256 palette-pair translucency table used by polygon
/// deferred blend classes. This compatibility wrapper delegates to the
/// byte-decoded gamma-space builder in cg-render; the table is indexed
/// `(source << 8) | old`.
pub fn build_palette_blend_table(palette: &[[u8; 3]; 256]) -> Vec<u8> {
    cg_render::build_palette_blend_table(palette)
}

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// FNV-1a32 digest used by the renderer regression benches and integration
/// tests. It is deliberately small, stable across platforms, and defined over
/// the exact indexed bytes rather than a lossy image encoding.
pub fn fnv1a32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Stable digest of one indexed frame and its shared depth buffer.
///
/// The pixel lane is the visible byte-exactness contract. The depth lane is
/// part of the renderer contract too: object/occlusion refactors can preserve
/// the final pixels in one scene while corrupting depth ordering in another.
/// The canonical regression/capture artifact remains the oracle-compatible
/// little-endian u16 depth format. Internal u32 values therefore export as
/// `u16::MAX` only for sky/empty depth and otherwise saturate at
/// `u16::MAX - 1`; values already inside the legacy finite range are exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDigest {
    pub width: usize,
    pub height: usize,
    pub pixels_fnv1a32: u32,
    pub depth_fnv1a32: u32,
    pub nonzero_pixels: usize,
}

/// Convert one internal u32 shared-depth value to the canonical u16 capture
/// representation used by framebuffer artifacts and their digests.
pub fn legacy_capture_depth_value(value: u32) -> u16 {
    if value == u32::MAX {
        u16::MAX
    } else {
        value.min(u16::MAX as u32 - 1) as u16
    }
}

pub fn digest_indexed_frame(
    width: usize,
    height: usize,
    pixels: &[u8],
    depth: &[u32],
) -> FrameDigest {
    assert_eq!(pixels.len(), width * height, "indexed frame length must match its dimensions");
    assert_eq!(depth.len(), width * height, "depth frame length must match its dimensions");
    let mut depth_bytes = Vec::with_capacity(depth.len() * 2);
    for &value in depth {
        depth_bytes.extend_from_slice(&legacy_capture_depth_value(value).to_le_bytes());
    }
    FrameDigest {
        width,
        height,
        pixels_fnv1a32: fnv1a32(pixels),
        depth_fnv1a32: fnv1a32(&depth_bytes),
        nonzero_pixels: pixels.iter().filter(|&&pixel| pixel != 0).count(),
    }
}

fn png_crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn png_adler32(bytes: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(name);
    out.extend_from_slice(data);
    let crc = png_crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn write_truecolor_png(
    path: &Path,
    rgb: &[u8],
    width: usize,
    height: usize,
) -> std::io::Result<()> {
    assert_eq!(rgb.len(), width * height * 3, "RGB frame length must match its dimensions");
    let row_len = width * 3;
    let mut scanlines = Vec::with_capacity((row_len + 1) * height);
    for y in 0..height {
        scanlines.push(0);
        scanlines.extend_from_slice(&rgb[y * row_len..(y + 1) * row_len]);
    }

    let mut zlib = vec![0x78, 0x01];
    let mut offset = 0usize;
    while offset < scanlines.len() {
        let len = (scanlines.len() - offset).min(usize::from(u16::MAX));
        let final_block = offset + len == scanlines.len();
        zlib.push(if final_block { 1 } else { 0 });
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&scanlines[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&png_adler32(&scanlines).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    File::create(path)?.write_all(&png)?;
    Ok(())
}

/// Write an indexed frame as a truecolor PNG. The encoder uses uncompressed
/// deflate blocks: validation captures prioritize simple deterministic output
/// and decode compatibility over file size.
pub fn write_png(
    path: &Path,
    pixels: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 3]; 256],
) -> std::io::Result<()> {
    let mut rgb = Vec::with_capacity(width * height * 3);
    for &p in pixels {
        rgb.extend_from_slice(&palette[p as usize]);
    }
    write_truecolor_png(path, &rgb, width, height)
}

/// Write a tightly packed RGB frame as a truecolor PNG using the same simple
/// validation encoder as indexed captures.
pub fn write_rgb_png(
    path: &Path,
    rgb: &[u8],
    width: usize,
    height: usize,
) -> std::io::Result<()> {
    write_truecolor_png(path, rgb, width, height)
}

/// Write an indexed frame as binary PPM (P6) using the given palette.
pub fn write_ppm(
    path: &Path,
    pixels: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 3]; 256],
) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    write!(out, "P6\n{} {}\n255\n", width, height)?;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for &p in pixels {
        let c = palette[p as usize];
        // LZP1 palettes are full 8-bit RGB (verified empirically: palette
        // byte values span the full range up to 255).
        rgb.push(c[0]);
        rgb.push(c[1]);
        rgb.push(c[2]);
    }
    out.write_all(&rgb)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_asset::{lzp1, pcx, AssetSource, Vfs};
    use cg_render::{render, Camera, Frame, RenderParams, POS_FRAC};

    #[test]
    fn fnv1a32_matches_standard_reference_vectors() {
        assert_eq!(fnv1a32(&[]), 0x811c_9dc5);
        assert_eq!(fnv1a32(b"abc"), 0x1a47_e90b);
    }

    #[test]
    fn indexed_frame_digest_covers_pixels_depth_endianness_and_dimensions() {
        let digest = digest_indexed_frame(2, 2, &[1, 2, 3, 4], &[0x1234, 0xabcd, 0, u32::MAX]);
        assert_eq!(digest.width, 2);
        assert_eq!(digest.height, 2);
        assert_eq!(digest.pixels_fnv1a32, fnv1a32(&[1, 2, 3, 4]));
        assert_eq!(
            digest.depth_fnv1a32,
            fnv1a32(&[0x34, 0x12, 0xcd, 0xab, 0, 0, 0xff, 0xff]),
            "depth digests use the canonical little-endian capture byte order"
        );
        assert_eq!(digest.nonzero_pixels, 4);
        assert_eq!(legacy_capture_depth_value(0x1234), 0x1234);
        assert_eq!(legacy_capture_depth_value(0x1_0000), u16::MAX - 1);
        assert_eq!(legacy_capture_depth_value(u32::MAX), u16::MAX);
    }

    fn oracle_asset_stack() -> Option<Vfs> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install");
        let cgold = dir.join("Cgold.pff");
        let resource = dir.join("Resource.pff");
        if !cgold.exists() || !resource.exists() {
            return None;
        }
        let mut vfs = Vfs::new();
        vfs.mount_pff(&cgold).unwrap();
        vfs.mount_pff(&resource).unwrap();
        Some(vfs)
    }

    #[test]
    fn real_terrain_renders_nonzero_pixels() {
        let Some(mut assets) = oracle_asset_stack() else {
            return; // game files not present - nothing to validate against
        };
        let (terrain, palette) = load_terrain(&mut assets, "MP01").expect("terrain loads");
        assert_eq!(terrain.size, 1024);
        let mut frame = Frame::new(320, 200);
        let cam = Camera {
            x: 512 << POS_FRAC,
            z: 512 << POS_FRAC,
            alt: 80,
            angle: 0,
            roll: 0,
            horizon: 100,
        };
        render(&mut frame, &terrain, &cam, &RenderParams::default());
        let nonzero = frame.pixels.iter().filter(|&&p| p != 0).count();
        assert!(nonzero > 1000, "terrain should cover a large part of the frame");
        let _ = palette;
    }

    #[test]
    fn real_aftmap_detail_entries_match_oracle_displacement_discriminator() {
        let pff = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
        let pff = pff.as_path();
        if !pff.exists() {
            return;
        }
        let file = File::open(pff).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let displacement_raw = archive.extract("AFTMAPD.PCX").unwrap().expect("AFTMAPD present");
        let shader_raw = archive.extract("AFTMAPS.PCX").unwrap().expect("AFTMAPS present");
        let color_raw = archive.extract("AFTMAPC.PCX").unwrap().expect("AFTMAPC present");
        let displacement = lzp1::decode(&displacement_raw).unwrap();
        let shader = lzp1::decode(&shader_raw).unwrap();
        let color = lzp1::decode(&color_raw).unwrap();
        let blend = vec![0u8; 256 * 256];

        let entries = build_character_detail_entries(&displacement, &shader, &color.pixels, &blend)
            .expect("AFTMAP detail entries build");

        assert_eq!(entries.len(), 128);
        let expected_displacements = [
            0x83, 0x95, 0x81, 0x8a, 0x82, 0x8c, 0x97, 0x98,
            0x91, 0x91, 0x83, 0x8f, 0x94, 0x82, 0x8c, 0x82,
        ];
        for (tile, expected) in expected_displacements.into_iter().enumerate() {
            assert_eq!((entries[tile] >> 16) as u8, expected, "tile {tile} displacement");
            assert_eq!(entries[tile] & 0xff00_0000, 0, "tile {tile} byte three is zero");
        }
        assert_eq!((entries[0x0a] >> 16) as u8, 0x83, "C1M2 type-0x0a discriminator");

        let levels = build_character_detail_entry_levels(&displacement, &shader, &color.pixels, &blend)
            .expect("AFTMAP detail levels build");
        assert_eq!(levels.level16.len(), 128 * 256);
        assert_eq!(levels.level4.len(), 128 * 16);
        assert_eq!(levels.level2.len(), 128 * 4);
        assert_eq!(levels.final_entries.len(), 128);
        assert_eq!((levels.level16[0] >> 16) as u8, 0x79);
        assert_eq!((levels.level4[0] >> 16) as u8, 0x81);
        assert_eq!((levels.level2[0] >> 16) as u8, 0x82);
        assert_eq!((levels.final_entries[0] >> 16) as u8, 0x83);
    }

    struct SkyOnlyAssets {
        sky: Vec<u8>,
    }

    impl AssetSource for SkyOnlyAssets {
        fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, cg_asset::pff::PffError> {
            Ok((name.eq_ignore_ascii_case("SKYGRAD1.PCX")).then(|| self.sky.clone()))
        }

        fn exists(&mut self, name: &str) -> bool {
            name.eq_ignore_ascii_case("SKYGRAD1.PCX")
        }
    }

    fn skygrad_test_pcx() -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[0] = 0x0a;
        out[1] = 5;
        out[2] = 1;
        out[3] = 8;
        out[8..10].copy_from_slice(&3u16.to_le_bytes());
        out[10..12].copy_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.push(0x0c);
        for i in 0..=255u8 {
            // Distinct, nonzero-ish RGB triples make nearest-color resolution exact.
            out.extend_from_slice(&[i, i.wrapping_mul(3) | 1, i.wrapping_mul(5) | 2]);
        }
        out
    }

    #[test]
    fn atmosphere_shade_table_uses_cg_render_oracle_builder() {
        let sky_raw = skygrad_test_pcx();
        let sky_palette = pcx::decode(&sky_raw).unwrap().palette.unwrap();
        let mut sky = SkyOnlyAssets { sky: sky_raw };
        let mut master = [[0u8; 3]; 256];
        for i in 0..256usize {
            master[i] = [i as u8, i as u8, i as u8];
        }
        let atmo = load_atmosphere(&mut sky, "-", "SKYGRAD1.PCX", &master)
            .expect("sky-only atmosphere loads");
        assert_eq!(
            atmo.shade_table,
            cg_render::build_primary_shade_table(&master, sky_palette[16]),
            "atmosphere loading delegates to the byte-decoded gamma-space builder"
        );
        assert_eq!(atmo.shade_table[0x20 * 256 + 77], 77, "row 0x20 is identity");
        assert_eq!(atmo.shade_table[1 * 256], 0, "nonidentity rows preserve key zero");
    }

    #[test]
    fn real_master_palette_sky_slot_probe() {
        let pff = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Cgold.pff");
        let pff = pff.as_path();
        if !pff.exists() {
            return;
        }
        let file = File::open(pff).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let master_raw = archive.extract("MP01_PAL.PCX").unwrap().expect("MP01_PAL present");
        let sky_raw = archive.extract("SKYGRAD1.PCX").unwrap().expect("SKYGRAD1 present");
        let master = pcx::decode(&master_raw).unwrap().palette.expect("master palette");
        let sky = pcx::decode(&sky_raw).unwrap().palette.expect("sky palette");
        for i in 0..16usize {
            assert_eq!(master[i + 1], sky[i], "sky ramp entry {i} at master slot {}", i + 1);
        }
        assert_ne!(
            master[17],
            sky[16],
            "shipping palettes require color-resolved haze rather than fixed slot 17"
        );
    }

    #[test]
    fn disabled_cloud_still_loads_sky_palette_carrier() {
        let sky = SkyOnlyAssets { sky: skygrad_test_pcx() };
        let mut sky = sky;
        let mut master = [[0u8; 3]; 256];
        // Place the carrier colors at nonstandard master-palette slots. The
        // loader must resolve colors, not assume fixed numeric palette slots.
        for i in 0..=15usize {
            master[40 + i] = [i as u8, (i as u8).wrapping_mul(3) | 1, (i as u8).wrapping_mul(5) | 2];
        }
        master[60] = [16, 16 * 3 | 1, 16 * 5 | 2];
        let atmo = load_atmosphere(&mut sky, "-", "SKYGRAD1.PCX", &master)
            .expect("sky loads even when the mission cloud binding is disabled");
        assert_eq!(atmo.cloud_size, 0);
        assert!(atmo.cloud_texels.is_empty());
        let mut expected: Vec<u8> = (0..=15u8).rev().map(|i| 40 + i).collect();
        expected.push(60);
        assert_eq!(atmo.sky_strip, expected);
        assert_eq!(atmo.sky_strip_height, 17);
    }
}
