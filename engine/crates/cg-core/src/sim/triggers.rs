use super::{object_key, oracle_ground_distance, PlayerKillStats, Sim};
use cg_mission::{Effect, UnitRef, WorldState};

impl Sim {
    pub(super) fn evaluate_triggers_and_reindex_if_due(&mut self) {
        // `sim_frame_step` increments DAT_00449b18 before the object phase,
        // and `trigger_execute_tick` (004a7df8) reads the post-increment
        // value: the interpreter and object reindex run only when the tick
        // this step produces - `self.tick + 1` - is a multiple of 32. Every
        // predicate, PEND deadline, TAIR/TGND boundary, and the reindex
        // cadence gate sees that same post-increment mission tick.
        let mission_tick = self.tick + 1;
        if mission_tick == 1 {
            // Mission-start path (004c0a49): the parsed waypoint grid is
            // installed during mission load and `mission_object_reindex`
            // runs once before the first frame, so the unified position
            // table is populated before any 32-tick evaluation or WAYP
            // scan can read it.
            self.install_position_waypoint_grid();
            let samples = self.object_position_samples();
            self.position_table.reindex_objects(&samples);
        }
        // Trigger evaluation, effect application, then the oracle's object
        // position reindex all share the same 32-tick branch. Predicates in
        // this evaluation therefore see object positions reindexed after the
        // previous cadence, never positions mutated later in the current tick.
        if cg_mission::trigger_evaluation_due(mission_tick) {
            self.install_position_waypoint_grid();
            if self.triggers.is_some() {
                let mut program = self.triggers.take().unwrap();
                let effects = {
                    let world = SimWorld { sim: self };
                    program.evaluate(&world)
                };
                self.triggers = Some(program);
                for effect in effects {
                    self.apply_effect(effect);
                }
            }
            self.reindex_position_table_after_trigger();
        }
    }

    /// Install the static mission waypoint grid into the oracle unified
    /// position table. Hosts expose the raw lists publicly for setup and
    /// presentation, so this reconstruction also tolerates test hosts that
    /// mutate those lists after Sim construction. Object namespace entries
    /// are not cleared here: the oracle reindex scan is write-only until
    /// mission reset.
    fn install_position_waypoint_grid(&mut self) {
        self.position_table.install_player_waypoints(&self.player_waypoints);
        for &(letter, ref points) in &self.npc_waypoints {
            self.position_table.install_npc_waypoints(letter, points);
        }
    }

    fn object_position_samples(&self) -> Vec<cg_mission::ObjectPositionSample> {
        self.objects
            .iter_indexed()
            .filter_map(|(object_slot, object)| {
                object.unit.map(|group| cg_mission::ObjectPositionSample {
                    slot: object_slot,
                    group,
                    x: object.x,
                    z: object.z,
                    flags: object.flags,
                })
            })
            .collect()
    }

    /// Oracle mission-object reindex. The scan belongs on the 32-tick branch
    /// immediately after trigger evaluation/effect application, uses only
    /// objects with active flag bit 0x01, scans fixed slots downward so lower
    /// slots win, and leaves previously written object entries in place when
    /// objects later become inactive.
    fn reindex_position_table_after_trigger(&mut self) {
        self.install_position_waypoint_grid();
        let samples = self.object_position_samples();
        self.position_table
            .reindex_objects_after_trigger(self.tick + 1, &samples);
    }

