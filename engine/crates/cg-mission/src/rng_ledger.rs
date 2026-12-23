//! Shared master-RNG consumer ledger.
//!
//! The oracle master RNG (`DAT_00449b08`, stepped by `advance_oracle_rng`)
//! is a single additive-feedback stream shared by wind, turbulence, object
//! constructors, sound pitch variation, damage/destruction, and periodic AI
//! consumers. Closing the shared-RNG cadence divergence requires knowing
//! exactly which consumer drew which value on which simulation tick. This
//! module records every draw - tick, call site, resulting stream value -
//! into a thread-local ledger when enabled.
//!
//! Cost when disabled: one thread-local flag test per draw; no allocation,
//! no formatting, no locking. The simulation is single-threaded and the
//! ledger is thread-local, so instrumented and uninstrumented runs produce
//! identical streams - the ledger observes, it never mutates.

use std::cell::{Cell, RefCell};

/// One recorded master-RNG draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RngDrawRecord {
    /// Simulation tick the draw belongs to, as last set by
    /// [`rng_ledger_set_tick`]. The sim loop stamps the oracle-equivalent
    /// tick (`self.tick + 1`), matching the oracle's top-of-frame increment.
    pub tick: i64,
    /// Draw ordinal within the process/thread since the last
    /// [`rng_ledger_clear`] - a total ordering across ticks.
    pub ordinal: u32,
    /// Post-step stream value, i.e. exactly what the consumer received.
    pub value: u32,
    /// Compile-time call-site file of the draw (the consumer, not the
    /// RNG primitive), captured with `#[track_caller]`.
    pub site_file: &'static str,
    /// Compile-time call-site line of the draw.
    pub site_line: u32,
    /// Object table index attributed to the draw, as last stamped by
    /// [`rng_ledger_set_object`]; `-1` when no object context is active
    /// (wind update, mission construction, host-side consumers).
    pub object_index: i64,
    /// Optional WC3.exe virtual address of the corresponding oracle draw
    /// site (`0` when untagged).
    pub oracle_va: u32,
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static TICK: Cell<i64> = const { Cell::new(0) };
    static OBJECT: Cell<i64> = const { Cell::new(-1) };
    static ORDINAL: Cell<u32> = const { Cell::new(0) };
    static LEDGER: RefCell<Vec<RngDrawRecord>> = const { RefCell::new(Vec::new()) };
}

/// Enable or disable recording. Disabling does not clear the ledger.
pub fn rng_ledger_enable(enabled: bool) {
    ENABLED.with(|cell| cell.set(enabled));
}

pub fn rng_ledger_enabled() -> bool {
    ENABLED.with(|cell| cell.get())
}

/// Stamp the simulation tick attributed to subsequent draws.
pub fn rng_ledger_set_tick(tick: i64) {
    TICK.with(|cell| cell.set(tick));
}

/// Stamp the object table index attributed to subsequent draws; pass `-1`
/// when leaving object context (end of the object-integration phase).
pub fn rng_ledger_set_object(index: i64) {
    OBJECT.with(|cell| cell.set(index));
}

/// Remove all recorded draws and reset the ordinal counter.
pub fn rng_ledger_clear() {
    LEDGER.with(|ledger| ledger.borrow_mut().clear());
    ORDINAL.with(|ordinal| ordinal.set(0));
}

/// Drain the ledger: return every recorded draw in order and reset.
pub fn rng_ledger_drain() -> Vec<RngDrawRecord> {
    ORDINAL.with(|ordinal| ordinal.set(0));
    LEDGER.with(|ledger| std::mem::take(&mut *ledger.borrow_mut()))
}

/// Copy out the recorded draws without clearing.
pub fn rng_ledger_snapshot() -> Vec<RngDrawRecord> {
    LEDGER.with(|ledger| ledger.borrow().clone())
}

/// Record one draw. Called only from the instrumented RNG step; the enabled
/// check happens there so the recording path never executes when disabled.
#[inline]
pub(crate) fn record_draw(value: u32, site_file: &'static str, site_line: u32, oracle_va: u32) {
    LEDGER.with(|ledger| {
        let tick = TICK.with(|cell| cell.get());
        let ordinal = ORDINAL.with(|cell| {
            let draw_ordinal = cell.get();
            cell.set(draw_ordinal + 1);
            draw_ordinal
        });
        let object_index = OBJECT.with(|cell| cell.get());
        ledger.borrow_mut().push(RngDrawRecord {
            tick,
            ordinal,
            value,
            site_file,
            site_line,
            object_index,
            oracle_va,
        });
    });
}

/// Fast-path enabled check for the instrumented step.
#[inline]
pub(crate) fn recording_enabled() -> bool {
    ENABLED.with(|enabled| enabled.get())
}
