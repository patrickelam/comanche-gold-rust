use crate::terrain::{Terrain, TerrainDetailTables};

type CacheOp = (usize, usize, usize);

/// Byte-proven expansion order of builder 0x42ab70 (16×16 cache entries).
/// Tuple fields are byte offsets `(first operand, second operand, target)`
/// in the oracle cache block; one dword entry is four bytes and one row is
/// 0x400 bytes.
const CACHE16_OPS: &[CacheOp] = &[
    (0x0,0x3c00,0x2000), (0x2000,0x0,0x1000), (0x2000,0x3c00,0x3000),
    (0x3c3c,0x3c,0x203c), (0x3c,0x203c,0x103c), (0x3c3c,0x203c,0x303c),
    (0x0,0x3c,0x20), (0x20,0x0,0x10), (0x20,0x3c,0x30),
    (0x103c,0x1000,0x1020), (0x1000,0x1020,0x1010), (0x103c,0x1020,0x1030),
    (0x2000,0x203c,0x2020), (0x2020,0x2000,0x2010), (0x2020,0x203c,0x2030),
    (0x303c,0x3000,0x3020), (0x3000,0x3020,0x3010), (0x303c,0x3020,0x3030),
    (0x3c3c,0x3c00,0x3c20), (0x3c00,0x3c20,0x3c10), (0x3c3c,0x3c20,0x3c30),
    (0x1000,0x0,0x800), (0x1000,0x2000,0x1800), (0x2000,0x3000,0x2800),
    (0x3000,0x3c00,0x3800), (0x800,0x0,0x400), (0x1000,0x800,0xc00),
    (0x1000,0x1800,0x1400), (0x2000,0x1800,0x1c00), (0x2000,0x2800,0x2400),
    (0x2800,0x3000,0x2c00), (0x3800,0x3000,0x3400),
    (0x3c,0x103c,0x83c), (0x203c,0x103c,0x183c), (0x303c,0x203c,0x283c),
    (0x3c3c,0x303c,0x383c), (0x3c,0x83c,0x43c), (0x83c,0x103c,0xc3c),
    (0x183c,0x103c,0x143c), (0x183c,0x203c,0x1c3c), (0x283c,0x203c,0x243c),
    (0x303c,0x283c,0x2c3c), (0x303c,0x383c,0x343c),
    (0x1020,0x20,0x820), (0x1020,0x2020,0x1820), (0x2020,0x3020,0x2820),
    (0x3020,0x3c20,0x3820), (0x820,0x20,0x420), (0x1020,0x820,0xc20),
    (0x1020,0x1820,0x1420), (0x2020,0x1820,0x1c20), (0x2020,0x2820,0x2420),
    (0x2820,0x3020,0x2c20), (0x3820,0x3020,0x3420),
    (0x30,0x1030,0x830), (0x2030,0x1030,0x1830), (0x3030,0x2030,0x2830),
    (0x3c30,0x3030,0x3830), (0x30,0x830,0x430), (0x830,0x1030,0xc30),
    (0x1830,0x1030,0x1430), (0x1830,0x2030,0x1c30), (0x2830,0x2030,0x2430),
    (0x3030,0x2830,0x2c30), (0x3030,0x3830,0x3430),
    (0x1010,0x10,0x810), (0x1010,0x2010,0x1810), (0x2010,0x3010,0x2810),
    (0x3010,0x3c10,0x3810), (0x810,0x10,0x410), (0x1010,0x810,0xc10),
    (0x1010,0x1810,0x1410), (0x2010,0x1810,0x1c10), (0x2010,0x2810,0x2410),
    (0x2810,0x3010,0x2c10), (0x3810,0x3010,0x3410),
];