    /// Oracle WAYP proximity scan (caseD_0 `004ab084..004ab199`). The caseD
    /// dispatcher `004a7ec0` has exactly one call site - `00450a42`, the
    /// `0041262d & 1` single-player branch - which passes only object
    /// `[0x4a7d90]` (the player-mapping head, the player slot). That path
    /// never XORs `DAT_00449b14` with the slot index, so the `&7`/`&0x31`
    /// gates compose to the *global* `(mission_tick + 1) & 0x37 == 0`
    /// cadence rather than a per-object phased one. NPC movers never run
    /// this scan - their latch bits come exclusively from verb route
    /// capture (`0x4596e8`-family `or [0x462408]` writes), so a unit bit
    /// like (9,99) can only set when a unit-9 object's route byte actually
    /// captures entry 99. Entries: A `0..DAT_00460790` then J
    /// `0x5a..0x5a+DAT_004607ea`; acceptance is the unsigned `00453c63`
    /// magnitude strictly below `0x42aa9a1`.
    pub(super) fn update_waypoint_latches(&mut self) {
        if (self.tick + 1) & 55 != 0 {
            return;
        }
        if self.player_slots.is_empty() {
            self.scan_current_player_waypoint_latches();
            return;
        }
        // Multiplayer keeps one route cursor per player object. Scan lanes
        // in server slot order so every peer writes the shared
        // waypoint bitmap and each lane cursor in the same order.
        let saved = self.capture_player_lane();
        for slot_index in 0..self.player_slots.len() {
            let lane = self.player_slots[slot_index].clone();
            self.install_player_lane(&lane);
            self.scan_current_player_waypoint_latches();
            self.player_slots[slot_index] = self.capture_player_lane();
        }
        // Restore the post-scan local lane, not the pre-scan workspace copy:
        // the scan may have advanced the local cursor too.
        if (self.local_player_slot as usize) < self.player_slots.len() {
            let local_lane = self.player_slots[self.local_player_slot as usize].clone();
            self.install_player_lane(&local_lane);
        } else {
            self.install_player_lane(&saved);
        }
    }

    /// Scan the currently installed player lane against the unified position
    /// table. In single-player the workspace is the only lane; in
    /// multiplayer `update_waypoint_latches` installs each slot in turn.
    fn scan_current_player_waypoint_latches(&mut self) {
        let Some(player_id) = self.player else {
            return;
        };
        let Some(object) = self.objects.get(player_id) else {
            return;
        };
        if object.hull <= 0 || !object.is_template_valid() {
            return;
        }
        let Some(unit) = object.unit else {
            return;
        };
        let (player_x, player_z) = (object.x, object.z);
        let entries: Vec<(UnitRef, i64, i64)> =
            self.position_table.waypoint_scan_entries().collect();
        for &(designator, target_x, target_z) in &entries {
            let magnitude = super::oracle_vector_magnitude(
                (player_x - target_x) as i32,
                (player_z - target_z) as i32,
            ) as u32;
            if magnitude >= self.waypoint_capture_radius as u32 {
                continue;
            }
            self.set_waypoint_latch(unit, designator);
            // Loop A advances the object's `0x4aa320` cursor when the
            // scanned entry equals it - the player's active-waypoint cue.
            // The link table points the final occupied ordinal back at
            // the group base.
            if designator.0 < 10 {
                let ordinal = designator.0 as usize;
                self.highest_waypoint = self.highest_waypoint.max(ordinal);
                if ordinal == self.active_waypoint {
                    let count = self.player_waypoints.len().min(10);
                    if count != 0 {
                        self.active_waypoint = if ordinal + 1 < count { ordinal + 1 } else { 0 };
                    }
                }
            }
        }
    }

    /// Mission-derived equivalent of the compiler's 160-entry
    /// `DAT_004606b0` route-chain table. Entries are `0xff` (sequential
    /// next) except that the final populated ordinal in each ten-point
    /// group explicitly links back to the group's base index. The parsed
    /// mission representation stores each group as one contiguous positional
    /// section, so its length is exactly the compiler's populated-prefix
    /// count; there is no separate hole representation in the source data.
    pub(super) fn compiled_route_link(&self, index: u8) -> u8 {
        let index = index as usize;
        if index >= 160 {
            return u8::MAX;
        }
        let group = index / 10;
        let ordinal = index % 10;
        let count = if group == 0 {
            self.player_waypoints.len().min(10)
        } else {
            let letter = b'a' + group as u8;
            self.npc_waypoints
                .iter()
                .find(|(group_letter, _)| *group_letter == letter)
                .map(|(_, points)| points.len().min(10))
                .unwrap_or(0)
        };
        if count != 0 && ordinal == count - 1 {
            (group * 10) as u8
        } else {
            u8::MAX
        }
    }

