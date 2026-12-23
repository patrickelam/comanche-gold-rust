//! Terrain heightfield: elevation + character + color maps, combined dword
//! cells, mip pyramid.
//!
//! The oracle stores terrain as one dword per cell. Byte 0 is the macro
//! color, byte 1 is the `_m` character/type byte, and the elevation byte is
//! shifted upward by the mission header's terrain scale bits. Height dominates
//! the upper bits so the renderer's raw dword compare is a height comparison;
//! the character byte also contributes a small numeric displacement.

pub const SPECIAL_TYPE_MIN: u8 = 15 << 4;
pub const TYPE_SHIFT: u32 = 8;
pub const LOW_BYTE_MASK: u32 = u8::MAX as u32;
pub const WITHOUT_COLOR_MASK: u32 = !(u8::MAX as u32);

const MSR2_ADJUST_LOW: [u8; 64] = [
    159, 163, 144, 147, 151, 155, 163, 163,
    151, 147, 147, 147, 147, 155, 147, 151,
    163, 163, 151, 147, 151, 147, 159, 155,
    155, 155, 151, 147, 163, 163, 147, 144,
    151, 147, 163, 163, 144, 144, 144, 144,
    144, 144, 144, 144, 144, 144, 144, 144,
    144, 144, 144, 151, 144, 144, 151, 144,
    144, 144, 144, 144, 144, 144, 144, 144,
];

const MSR2_ADJUST_SPECIAL: [u8; 16] = [
    138, 137, 134, 137, 138, 137, 130, 128,
    137, 137, 127, 134, 137, 135, 134, 137,
];

pub fn msr2_height_adjustment(character: u8) -> u32 {
    let lane = match character {
        0..=63 => MSR2_ADJUST_LOW[character as usize],
        64..=239 => 144,
        _ => MSR2_ADJUST_SPECIAL[usize::from(character - 240)],
    };
    (lane as u32) << 16
}

/// One packed terrain cell dword.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainCell(pub u32);

impl TerrainCell {
    /// Pack the raw mission lanes before the character-detail preprocessing
    /// pass. Displacement is intentionally absent here: the oracle adds it
    /// later from the mission-generated detail-entry table.
    pub fn pack_raw(height: u8, character: u8, macro_color: u8, scale_bits: u8) -> Self {
        assert!((16..=23).contains(&scale_bits), "terrain scale bits must keep lanes disjoint");
        TerrainCell(((height as u32) << scale_bits) | ((character as u32) << TYPE_SHIFT) | macro_color as u32)
    }

    /// Compatibility packing used by legacy synthetic constructors and tests.
    /// Mission terrain must use [`Self::pack_raw`] followed by the oracle
    /// character-detail preprocessing pass instead of this approximation.
    pub fn pack(height: u8, character: u8, macro_color: u8, scale_bits: u8) -> Self {
        assert!((16..=23).contains(&scale_bits), "terrain scale bits must keep lanes disjoint");
        let adjusted_height = ((height as u32) << scale_bits)
            .wrapping_add(msr2_height_adjustment(character));
        TerrainCell(adjusted_height | ((character as u32) << TYPE_SHIFT) | macro_color as u32)
    }

    #[inline]
    pub fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub fn macro_color(self) -> u8 {
        self.0 as u8
    }

    #[inline]
    pub fn character(self) -> u8 {
        (self.0 >> TYPE_SHIFT) as u8
    }

    #[inline]
    pub fn is_special(self) -> bool {
        self.character() >= SPECIAL_TYPE_MIN
    }

    #[inline]
    pub fn height_byte(self, scale_bits: u8) -> u8 {
        (self.0 >> scale_bits) as u8
    }

    /// Fixed-point height input with byte 0 removed but byte 1 preserved.
    #[inline]
    pub fn fixed_point_height(self) -> i32 {
        (self.0 & WITHOUT_COLOR_MASK) as i32
    }

    /// Direct oracle reader: ((dword >> 8) * 0x20), wrapping as a dword.
    #[inline]
    pub fn direct_height(self) -> i32 {
        (self.0 >> TYPE_SHIFT).wrapping_mul(32) as i32
    }
}

/// Terrain probe result for physics and contact logic.
#[derive(Clone, Copy, Debug)]
pub struct TerrainProbe {
    pub cell: TerrainCell,
    pub direct_height: i32,
    pub bilinear_height: i32,
}

impl TerrainProbe {
    pub fn character(&self) -> u8 {
        self.cell.character()
    }

    pub fn is_special(&self) -> bool {
        self.cell.is_special()
    }
}

