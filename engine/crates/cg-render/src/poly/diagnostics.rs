/// Coarse object-pipeline population counters used by the headless render
/// harness. These are counts of work already being performed, not a behavior
/// input; rendering never branches on them.
#[derive(Clone, Copy, Debug, Default)]
pub struct PolyRenderStats {
    pub instances: u64,
    pub vertices_transformed: u64,
    pub model_triangles: u64,
    pub deferred_triangles: u64,
    pub triangle_calls: u64,
    pub near_culled: u64,
    pub backface_culled: u64,
    pub subdivision_splits: u64,
    pub leaves_emitted: u64,
    pub point_or_collapse: u64,
    pub bbox_pixels: u64,
    pub inside_pixels: u64,
    pub depth_pass_pixels: u64,
    pub texture_samples: u64,
    pub shade_samples: u64,
    pub pixels_written: u64,
}

thread_local! {
    static POLY_RENDER_STATS: std::cell::RefCell<PolyRenderStats> = std::cell::RefCell::new(PolyRenderStats::default());
}

pub fn reset_poly_render_stats() {
    POLY_RENDER_STATS.with(|stats| *stats.borrow_mut() = PolyRenderStats::default());
}

pub fn poly_render_stats() -> PolyRenderStats {
    POLY_RENDER_STATS.with(|stats| *stats.borrow())
}

pub(super) fn record_poly_stats(record: impl FnOnce(&mut PolyRenderStats)) {
    POLY_RENDER_STATS.with(|stats| record(&mut stats.borrow_mut()));
}

#[derive(Clone, Copy)]
pub(super) enum TriangleRowClip {
    /// Exclusive scanline interval `[start, end)`.
    Interval { start: i64, end: i64 },
    /// Round-robin strips of `stripe_rows` scanlines. Stripes remain
    /// contiguous enough to preserve cache locality while distributing the
    /// object-dense vertical bands across all workers.
    Stripes { stripe_rows: i64, stride: i64, index: i64 },
}

thread_local! {
    /// Optional scanline ownership rule for triangle rasterization. The
    /// object compositor uses this only when the same painter-ordered object
    /// sequence is evaluated independently on disjoint output rows. Pixels
    /// outside the rule are not clipped geometrically - they belong to
    /// another worker.
    static TRIANGLE_ROW_CLIP: std::cell::Cell<Option<TriangleRowClip>> = const { std::cell::Cell::new(None) };
}

fn with_row_clip_state<R>(clip: TriangleRowClip, run: impl FnOnce() -> R) -> R {
    struct Restore(Option<TriangleRowClip>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous_clip = self.0;
            TRIANGLE_ROW_CLIP.with(|clip_cell| clip_cell.set(previous_clip));
        }
    }
    let previous_clip = TRIANGLE_ROW_CLIP.with(|clip_cell| clip_cell.replace(Some(clip)));
    let _restore = Restore(previous_clip);
    run()
}

/// Run `f` with triangle rasterization confined to one scanline interval.
/// The default unclipped state is restored even if the closure panics.
#[allow(dead_code)]
pub fn with_triangle_row_clip<R>(clip: (i64, i64), run: impl FnOnce() -> R) -> R {
    with_row_clip_state(TriangleRowClip::Interval { start: clip.0, end: clip.1 }, run)
}

/// Run `f` with triangle rasterization confined to round-robin row strips.
pub fn with_triangle_row_stripes<R>(
    stripe_rows: i64,
    stride: i64,
    index: i64,
    run: impl FnOnce() -> R,
) -> R {
    with_row_clip_state(TriangleRowClip::Stripes { stripe_rows, stride, index }, run)
}

#[inline]
pub(super) fn triangle_row_clip() -> Option<TriangleRowClip> {
    TRIANGLE_ROW_CLIP.with(|cell| cell.get())
}

#[inline]
pub(super) fn triangle_row_owned(clip: TriangleRowClip, scanline: i64) -> bool {
    match clip {
        TriangleRowClip::Interval { start, end } => scanline >= start && scanline < end,
        TriangleRowClip::Stripes { stripe_rows, stride, index } => {
            scanline >= 0 && ((scanline / stripe_rows) % stride) == index
        }
    }
}
