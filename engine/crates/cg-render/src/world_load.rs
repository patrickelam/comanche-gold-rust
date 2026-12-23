//! Production world/atmosphere asset loaders: mission terrain heightfields,
//! character-detail mip levels, palette remapping, and sky/cloud atmosphere
//! decoding. These are host-side asset-pipeline functions - they read through
//! the canonical `cg-asset` decoders (`lzp1`, `pcx`, `AssetSource`) and produce
//! the renderable `Terrain`/`AtmosphereAssets` values consumed by cg-render
//! and the game host. They live here rather than in cg-harness so that
//! production code paths do not depend on the validation/harness crate.

use cg_asset::{lzp1, pcx, AssetSource};
use crate::{
    adapt_palette, apply_oracle_character_detail_preprocessing, build_palette_blend_table,
    build_primary_shade_table, build_secondary_shade_table, PaletteMatcher, Terrain, TerrainCell,
    TerrainDetailTables, TerrainMipTables,
};

/// Cloud/sky raw assets decoded from the archive, when present.
pub struct AtmosphereAssets {
    pub cloud_size: usize,
    pub cloud_texels: Vec<u8>,
    pub cloud_dark_inversion: bool,
    /// Primary 64x256 shade table indexed as row<<8 | framebuffer byte.
    pub shade_table: Vec<u8>,
    pub sky_strip: Vec<u8>,
    pub sky_strip_height: usize,
}

/// Load cloud layer texture and sky gradient strip if the asset stack has them.
/// `master_palette` is the mission palette index space. Sky PCX files are
/// palette carriers: entries 0..15 are the vertical blue ramp and entry 16
/// is the horizon/haze color. Match by color so the master-palette insertion
/// point remains data-driven rather than hard-coding slots.
pub fn load_atmosphere(
    assets: &mut dyn AssetSource,
    cloud_name: &str,
    sky_name: &str,
    master_palette: &[[u8; 3]; 256],
) -> Option<AtmosphereAssets> {
    // `-` in the mission header disables the cloud plane but not the sky.
    // Decode failures or absence of an explicitly named cloud likewise leave
    // an empty cloud payload while preserving the mission's atmosphere.
    let cloud = if cloud_name.trim().is_empty() || cloud_name.as_bytes().first() == Some(&b'-') {
        None
    } else {
        assets.extract(cloud_name).ok().flatten()
            .and_then(|raw| lzp1::decode(&raw).ok())
    };
    let sky_raw = assets.extract(sky_name).ok()??;
    // sky gradients are raw PCX palette carriers (verified: 0a 05 magic),
    // clouds are LZP1 images with local optimized palettes
    let sky = pcx::decode(&sky_raw).ok()?;
    let sky_palette = sky.palette.as_ref()?;
    // The sky file is a palette carrier. Entries 0..15 are the blue ramp
    // (lightest at 0, darkest at 15) and entry 16 is the horizon/haze color.
    // Resolve those colors into the mission master palette rather than assuming
    // fixed slots; mission palette negotiation can place them differently.
    // `ramp` is zenith-to-horizon for SkyGradient::from_strip: entries 15..0
    // followed by the haze endpoint.
    let matcher = PaletteMatcher::new(master_palette);
    let mut ramp: Vec<u8> = (0..=15usize)
        .rev()
        .map(|i| matcher.nearest(sky_palette[i]))
        .collect();
    ramp.push(matcher.nearest(sky_palette[16]));
    let dark_inversion = sky_palette[0].iter().map(|&v| v as u32).sum::<u32>() < 61;
    let inversion = if dark_inversion { 63 } else { 0 };
    // Cloud texels are shade-table row selectors, not palette indices:
    // transform each raw byte independently and never palette-remap it.
    let (cloud_size, cloud_texels) = match cloud.as_ref() {
        Some(cloud) => (
            cloud.width,
            cloud.pixels.iter()
                .map(|&p| ((p >> 2) & 63) ^ inversion)
                .collect(),
        ),
        None => (0, Vec::new()),
    };
    let shade_table = build_primary_shade_table(master_palette, sky_palette[16]);
    Some(AtmosphereAssets {
        cloud_size,
        cloud_texels,
        cloud_dark_inversion: dark_inversion,
        shade_table,
        sky_strip_height: ramp.len(),
        sky_strip: ramp,
    })
}

