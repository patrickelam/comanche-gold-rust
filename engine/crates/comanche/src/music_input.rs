//! Adaptive-music input extraction from cg-core's oracle music lanes.
//!
//! cg-core owns the simulation-side writers and timing of the oracle bytes:
//!
//! - `DAT_00460d34` is reloaded to 420 inside the weighted threat-scan helper
//!   when the selected target occupies special-aircraft object slots 0-9,
//!   before hold-fire target rejection;
//! - `DAT_00460d38` is reloaded to 300 by the player object's 256-tick
//!   zero-bonus weighted scan when the selected threat carries flag 0x20;
//! - both timers decrement once per simulation tick after the object phase;
//! - `DAT_00462c19` is set in the central damage body only when the fatal
//!   attacker owner is the local player object slot.
//!
//! This module is only the read-only host adapter for those public lanes.

use cg_core::Sim;
use cg_mission::MusicInput;

/// Build one adaptive-music input frame from the simulation's exact oracle
/// lanes. `initial_hp` is host mission configuration rather than simulation
/// state, so it remains an argument exactly as the oracle's initial-HP lane is
/// mission setup state.
pub fn sample_music_input(sim: &Sim, initial_hp: i64) -> MusicInput {
    // Presentation-side ownship fire report: cg-core emits no sound event
    // for the byte-decoded player class-0 helicopter shot (the oracle noise
    // byte feeds the force-feedback latch at 004b8230..004b829c, not a
    // mixer voice), so the public cannon-rounds lane is republished once
    // per interactive tick for `MissionAudio`'s consumer. Ground platforms
    // are excluded: their discharge constructors DO submit the positional
    // direct-fire report (sound 7/10 per accepted shot, panning with each
    // mount), so the invented flat voice would double every shot - and the
    // staged aircraft cannon asset is the wrong timbre for a ground gun.
    if sim.player_platform.ground().is_none() {
        crate::audio::publish_ownship_cannon_rounds(sim.weapons.cannon);
    }

    let timers = sim.music_scan_timers();
    let player_hp = sim
        .player
        .and_then(|id| sim.objects.get(id))
        .map(|player| player.hull)
        .unwrap_or(0);
    MusicInput {
        player_hp,
        initial_hp,
        combat_timer: timers.combat_timer,
        alert_timer: timers.alert_timer,
        mission_win: sim.mission_state == 1,
        mission_lose: sim.mission_state == 3,
        player_kill: sim.music_player_kill_latch(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mission_state_maps_win_lose() {
        let mut sim = Sim::new();
        sim.mission_state = 1;
        assert!(sample_music_input(&sim, 500).mission_win);
        sim.mission_state = 3;
        assert!(sample_music_input(&sim, 500).mission_lose);
        sim.mission_state = 2;
        let input = sample_music_input(&sim, 500);
        assert!(!input.mission_win && !input.mission_lose, "END is neither terminal flag");
    }

    #[test]
    fn absent_player_reports_zero_hp() {
        let sim = Sim::new();
        let input = sample_music_input(&sim, 500);
        assert_eq!(input.player_hp, 0);
        assert_eq!(input.initial_hp, 500);
        assert_eq!(input.combat_timer, 0);
        assert_eq!(input.alert_timer, 0);
        assert!(!input.player_kill);
    }
}
