//! Host-side rocket burst-mode input mapping (non-oracle enhancement).
//!
//! The oracle sim consumes exactly one ordnance fire quantum per tick and
//! alternates launch rails per dispatch, so a burst preset is pure input
//! shaping: the local trigger is reshaped into ordinary oracle fire-event
//! counts before recording, multiplayer packing, or single-player stepping.
//! Because the sim never observes anything but standard input, the feature
//! needs no wire-format, lobby-authority, replay, or digest accommodation -
//! remote peers and replays simply reproduce the generated events.
//!
//! Two oracle behaviors shape the design:
//!
//! - The packed control frame carries at most 15 fire events per generation
//!   and the sim's quantum counter is modulo 16, but the drain rate is one
//!   per tick. Emitting at most one event per input quantum is mathematically
//!   identical in launch timing to flushing a burst count at once - every
//!   queued quantum still produces exactly one rocket per tick - while making
//!   nibble overflow impossible no matter how fast the user re-pulls.
//! - The Comanche bay gate clears all fire quanta while the rail presents
//!   and launches only the single latched `pending_hardpoint` rocket once
//!   open. Feeding a whole burst into the closed bay would silently lose
//!   every round but the first, so the surplus waits host-side until the
//!   rail reports fully presented.

use crate::config_store::RocketBurstMode;

/// Comanche bay-rail fully-presented position - cg-core `BAY_RAIL_LIMIT`
/// (`1 << 30`). The gate value is oracle byte behavior, not a tunable.
pub(crate) const BAY_RAIL_OPEN: u32 = 1 << 30;

/// Cap on host-queued burst events. Deep queues are reachable only while
/// the bay presents (~64 ticks) or while the user out-pulls the one-per-tick
/// drain; the cap covers several queued 8x pulls without unbounded growth.
const PENDING_CAP: u32 = 64;

/// Stateful burst input mapper. One instance lives on the mission session;
/// `fire_events` runs once per input quantum.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RocketBurstInput {
    /// Host-held fire events waiting for emission. Only burst modes queue:
    /// auto is a pure held-level stream and single passes raw input through.
    pending: u32,
    /// One fire event has been fed into the closed bay gate. The sim latches
    /// it in `pending_hardpoint` and launches it when the rail presents, so
    /// it is neither re-fed (further events are silently eaten) nor lost.
    latch_fed: bool,
    /// Previous quantum's trigger level for pull-edge detection. Burst modes
    /// trigger on the physical pull rather than press events so keyboard
    /// typematic repetition cannot re-fire a burst the way raw event counts
    /// would; mouse and gamepad have no repeat channel at all.
    trigger_was_down: bool,
}

