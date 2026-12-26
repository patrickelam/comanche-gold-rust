//! Player weapon slots and ammunition stores.
//!
//! Slot numbering follows the oracle weapon-class decode in
//! `docs/specs/ai-behavior-spec.md` §9.5: cannon 0, rockets 1, Stingers 2,
//! Hellfires 3, artillery 4, wingman command 5, Sidewinders 6. Only cannon
//! and unguided rockets have firing implementations at present; the other
//! slots are retained as first-class state so loadout, HUD, triggers, and
//! input mapping do not have to be reshaped when their behavior is decoded.

/// Oracle weapon-class slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WeaponSlot {
    Cannon,
    Rockets,
    Stingers,
    Hellfires,
    Artillery,
    Wingman,
    Sidewinders,
}

impl WeaponSlot {
    pub const ALL: [WeaponSlot; 7] = [
        WeaponSlot::Cannon,
        WeaponSlot::Rockets,
        WeaponSlot::Stingers,
        WeaponSlot::Hellfires,
        WeaponSlot::Artillery,
        WeaponSlot::Wingman,
        WeaponSlot::Sidewinders,
    ];

    pub fn index(self) -> usize {
        match self {
            WeaponSlot::Cannon => 0,
            WeaponSlot::Rockets => 1,
            WeaponSlot::Stingers => 2,
            WeaponSlot::Hellfires => 3,
            WeaponSlot::Artillery => 4,
            WeaponSlot::Wingman => 5,
            WeaponSlot::Sidewinders => 6,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn cycle(self, delta: i32) -> Self {
        let slot_count = Self::ALL.len() as i32;
        let next_index = (self.index() as i32 + delta).rem_euclid(slot_count);
        Self::ALL[next_index as usize]
    }

    /// Cycle past slots the aircraft's `disabled_weapons` mask forbids.
    /// Each input quantum still consumes exactly one step of the oracle
    /// cycle - the skip advances within that step - so a zero mask is
    /// bit-identical to the plain modular `cycle`. When every weapon slot
    /// is disabled the cycle degrades to the unfiltered oracle behavior
    /// rather than spinning forever (the wingman command channel is never
    /// maskable, so this is only a theoretical guard).
    pub fn cycle_skipping_disabled(self, delta: i32, disabled: u8) -> Self {
        if disabled == 0 {
            return self.cycle(delta);
        }
        let step = delta.signum();
        let mut slot = self;
        for _ in 0..delta.abs() {
            slot = slot.cycle(step);
            let mut hops = 1;
            while crate::sim::weapon_toggle::for_weapon_slot(slot)
                .map(|bit| disabled & bit != 0)
                .unwrap_or(false)
                && hops < Self::ALL.len()
            {
                slot = slot.cycle(step);
                hops += 1;
            }
        }
        slot
    }

    /// Whether this slot is forbidden by an OR-ed `weapon_toggle` mask.
    /// The wingman command channel maps to no bit and is never disabled.
    pub fn disabled_by(self, mask: u8) -> bool {
        crate::sim::weapon_toggle::for_weapon_slot(self)
            .map(|bit| mask & bit != 0)
            .unwrap_or(false)
    }
}

/// Per-slot ammunition/equipment counts. Artillery, wingman uses, and
/// Sidewinders are carried even though their fire behaviors are not yet
/// implemented; mission headers already provide independent counts for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeaponStores {
    pub cannon: i64,
    pub rockets: i64,
    pub stingers: i64,
    pub hellfires: i64,
    pub artillery: i64,
    pub wingmen: i64,
    pub sidewinders: i64,
}

/// Replace a Hellfire loadout with the retail GPS-Hellfire weapon pool.
/// Internally that pool occupies the Sidewinder byte lane; the HUD labels it
/// `GPS HELLFIRES`. The move overwrites the destination lanes rather than
/// creating ammunition, so a custom per-player loadout exactly follows its
/// selected Hellfire count while the normal Hellfire lanes are empty.
pub fn move_hellfires_to_gps_hellfires(capacity: &mut WeaponStores, stores: &mut WeaponStores) {
    capacity.sidewinders = capacity.hellfires;
    stores.sidewinders = stores.hellfires;
    capacity.hellfires = 0;
    stores.hellfires = 0;
}

/// Reverse [`move_hellfires_to_gps_hellfires`] for the single-player live
/// escape-menu toggle. Any already-fired GPS rounds stay fired because the
/// runtime count is the lane being moved back.
pub fn move_gps_hellfires_to_hellfires(capacity: &mut WeaponStores, stores: &mut WeaponStores) {
    capacity.hellfires = capacity.sidewinders;
    stores.hellfires = stores.sidewinders;
    capacity.sidewinders = 0;
    stores.sidewinders = 0;
}

impl WeaponStores {
    /// Oracle input-mapper initial weapon selection (`004acd60`, weapon-
    /// fire-spec §2): first nonzero loadout availability in strict cannon,
    /// rockets, Stinger, Hellfire order; artillery class 4 is the no-loadout
    /// fallback. Counts at or below zero are unavailable.
    pub fn oracle_initial_selection(&self) -> WeaponSlot {
        if self.cannon > 0 {
            WeaponSlot::Cannon
        } else if self.rockets > 0 {
            WeaponSlot::Rockets
        } else if self.stingers > 0 {
            WeaponSlot::Stingers
        } else if self.hellfires > 0 {
            WeaponSlot::Hellfires
        } else {
            WeaponSlot::Artillery
        }
    }