    /// Compiled waypoint-grid lookup used by ground route following. The
    /// unified position table is refreshed on the trigger cadence, whereas
    /// the movement body reads the static compiled waypoint arrays directly
    /// every 32 ticks; this helper therefore reads the installed mission
    /// route data rather than the trigger cache.
    pub(super) fn compiled_waypoint_position(&self, index: u8) -> Option<(i64, i64)> {
        let index = index as usize;
        if index >= 160 {
            return None;
        }
        let group = index / 10;
        let ordinal = index % 10;
        if group == 0 {
            return self.player_waypoints.get(ordinal).copied();
        }
        let letter = b'a' + group as u8;
        self.npc_waypoints
            .iter()
            .find(|(group_letter, _)| *group_letter == letter)
            .and_then(|(_, points)| points.get(ordinal).copied())
    }

    pub fn apply_effect(&mut self, effect: Effect) {
        match effect {
            Effect::Win => self.mission_state = 1,
            Effect::End => {
                self.mission_state = 2;
                // Oracle END (0046448c) writes DAT_004b3ba0 = 2 directly.
                self.mission_ended = true;
            }
            Effect::Lose => self.mission_state = 3,
            // Oracle CLEARCOUNTER stamps the post-increment DAT_00449b18 -
            // the same mission tick the trigger interpreter evaluates with.
            Effect::ClearCounter => self.counter_baseline = self.tick + 1,
            ref effect @ (Effect::Kill { unit } | Effect::Vaporize { unit }) => {
                // Oracle ELIM/VAPO are fixed-slot group operations. Besides
                // zeroing hull they write the shared death-countdown lane;
                // destruction.rs owns that parallel-array application.
                self.apply_group_destruction_effect(effect, unit);
            }
            Effect::Route { unit, route } => {
                // ROUT handler 00463c93: scan every object slot by mission
                // unit byte and write the compiled waypoint byte verbatim
                // into the universal DAT_0046bd80 lane - no type or hitpoint
                // filter, so structure slots receive it too.
                let route = route as u8;
                let members: Vec<(u32, u32)> = self
                    .objects
                    .iter_indexed()
                    .filter(|(_, object)| object.unit == Some(unit))
                    .map(|(index, object)| (index, object.generation))
                    .collect();
                for (index, generation) in members {
                    let id = crate::object::ObjectId { index, generation };
                    let (_, control) = self.objects.route_control(id).unwrap_or((0, 0));
                    self.objects.write_route_control(id, route, control);
                    if let Some(state) = self.ground_ai.get_mut(&object_key(index, generation)) {
                        state.route = route;
                    }
                    if let Some(state) = self.helicopter_ai.get_mut(&object_key(index, generation)) {
                        state.route = route;
                    }
                }
            }
            Effect::SetAi { unit, ai } => {
                // SETA handler 00463d78: same unit scan, writing the
                // control/capability byte into the universal DAT_0046c580
                // lane for every matching slot - including structure slots
                // with no family AI state (the train consist's brake bit
                // 0x10 lives in that lane). Bits include double speed 0x80,
                // fast turret traverse 0x02, slow fire cadence 0x10, and
                // the GUN3 payload selector 0x40.
                let control = ai as u8;
                let members: Vec<(u32, u32)> = self
                    .objects
                    .iter_indexed()
                    .filter(|(_, object)| object.unit == Some(unit))
                    .map(|(index, object)| (index, object.generation))
                    .collect();
                for (index, generation) in members {
                    let id = crate::object::ObjectId { index, generation };
                    let (route, _) = self.objects.route_control(id).unwrap_or((0, 0));
                    self.objects.write_route_control(id, route, control);
                    if let Some(state) = self.ground_ai.get_mut(&object_key(index, generation)) {
                        state.control = control;
                    }
                    if let Some(state) = self.helicopter_ai.get_mut(&object_key(index, generation)) {
                        state.control = control;
                    }
                }
            }
            _ => {} // presentation effects (text/sound/hud) drain below
        }
        self.pending_effects.push(effect);
    }

    /// Effects since last drain - the game layer consumes presentation
    /// effects (sound, text) from here; sim effects are already applied.
    pub fn drain_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.pending_effects)
    }
}