/// Oracle character-detail tables retained for the negative ray-mip cache
/// expansion. `level16`, `level4`, and `level2` are character-major rows of
/// respectively 256, 16, and 4 packed detail dwords per character, padded to
/// the oracle's byte-indexed 256-character shape. `final_zeroed` is the
/// single-entry-per-character table after the terrain preprocessing pass has
/// cleared its low words, exactly the state consumed by the cache builders.
pub struct TerrainDetailTables {
    pub level16: Vec<u32>,
    pub level4: Vec<u32>,
    pub level2: Vec<u32>,
    pub final_zeroed: Vec<u32>,
    pub primary_shade_table: std::sync::Arc<Vec<u8>>,
    pub blend_table: std::sync::Arc<Vec<u8>>,
}

/// A terrain heightfield with a precomputed mip pyramid.
///
/// Level 0 is full resolution (size×size); each coarser level halves both
/// dimensions. `scale_bits` is construction-time data: changing it after
/// packing would invalidate every cell.
pub struct Terrain {
    pub size: usize,
    /// Mip pyramid of combined cells. `mips[0]` is full resolution.
    /// Each level is row-major, (size>>level)² entries.
    pub mips: Vec<Vec<TerrainCell>>,
    /// Mission detail-atlas mip tables used by the signed negative ray-mip
    /// states. Synthetic terrain leaves this absent and uses the structural
    /// bilinear fallback.
    pub detail_tables: Option<TerrainDetailTables>,
    scale_bits: u8,
    /// Construction-unique invalidation token for computational expansion
    /// caches. Assigned once per construction (and re-assigned by controlled
    /// mutation passes) from a process-global counter, so cache keys never
    /// depend on backing-store addresses that an allocator could reuse.
    cache_token: u64,
}

static TERRAIN_CACHE_TOKEN_COUNTER: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