    /// Initial selection with the airframe's disabled classes filtered out.
    /// The scan keeps the oracle's cannon→rockets→Stinger→Hellfire order;
    /// artillery remains the no-valid-loadout fallback even if its own bit
    /// is masked, matching construction's fallback behavior.
    pub fn oracle_initial_selection_for_vehicle(&self, disabled_weapons: u8) -> WeaponSlot {
        let selection = self.oracle_initial_selection();
        if !selection.disabled_by(disabled_weapons) {
            return selection;
        }
        [
            WeaponSlot::Cannon,
            WeaponSlot::Rockets,
            WeaponSlot::Stingers,
            WeaponSlot::Hellfires,
        ]
        .into_iter()
        .find(|slot| self.ammunition(*slot) > 0 && !slot.disabled_by(disabled_weapons))
        .unwrap_or(WeaponSlot::Artillery)
    }

    /// Initial selection after Enhanced Hellfires has moved the Hellfire
    /// loadout into the GPS-Hellfire/Sidewinder lane. The stock oracle scan
    /// does not know that cheat-only lane; when the moved loadout was the
    /// first otherwise-selectable weapon, preserve that construction choice
    /// instead of falling through to the inert artillery fallback.
    pub fn gps_hellfire_replacement_initial_selection(&self, disabled_weapons: u8) -> WeaponSlot {
        let selection = self.oracle_initial_selection_for_vehicle(disabled_weapons);
        if selection == WeaponSlot::Artillery
            && self.sidewinders > 0
            && !WeaponSlot::Sidewinders.disabled_by(disabled_weapons)
        {
            WeaponSlot::Sidewinders
        } else {
            selection
        }
    }

    pub fn ammunition(&self, slot: WeaponSlot) -> i64 {
        match slot {
            WeaponSlot::Cannon => self.cannon,
            WeaponSlot::Rockets => self.rockets,
            WeaponSlot::Stingers => self.stingers,
            WeaponSlot::Hellfires => self.hellfires,
            WeaponSlot::Artillery => self.artillery,
            WeaponSlot::Wingman => self.wingmen,
            WeaponSlot::Sidewinders => self.sidewinders,
        }
    }