/// Byte-proven expansion order of builder 0x42bd90 (4×4 cache entries).
const CACHE4_OPS: &[CacheOp] = &[
    (0x0,0xc00,0x800), (0x800,0x0,0x400), (0x800,0xc00,0xc00),
    (0xc0c,0xc,0x80c), (0xc,0x80c,0x40c), (0xc0c,0x80c,0xc0c),
    (0x0,0xc,0x8), (0x8,0x0,0x4), (0x8,0xc,0xc),
    (0x40c,0x400,0x408), (0x400,0x408,0x404), (0x40c,0x408,0x40c),
    (0x800,0x80c,0x808), (0x808,0x800,0x804), (0x808,0x80c,0x80c),
    (0xc0c,0xc00,0xc08), (0xc00,0xc08,0xc04), (0xc0c,0xc08,0xc0c),
];

/// Byte-proven expansion order of builder 0x42c2d0 (2×2 cache entries).
const CACHE2_OPS: &[CacheOp] = &[
    (0x4,0x404,0x404), (0x400,0x0,0x400),
    (0x0,0x4,0x4), (0x404,0x400,0x404),
];

const CACHE16_ODD_ROW_OPS: &[CacheOp] = &[
    (0x0,0x10,0x8), (0x10,0x20,0x18), (0x30,0x20,0x28), (0x3c,0x30,0x38),
    (0x0,0x8,0x4), (0x10,0x8,0xc), (0x10,0x18,0x14), (0x20,0x18,0x1c),
    (0x20,0x28,0x24), (0x30,0x28,0x2c), (0x30,0x38,0x34),
];

const CACHE16_EVEN_ROW_OPS: &[CacheOp] = &[
    (0x0,0x10,0x8), (0x20,0x10,0x18), (0x20,0x30,0x28), (0x30,0x3c,0x38),
    (0x8,0x0,0x4), (0x8,0x10,0xc), (0x18,0x10,0x14), (0x18,0x20,0x1c),
    (0x28,0x20,0x24), (0x28,0x30,0x2c), (0x38,0x30,0x34),
];

#[inline]
fn cache_index(byte_offset: usize, lattice_size: usize) -> usize {
    // Oracle byte offsets use row stride 0x400 and dword stride 4. Only the
    // active n×n lattice is behaviorally reachable, so compact those sparse
    // offsets row-major instead of materializing the oracle's 4KiB sparse row
    // aperture. The transformation is a pure address relayout.
    (byte_offset >> 10) * lattice_size + ((byte_offset >> 2) & 255)
}

/// Key fields are `(invalidation epoch, terrain cache token, cell_x, cell_z,
/// hash, expansion size)`. The terrain token is construction-unique, so
/// allocator reuse after a mission reload can never resurrect stale blocks
/// even though entries now persist across frames.
type NegativeMipCacheKey = (u64, u64, i32, i32, u8, usize);
type NegativeMipGrid = [u32; 256];

/// One expansion-cache slot. Beyond the key and compact lattice - stored at
/// its exact n² length, since the 4×4/2×2 expansions touch only their first
/// entries - the entry memoizes construction-time invariants of the oracle
/// detail-application chain: the first corner's character byte (a pure
/// function of the keyed cell) and the most recent post-detail sample
/// result, indexed by lattice position. Detail application is a pure
/// function of the lattice value, the keyed character, the lattice index,
/// and the keyed tables, so both memos are exact.
type NegativeMipCacheEntry = (NegativeMipCacheKey, Box<[u32]>, usize, usize, u32);

/// Direct-mapped cache slots per worker thread. Entries are boxed and
/// lazily allocated, so the resident memory cost tracks the live working
/// set rather than the slot count.
const NEGATIVE_MIP_CACHE_SLOTS: usize = 131072;