fn next_cache_token() -> u64 {
    TERRAIN_CACHE_TOKEN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Palette tables consumed by the oracle terrain mip reducer.
///
/// `blend_table` is the 64 KiB palette-pair table indexed as
/// `(source << 8) | destination`. `secondary_shade_table` is the 64×256
/// secondary shade table; generation pass `p` consumes row `0x20 + 2*p`.
/// Callers with final negotiated-palette knowledge should construct these
/// through `crate::palette`; the grayscale fallback only preserves the packed
/// reducer's structure for synthetic terrain and legacy constructors.
#[derive(Clone)]
pub struct TerrainMipTables {
    pub blend_table: std::sync::Arc<Vec<u8>>,
    pub secondary_shade_table: std::sync::Arc<Vec<u8>>,
}

impl TerrainMipTables {
    pub fn new(blend_table: Vec<u8>, secondary_shade_table: Vec<u8>) -> Self {
        assert_eq!(blend_table.len(), 256 * 256);
        assert_eq!(secondary_shade_table.len(), 64 * 256);
        TerrainMipTables {
            blend_table: std::sync::Arc::new(blend_table),
            secondary_shade_table: std::sync::Arc::new(secondary_shade_table),
        }
    }

    /// Oracle-reducer tables for the synthetic grayscale palette. This is a
    /// deterministic structural fallback, not a substitute for the mission's
    /// final negotiated palette tables.
    pub fn grayscale() -> Self {
        static TABLES: std::sync::OnceLock<TerrainMipTables> = std::sync::OnceLock::new();
        TABLES.get_or_init(|| {
            let mut blend_table = vec![0u8; 256 * 256];
            for destination in 0..256usize {
                for source in destination..256usize {
                    let blend = if destination == 0 {
                        source as u8
                    } else if source == destination {
                        destination as u8
                    } else {
                        // Grayscale palette channels are all the index value,
                        // so the perceptual nearest match of the exact mixed
                        // gamma byte is that byte itself.
                        let source_linear = crate::palette::GAMMA_LINEAR[source] as u16;
                        let destination_linear = crate::palette::GAMMA_LINEAR[destination] as u16;
                        let linear_avg = (source_linear + destination_linear + 1) >> 1;
                        crate::palette::GAMMA_INVERSE[linear_avg as usize]
                    };
                    blend_table[(source << 8) | destination] = blend;
                    let reversed = if blend == source as u8 {
                        destination as u8
                    } else if blend == destination as u8 {
                        source as u8
                    } else {
                        blend
                    };
                    blend_table[(destination << 8) | source] = reversed;
                }
            }

            let mut secondary = vec![0u8; 64 * 256];
            for index in 0..256usize {
                secondary[(32 << 8) | index] = index as u8;
            }
            for row in 33..64usize {
                let weight = (row - 32) as u32 * 8 - 1;
                let source_weight = 255 - weight;
                for index in 1..256usize {
                    // Grayscale haze entry zero is black in this structural
                    // fallback. The channel computation is the oracle's
                    // per-product truncation order in gamma-linear space.
                    let source_linear = (crate::palette::GAMMA_LINEAR[index] as u32 * source_weight) >> 8;
                    let tint_linear = (crate::palette::GAMMA_LINEAR[0] as u32 * weight) >> 8;
                    secondary[(row << 8) | index] =
                        crate::palette::GAMMA_INVERSE[((source_linear + tint_linear) & u8::MAX as u32) as usize];
                }
            }
            TerrainMipTables {
                blend_table: std::sync::Arc::new(blend_table),
                secondary_shade_table: std::sync::Arc::new(secondary),
            }
        }).clone()
    }
}

#[inline]
fn blend_byte(table: &[u8], source: u8, destination: u8) -> u8 {
    table[((source as usize) << 8) | destination as usize]
}

/// Apply the oracle character displacement/detail pass to packed level-0
/// cells in place.
///
/// This is the byte-decoded `FUN_004557f0` transformation. The displacement
/// table contains one dword per character byte. For every cell the original
/// low 16 bits are cleared, the character's displacement dword is added, and
/// the original character byte is restored after the color path:
///
/// - post-add byte 1 bit 7 clear: shade the original color through primary
///   shade row post-add byte 1, then blend it as destination with the nonzero
///   post-add low byte as source;
/// - post-add byte 1 bit 7 set: use the post-add low byte directly as color.
///
/// As in the oracle, the low 16 bits of every displacement entry are zeroed
/// after the pass. The oracle also copies the first terrain row immediately
/// after the map for its edge reducer; this fixed-size representation does
/// not store that copy. `downsample_packed_oracle` reproduces the same row
/// index through modular edge addressing until the remaining edge-control
/// flow is transcribed.
pub fn apply_oracle_character_detail_preprocessing(
    cells: &mut [TerrainCell],
    displacement_entries: &mut [u32],
    primary_shade_table: &[u8],
    blend_table: &[u8],
) {
    assert_eq!(displacement_entries.len(), 256);
    assert_eq!(primary_shade_table.len(), 64 * 256);
    assert_eq!(blend_table.len(), 256 * 256);
    for cell in cells {
        let original = cell.raw();
        let character = (original >> TYPE_SHIFT) as u8;
        let post_add = (original & (u32::MAX << 16))
            .wrapping_add(displacement_entries[character as usize]);
        let post_byte1 = (post_add >> 8) as u8;
        let post_low = post_add as u8;
        let color = if post_byte1 & (1 << 7) == 0 {
            let shaded = primary_shade_table[((post_byte1 as usize) << 8) | original as u8 as usize];
            if post_low != 0 {
                blend_byte(blend_table, post_low, shaded)
            } else {
                shaded
            }
        } else {
            post_low
        };
        *cell = TerrainCell((post_add & (u32::MAX << 16)) | ((character as u32) << TYPE_SHIFT) | color as u32);
    }
    for entry in displacement_entries {
        *entry &= u32::MAX << 16;
    }
}

#[inline]
fn wrapped_source_index(size: usize, x: usize, z: usize) -> usize {
    // Terrain x wrapping is oracle semantics. The same modular path is used
    // for z at the final mip edge until FUN_004551a2's exact duplicated-row
    // neighborhood is transcribed; interior cells never take this wrap.
    let x = if size & (size - 1) == 0 { x & (size - 1) } else { x % size };
    let z = if size & (size - 1) == 0 { z & (size - 1) } else { z % size };
    z * size + x
}

/// Downsample one packed-cell generation with the oracle's mip-cell reducer.
///
/// The maximum uses the full source dword as an unsigned integer. Comparison
/// order is the byte-decoded order; because the oracle uses `<=` before every
/// replacement, later positions in this order win exact dword ties:
///
/// `(0,0), (1,0), (0,1), (1,1), (0,2), (1,2), (2,2), (2,0), (2,1)`.
///
/// Colors come from the upper-left aligned 2×2 footprint plus the low byte of
/// the single maximum dword, through the nested palette-pair blend chain and
/// the secondary shade row for this generation pass.
fn downsample_packed_oracle(
    fine: &[TerrainCell],
    fine_size: usize,
    mip_pass: usize,
    tables: &TerrainMipTables,
) -> Vec<TerrainCell> {
    const ORDER: [(usize, usize); 9] = [
        (0, 0), (1, 0), (0, 1), (1, 1),
        (0, 2), (1, 2), (2, 2), (2, 0), (2, 1),
    ];
    let coarse_size = fine_size / 2;
    let mut coarse = vec![TerrainCell(0); coarse_size * coarse_size];
    let shade_row = 32 + 2 * mip_pass;
    assert!(shade_row < 64);

    for z in 0..coarse_size {
        for x in 0..coarse_size {
            let sx = 2 * x;
            let sz = 2 * z;
            let at = |dx: usize, dz: usize| {
                fine[wrapped_source_index(fine_size, sx + dx, sz + dz)].raw()
            };

            let mut maximum = at(ORDER[0].0, ORDER[0].1);
            for &(dx, dz) in &ORDER[1..] {
                let candidate = at(dx, dz);
                if maximum <= candidate {
                    maximum = candidate;
                }
            }

            let c00 = at(0, 0) as u8;
            let c01 = at(1, 0) as u8;
            let c10 = at(0, 1) as u8;
            let c11 = at(1, 1) as u8;
            let cm = maximum as u8;
            let p0 = blend_byte(&tables.blend_table, c01, c00);
            let p1 = blend_byte(&tables.blend_table, c11, c10);
            let p2 = blend_byte(&tables.blend_table, p1, p0);
            let mixed = blend_byte(&tables.blend_table, p2, cm);
            let color = tables.secondary_shade_table[(shade_row << 8) | mixed as usize];
            coarse[z * coarse_size + x] = TerrainCell((maximum & WITHOUT_COLOR_MASK) | color as u32);
        }
    }
    coarse
}

fn build_mip_pyramid(
    level0: Vec<TerrainCell>,
    mut size: usize,
    tables: &TerrainMipTables,
) -> Vec<Vec<TerrainCell>> {
    let mut mips = vec![level0];
    // The oracle performs nine generation passes for its 1024-cell terrain,
    // reaching size 2. Smaller synthetic maps stop when another halving would
    // be meaningless; the pass count itself is still the oracle count.
    let mut mip_pass = 0usize;
    while size > 2 && mip_pass < 9 {
        let fine = mips.last().expect("mip pyramid always contains level zero");
        let coarse = downsample_packed_oracle(fine, size, mip_pass, tables);
        mips.push(coarse);
        size /= 2;
        mip_pass += 1;
    }
    mips
}

#[inline]
fn oracle_lerp(a: i32, b: i32, f: i32) -> i32 {
    let delta = a.wrapping_sub(b) as i64;
    let hi = (delta.wrapping_mul(f as i64) >> 32) as i32;
    a.wrapping_sub(hi.wrapping_mul(2))
}

#[inline]
fn shadow_decayed(value: u32, decay: u32) -> u32 {
    if value >= decay { value - decay } else { 0 }
}

/// Byte-exact terrain self-shadow sweep applied by the oracle to the fixed
/// 256×256 packed mip after pyramid generation. The first horizontal pass
/// primes the accumulator across the wrap; the second pass rewrites byte
/// lane 1 in place. All other byte lanes are preserved. This mutation is not
/// merely presentational: the aircraft terrain-avoidance probe samples the
/// post-sweep dword.
pub fn oracle_shadow_sweep_cells(cells: &[TerrainCell], sun_slope: i32) -> Vec<TerrainCell> {
    assert_eq!(cells.len(), 256 * 256);
    let mut work: Vec<u32> = cells.iter().map(|cell| cell.raw()).collect();
    let decay = (sun_slope as u32).wrapping_shl(15).wrapping_mul(4);
    let mut accumulator = 0u32;

    for row in 0..256usize {
        let base = row * 256;
        for col in 0..256usize {
            accumulator = shadow_decayed(accumulator, decay);
            let cell = work[base + col];
            if cell >= accumulator {
                accumulator = cell;
            }
        }
        for col in 0..256usize {
            accumulator = shadow_decayed(accumulator, decay);
            let cell = work[base + col];
            let lane1 = if cell >= accumulator {
                accumulator = cell;
                0
            } else {
                ((accumulator >> 20) & u8::MAX as u32) as u8
            };
            work[base + col] = (cell & !((u8::MAX as u32) << 8)) | ((lane1 as u32) << 8);
        }
    }
    work.into_iter().map(TerrainCell).collect()
}

impl Terrain {
    /// Build from the oracle terrain trio at mission scale.
    ///
    /// This compatibility constructor uses the grayscale structural fallback
    /// mip tables. Mission-accurate rendering needs the final negotiated
    /// palette tables and should use [`Self::from_oracle_maps_with_mip_tables`].
    pub fn from_oracle_maps(
        size: usize,
        elevations: &[u8],
        macro_colors: &[u8],
        characters: &[u8],
        scale_bits: u8,
    ) -> Self {
        Self::from_oracle_maps_with_mip_tables(
            size,
            elevations,
            macro_colors,
            characters,
            scale_bits,
            &TerrainMipTables::grayscale(),
        )
    }

    /// Build from the oracle terrain trio plus the final palette-dependent
    /// mip tables. Level 0 is packed first; every coarser level is reduced
    /// directly from packed dwords, never repacked from independent planes.
    ///
    /// The oracle additionally rewrites level 0 through the character
    /// displacement/detail pipeline before mip generation. That preprocessing
    /// is mission-table data and belongs to the terrain loader; callers that
    /// model it should pass the postprocessed cells through
    /// [`Self::from_packed_level0_with_mip_tables`].
    pub fn from_oracle_maps_with_mip_tables(
        size: usize,
        elevations: &[u8],
        macro_colors: &[u8],
        characters: &[u8],
        scale_bits: u8,
        mip_tables: &TerrainMipTables,
    ) -> Self {
        assert_eq!(elevations.len(), size * size);
        assert_eq!(macro_colors.len(), size * size);
        assert_eq!(characters.len(), size * size);
        // Raw oracle maps are pre-displacement lanes. FUN_004557f0's
        // character-detail pass is a separate mission-table pipeline; applying
        // the legacy fixed displacement here would double-count it in packed
        // mission data and makes zero-character synthetic terrain almost one
        // elevation-byte taller than its authored height byte.
        let level0: Vec<TerrainCell> = (0..size * size)
            .map(|i| TerrainCell::pack_raw(elevations[i], characters[i], macro_colors[i], scale_bits))
            .collect();
        let mips = build_mip_pyramid(level0, size, mip_tables);
        Terrain { size, mips, detail_tables: None, scale_bits, cache_token: next_cache_token() }
    }

    /// Build from an already packed level-0 plane using the grayscale
    /// structural fallback tables.
    pub fn from_packed_level0(size: usize, scale_bits: u8, cells: Vec<TerrainCell>) -> Self {
        Self::from_packed_level0_with_mip_tables(size, scale_bits, cells, &TerrainMipTables::grayscale())
    }

    /// Build from an already packed, postprocessed level-0 plane and the
    /// final palette-dependent mip tables. This is the oracle-accurate input
    /// shape: mip reduction never decomposes the cells into independent
    /// elevation/color/character planes.
    pub fn from_packed_level0_with_mip_tables(
        size: usize,
        scale_bits: u8,
        cells: Vec<TerrainCell>,
        mip_tables: &TerrainMipTables,
    ) -> Self {
        assert_eq!(cells.len(), size * size);
        let mips = build_mip_pyramid(cells, size, mip_tables);
        Terrain { size, mips, detail_tables: None, scale_bits, cache_token: next_cache_token() }
    }

    /// Legacy synthetic constructor for renderer unit tests: zero character
    /// bytes and the common scale-20 mission packing. Character zero still
    /// carries the current packing model's mission displacement lane; use
    /// raw `TerrainCell` values in tests that need displacement-free dwords.
    pub fn new(size: usize, heights: &[u8], colors: &[u8]) -> Self {
        let characters = vec![0u8; size * size];
        Self::from_oracle_maps(size, heights, colors, &characters, 20)
    }

    pub fn scale_bits(&self) -> u8 {
        self.scale_bits
    }

    /// Construction-unique cache invalidation token. Renderer expansion
    /// caches key on this value rather than backing-store addresses; hosts
    /// that mutate `mips` or `detail_tables` in place behind a shared
    /// reference must instead call
    /// `crate::voxel::invalidate_negative_mip_cache()`.
    pub fn cache_token(&self) -> u64 {
        self.cache_token
    }

    /// Sample the raw cell dword at integer cell coords (x, z) at a mip
    /// level, wrapping at the edges - the original terrain wraps horizontally.
    #[inline]
    pub fn sample(&self, x: i32, z: i32, mip: usize) -> u32 {
        self.sample_cell(x, z, mip).raw()
    }

    /// Sample the typed cell at integer cell coords (x, z) at a mip level.
    #[inline]
    pub fn sample_cell(&self, x: i32, z: i32, mip: usize) -> TerrainCell {
        let level_size = (self.size >> mip) as i32;
        let cells = &self.mips[mip];
        // Oracle terrain dimensions are powers of two. Two's-complement
        // masking is exactly `rem_euclid` for those sizes and avoids two
        // integer divisions in the raycaster's innermost sample loop; retain
        // the general Euclidean path for synthetic non-power-of-two tests.
        let power_of_two = level_size & (level_size - 1) == 0;
        let (xw, zw) = if power_of_two {
            (x & (level_size - 1), z & (level_size - 1))
        } else {
            (x.rem_euclid(level_size), z.rem_euclid(level_size))
        };
        cells[(zw * level_size + xw) as usize]
    }

    /// Height byte at full resolution, wrapped. Presentation/debug helper;
    /// physics should use the packed probe instead.
    #[inline]
    pub fn height_at(&self, x: i32, z: i32) -> u8 {
        self.sample_cell(x, z, 0).height_byte(self.scale_bits)
    }

    #[inline]
    pub fn character_at(&self, x: i32, z: i32) -> u8 {
        self.sample_cell(x, z, 0).character()
    }

    /// Bilinear heightfield probe in object-position units. Positions use
    /// 2^19 units per cell. The per-cell input is the packed dword with only
    /// byte 0 masked out; byte 1 therefore contributes its oracle numeric
    /// displacement. The final `>> 3` is part of the oracle reader.
    pub fn height_world(&self, x: i32, z: i32) -> i32 {
        let size = self.size as i32;
        let col = (x >> 19).rem_euclid(size);
        let row = (z >> 19).rem_euclid(size);
        let row2 = (row + 1).rem_euclid(size);
        let col2 = (col + 1).rem_euclid(size);
        let cell_h = |c: i32, r: i32| {
            self.mips[0][(r * size + c) as usize].fixed_point_height()
        };

        let fz = ((z & ((1 << 19) - 1)) << 12) as i32;
        let ha_col0 = oracle_lerp(cell_h(col, row), cell_h(col, row2), fz);
        let ha_col1 = oracle_lerp(cell_h(col2, row), cell_h(col2, row2), fz);
        let fx = ((x & ((1 << 19) - 1)) << 12) as i32;
        oracle_lerp(ha_col0, ha_col1, fx) >> 3
    }

    /// Direct nearest-cell reader in object-position units. Both oracle
    /// direct readers - the waypoint-stake sampler at 0x004b12e2 and the
    /// ground-contact sampler at 0x004507a5 - round to the nearest cell
    /// with a half-cell offset: cell = (pos + 0x40000) >> 19
    /// (position-units-spec §2.4/§2.6).
    pub fn direct_height_world(&self, x: i32, z: i32) -> i32 {
        let size = self.size as i32;
        let col = ((x.wrapping_add(1 << 18)) >> 19).rem_euclid(size);
        let row = ((z.wrapping_add(1 << 18)) >> 19).rem_euclid(size);
        self.sample_cell(col, row, 0).direct_height()
    }

    /// Apply the oracle post-pyramid terrain-shadow sweep to the fixed
    /// 256×256 mip. The oracle mutates that mip in place, so the same swept
    /// dwords are consumed by distant terrain rendering, object shadowing, and
    /// aircraft avoidance. Mission loading must pass the mission header's Sun
    /// Slope value; the sweep is data-dependent and cannot be represented by a
    /// constant lane correction.
    pub fn apply_oracle_shadow_pass(&mut self, sun_slope: i32) {
        let Some(level) = self.mips.iter().position(|level| level.len() == 256 * 256) else {
            return;
        };
        let swept = oracle_shadow_sweep_cells(&self.mips[level], sun_slope);
        self.mips[level].copy_from_slice(&swept);
        // In-place mip mutation invalidates every computational expansion
        // cache keyed on this terrain's construction token.
        self.cache_token = next_cache_token();
    }

    /// Coarse aircraft terrain-avoidance probe in object-position units.
    /// The oracle HELO/WING decision chain samples mip level 2 (four-by-four
    /// level-0 cells) after rounding by half a coarse cell: x/z byte offsets
    /// are `(pos + 0x100000) >> 0x13` and `>> 0x0b`, equivalent to nearest
    /// level-2 cell indices at 2^21 world units per cell. Unlike rendering,
    /// this probe is physics-relevant because the avoidance writer consumes
    /// the sampled excess directly. Mission terrain applies the oracle shadow
    /// sweep before use, so byte lane 1 contributes shadow data rather than
    /// the original character lane.
    pub fn avoidance_height_world(&self, x: i32, z: i32) -> i32 {
        let level = 2;
        let size = (self.size >> level) as i32;
        let col = ((x.wrapping_add(1 << 20)) >> 21).rem_euclid(size);
        let row = ((z.wrapping_add(1 << 20)) >> 21).rem_euclid(size);
        self.sample_cell(col, row, level).direct_height()
    }

    /// Level-0 probe for flight/contact logic. Coarse mips are renderer data
    /// and are never valid physics planes.
    pub fn probe_world(&self, x: i32, z: i32) -> TerrainProbe {
        let size = self.size as i32;
        let col = (x >> 19).rem_euclid(size);
        let row = (z >> 19).rem_euclid(size);
        let cell = self.sample_cell(col, row, 0);
        TerrainProbe {
            cell,
            direct_height: cell.direct_height(),
            bilinear_height: self.height_world(x, z),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dword_packs_oracle_lanes() {
        let cell = TerrainCell::pack(0x81, 0x23, 0x97, 20);
        // Character 0x23 selects the mission-table displacement lane 0xa3 in
        // the packing model; unlike the pre-displacement prototype, packing is
        // not just `height << scale | type << 8 | color`.
        assert_eq!(cell.raw(), 0x08b3_2397);
        assert_eq!(cell.macro_color(), 0x97);
        assert_eq!(cell.character(), 0x23);
        assert_eq!(cell.height_byte(20), 0x8b);
    }

    #[test]
    fn direct_height_has_type_contribution_and_color_independence() {
        // Exercise the oracle reader on a controlled packed dword. This test
        // is deliberately independent of the character-displacement packing
        // approximation above.
        let a = TerrainCell((1 << 20) | (3 << TYPE_SHIFT) | 200);
        let b = TerrainCell((1 << 20) | (3 << TYPE_SHIFT) | 7);
        assert_eq!(a.direct_height(), 0x20000 + 3 * 0x20);
        assert_eq!(a.direct_height(), b.direct_height());
    }

    #[test]
    fn avoidance_probe_uses_post_shadow_sweep_lane_one() {
        let mut cells = vec![TerrainCell(0); 256 * 256];
        cells[0] = TerrainCell(0x0100_0077);
        let swept = oracle_shadow_sweep_cells(&cells, 1);
        assert_eq!(swept[0].raw() & 0xff00, 0, "illuminated peak lane is clear");
        assert_eq!((swept[1].raw() >> 8) & 0xff, 15, "decayed shadow reaches lane one");

        let mut terrain = Terrain {
            size: 1024,
            mips: vec![Vec::new(), Vec::new(), cells],
            detail_tables: None,
            scale_bits: 20,
            cache_token: next_cache_token(),
        };
        terrain.apply_oracle_shadow_pass(1);
        let peak_height = terrain.avoidance_height_world(-0x10_0000, -0x10_0000);
        let shadow_height = terrain.avoidance_height_world(0x10_0000, -0x10_0000);
        assert_eq!(peak_height, 0x20_0000);
        assert_eq!(shadow_height, 15 * 0x20);
    }

    #[test]
    fn mip_pyramid_halves_each_level() {
        let heights = vec![100u8; 64];
        let colors = vec![7u8; 64];
        let t = Terrain::new(8, &heights, &colors);
        assert_eq!(t.mips[0].len(), 64);
        assert_eq!(t.mips[1].len(), 16);
        assert_eq!(t.mips.len(), 3, "oracle generation continues to size two when dimensions permit");
        assert_eq!(t.mips[1][0].height_byte(20), 100, "raw map lanes stay pre-displacement; FUN_004557f0 owns character detail");
    }

    #[test]
    fn mip_height_uses_max_not_average() {
        let mut heights = vec![10u8; 64];
        heights[0] = 100;
        let colors = vec![7u8; 64];
        let t = Terrain::new(8, &heights, &colors);
        assert_eq!(t.mips[1][0].height_byte(20), 100);
    }

    #[test]
    fn avoidance_probe_uses_level2_half_coarse_cell_rounding() {
        let size = 8usize;
        let cells = vec![TerrainCell(10 << 20); size * size];
        let mut terrain = Terrain::from_packed_level0_with_mip_tables(
            size,
            20,
            cells,
            &subtraction_mip_tables(),
        );
        terrain.mips[2][0] = TerrainCell(100 << 20);
        terrain.mips[2][1] = TerrainCell(10 << 20);
        assert_eq!(terrain.avoidance_height_world(0, 0), (100i32 << 12).wrapping_mul(0x20));
        assert_eq!(terrain.avoidance_height_world(0x0f_ffff, 0), (100i32 << 12).wrapping_mul(0x20));
        assert_eq!(terrain.avoidance_height_world(0x10_0000, 0), (10i32 << 12).wrapping_mul(0x20));
    }

    fn subtraction_mip_tables() -> TerrainMipTables {
        let mut blend = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for destination in 0..256usize {
                blend[(source << 8) | destination] = (source as u8).wrapping_sub(destination as u8);
            }
        }
        let mut secondary = vec![0u8; 64 * 256];
        for index in 0..256usize {
            secondary[(0x20 << 8) | index] = index as u8;
        }
        TerrainMipTables::new(blend, secondary)
    }

    #[test]
    fn character_detail_preprocessing_matches_oracle_byte_paths() {
        let mut primary = vec![0u8; 64 * 256];
        primary[(0x21 << 8) | 0x30] = 0x40;
        let mut blend = vec![0u8; 256 * 256];
        blend[(0x07 << 8) | 0x40] = 0x58;
        let mut displacement = vec![0u32; 256];
        displacement[4] = 0x0000_2107;
        displacement[5] = 0x0000_8099;
        let mut cells = vec![
            TerrainCell(0x1234_0430),
            TerrainCell(0x1234_0530),
        ];

        apply_oracle_character_detail_preprocessing(&mut cells, &mut displacement, &primary, &blend);

        assert_eq!(cells[0].raw(), 0x1234_0458, "positive detail byte shades then blends the color");
        assert_eq!(cells[1].raw(), 0x1234_0599, "bit-seven detail byte uses the post-add low byte directly");
        assert_eq!(displacement[4], 0);
        assert_eq!(displacement[5], 0);
    }

    #[test]
    fn mip_height_maximum_uses_aligned_three_by_three_packed_neighborhood() {
        let size = 8usize;
        let mut cells = vec![TerrainCell(10 << 20); size * size];
        // (2,0) is inside the oracle's aligned 3×3 comparison neighborhood
        // but outside the smaller 2×2 color footprint/prototype reduction.
        cells[2] = TerrainCell(100 << 20);
        let terrain = Terrain::from_packed_level0_with_mip_tables(
            size,
            20,
            cells,
            &subtraction_mip_tables(),
        );
        assert_eq!(terrain.mips[1][0].height_byte(20), 100);
    }

    #[test]
    fn mip_color_uses_nested_palette_pair_chain_and_maximum_dword() {
        let size = 8usize;
        let base = 10u32 << 20;
        let mut cells = vec![TerrainCell(base); size * size];
        let set = |cells: &mut Vec<TerrainCell>, x, z, color: u8, raw_height: u32, character: u8| {
            cells[z * size + x] = TerrainCell((raw_height << 20) | ((character as u32) << TYPE_SHIFT) | color as u32);
        };
        // Upper-left aligned footprint colors c00,c01,c10,c11. With the
        // subtraction table the oracle chain is:
        // p0=5-3=2, p1=20-1=19, p2=19-2=17, mixed=17-4=13.
        set(&mut cells, 0, 0, 3, 10, 0);
        set(&mut cells, 1, 0, 5, 10, 0);
        set(&mut cells, 0, 1, 1, 10, 0);
        set(&mut cells, 1, 1, 20, 10, 0);
        // The maximum packed dword is outside the color footprint at (2,2),
        // proving that its low byte enters only as cm while its upper 24 bits
        // supply the output height/type lanes.
        set(&mut cells, 2, 2, 4, 100, 0x55);
        let terrain = Terrain::from_packed_level0_with_mip_tables(
            size,
            20,
            cells,
            &subtraction_mip_tables(),
        );
        let out = terrain.mips[1][0];
        assert_eq!(out.macro_color(), 13);
        assert_eq!(out.raw() & WITHOUT_COLOR_MASK, (100u32 << 20) | ((0x55u32) << TYPE_SHIFT));
    }

    #[test]
    fn mip_color_passes_through_secondary_shade_row_for_later_passes() {
        let size = 8usize;
        let mut tables = subtraction_mip_tables();
        let mut secondary = (*tables.secondary_shade_table).clone();
        for index in 0..256usize {
            secondary[(0x22 << 8) | index] = 0xab;
        }
        tables.secondary_shade_table = std::sync::Arc::new(secondary);
        let cells = vec![TerrainCell(10 << 20); size * size];
        let terrain = Terrain::from_packed_level0_with_mip_tables(size, 20, cells, &tables);
        assert_eq!(terrain.mips[2][0].macro_color(), 0xab, "generation pass one consumes row 0x22");
    }

    #[test]
    fn sampling_wraps() {
        let heights = vec![1u8; 16];
        let colors = vec![0u8; 16];
        let t = Terrain::new(4, &heights, &colors);
        assert_eq!(t.sample(4, 0, 0), t.sample(0, 0, 0));
        assert_eq!(t.sample(-1, 0, 0), t.sample(3, 0, 0));
    }

    #[test]
    fn flat_world_height_matches_direct_height() {
        let heights = vec![2u8; 16];
        let colors = vec![0u8; 16];
        let characters = vec![3u8; 16];
        let t = Terrain::from_oracle_maps(4, &heights, &colors, &characters, 20);
        let x = (1 << 19) + 17;
        let z = (1 << 19) + 31;
        assert_eq!(t.height_world(x, z), t.direct_height_world(x, z));
    }
}