    pub fn ammunition_mut(&mut self, slot: WeaponSlot) -> &mut i64 {
        match slot {
            WeaponSlot::Cannon => &mut self.cannon,
            WeaponSlot::Rockets => &mut self.rockets,
            WeaponSlot::Stingers => &mut self.stingers,
            WeaponSlot::Hellfires => &mut self.hellfires,
            WeaponSlot::Artillery => &mut self.artillery,
            WeaponSlot::Wingman => &mut self.wingmen,
            WeaponSlot::Sidewinders => &mut self.sidewinders,
        }
    }

    /// Consume ammunition, saturating at zero. Returns whether the full
    /// requested amount was available before consumption.
    pub fn consume(&mut self, slot: WeaponSlot, rounds: i64) -> bool {
        let ammo = self.ammunition_mut(slot);
        if *ammo >= rounds {
            *ammo -= rounds;
            true
        } else {
            false
        }
    }

    /// Clamp every expendable store to the aircraft profile's per-class
    /// caps. Applied at loadout construction to both the runtime cells
    /// and the untruncated FARP capacities, so an airframe-limited class
    /// can never be carried or rearmed past its cap. Wingmen are not
    /// ammunition and stay uncapped.
    pub fn apply_store_caps(&mut self, caps: &WeaponStores) {
        self.cannon = self.cannon.min(caps.cannon);
        self.rockets = self.rockets.min(caps.rockets);
        self.stingers = self.stingers.min(caps.stingers);
        self.hellfires = self.hellfires.min(caps.hellfires);
        self.artillery = self.artillery.min(caps.artillery);
        self.sidewinders = self.sidewinders.min(caps.sidewinders);
    }

    /// One oracle FARP/depot service quantum. The byte-decoded cascade at
    /// `004ac5dc` services at most one family per eligible tick in priority
    /// order cannon, rockets, Stingers, Hellfires, Sidewinders. Cannon uses
    /// full dword arithmetic against the mission count; every non-cannon pool
    /// and cap is the mission count's low byte. Artillery and wingmen are not
    /// resupplied. Returns true when a family accepted service.
    pub fn oracle_farp_service(&mut self, capacity: &WeaponStores) -> bool {
        let cannon = self.cannon as u32;
        let cannon_cap = capacity.cannon as u32;
        if cannon < cannon_cap {
            let mut restocked = cannon.wrapping_add(10);
            if restocked > cannon_cap {
                restocked = cannon_cap;
            }
            self.cannon = restocked as i64;
            return true;
        }

        fn byte_pool(value: i64) -> u8 {
            value as u8
        }
        let rockets = byte_pool(self.rockets);
        let rocket_cap = byte_pool(capacity.rockets);
        if rockets < rocket_cap {
            let mut restocked = rockets.wrapping_add(2);
            if restocked > rocket_cap {
                restocked = rocket_cap;
            }
            self.rockets = restocked as i64;
            return true;
        }
        let stingers = byte_pool(self.stingers);
        let stinger_cap = byte_pool(capacity.stingers);
        if stingers < stinger_cap {
            self.stingers = stingers.wrapping_add(1) as i64;
            return true;
        }
        let hellfires = byte_pool(self.hellfires);
        let hellfire_cap = byte_pool(capacity.hellfires);
        if hellfires < hellfire_cap {
            self.hellfires = hellfires.wrapping_add(1) as i64;
            return true;
        }
        let sidewinders = byte_pool(self.sidewinders);
        let sidewinder_cap = byte_pool(capacity.sidewinders);
        if sidewinders < sidewinder_cap {
            self.sidewinders = sidewinders.wrapping_add(1) as i64;
            return true;
        }
        false
    }
}

impl Default for WeaponStores {
    /// Representative Comanche loadout used when no mission header is
    /// available. Mission loading normally replaces every count with the
    /// header's explicit per-slot values.
    fn default() -> Self {
        WeaponStores {
            cannon: 500,
            rockets: 38,
            stingers: 4,
            hellfires: 8,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
        }
    }
}

/// Ordnance visual-effect kinds - the oracle's effect type-template
/// identities from the asset-extraction-spec effect `.AI` table. These are
/// the visual types ordnance spawns: explosions are camera-facing flipbook
/// quads (BOOM move), smoke-trail segments are stationary velocity-tagged
/// ribbon primitives (GLUE plot, BOOM move - they do not integrate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    /// `DIRTBOOM` - green/snow-theater land explosion, type slot 2.
    /// `dirtboom.3do`, 23 frames.
    DirtBoom,
    /// `DUSTBOOM` - desert-theater land explosion, type slot 2.
    /// `dust.3do`, 30 frames. Both names occupy the same oracle type slot;
    /// the theater-selected `.AI` template is what differs.
    DustBoom,
    /// `WETBOOM` - water explosion, type slot 3. `wetu.3do`, 16 frames.
    WetBoom,
    /// `NUKEBOOM` - large explosion, type slot 9. `nuke2.3do`, 48 frames.
    NukeBoom,
    /// `AIRBOOM` - air explosion, type slot 0xb. `airboom.3do`, 19 frames.
    AirBoom,
    /// `DIRTHIT` - small bullet-impact effect, type slot 8. `sparks.3do`.
    DirtHit,
    /// `TRAIL` - rocket smoke-trail ribbon segment, type slot 0xf.
    /// `tra_h.3do` GLUE primitive; stationary once spawned.
    SmokeTrail,
    /// `SMOKE` - smoke puff template family, type slot 4.
    Smoke,
}