impl Sim {
    /// Oracle once-only kill bookkeeping count for a mission unit.
    pub fn kill_count(&self, unit: UnitRef) -> u32 {
        self.kill_counts.get(&unit.0).copied().unwrap_or(0)
    }

    /// Install the compiled oracle objective census lanes after mission setup.
    /// The host has already reconciled DEST sentinel lanes with the initial
    /// object census; this table is the mutable lane decremented once by
    /// oracle kill bookkeeping.
    pub fn install_objective_lanes(&mut self, lanes: [i32; 64]) {
        self.objective_lanes = lanes;
        self.objective_initial_total = lanes.iter().copied().filter(|count| *count > 0).sum();
        self.objective_remaining = self.objective_initial_total;
    }

    /// Current mutable objective lane for a mission unit.
    pub fn objective_lane(&self, unit: UnitRef) -> i32 {
        if unit.0 < 64 {
            self.objective_lanes[unit.0 as usize]
        } else {
            0
        }
    }

    /// Whether this mission unit owns a nonzero oracle objective lane.
    pub fn is_objective_unit(&self, unit: UnitRef) -> bool {
        self.objective_lane(unit) != 0
    }

    /// Oracle global remaining objective count (`DAT_00460b28` analogue).
    pub fn mission_objectives_remaining(&self) -> i32 {
        self.objective_remaining
    }

    /// Oracle global objective kills (`DAT_00460b2c` analogue), including
    /// objective deaths not caused by a player.
    pub fn mission_objectives_destroyed(&self) -> i32 {
        (self.objective_initial_total - self.objective_remaining).max(0)
    }

    /// Oracle per-player kill statistics for object/player slots 0..9.
    pub fn player_kill_stats(&self, player_slot: u32) -> PlayerKillStats {
        self.player_kill_stats
            .get(player_slot as usize)
            .copied()
            .unwrap_or_default()
    }

    /// Kill statistics for the local player object, when one is present.
    pub fn local_player_kill_stats(&self) -> PlayerKillStats {
        self.player
            .map(|id| self.player_kill_stats(id.index))
            .unwrap_or_default()
    }

    /// Oracle adaptive-music scan timers after this tick's object phase.
    /// `combat_timer` is `DAT_00460d34`; `alert_timer` is `DAT_00460d38`.
    pub fn music_scan_timers(&self) -> cg_mission::MusicScanTimers {
        self.music_scan_timers
    }

    /// Oracle adaptive-music player-kill latch (`DAT_00462c19`).
    pub fn music_player_kill_latch(&self) -> bool {
        self.music_player_kill_latch
    }

    /// Clear `DAT_00462c19` when the adaptive music machine consumes the
    /// little-win insert for a flight/alert transition.
    pub fn consume_music_player_kill_latch(&mut self) {
        self.music_player_kill_latch = false;
    }

    /// Once-per-tick timer decrement performed by oracle frame body
    /// `004a7df8` after object processing.
    pub(in crate::sim) fn decrement_music_scan_timers(&mut self) {
        self.music_scan_timers.tick();
    }

    /// Remaining census population for a mission unit. This is the currently
    /// represented portion of the oracle tracked/objective count lane; it is
    /// nonzero-tested by radar presentation rather than compared against zero.
    pub fn unit_remaining_count(&self, unit: UnitRef) -> i32 {
        self.initial_population(unit) as i32 - self.kill_count(unit) as i32
    }

    /// Capture the mission-start group census once, after the host has
    /// installed mission placements and before ordinary object destruction.
    pub(in crate::sim) fn ensure_group_population_census(&mut self) {
        if self.group_population_captured {
            return;
        }
        self.initial_group_population.clear();
        for object in self.objects.iter() {
            if let Some(unit) = object.unit {
                *self.initial_group_population.entry(unit.0).or_insert(0) += 1;
            }
        }
        self.group_population_captured = true;
    }

    fn initial_population(&self, unit: UnitRef) -> u32 {
        self.initial_group_population.get(&unit.0).copied().unwrap_or(0)
    }

    fn waypoint_bit_index(unit: UnitRef, designator: UnitRef) -> Option<usize> {
        if unit.0 >= 64 || designator.0 >= 256 {
            return None;
        }
        Some((unit.0 as usize) * 256 + designator.0 as usize)
    }