static NEGATIVE_MIP_CACHE_HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static NEGATIVE_MIP_CACHE_MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static NEGATIVE_MIP_CACHE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Diagnostic counters for renderer profiling builds.
pub fn negative_mip_cache_stats() -> (usize, usize) {
    (
        NEGATIVE_MIP_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed),
        NEGATIVE_MIP_CACHE_MISSES.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Reset the diagnostic counters used by renderer profiling builds.
pub fn reset_negative_mip_cache_stats() {
    NEGATIVE_MIP_CACHE_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    NEGATIVE_MIP_CACHE_MISSES.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Invalidate every negative-mip expansion cache entry process-wide.
///
/// Entries persist across frames: an expansion is a pure function of the
/// keyed terrain (identified by its construction-unique `cache_token`),
/// the detail tables, and the lattice coordinates, none of which mutates
/// during normal rendering. Hosts that mutate terrain backing stores or
/// detail tables in place behind a shared reference - outside the
/// token-refreshing mutation passes on `Terrain` - must call this once
/// after the mutation, before the next frame renders.
pub fn invalidate_negative_mip_cache() {
    NEGATIVE_MIP_CACHE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// Purely computational negative-mip expansion cache. Entries are keyed
    /// by every input that participates in block construction; the fractional
    /// lattice coordinate is deliberately excluded because it selects the
    /// already-expanded sample rather than changing the expansion. Workers
    /// are persistent and entries persist across frames: the keyed terrain
    /// cache token is construction-unique, so neither allocator reuse nor a
    /// mission reload can collide with a live entry, and controlled terrain
    /// mutation passes refresh the token. Hosts performing uncontrolled
    /// in-place mutation must use `invalidate_negative_mip_cache`.
    static NEGATIVE_MIP_CACHE: std::cell::RefCell<Vec<Option<Box<NegativeMipCacheEntry>>>> =
        std::cell::RefCell::new(std::iter::repeat_with(|| None).take(NEGATIVE_MIP_CACHE_SLOTS).collect());
}

#[inline]
pub(crate) fn negative_mip_position_params(
    x: i64,
    z: i64,
    lattice_size: usize,
) -> (u32, u8, i32, i32) {
    let x_u32 = x as u32;
    let z_u32 = z as u32;
    let (rotation, hash) = match lattice_size {
        // Builder 0042ab70 rotates both original coordinates back out of the
        // sampler's ROL-14 form, then executes `rol ebx,6` / `rol edx,6`.
        // BL (x) is written only to the separate cache-tag bytes at
        // [esi+0x40000..]; every data seed and interpolation midpoint instead
        // executes `mov ah,dl`. Unlike the 4x4/2x2 builders there is no x/z
        // xor in the 16x16 data hash: byte one is z ROL 6.
        16 => (14, z_u32.rotate_left(6) as u8),
        4 => {
            let x_hash = x_u32.rotate_left(4) as u8;
            let z_hash = (z_u32.rotate_left(4) as u8).rotate_left(4);
            (12, z_hash ^ x_hash)
        }
        2 => {
            let x_hash = x_u32.rotate_left(3) as u8;
            let z_hash = (z_u32.rotate_left(3) as u8).rotate_left(3);
            (11, z_hash ^ x_hash)
        }
        _ => unreachable!(),
    };
    (rotation, hash, (x_u32 >> 22) as i32, (z_u32 >> 22) as i32)
}

/// The oracle cache interpolator's packed-dword halving operation. Color is
/// not arithmetic: after the packed sum is halved, the original first color
/// byte and the second operand's recovered color byte index the 64KiB palette
/// pair blend table. Byte one is always overwritten with the cache block's
/// position-hash byte.
#[inline]
pub(crate) fn cache_packed_half(
    first: u32,
    second: u32,
    hash: u8,
    blend_table: &[u8],
) -> u32 {
    let first_low_byte = first as u8;
    let summed = first.wrapping_add(second);
    let second_low_byte = (summed as u8).wrapping_sub(first_low_byte);
    let with_second_low = (summed & !u32::from(u8::MAX)) | second_low_byte as u32;
    let halved_sum = with_second_low >> 1;
    let color = blend_table[((second_low_byte as usize) << 8) | first_low_byte as usize];
    (halved_sum & !u32::from(u16::MAX)) | ((hash as u32) << 8) | color as u32
}

/// Apply one detail-table entry exactly as the three cache builders do.
/// The high half of the cache dword survives the `xor ax,ax`; the detail
/// dword is then added as a full dword, byte one is restored from the cache
/// entry, and positive post-add shader bytes take the primary-shade then
/// nonzero-color blend path. Tables are indexed by packed low bytes exactly
/// like the oracle's aligned-table high-word register trick.
#[inline]
pub(crate) fn cache_apply_detail(
    cell: u32,
    entry: u32,
    primary_shade_table: &[u8],
    blend_table: &[u8],
) -> u32 {
    let original_low_byte = cell as u8;
    let post_add = (cell & !u32::from(u16::MAX)).wrapping_add(entry);
    let post_low_byte = post_add as u8;
    let post_byte1 = (post_add >> 8) as u8;
    let high_half_and_low_byte = !u32::from(u16::MAX) | u32::from(u8::MAX);
    let mut result = (post_add & high_half_and_low_byte) | (((cell >> 8) as u8 as u32) << 8);
    if post_byte1 & (1 << 7) == 0 {
        // `mov dx,ax` copies the cache entry's original low bytes before the
        // add, but the later `xchg ah,dh` writes the post-add shader byte
        // into dh. The aligned primary table is therefore indexed exactly as
        // row post-byte1, column original color.
        let shaded =
            primary_shade_table[((post_byte1 as usize) << 8) | original_low_byte as usize];
        let color = if post_low_byte == 0 {
            shaded
        } else {
            blend_table[((post_low_byte as usize) << 8) | shaded as usize]
        };
        result = (result & !u32::from(u8::MAX)) | color as u32;
    }
    result
}

/// Byte-exact oracle negative-mip cache-block expansion. The three active
/// builders are selected through the signed-index jump table ending at
/// 0x429807: states -5/-4 use the 16×16 expansion, -3/-2 use 4×4, and -1
/// uses 2×2. The returned compact row-major lattice contains every sampleable
/// subcell after detail application. `hash` and the wrapped cell coordinates
/// are precisely the construction inputs; the fractional sample coordinate is
/// not.
fn oracle_cache_block_expansion(
    terrain: &Terrain,
    detail: &TerrainDetailTables,
    hash: u8,
    cell_x: i32,
    cell_z: i32,
    lattice_size: usize,
) -> (NegativeMipGrid, usize) {
    let corner_x0 = terrain.sample(cell_x, cell_z, 0);
    let corner_x1 = terrain.sample(cell_x + 1, cell_z, 0);
    let character = ((corner_x0 >> 8) & u8::MAX as u32) as usize;
    // Each corner subtracts the final detail entry selected by that corner's
    // own character byte. The later detail re-add uses a different byte: the
    // first corner's character, which the builder preserves in dh and shifts
    // into the intermediate detail-table row.
    let seed = |corner: u32| {
        let high_half_and_low_byte = !u32::from(u16::MAX) | u32::from(u8::MAX);
        let corner_character = ((corner >> 8) & u8::MAX as u32) as usize;
        let subtracted = corner.wrapping_sub(detail.final_zeroed[corner_character]);
        (subtracted & high_half_and_low_byte) | ((hash as u32) << 8)
    };
    let corner_x0_seed = seed(corner_x0);
    let corner_x1_seed = seed(corner_x1);

    // Cache rows are 0x400 bytes apart in the oracle's interleaved byte
    // lattice even for the 2x2/4x4 expansions. The local simulation keeps
    // the sparse 256-dword row stride rather than compacting rows, because
    // all byte-proven offsets below are oracle memory offsets.
    let mut grid = [0u32; 256];
    let edge = lattice_size - 1;
    grid[0] = corner_x0_seed;
    grid[cache_index(edge * 1024, lattice_size)] = corner_x0_seed;
    grid[cache_index(edge * 4, lattice_size)] = corner_x1_seed;
    grid[cache_index(edge * 1024 + edge * 4, lattice_size)] = corner_x1_seed;

    let blend = detail.blend_table.as_slice();
    let run_op = |grid: &mut NegativeMipGrid, op: CacheOp| {
        let (first_offset, second_offset, target_offset) = op;
        grid[cache_index(target_offset, lattice_size)] = cache_packed_half(
            grid[cache_index(first_offset, lattice_size)],
            grid[cache_index(second_offset, lattice_size)],
            hash,
            blend,
        );
    };
    match lattice_size {
        16 => {
            for &op in CACHE16_OPS {
                run_op(&mut grid, op);
            }
            // The oracle loop starts at row 15 and decrements one row per
            // pass. Odd rows use the forward midpoint order; even rows use
            // the reversed order. Row zero is included before ebp goes
            // negative.
            for row in (0..16).rev() {
                let row_ops = if row & 1 != 0 {
                    CACHE16_ODD_ROW_OPS
                } else {
                    CACHE16_EVEN_ROW_OPS
                };
                for &(first_offset, second_offset, target_offset) in row_ops {
                    run_op(
                        &mut grid,
                        (
                            row * 1024 + first_offset,
                            row * 1024 + second_offset,
                            row * 1024 + target_offset,
                        ),
                    );
                }
            }
        }
        4 => {
            for &op in CACHE4_OPS {
                run_op(&mut grid, op);
            }
        }
        2 => {
            for &op in CACHE2_OPS {
                run_op(&mut grid, op);
            }
        }
        _ => unreachable!(),
    }

    // The oracle applies the detail sweep to every lattice cell after the
    // midpoint ops. That sweep is a pure per-cell function of the pre-detail
    // value and the cell's own detail-table entry: no cell reads another
    // cell's post-detail bytes. Deferring it to the sample site therefore
    // cannot change any sampled value, while the expansion - whose cost is
    // paid once per cache miss - drops the entire n² sweep.
    let _ = blend;

    (grid, character)
}

/// Detail-table entry selection shared by the cached and uncached sample
/// paths. `character` is the first corner's character byte, which the oracle
/// builder preserves across the whole block construction.
#[inline]
fn negative_mip_apply_detail(
    detail: &TerrainDetailTables,
    pre_detail: u32,
    character: usize,
    sample_index: usize,
    lattice_size: usize,
) -> u32 {
    let level = match lattice_size {
        16 => &detail.level16,
        4 => &detail.level4,
        2 => &detail.level2,
        _ => unreachable!(),
    };
    let entry = level[character * lattice_size * lattice_size + sample_index];
    cache_apply_detail(
        pre_detail,
        entry,
        detail.primary_shade_table.as_slice(),
        detail.blend_table.as_slice(),
    )
}

/// Uncached oracle negative-mip cache-block sample, retained as the direct
/// expansion/reference path for validation.
#[cfg(test)]
pub(crate) fn oracle_cache_block_sample(
    terrain: &Terrain,
    detail: &TerrainDetailTables,
    x: i64,
    z: i64,
    lattice_size: usize,
) -> u32 {
    let (rotation, hash, cell_x, cell_z) =
        negative_mip_position_params(x, z, lattice_size);
    let (grid, character) =
        oracle_cache_block_expansion(terrain, detail, hash, cell_x, cell_z, lattice_size);
    let lattice_x = ((x as u32).rotate_left(rotation) & 255) as usize;
    let lattice_z = ((z as u32).rotate_left(rotation) & 255) as usize;
    let sample_x = lattice_x & (lattice_size - 1);
    let sample_z = lattice_z & (lattice_size - 1);
    let sample_index = sample_z * lattice_size + sample_x;
    negative_mip_apply_detail(
        detail,
        grid[sample_index],
        character,
        sample_index,
        lattice_size,
    )
}

/// Cached expansion sample. The cache cannot affect ordering or arithmetic:
/// an expansion is a pure function of the terrain cells, detail-zeroing and
/// blend tables, `hash`, `cell_x`, `cell_z`, and `n`. The key therefore uses
/// backing-storage addresses rather than the `Terrain` struct address alone;
/// allocator reuse after a mission reload must not resurrect stale blocks.
/// Hits reuse the exact compact lattice bytes that the uncached expansion
/// would recompute.
/// Cached-expansion sample core, with the thread-local cache store passed
/// in. Callers that sample many times in one independent work item (one
/// terrain column) hoist the thread-local borrow out of the sample loop;
/// the cache is purely computational, so the access pattern cannot affect
/// results.
#[inline]
fn oracle_cache_block_sample_in(
    cache: &mut [Option<Box<NegativeMipCacheEntry>>],
    terrain: &Terrain,
    detail: &TerrainDetailTables,
    x: i64,
    z: i64,
    lattice_size: usize,
) -> u32 {
    let (rotation, hash, cell_x, cell_z) =
        negative_mip_position_params(x, z, lattice_size);
    let lattice_x = ((x as u32).rotate_left(rotation) & 255) as usize;
    let lattice_z = ((z as u32).rotate_left(rotation) & 255) as usize;
    let sample_x = lattice_x & (lattice_size - 1);
    let sample_z = lattice_z & (lattice_size - 1);
    let sample_index = sample_z * lattice_size + sample_x;
    let slot = ((cell_x as usize)
        .wrapping_mul(0x9e37_79b9)
        ^ (cell_z as usize).wrapping_mul(0x85eb_ca6b)
        ^ (hash as usize).wrapping_mul(0xc2b2_ae35)
        ^ lattice_size.wrapping_mul(0x27d4_eb2f)) & (NEGATIVE_MIP_CACHE_SLOTS - 1);
    // Fast entry-validity probe before the full key compare: the variable
    // lattice coordinates and expansion size are the fields that differ
    // between neighboring blocks, so most collision/stale slots reject on
    // the first three comparisons.
    let probe_hit = cache[slot].as_ref().is_some_and(|entry| {
        entry.0.2 == cell_x && entry.0.3 == cell_z && entry.0.4 == hash && entry.0.5 == lattice_size
    });
    if probe_hit {
        let key = (
            NEGATIVE_MIP_CACHE_EPOCH.load(std::sync::atomic::Ordering::Relaxed),
            terrain.cache_token(),
            cell_x,
            cell_z,
            hash,
            lattice_size,
        );
        let full_hit = cache[slot].as_ref().is_some_and(|entry| entry.0 == key);
        if full_hit {
            NEGATIVE_MIP_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let entry = cache[slot].as_mut().expect("probed entry present");
            // Same-lattice-subcell repeat: the post-detail byte is a pure
            // function of keyed state plus the lattice index, so the memo
            // replay is exact.
            if entry.3 == sample_index {
                return entry.4;
            }
            let pre_detail = entry.1[sample_index];
            let character = entry.2;
            let result = negative_mip_apply_detail(
                detail,
                pre_detail,
                character,
                sample_index,
                lattice_size,
            );
            entry.3 = sample_index;
            entry.4 = result;
            return result;
        }
    }
    NEGATIVE_MIP_CACHE_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let key = (
        NEGATIVE_MIP_CACHE_EPOCH.load(std::sync::atomic::Ordering::Relaxed),
        terrain.cache_token(),
        cell_x,
        cell_z,
        hash,
        lattice_size,
    );
    let (grid, character) = oracle_cache_block_expansion(
        terrain,
        detail,
        hash,
        cell_x,
        cell_z,
        lattice_size,
    );
    let pre_detail = grid[sample_index];
    let result = negative_mip_apply_detail(
        detail,
        pre_detail,
        character,
        sample_index,
        lattice_size,
    );
    // The compact lattice is row-major lattice_size²; entries past that are
    // never sampled, so only the live prefix is retained.
    cache[slot] = Some(Box::new((
        key,
        grid[..lattice_size * lattice_size].to_vec().into_boxed_slice(),
        character,
        sample_index,
        result,
    )));
    result
}

pub(crate) fn oracle_cache_block_sample_cached(
    terrain: &Terrain,
    detail: &TerrainDetailTables,
    x: i64,
    z: i64,
    lattice_size: usize,
) -> u32 {
    NEGATIVE_MIP_CACHE.with(|cache_cell| {
        let mut cache = cache_cell.borrow_mut();
        oracle_cache_block_sample_in(&mut cache, terrain, detail, x, z, lattice_size)
    })
}

/// Structural fallback used by synthetic terrain without the mission detail
/// atlas tables. This is the original continuous bilinear approximation; it
/// is intentionally not used for oracle missions once the cache tables are
/// attached.
fn oracle_negative_mip_sample_fallback(terrain: &Terrain, x: i64, z: i64) -> u32 {
    #[inline]
    fn lerp(left: i32, right: i32, fraction: i32) -> i32 {
        let delta = left.wrapping_sub(right) as i64;
        let scaled_delta = (delta.wrapping_mul(fraction as i64) >> 32) as i32;
        left.wrapping_sub(scaled_delta.wrapping_mul(2))
    }

    let origin_x = x >> 3;
    let origin_z = z >> 3;
    let size = terrain.size as i64;
    let cell_col = (origin_x >> 19).rem_euclid(size) as i32;
    let cell_row = (origin_z >> 19).rem_euclid(size) as i32;
    let next_col = ((cell_col as i64 + 1).rem_euclid(size)) as i32;
    let next_row = ((cell_row as i64 + 1).rem_euclid(size)) as i32;
    let mip0 = &terrain.mips[0];
    let mip_side = terrain.size as i32;
    let cell_at = |c: i32, r: i32| mip0[(r * mip_side + c) as usize];
    let height_col_row = cell_at(cell_col, cell_row).fixed_point_height();
    let height_col_next_row = cell_at(cell_col, next_row).fixed_point_height();
    let height_next_col_row = cell_at(next_col, cell_row).fixed_point_height();
    let height_next_col_next_row = cell_at(next_col, next_row).fixed_point_height();
    let fraction_z = ((origin_z & 524_287) << 12) as i32;
    let height_z0 = lerp(height_col_row, height_col_next_row, fraction_z);
    let height_z1 = lerp(height_next_col_row, height_next_col_next_row, fraction_z);
    let fraction_x = ((origin_x & 524_287) << 12) as i32;
    let height = lerp(height_z0, height_z1, fraction_x);
    ((height as u32) & crate::terrain::WITHOUT_COLOR_MASK)
        | cell_at(cell_col, cell_row).macro_color() as u32
}

#[inline]
pub(crate) fn negative_mip_cache_size(mip: i32) -> usize {
    match mip {
        -5 | -4 => 16,
        -3 | -2 => 4,
        -1 => 2,
        _ => 16,
    }
}

pub(crate) fn oracle_negative_mip_sample(terrain: &Terrain, x: i64, z: i64, mip: i32) -> u32 {
    let Some(detail) = terrain.detail_tables.as_ref() else {
        return oracle_negative_mip_sample_fallback(terrain, x, z);
    };
    let lattice_size = negative_mip_cache_size(mip);
    let lattice_entries = lattice_size * lattice_size;
    let level_len = match lattice_size {
        16 => detail.level16.len(),
        4 => detail.level4.len(),
        2 => detail.level2.len(),
        _ => unreachable!(),
    };
    if detail.final_zeroed.len() < 256 || level_len < 256 * lattice_entries {
        return oracle_negative_mip_sample_fallback(terrain, x, z);
    }
    oracle_cache_block_sample_cached(terrain, detail, x, z, lattice_size)
}
