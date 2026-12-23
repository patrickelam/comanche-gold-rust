/// Oracle initial ray-mip threshold DAT_00429984 in the same signed-distance
/// accumulator units as DAT_0042997c/edi. This is the byte chain at
/// 0042c800..0042c823:
/// `low32((S*quality)>>7)`, then a full unsigned product by amplitude-2^31
/// roll cosine and a high-word/division collapse to `floor(product/2^32)`.
/// The renderer copies this value into DAT_00429988 at column setup and
/// doubles that copy on every signed ray-mip transition.
pub(crate) fn oracle_ray_mip_threshold(
    step_scale: i64,
    mip_quality: u32,
    roll_cos31: i32,
) -> i64 {
    let product = (step_scale as u32 as u64) * (mip_quality as u64);
    let scaled_product = ((product >> 7) as u32) as u64;
    ((scaled_product * (roll_cos31 as u32 as u64)) >> 32) as i64
}

/// Runtime-patched signed ray-mip control-state limit. All four marcher
/// template patchers copy the initialized dword 7 at 004291ac over the cold
/// `cmp al,0fH` immediate; DAT_0041be24 is used only for terrain-index shift
/// counts. Reaching state 7 terminates the column.
#[inline]
pub(crate) fn oracle_active_ray_mip_limit() -> i32 {
    7
}

/// Canonical signed-dword value of an oracle march register.
#[inline]
pub(crate) fn wrap_march32(value: i64) -> i64 {
    value as i32 as i64
}

/// Initial terrain-march position/height seed. The oracle forms raw world
/// units <<3 in dword registers, so the seed canonicalizes to signed 32 bits
/// before the first probe rather than after the first advance.
#[inline]
pub(crate) fn oracle_march_seed(world_units: i64) -> i64 {
    wrap_march32(world_units << 3)
}

/// Initial ray-height seed. Camera setup clamps the loaded dword at
/// 0x0fffffff with a signed `jle` before shifting it left three, keeping the
/// height seed below the signed-positive overflow edge.
#[inline]
pub(crate) fn oracle_march_height_seed(world_units: i64) -> i64 {
    let height_dword = world_units as i32;
    wrap_march32((height_dword.min((1 << 28) - 1) as i64) << 3)
}

/// x86 dword shifts used by the coarse-scan `ebp` mutation/restoration pair.
/// Right restoration is arithmetic `sar`, not a logical undo of the left shift.
#[inline]
pub(crate) fn shl_march32(value: i64, count: u32) -> i64 {
    (value as i32).wrapping_shl(count) as i64
}

#[inline]
pub(crate) fn sar_march32(value: i64, count: u32) -> i64 {
    (value as i32).wrapping_shr(count) as i64
}

/// Signed-dword addition with the overflow flag exposed. The oracle's fine
/// ray-height step terminates the column on `jo`; coarse/fill additions use
/// the wrapped result without testing the flag.
#[inline]
pub(crate) fn add_march32(augend: i64, addend: i64) -> (i64, bool) {
    let (value, overflow) = (augend as i32).overflowing_add(addend as i32);
    (value as i64, overflow)
}

/// Diagnostic total of rolled lanes that fell inside the ±2-pixel shared-
/// write window and therefore re-ran serially in oracle column order.
pub static ROLL_DIRTY_LANE_TOTAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Cacheline-padded atomic so the diagnostic counters do not ping-pong a
/// shared line between workers in the hot fill loop.
#[repr(align(64))]
pub struct PaddedCounter(pub std::sync::atomic::AtomicUsize);

/// Coarse march-loop diagnostic counters for renderer profiling builds.
/// Indexed as: 0 = coarse-scan iterations, 1 = detailed forward steps,
/// 2 = detailed negative-mip samples, 3 = detailed pyramid samples,
/// 4 = fast-forward probes, 5 = fill scanline iterations.
pub static MARCH_COUNTERS: [PaddedCounter; 6] = [
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
    PaddedCounter(std::sync::atomic::AtomicUsize::new(0)),
];

/// Reset the march-loop diagnostic counters.
pub fn reset_march_counters() {
    for counter in &MARCH_COUNTERS {
        counter.0.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Read the march-loop diagnostic counters.
pub fn march_counters() -> [usize; 6] {
    std::array::from_fn(|i| MARCH_COUNTERS[i].0.load(std::sync::atomic::Ordering::Relaxed))
}

#[inline]
pub(crate) fn march_count(index: usize) {
    // Counting is compiled in only for diagnostic builds; the counters are
    // cacheline-padded so parallel workers do not serialize on a shared line,
    // but the atomic increment still costs a few percent in fill-heavy views.
    #[cfg(feature = "march-counters")]
    MARCH_COUNTERS[index].0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "march-counters"))]
    let _ = index;
}