/// Terrain assets explicitly named by a mission header.
pub struct TerrainAssetRequest<'a> {
    pub color_map: &'a str,
    pub elevation_map: &'a str,
    pub character_map: &'a str,
    /// Mission-selected character detail atlases. Despite their `.pcx`
    /// extensions, the shipping files are LZP1 indexed images.
    pub char_displacement: &'a str,
    pub char_shader: &'a str,
    pub char_color: &'a str,
    /// Mission-selected SKYGRAD palette carrier. Entry 16 supplies the
    /// primary haze color consumed by character-detail preprocessing.
    pub sky_gradient: &'a str,
    /// Mission master palette carrier (`<stem>_PAL.PCX`). Terrain bitmaps
    /// carry local optimized palettes; their indices are remapped into this
    /// master index space before rendering.
    pub palette_map: &'a str,
    pub scale_bits: u8,
    /// Mission header Sun Slope value. The oracle uses it in the fixed
    /// 256×256 terrain-shadow sweep that mutates the avoidance mip in place.
    pub sun_slope: i32,
    /// Mission header palette adaptation `(gamma/brightness, saturation,
    /// red/green/blue gains)` used by oracle indexed-image registration before
    /// local palettes are nearest-matched into the mission master palette.
    pub palette_adaptation: (u8, u8, [u8; 3]),
}

/// Nearest-color remap table from a local image palette into the mission
/// master palette, using cg-render's oracle weighted/halved-channel matcher.
pub fn palette_remap_table(
    local: &[[u8; 3]; 256],
    master: &[[u8; 3]; 256],
) -> [u8; 256] {
    let matcher = PaletteMatcher::new(master);
    let mut table = [0u8; 256];
    for (i, rgb) in local.iter().enumerate() {
        table[i] = matcher.nearest(*rgb);
    }
    table
}

pub fn remap_pixels(pixels: &[u8], table: &[u8; 256]) -> Vec<u8> {
    pixels.iter().map(|&p| table[p as usize]).collect()
}

fn reduce2x2<F>(pixels: &[u8], width: usize, height: usize, mut reduce: F) -> Vec<u8>
where
    F: FnMut(u8, u8, u8, u8) -> u8,
{
    let out_width = width / 2;
    let out_height = height / 2;
    let mut out = Vec::with_capacity(out_width * out_height);
    for y in 0..out_height {
        for x in 0..out_width {
            let row = 2 * y * width;
            let col = 2 * x;
            let v00 = pixels[row + col];
            let v01 = pixels[row + col + 1];
            let v10 = pixels[row + width + col];
            let v11 = pixels[row + width + col + 1];
            out.push(reduce(v00, v01, v10, v11));
        }
    }
    out
}

/// Character-detail entries at each oracle cache-expansion resolution. The
/// vectors are unpadded atlas rows: `level16` has 256 dwords per tile,
/// `level4` has sixteen, `level2` has four, and `final_entries` has one.
/// (`levelN` is named for the N×N cache expansion that consumes it.)
pub struct CharacterDetailEntries {
    pub level16: Vec<u32>,
    pub level4: Vec<u32>,
    pub level2: Vec<u32>,
    pub final_entries: Vec<u32>,
}

fn pack_character_detail_entries(
    displacement_pixels: &[u8],
    shader_pixels: &[u8],
    color_pixels: &[u8],
) -> Vec<u32> {
    let mut entries = Vec::with_capacity(color_pixels.len());
    for index in 0..color_pixels.len() {
        let displacement = displacement_pixels[index];
        let shader = shader_pixels[index];
        let color = color_pixels[index];
        let shader_was_zero = shader == 0;
        let mut shader_out = shader.wrapping_add(4) >> 2;
        if color != 0 && shader_was_zero {
            shader_out |= 1 << 7;
        }
        entries.push(
            color as u32
                | ((shader_out as u32) << 8)
                | ((displacement as u32) << 16),
        );
    }
    entries
}

