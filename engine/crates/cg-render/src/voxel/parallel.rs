/// Execute an index-space partition whose elements are mathematically
/// disjoint. Striding the partition keeps adjacent screen columns/rows (with
/// their smoothly varying march costs) spread across workers. Every element
/// is still computed exactly once and no element reads another element's
/// output, so scheduling cannot affect the framebuffer result.
pub(crate) fn parallel_independent(extent: usize, parallel: bool, work: impl Fn(usize) + Sync) {
    crate::parallel::parallel_independent(extent, parallel, work);
}

/// Chunked variant of the disjoint index-space partition. Workers receive
/// contiguous runs of `chunk` indices strided by `workers * chunk`, keeping
/// screen-adjacent columns - whose world-space march samples overlap
/// heavily - on the same worker so the per-worker expansion cache can reuse
/// them, while round-robin chunks still spread smoothly varying costs across
/// workers. Element coverage is identical to the single-stride partition, so
/// output cannot change.
pub(crate) fn parallel_independent_chunked(
    extent: usize,
    parallel: bool,
    chunk: usize,
    work: impl Fn(usize) + Sync,
) {
    crate::parallel::parallel_independent_chunked(extent, parallel, chunk, work);
}

/// Fill a byte buffer through the same disjoint worker partition used by the
/// render passes. Each worker owns a contiguous non-overlapping span; ordering
/// is irrelevant because every byte receives the same value.
pub(crate) fn parallel_fill_u8(buffer: &mut [u8], value: u8, parallel: bool) {
    const CHUNK: usize = 32 * 1024;
    let buffer_len = buffer.len();
    if buffer_len < 4 * CHUNK {
        buffer.fill(value);
        return;
    }
    let buffer_base = buffer.as_mut_ptr() as usize;
    parallel_independent_chunked(buffer_len.div_ceil(CHUNK), parallel, 1, |chunk_index| {
        let start = chunk_index * CHUNK;
        let end = (start + CHUNK).min(buffer_len);
        // SAFETY: chunks partition `0..buffer_len` disjointly and cover it exactly.
        unsafe {
            std::ptr::write_bytes((buffer_base as *mut u8).add(start), value, end - start);
        }
    });
}

/// u32 counterpart of `parallel_fill_u8` for the depth buffer.
pub(crate) fn parallel_fill_u32(buffer: &mut [u32], value: u32, parallel: bool) {
    const CHUNK: usize = 16 * 1024;
    let buffer_len = buffer.len();
    if buffer_len < 4 * CHUNK {
        buffer.fill(value);
        return;
    }
    let buffer_base = buffer.as_mut_ptr() as usize;
    parallel_independent_chunked(buffer_len.div_ceil(CHUNK), parallel, 1, |chunk_index| {
        let start = chunk_index * CHUNK;
        let end = (start + CHUNK).min(buffer_len);
        // SAFETY: chunks partition `0..buffer_len` disjointly and cover it exactly.
        unsafe {
            std::slice::from_raw_parts_mut((buffer_base as *mut u32).add(start), end - start)
                .fill(value);
        }
    });
}