impl RocketBurstInput {
    /// Drop every piece of mapper state - used when the mode is cycled so a
    /// half-drained queue from the previous preset cannot leak into the new
    /// one's semantics.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Map one input quantum's raw trigger input into the fire-event count
    /// handed to recording, multiplayer packing, and single-player stepping.
    ///
    /// `raw_edges` is the oracle press-event count (typematic included),
    /// `trigger_down` the continuous held level, `rockets_selected` whether
    /// the rocket class is the effective selection after this quantum's
    /// weapon commands, and `bay_open` whether the launch path is clear -
    /// always true for bayless airframes.
    pub(crate) fn fire_events(
        &mut self,
        mode: RocketBurstMode,
        raw_edges: u32,
        trigger_down: bool,
        rockets_selected: bool,
        bay_open: bool,
    ) -> u32 {
        // A pull is the rising edge of the held level, or a press event that
        // both arrived and released inside one quantum (the level never
        // sampled high for it). Typematic repeats only occur while the level
        // reads held, so they can never satisfy either form.
        let pull_edge = (trigger_down && !self.trigger_was_down)
            || (!trigger_down && raw_edges > 0);
        self.trigger_was_down = trigger_down;

        if !rockets_selected {
            // Not the rocket channel: input passes through stock, and any
            // held burst is dropped so a weapon swap cannot unload queued
            // rockets into a later reselection.
            self.pending = 0;
            self.latch_fed = false;
            return raw_edges;
        }

        let burst_count = mode.burst_count();
        if mode == RocketBurstMode::Single {
            // Stock-exact pass-through: oracle press events, typematic and
            // all, exactly like the unmodified input path.
            self.pending = 0;
            self.latch_fed = false;
            return raw_edges;
        }

        // Queue this quantum's contribution. Burst modes enqueue the preset
        // count once per pull; auto contributes a steady one-per-quantum
        // stream but never accumulates - whatever cannot emit this quantum
        // is discarded, so releasing the trigger never leaves a tail of
        // rockets draining after the fact.
        if let Some(count) = burst_count {
            if pull_edge {
                self.pending = (self.pending + count).min(PENDING_CAP);
            }
        } else if trigger_down {
            self.pending = 1;
        } else {
            self.pending = 0;
        }

        if self.pending == 0 {
            return 0;
        }
        if bay_open {
            // The rail machine's pending latch (if any) belongs to an
            // earlier feed; once the bay is open again the next emission
            // cycle starts clean.
            self.latch_fed = false;
            let emit = self.pending.min(1);
            self.pending -= emit;
            emit
        } else if self.latch_fed {
            // The gate would eat anything further while presenting - hold.
            0
        } else {
            // Feed exactly one event into the closed bay: the sim presents
            // the doors itself and latches this round in `pending_hardpoint`
            // for the first open-rail tick. The burst remainder follows
            // host-side as soon as the rail reports open.
            self.pending -= 1;
            self.latch_fed = true;
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(mode: RocketBurstMode, state: &mut RocketBurstInput, bay_open: bool) -> u32 {
        state.fire_events(mode, 1, true, true, bay_open)
    }

    fn held(mode: RocketBurstMode, state: &mut RocketBurstInput, bay_open: bool) -> u32 {
        state.fire_events(mode, 0, true, true, bay_open)
    }

    fn released(mode: RocketBurstMode, state: &mut RocketBurstInput, bay_open: bool) -> u32 {
        state.fire_events(mode, 0, false, true, bay_open)
    }

    #[test]
    fn single_mode_passes_raw_events_through_exactly() {
        let mut state = RocketBurstInput::default();
        // Multi-count typematic quanta survive untouched - stock behavior.
        assert_eq!(state.fire_events(RocketBurstMode::Single, 3, true, true, true), 3);
        assert_eq!(state.fire_events(RocketBurstMode::Single, 1, true, true, false), 1);
        assert_eq!(state.fire_events(RocketBurstMode::Single, 0, false, true, true), 0);
    }

    #[test]
    fn pair_burst_drips_one_per_quantum_from_the_pull() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Pair, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Pair, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Pair, &mut state, true), 0);
        // Holding the trigger never re-fires: typematic-style repeated press
        // events with the level continuously high are not new pulls.
        assert_eq!(state.fire_events(RocketBurstMode::Pair, 1, true, true, true), 0);
        assert_eq!(held(RocketBurstMode::Pair, &mut state, true), 0);
    }

    #[test]
    fn octet_burst_drains_exactly_eight() {
        let mut state = RocketBurstInput::default();
        let mut total = pull(RocketBurstMode::Octet, &mut state, true);
        for _ in 0..20 {
            total += held(RocketBurstMode::Octet, &mut state, true);
        }
        assert_eq!(total, 8);
    }

    #[test]
    fn release_and_repull_queues_a_second_burst() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Quad, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Quad, &mut state, true), 1);
        assert_eq!(released(RocketBurstMode::Quad, &mut state, true), 1);
        // The first burst is still draining (one round remains) when the
        // second pull edges in: four more queue behind it.
        assert_eq!(pull(RocketBurstMode::Quad, &mut state, true), 1);
        let mut total = 0u32;
        for _ in 0..10 {
            total += held(RocketBurstMode::Quad, &mut state, true);
        }
        assert_eq!(total, 4, "eight rounds across two bursts, four already emitted");
    }

    #[test]
    fn sub_quantum_tap_counts_as_a_pull() {
        let mut state = RocketBurstInput::default();
        // Press event observed while the level already reads released again:
        // a tap shorter than one input quantum still fires the burst.
        assert_eq!(state.fire_events(RocketBurstMode::Pair, 1, false, true, true), 1);
        assert_eq!(state.fire_events(RocketBurstMode::Pair, 0, false, true, true), 1);
    }

    #[test]
    fn closed_bay_feeds_one_latch_event_and_holds_the_rest() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Quad, &mut state, false), 1);
        // Everything further is held while the rail presents.
        for _ in 0..63 {
            assert_eq!(held(RocketBurstMode::Quad, &mut state, false), 0);
        }
        // Rail open: the latch rocket fires sim-side, the remaining three
        // drip out host-side one per quantum.
        assert_eq!(held(RocketBurstMode::Quad, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Quad, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Quad, &mut state, true), 1);
        assert_eq!(held(RocketBurstMode::Quad, &mut state, true), 0);
    }

    #[test]
    fn burst_queued_during_travel_flushes_once_open() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Pair, &mut state, false), 1);
        assert_eq!(held(RocketBurstMode::Pair, &mut state, false), 0);
        // A second pull mid-travel queues host-side without further emission.
        assert_eq!(released(RocketBurstMode::Pair, &mut state, false), 0);
        assert_eq!(pull(RocketBurstMode::Pair, &mut state, false), 0);
        // Trigger stays continuously held from here - no further pull edges.
        assert_eq!(held(RocketBurstMode::Pair, &mut state, false), 0);
        let mut total = 0u32;
        for _ in 0..10 {
            total += held(RocketBurstMode::Pair, &mut state, true);
        }
        // First burst: one latched sim-side plus one host remainder; second
        // burst: two more - three host-side events in total.
        assert_eq!(total, 3);
    }

    #[test]
    fn auto_streams_while_held_and_stops_dead_on_release() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Auto, &mut state, true), 1);
        for _ in 0..30 {
            assert_eq!(held(RocketBurstMode::Auto, &mut state, true), 1);
        }
        assert_eq!(released(RocketBurstMode::Auto, &mut state, true), 0);
        assert_eq!(released(RocketBurstMode::Auto, &mut state, true), 0);
    }

    #[test]
    fn auto_closed_bay_never_accumulates_a_tail() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Auto, &mut state, false), 1);
        // Long trigger hold across the whole door travel: no queue builds.
        for _ in 0..100 {
            assert_eq!(held(RocketBurstMode::Auto, &mut state, false), 0);
        }
        // Release before the doors finish: nothing whatsoever comes after.
        for _ in 0..10 {
            assert_eq!(released(RocketBurstMode::Auto, &mut state, true), 0);
        }
    }

    #[test]
    fn non_rocket_selection_passes_through_and_drops_the_queue() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Octet, &mut state, true), 1);
        // Weapon swapped away mid-drain: raw events pass stock, queue drops.
        assert_eq!(state.fire_events(RocketBurstMode::Octet, 2, true, false, true), 2);
        // Reselecting rockets finds no leftover tail.
        assert_eq!(held(RocketBurstMode::Octet, &mut state, true), 0);
    }

    #[test]
    fn pending_cap_bounds_repeated_pulls() {
        let mut state = RocketBurstInput::default();
        for _ in 0..20 {
            pull(RocketBurstMode::Octet, &mut state, true);
            released(RocketBurstMode::Octet, &mut state, true);
        }
        // Drain completely and count: bounded by the cap rather than 160.
        let mut total = 0u32;
        for _ in 0..200 {
            total += held(RocketBurstMode::Octet, &mut state, true);
        }
        assert!(total <= super::PENDING_CAP + 8, "total {total} must stay near the cap");
    }

    #[test]
    fn latch_feed_re_arms_after_the_bay_reopens() {
        let mut state = RocketBurstInput::default();
        assert_eq!(pull(RocketBurstMode::Pair, &mut state, false), 1);
        assert_eq!(held(RocketBurstMode::Pair, &mut state, true), 1);
        // Bay manually closed again with a fresh pull: the latch feed is
        // armed again because the open phase cleared it.
        assert_eq!(released(RocketBurstMode::Pair, &mut state, false), 0);
        assert_eq!(pull(RocketBurstMode::Pair, &mut state, false), 1);
    }
}