/// Build the oracle runtime character-detail entries from the three
/// mission-selected detail atlases, retaining the intermediate mip generations
/// consumed by the 16×16/4×4/2×2 negative-ray-mip cache-block builders.
/// Detail color bytes are already final palette-index/brightness data in the
/// shipping atlases. Their file-local grayscale palette is informational for
/// image tooling; the oracle shader pipeline consumes the byte values directly.
pub fn build_character_detail_entry_levels(
    displacement: &lzp1::Lzp1Image,
    shader: &lzp1::Lzp1Image,
    color_pixels: &[u8],
    blend_table: &[u8],
) -> Option<CharacterDetailEntries> {
    if displacement.width != shader.width
        || displacement.height != shader.height
        || color_pixels.len() != displacement.width * displacement.height
        || blend_table.len() != 256 * 256
    {
        return None;
    }

    let mut width = displacement.width;
    let mut height = displacement.height;
    let mut displacement_pixels = displacement.pixels.clone();
    let mut shader_pixels = shader.pixels.clone();
    let mut color_pixels = color_pixels.to_vec();
    // The unreduced atlas is the 16×16 cache-detail generation.
    let initial_entries = pack_character_detail_entries(
        &displacement_pixels,
        &shader_pixels,
        &color_pixels,
    );
    let mut snapshots = Vec::new();

    for _ in 0..4 {
        if width < 2 || height < 2 || width % 2 != 0 || height % 2 != 0 {
            return None;
        }

        displacement_pixels = reduce2x2(&displacement_pixels, width, height, |a, b, c, d| {
            a.max(b).max(c).max(d)
        });
        shader_pixels = reduce2x2(&shader_pixels, width, height, |a, b, c, d| {
            let values = [a, b, c, d];
            let zeroes = values.iter().filter(|&&v| v == 0).count() as u32;
            if zeroes == 4 {
                0
            } else {
                let sum = values.iter().map(|&v| v as u32).sum::<u32>();
                ((sum + zeroes * 128 + 2) >> 2) as u8
            }
        });
        color_pixels = reduce2x2(&color_pixels, width, height, |c00, c01, c10, c11| {
            let blend = |source: u8, destination: u8| {
                blend_table[((source as usize) << 8) | destination as usize]
            };
            let p0 = blend(c01, c00);
            let p1 = blend(c11, c10);
            blend(p1, p0)
        });

        width /= 2;
        height /= 2;
        snapshots.push(pack_character_detail_entries(
            &displacement_pixels,
            &shader_pixels,
            &color_pixels,
        ));
    }

    if width != 1 || height == 0 || height > 256 {
        return None;
    }
    let tile_count = height;
    if initial_entries.len() != tile_count * 256
        || snapshots[0].len() != tile_count * 64
        || snapshots[1].len() != tile_count * 16
        || snapshots[2].len() != tile_count * 4
        || snapshots[3].len() != tile_count
    {
        return None;
    }
    // The first reduced generation is the 8×8 intermediate. It is present in
    // the oracle pipeline but has no negative-mip cache consumer.
    let mut reduced = snapshots.into_iter();
    let _level8 = reduced.next()?;
    let level4 = reduced.next()?;
    let level2 = reduced.next()?;
    let final_entries = reduced.next()?;
    Some(CharacterDetailEntries {
        level16: initial_entries,
        level4,
        level2,
        final_entries,
    })
}

/// Build only the final single-entry-per-character detail table. New terrain
/// loading uses [`build_character_detail_entry_levels`] so the negative-mip
/// cache builders retain their intermediate generations.
pub fn build_character_detail_entries(
    displacement: &lzp1::Lzp1Image,
    shader: &lzp1::Lzp1Image,
    color_pixels: &[u8],
    blend_table: &[u8],
) -> Option<Vec<u32>> {
    Some(build_character_detail_entry_levels(displacement, shader, color_pixels, blend_table)?.final_entries)
}