impl EffectKind {
    /// Oracle BOOM move-triple rate: ticks between flipbook frame advances
    /// (the countdown reload, first move parameter).
    pub fn flipbook_rate(self) -> i64 {
        match self {
            EffectKind::DirtBoom | EffectKind::DustBoom => 4,
            EffectKind::WetBoom => 7,
            EffectKind::NukeBoom => 3,
            EffectKind::AirBoom => 5,
            EffectKind::DirtHit => 5,
            EffectKind::SmokeTrail => 4,
            EffectKind::Smoke => 5,
        }
    }

    /// Hitpoint dword copied from the oracle effect template into the spawned
    /// effect object (effect spawn `004a86dc`, template +0xa0). For an
    /// explosion fitted with the blast-pulse tick vector this value is also
    /// the damage applied by each pulse (damage-model-spec §4.3); for purely
    /// visual effects it is inert template data.
    pub fn hit_points(self) -> i64 {
        match self {
            EffectKind::DirtBoom | EffectKind::DustBoom => 2,
            EffectKind::WetBoom => 1,
            EffectKind::NukeBoom => 3,
            EffectKind::AirBoom => 50,
            EffectKind::DirtHit => 1,
            EffectKind::SmokeTrail => 1,
            EffectKind::Smoke => 1,
        }
    }

    /// Oracle BOOM move-triple frame count (third move parameter) - equals
    /// the number of texture-frame face records in the effect model:
    /// 23 for DIRTBOOM, 19 for AIRBOOM, 16 for WETBOOM, 48 for NUKEBOOM,
    /// 8 for TRAIL (asset-extraction-spec flipbook table).
    pub fn flipbook_frames(self) -> i64 {
        match self {
            EffectKind::DirtBoom => 23,
            EffectKind::DustBoom => 30,
            EffectKind::WetBoom => 16,
            EffectKind::NukeBoom => 48,
            EffectKind::AirBoom => 19,
            EffectKind::DirtHit => 7,
            EffectKind::SmokeTrail => 8,
            EffectKind::Smoke => 32,
        }
    }

    /// Update-phase death tick of the oracle BOOM countdown recurrence.
    /// Construction zeroes both frame and countdown, so tick 1 immediately
    /// advances frame 0→1. Later advances occur every `rate` ticks, and the
    /// object deactivates on the advance that would reach the frame count:
    /// `1 + rate * (frames - 1)`, not the simplified `rate * frames`.
    pub fn ttl(self) -> i64 {
        1 + self.flipbook_rate() * (self.flipbook_frames() - 1)
    }