    pub(in crate::sim) fn set_waypoint_latch(&mut self, unit: UnitRef, designator: UnitRef) {
        if let Some(bit) = Self::waypoint_bit_index(unit, designator) {
            self.waypoint_latches[bit / 64] |= 1u64 << (bit % 64);
        }
    }

    pub(in crate::sim) fn waypoint_latch(&self, unit: UnitRef, designator: UnitRef) -> bool {
        Self::waypoint_bit_index(unit, designator)
            .is_some_and(|bit| self.waypoint_latches[bit / 64] & (1u64 << (bit % 64)) != 0)
    }
}

/// WorldState adapter - the trigger runtime's query interface over the sim.
/// Borrows the sim immutably during evaluation.
pub(super) struct SimWorld<'a> {
    pub(super) sim: &'a Sim,
}

impl SimWorld<'_> {
    /// Raw oracle table read: the physical dword pair is zero-filled, never
    /// absent. Trigger operands can name unpopulated table entries and still
    /// compare a meaningful `(0, 0)` position.
    fn position_entry(&self, unit: UnitRef) -> (i64, i64) {
        self.sim.position_table.position(unit)
    }
}

impl WorldState for SimWorld<'_> {
    fn mission_tick(&self) -> i64 {
        // 004a7df8 reads DAT_00449b18 after the frame's increment, so trigger
        // predicates see the post-increment mission tick.
        self.sim.tick + 1
    }
    fn counter_elapsed(&self) -> i64 {
        self.sim.tick + 1 - self.sim.counter_baseline
    }
    fn unit_alive(&self, unit: UnitRef) -> bool {
        let population = self.sim.initial_population(unit);
        population != 0 && self.sim.kill_count(unit) < population
    }
    fn unit_intact(&self, unit: UnitRef) -> bool {
        self.sim.initial_population(unit) != 0 && self.sim.kill_count(unit) == 0
    }
    fn unit_destroyed(&self, unit: UnitRef) -> bool {
        let population = self.sim.initial_population(unit);
        population != 0 && self.sim.kill_count(unit) >= population
    }
    fn unit_kill_count(&self, unit: UnitRef) -> i64 {
        self.sim.kill_count(unit) as i64
    }
    fn group_eliminated(&self, unit: UnitRef) -> bool {
        self.unit_destroyed(unit)
    }
    fn distance_to(&self, unit: UnitRef) -> i64 {
        let Some(player_id) = self.sim.canonical_player_id() else {
            return i64::MAX;
        };
        let Some(player_object) = self.sim.objects.get(player_id) else {
            return i64::MAX;
        };
        let (target_x, target_z) = self.position_entry(unit);
        oracle_ground_distance(player_object.x - target_x, player_object.z - target_z)
    }
    fn player_altitude(&self) -> i64 {
        self.sim
            .canonical_player_id()
            .and_then(|id| self.sim.objects.get(id))
            .map(|object| object.dynamics.agl as i64)
            .unwrap_or(0)
    }
    fn object_speed(&self) -> i64 {
        // trig_cond_SPEED reads the player-indexed aa3c0 airspeed dword,
        // not a fresh Euclidean velocity recomputation. HelicopterDynamics
        // already carries that byte-decoded max-component-plus-fraction
        // magnitude. Multiplayer resolves slot 0 so every client agrees.
        self.sim
            .canonical_player_id()
            .and_then(|id| self.sim.objects.get(id))
            .map(|object| i64::from(object.dynamics.airspeed))
            .unwrap_or(0)
    }
    fn visibility(&self, a: UnitRef, b: UnitRef) -> bool {
        // Relational awareness bit observer*64 + target - the oracle's
        // ENCO latch, set when the observer unit's scan locks the target.
        if a.0 >= 64 || b.0 >= 64 {
            return false;
        }
        self.sim.relational_bits[a.0 as usize] & (1u64 << b.0) != 0
    }
    fn waypoint_reached(&self, unit: UnitRef, target: UnitRef) -> bool {
        self.sim.waypoint_latch(unit, target)
    }
    fn facing(&self, target: UnitRef) -> bool {
        let Some(player_id) = self.sim.canonical_player_id() else { return false };
        let Some(player) = self.sim.objects.get(player_id) else { return false };
        let (target_x, target_z) = self.position_entry(target);
        // Oracle angle primitive 00453c63 with the FACE handler's operand
        // order - ecx = x_player − x_target, eax = z_player − z_target
        // (004641b1) - then the byte-exact wrapped ±45° unsigned range test.
        let angle = crate::helicopter_dynamics::oracle_vector_angle(
            (player.x - target_x) as i32,
            (player.z - target_z) as i32,
        );
        let diff = angle.wrapping_sub(player.yaw);
        diff.wrapping_add(cg_mission::oracle_angle_degrees(45))
            <= cg_mission::oracle_angle_degrees(90)
    }
    fn target_object_slot(&self) -> i64 {
        self.sim.canonical_current_target().map(|id| i64::from(id.index)).unwrap_or(-1)
    }
    fn target_object_flags(&self) -> u32 {
        self.sim
            .canonical_current_target()
            .and_then(|id| self.sim.objects.get(id))
            .map(|object| object.flags)
            .unwrap_or(0)
    }
    fn gear_value(&self) -> i64 {
        // DAT_00492d80[player] analogue: the dynamics gear rail itself,
        // initialized/deploying toward 0x50000000. GEAR compares the raw
        // dword against 0x40000000.
        self.sim
            .canonical_player_id()
            .and_then(|id| self.sim.objects.get(id))
            .map(|object| i64::from(object.dynamics.gear_channel))
            .unwrap_or(0)
    }
    fn consume_wingman_event(&self, id: i64) -> bool {
        self.sim.wingman_event_mailbox.consume(id)
    }
    fn ammo_rockets(&self) -> i64 {
        self.sim.canonical_weapon_stores().rockets
    }
    fn ammo_hellfire(&self) -> i64 {
        self.sim.canonical_weapon_stores().hellfires
    }
    fn ammo_stinger(&self) -> i64 {
        self.sim.canonical_weapon_stores().stingers
    }
    // Platform capability gates for the ROCK/HELL/STIN ammo predicates. The
    // oracle never needed them - its only player airframe carries every
    // weapon class - but multi-aircraft hosts fly airframes whose authored
    // `disabled_weapons` mask excludes a class entirely, and player ground
    // vehicles carry only the lanes in their fixed armament tables. For an
    // incapable platform "out of hellfires" can never be a meaningful event:
    // the count is zero from spawn and no rearm can change that, so a script
    // warning the player about exhaustion would voice immediately and
    // wrongly. The gate reads the same canonical lane the ammo predicates
    // do, keeping the multiplayer resolution identical on every client.
    fn has_rocket_capability(&self) -> bool {
        self.sim.canonical_weapon_capability(crate::WeaponSlot::Rockets)
    }
    fn has_hellfire_capability(&self) -> bool {
        self.sim.canonical_weapon_capability(crate::WeaponSlot::Hellfires)
    }
    fn has_stinger_capability(&self) -> bool {
        self.sim.canonical_weapon_capability(crate::WeaponSlot::Stingers)
    }
    fn unit_initial_population(&self, unit: UnitRef) -> i64 {
        self.sim.initial_population(unit) as i64
    }
    fn unit_acquired(&self, unit: UnitRef) -> bool {
        unit.0 < 64 && self.sim.unit_scan_state[unit.0 as usize] != 0
    }
    fn unit_attacked(&self, unit: UnitRef) -> bool {
        unit.0 < 64 && self.sim.unit_attacked[unit.0 as usize] != 0
    }
    fn artillery_rounds(&self) -> i64 {
        self.sim.canonical_weapon_stores().artillery
    }
    fn player_hull(&self) -> i64 {
        self.sim
            .canonical_player_id()
            .and_then(|id| self.sim.objects.get(id))
            .map(|object| object.hull)
            .unwrap_or(0)
    }
    fn weapon_state(&self) -> i64 {
        (self.sim.canonical_selected_weapon().index() & 7) as i64
    }
}