/// Load the oracle terrain trio (color + elevation + character) and build
/// the packed renderable heightfield at the mission's scale.
pub fn load_terrain_request(
    assets: &mut dyn AssetSource,
    request: TerrainAssetRequest<'_>,
) -> Option<(Terrain, Box<[[u8; 3]; 256]>)> {
    let color_raw = assets.extract(request.color_map).ok()??;
    let elev_raw = assets.extract(request.elevation_map).ok()??;
    let char_raw = assets.extract(request.character_map).ok()??;
    let displacement_raw = assets.extract(request.char_displacement).ok()??;
    let shader_raw = assets.extract(request.char_shader).ok()??;
    let detail_color_raw = assets.extract(request.char_color).ok()??;
    let sky_raw = assets.extract(request.sky_gradient).ok()??;

    let color = lzp1::decode(&color_raw).ok()?;
    let elev = lzp1::decode(&elev_raw).ok()?;
    let chars = lzp1::decode(&char_raw).ok()?;
    let displacement = lzp1::decode(&displacement_raw).ok()?;
    let shader = lzp1::decode(&shader_raw).ok()?;
    let detail_color = lzp1::decode(&detail_color_raw).ok()?;
    let sky_palette = pcx::decode(&sky_raw).ok()?.palette?;

    assert_eq!(color.width, elev.width);
    assert_eq!(color.height, elev.height);
    assert_eq!(color.width, chars.width);
    assert_eq!(color.height, chars.height);

    let master_palette = assets.extract(request.palette_map).ok().flatten()
        .and_then(|raw| pcx::decode(&raw).ok())
        .and_then(|img| img.palette);
    let (brightness, saturation, rgb) = request.palette_adaptation;
    let adapted_color_palette = adapt_palette(&color.palette, brightness, saturation, rgb);
    let (color_pixels, detail_color_pixels, mut palette) = match master_palette {
        Some(master) => {
            // Oracle registration order: decode the image-local palette, apply
            // mission gamma/saturation/RGB adaptation to that local copy, then
            // nearest-match the adapted colors into the unadapted mission
            // `_PAL` index space.
            let color_table = palette_remap_table(&adapted_color_palette, &master);
            (
                remap_pixels(&color.pixels, &color_table),
                // Detail-atlas color bytes are palette-index/brightness data
                // consumed by the terrain shader pipeline, not image-local
                // colors to be nearest-matched into the mission palette.
                detail_color.pixels.clone(),
                master,
            )
        }
        None => {
            // Structural fallback only: without a mission palette carrier the
            // adapted color map's local palette is the final index space.
            // Detail bytes still bypass image-palette remapping.
            (
                color.pixels.clone(),
                detail_color.pixels.clone(),
                Box::new(adapted_color_palette),
            )
        }
    };

    // Oracle FUN_0042dd81 / protected-palette insertion: SKYGRAD entries
    // 0..15 become runtime palette slots 1..16 before any downstream table
    // is built, which is what makes the sky clear's literal bytes 1..16
    // meaningful. Without this the slots keep whatever the mission master
    // palette happened to hold and the sky renders foreign colors.
    crate::insert_protected_sky_ramp(palette.as_mut(), &sky_palette);

    let blend_table = build_palette_blend_table(&palette);
    let detail_entries = build_character_detail_entry_levels(
        &displacement,
        &shader,
        &detail_color_pixels,
        &blend_table,
    )?;
    let tile_count = detail_entries.final_entries.len();
    let pad_character_entries = |entries: &[u32], entries_per_tile: usize| {
        let mut padded = vec![0u32; 256 * entries_per_tile];
        for tile in 0..tile_count {
            let source = tile * entries_per_tile;
            let target = tile * entries_per_tile;
            padded[target..target + entries_per_tile]
                .copy_from_slice(&entries[source..source + entries_per_tile]);
        }
        padded
    };
    let detail_level16 = pad_character_entries(&detail_entries.level16, 256);
    let detail_level4 = pad_character_entries(&detail_entries.level4, 16);
    let detail_level2 = pad_character_entries(&detail_entries.level2, 4);
    let mut entries256 = vec![0u32; 256];
    entries256[..detail_entries.final_entries.len()].copy_from_slice(&detail_entries.final_entries);

    // SKYGRAD entry 16 is the oracle primary haze/fog color; entry 0 is the
    // secondary haze color. Both are raw RGB inputs to the table builders,
    // which resolve their mixed results back into the mission palette.
    let primary_shade_table = std::sync::Arc::new(build_primary_shade_table(&palette, sky_palette[16]));
    let mip_tables = TerrainMipTables::new(
        blend_table.clone(),
        build_secondary_shade_table(&palette, sky_palette[0]),
    );

    // Pack raw lanes only. Character displacement/detail bytes are added by
    // the oracle preprocessing pass below; the legacy MSR2 packing
    // approximation must not participate in mission terrain construction.
    let mut level0: Vec<TerrainCell> = (0..color.width * color.height)
        .map(|i| TerrainCell::pack_raw(
            elev.pixels[i],
            chars.pixels[i],
            color_pixels[i],
            request.scale_bits,
        ))
        .collect();
    apply_oracle_character_detail_preprocessing(
        &mut level0,
        &mut entries256,
        primary_shade_table.as_slice(),
        &blend_table,
    );
    let mut terrain = Terrain::from_packed_level0_with_mip_tables(
        color.width,
        request.scale_bits,
        level0,
        &mip_tables,
    );
    terrain.apply_oracle_shadow_pass(request.sun_slope);
    terrain.detail_tables = Some(TerrainDetailTables {
        level16: detail_level16,
        level4: detail_level4,
        level2: detail_level2,
        // This table has already passed through the oracle preprocessing
        // mutation above, so its low words are clear exactly as they are in
        // the runtime when cache blocks are expanded.
        final_zeroed: entries256,
        primary_shade_table,
        blend_table: mip_tables.blend_table.clone(),
    });
    Some((terrain, palette))
}

/// Stem-based compatibility loader used when no mission header is available.
/// Shipping missions normally use scale 20; callers with a mission header
/// should use `load_terrain_request` so scale and filenames are exact.
pub fn load_terrain(assets: &mut dyn AssetSource, stem: &str) -> Option<(Terrain, Box<[[u8; 3]; 256]>)> {
    load_terrain_request(assets, TerrainAssetRequest {
        color_map: &format!("{stem}_C.PCX"),
        elevation_map: &format!("{stem}_D.PCX"),
        character_map: &format!("{stem}_M.PCX"),
        // Explicit non-oracle compatibility defaults. Real mission loading
        // must pass the mission header's detail and sky bindings instead.
        char_displacement: "MSR2_D.PCX",
        char_shader: "MSR2_S.PCX",
        char_color: "MSR2_C.PCX",
        sky_gradient: "SKYGRAD1.PCX",
        palette_map: &format!("{stem}_PAL.PCX"),
        scale_bits: 20,
        // Compatibility default used by the executable shell when no mission
        // header is available.
        sun_slope: 25,
        palette_adaptation: (128, 128, [128; 3]),
    })
}