    /// Current flipbook frame index at a given effect age - the exact
    /// zero-initial-countdown recurrence, clamped to the final displayable
    /// frame. Age 0 is the construction frame; frame `n >= 1` first appears
    /// after `1 + (n - 1) * rate` object ticks.
    pub fn frame_at(self, age: i64) -> i64 {
        if age <= 0 {
            return 0;
        }
        (1 + (age - 1) / self.flipbook_rate()).min(self.flipbook_frames() - 1)
    }
}

/// Effect objects carry their visual kind in object flags bits 8..=11.
/// Effect objects spawn with zero low flag bits, so the encoding does not
/// collide with the oracle target-scan/team mask bits 0x10..0x80 used by
/// live objects.
pub const EFFECT_KIND_SHIFT: u32 = 8;
pub const EFFECT_KIND_MASK: u32 = 15 << EFFECT_KIND_SHIFT;

impl EffectKind {
    fn encode(self) -> u32 {
        match self {
            EffectKind::DirtBoom => 1,
            EffectKind::WetBoom => 2,
            EffectKind::NukeBoom => 3,
            EffectKind::AirBoom => 4,
            EffectKind::DirtHit => 5,
            EffectKind::SmokeTrail => 6,
            EffectKind::Smoke => 7,
            EffectKind::DustBoom => 8,
        }
    }

    /// Land-effect selection for oracle type slot 2. The theater loader binds
    /// DUSTBOOM instead of DIRTBOOM in desert missions; both are the same
    /// runtime slot with different artwork/frame count.
    pub fn land_for_theater(theater: cg_mission::Theater) -> Self {
        match theater {
            cg_mission::Theater::Desert => EffectKind::DustBoom,
            cg_mission::Theater::Green | cg_mission::Theater::Snow => EffectKind::DirtBoom,
        }
    }

    /// Encode this kind into a fresh object-flags word. Low bit 0x01 is
    /// the oracle effect constructor's nonzero active/valid byte; the kind
    /// metadata lives wholly outside that oracle byte.
    pub fn to_object_flags(self) -> u32 {
        1 | (self.encode() << EFFECT_KIND_SHIFT)
    }

    /// Decode the effect kind from an object flags word, if present.
    pub fn from_object_flags(flags: u32) -> Option<EffectKind> {
        match (flags & EFFECT_KIND_MASK) >> EFFECT_KIND_SHIFT {
            1 => Some(EffectKind::DirtBoom),
            2 => Some(EffectKind::WetBoom),
            3 => Some(EffectKind::NukeBoom),
            4 => Some(EffectKind::AirBoom),
            5 => Some(EffectKind::DirtHit),
            6 => Some(EffectKind::SmokeTrail),
            7 => Some(EffectKind::Smoke),
            8 => Some(EffectKind::DustBoom),
            _ => None,
        }
    }
}

/// Oracle smoke-trail emission windows per ordnance behavior
/// (ordnance-effects-spec and guided-weapons-spec truth table):
/// rockets emit burn-only, Stingers a sustained trail, Hellfires and
/// Sidewinders none at all.
pub mod smoke_windows {
    /// ROCK: puffs every 4th tick while 12 <= age <= 120 - burn-only.
    pub const ROCKET_START: i64 = 12;
    pub const ROCKET_END: i64 = 120;
    /// STGR: puffs every guidance (4th) tick while 12 <= age <= 720 -
    /// sustained trail.
    pub const STINGER_START: i64 = 12;
    pub const STINGER_END: i64 = 720;
    /// Emission cadence divisor - puffs spawn on integration ticks, when
    /// (age & 3) == 0 inside the ordnance tick.
    pub const CADENCE_MASK: i64 = 3;

    /// ROCK smoke emission test for one rocket age. The oracle emits on
    /// the rocket's own 4th-tick integration cadence inside the burn
    /// window, so the first puff appears at age 12 and the last at 120.
    pub fn rocket_emits(age: i64) -> bool {
        age & CADENCE_MASK == 0 && age >= ROCKET_START && age <= ROCKET_END
    }

    /// STGR smoke emission test - same cadence, sustained window.
    pub fn stinger_emits(age: i64) -> bool {
        age & CADENCE_MASK == 0 && age >= STINGER_START && age <= STINGER_END
    }
}

/// Oracle smoke-trail segment spawn encoding (ordnance-effects-spec):
/// the trail object's stored velocity is the rocket velocity ×4. Since the
/// BOOM move does not integrate position, the velocity field is a pure
/// trail-vector encoding - the ribbon tail reaches the rocket's position
/// of 4 ticks earlier, chaining adjacent segments into a continuous
/// stationary ribbon.
pub const TRAIL_VELOCITY_SCALE: i64 = 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_slot_numbering_is_stable() {
        assert_eq!(WeaponSlot::Cannon.index(), 0);
        assert_eq!(WeaponSlot::Rockets.index(), 1);
        assert_eq!(WeaponSlot::Stingers.index(), 2);
        assert_eq!(WeaponSlot::Hellfires.index(), 3);
        assert_eq!(WeaponSlot::Artillery.index(), 4);
        assert_eq!(WeaponSlot::Wingman.index(), 5);
        assert_eq!(WeaponSlot::Sidewinders.index(), 6);
    }

    #[test]
    fn weapon_cycle_wraps_in_slot_order() {
        assert_eq!(WeaponSlot::Cannon.cycle(1), WeaponSlot::Rockets);
        assert_eq!(WeaponSlot::Cannon.cycle(-1), WeaponSlot::Sidewinders);
        assert_eq!(WeaponSlot::Sidewinders.cycle(1), WeaponSlot::Cannon);
        assert_eq!(WeaponSlot::Hellfires.cycle(-2), WeaponSlot::Rockets);
    }

    #[test]
    fn oracle_initial_selection_is_first_nonzero_in_fixed_order() {
        assert_eq!(WeaponStores::default().oracle_initial_selection(), WeaponSlot::Cannon);
        let mut stores = WeaponStores { cannon: 0, rockets: 5, stingers: 4, hellfires: 8, artillery: 0, wingmen: 0, sidewinders: 0 };
        assert_eq!(stores.oracle_initial_selection(), WeaponSlot::Rockets);
        stores.rockets = 0;
        assert_eq!(stores.oracle_initial_selection(), WeaponSlot::Stingers);
        stores.stingers = 0;
        assert_eq!(stores.oracle_initial_selection(), WeaponSlot::Hellfires);
        stores.hellfires = 0;
        assert_eq!(stores.oracle_initial_selection(), WeaponSlot::Artillery);
    }

    #[test]
    fn vehicle_initial_selection_skips_disabled_classes() {
        let stores = WeaponStores::default();
        assert_eq!(
            stores.oracle_initial_selection_for_vehicle(crate::sim::weapon_toggle::CANNON),
            WeaponSlot::Rockets
        );
        assert_eq!(
            stores.oracle_initial_selection_for_vehicle(
                crate::sim::weapon_toggle::CANNON
                    | crate::sim::weapon_toggle::ROCKETS
                    | crate::sim::weapon_toggle::STINGERS
                    | crate::sim::weapon_toggle::HELLFIRES
            ),
            WeaponSlot::Artillery
        );
    }

    #[test]
    fn gps_hellfire_replacement_can_be_initial_selection() {
        let mut stores = WeaponStores {
            cannon: 0,
            rockets: 0,
            stingers: 0,
            hellfires: 0,
            artillery: 0,
            wingmen: 0,
            sidewinders: 7,
        };
        assert_eq!(
            stores.gps_hellfire_replacement_initial_selection(0),
            WeaponSlot::Sidewinders
        );
        assert_eq!(
            stores.gps_hellfire_replacement_initial_selection(crate::sim::weapon_toggle::SIDEWINDERS),
            WeaponSlot::Artillery
        );
        stores.rockets = 2;
        assert_eq!(
            stores.gps_hellfire_replacement_initial_selection(0),
            WeaponSlot::Rockets,
            "the replacement does not reorder GPS Hellfires ahead of the oracle's earlier classes"
        );
    }

    #[test]
    fn consuming_cannon_rounds_requires_a_complete_burst() {
        let mut stores = WeaponStores::default();
        assert!(stores.consume(WeaponSlot::Cannon, 2));
        assert_eq!(stores.cannon, 498);
        stores.cannon = 1;
        assert!(!stores.consume(WeaponSlot::Cannon, 2));
        assert_eq!(stores.cannon, 1, "partial bursts are not consumed");
    }

    #[test]
    fn farp_service_prioritizes_cannon_and_clamps_to_dword_cap() {
        let capacity = WeaponStores::default();
        let mut stores = WeaponStores { cannon: 495, rockets: 0, ..capacity };
        assert!(stores.oracle_farp_service(&capacity));
        assert_eq!(stores.cannon, 500, "+10 saturates at the full dword cap");
        assert_eq!(stores.rockets, 0, "only one family is serviced per tick");
        assert!(stores.oracle_farp_service(&capacity));
        assert_eq!(stores.rockets, 2, "rockets are next once cannon is full");
    }

    #[test]
    fn farp_service_uses_low_byte_caps_and_single_missile_steps() {
        let capacity = WeaponStores {
            cannon: 0,
            rockets: 38,
            stingers: 4,
            hellfires: 8,
            artillery: 0,
            wingmen: 0,
            sidewinders: 6,
        };
        let mut stores = WeaponStores { cannon: 0, rockets: 37, stingers: 4, hellfires: 7, artillery: 0, wingmen: 0, sidewinders: 6 };
        assert!(stores.oracle_farp_service(&capacity));
        assert_eq!(stores.rockets, 38, "+2 clamps at the byte cap");
        stores.hellfires = 7;
        assert!(stores.oracle_farp_service(&capacity));
        assert_eq!(stores.hellfires, 8, "Hellfires increment by one after earlier families are full");
        assert!(!stores.oracle_farp_service(&capacity), "artillery is absent and cannot create a service pulse");
    }

    #[test]
    fn farp_service_preserves_oracle_byte_overflow_quirks() {
        let capacity = WeaponStores {
            cannon: 0,
            rockets: 255,
            stingers: 0,
            hellfires: 0,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
        };
        let mut stores = WeaponStores { rockets: 254, ..capacity };
        assert!(stores.oracle_farp_service(&capacity));
        assert_eq!(stores.rockets, 0, "byte +2 wraps before the cap comparison, exactly like the oracle");

        let zero_capacity = WeaponStores { rockets: 256, ..capacity };
        let mut stores = WeaponStores { rockets: 0, ..zero_capacity };
        assert!(!stores.oracle_farp_service(&zero_capacity), "a cap whose low byte is zero never resupplies rockets");
    }

    #[test]
    fn effect_flipbook_tables_match_extracted_ai_move_triples() {
        // Asset-extraction-spec effect .AI table: move triples are
        // (rate, control, frames); frame counts equal the models' texture
        // frame face-record counts.
        assert_eq!((EffectKind::AirBoom.flipbook_rate(), EffectKind::AirBoom.flipbook_frames()), (5, 19));
        assert_eq!((EffectKind::DirtBoom.flipbook_rate(), EffectKind::DirtBoom.flipbook_frames()), (4, 23));
        assert_eq!((EffectKind::DustBoom.flipbook_rate(), EffectKind::DustBoom.flipbook_frames()), (4, 30));
        assert_eq!((EffectKind::WetBoom.flipbook_rate(), EffectKind::WetBoom.flipbook_frames()), (7, 16));
        assert_eq!((EffectKind::NukeBoom.flipbook_rate(), EffectKind::NukeBoom.flipbook_frames()), (3, 48));
        assert_eq!((EffectKind::DirtHit.flipbook_rate(), EffectKind::DirtHit.flipbook_frames()), (5, 7));
        assert_eq!((EffectKind::SmokeTrail.flipbook_rate(), EffectKind::SmokeTrail.flipbook_frames()), (4, 8));
    }

    #[test]
    fn effect_ttl_is_zero_countdown_recurrence_death_tick() {
        // Oracle construction zeroes the countdown, making the first frame
        // advance immediate at tick 1: death tick 1 + rate*(frames-1).
        assert_eq!(EffectKind::SmokeTrail.ttl(), 29);
        assert_eq!(EffectKind::AirBoom.ttl(), 91);
        assert_eq!(EffectKind::DirtBoom.ttl(), 89);
        assert_eq!(EffectKind::DustBoom.ttl(), 117);
        assert_eq!(EffectKind::NukeBoom.ttl(), 142);
    }

    #[test]
    fn flipbook_frame_advances_immediately_then_on_rate_cadence() {
        // TRAIL: frame 0 only before the first tick. Tick 1 advances to
        // frame 1; later advances occur every 4 ticks. Frame 7 appears at
        // age 25 and remains displayable until death at age 29.
        assert_eq!(EffectKind::SmokeTrail.frame_at(0), 0);
        assert_eq!(EffectKind::SmokeTrail.frame_at(1), 1);
        assert_eq!(EffectKind::SmokeTrail.frame_at(4), 1);
        assert_eq!(EffectKind::SmokeTrail.frame_at(5), 2);
        assert_eq!(EffectKind::SmokeTrail.frame_at(25), 7);
        assert_eq!(EffectKind::SmokeTrail.frame_at(28), 7);
    }

    #[test]
    fn rocket_smoke_window_is_burn_only_fourth_tick_cadence() {
        // Ordnance spec: puffs every 4th tick, ages 12..=120 inclusive.
        assert!(!smoke_windows::rocket_emits(8));
        assert!(!smoke_windows::rocket_emits(11));
        assert!(smoke_windows::rocket_emits(12));
        assert!(!smoke_windows::rocket_emits(13));
        assert!(smoke_windows::rocket_emits(120));
        assert!(!smoke_windows::rocket_emits(124));
        // 28 puffs total over the burn window: ages 12,16,...,120.
        let count = (0..=200).filter(|&age| smoke_windows::rocket_emits(age)).count();
        assert_eq!(count, 28);
    }

    #[test]
    fn stinger_smoke_window_is_sustained() {
        assert!(!smoke_windows::stinger_emits(8));
        assert!(smoke_windows::stinger_emits(12));
        assert!(smoke_windows::stinger_emits(720));
        assert!(!smoke_windows::stinger_emits(724));
        let count = (0..=1020).filter(|&age| smoke_windows::stinger_emits(age)).count();
        assert_eq!(count, 178);
    }

    #[test]
    fn effect_kind_flags_roundtrip() {
        for kind in [
            EffectKind::DirtBoom,
            EffectKind::DustBoom,
            EffectKind::WetBoom,
            EffectKind::NukeBoom,
            EffectKind::AirBoom,
            EffectKind::DirtHit,
            EffectKind::SmokeTrail,
            EffectKind::Smoke,
        ] {
            let flags = kind.to_object_flags();
            assert_eq!(flags & crate::object::object_flags::FLAGS_BYTE, 1, "effect constructors carry only the oracle active byte in low bits");
            assert_eq!(EffectKind::from_object_flags(flags), Some(kind));
        }
        assert_eq!(EffectKind::from_object_flags(0), None);
    }

    #[test]
    fn land_effect_type_slot_selects_theater_artwork() {
        assert_eq!(EffectKind::land_for_theater(cg_mission::Theater::Green), EffectKind::DirtBoom);
        assert_eq!(EffectKind::land_for_theater(cg_mission::Theater::Snow), EffectKind::DirtBoom);
        assert_eq!(EffectKind::land_for_theater(cg_mission::Theater::Desert), EffectKind::DustBoom);
    }
}
