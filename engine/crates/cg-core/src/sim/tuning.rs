//! Optional per-group gameplay tuning profiles.
//!
//! Three independent profiles - `player`, `allies`, `enemies` - each
//! `Stock` by default. A profile carries three bounded percentage
//! multipliers (health, targeting/engagement distance, finite ammunition)
//! and a bitmask of weapon-category toggles. Every value is a plain
//! integer so the same profile is bit-identical on every peer and
//! in the host config file; `Stock` reproduces unmodified oracle behavior
//! exactly (no scaling math runs at all).
//!
//! Classification is observer/owner-side: the *scanning or firing* unit's
//! group selects the profile. A unit's own stored detection radius
//! (visibility signature) is never scaled - the observer's range factor is
//! applied to the candidate gate at scan time instead.

use crate::object::object_flags;

/// Which tuning profile governs a unit. `Neutral` is not a profile: units
/// without a team tag (and ordnance/effects/debris/wrecks) always simulate
/// stock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuningSide {
    /// Human-piloted helicopters: the local player in single-player, every
    /// player slot in multiplayer.
    Player,
    /// Friendly NPC units (good-team flag 0x80).
    Allies,
    /// Hostile NPC units (bad-team flag 0x40).
    Enemies,
}

impl TuningSide {
    pub const ALL: [TuningSide; 3] = [TuningSide::Player, TuningSide::Allies, TuningSide::Enemies];

    pub fn name(self) -> &'static str {
        match self {
            TuningSide::Player => "player",
            TuningSide::Allies => "allies",
            TuningSide::Enemies => "enemies",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TuningSide::Player => "Player",
            TuningSide::Allies => "Allies",
            TuningSide::Enemies => "Enemies",
        }
    }
}

/// Weapon-category toggle bits. A set bit in `GroupTuning::disabled_weapons`
/// prevents the unit from *firing* that category; it never grants a weapon
/// the unit did not already have. Categories cover every fire path that
/// exists: player weapon slots, NPC helicopter ordnance lanes, and ground
/// weapon helpers (direct guns share the cannon category; the GUN3
/// missile/rocket helper is `GroundMissiles`).
pub mod weapon_toggle {
    /// Player cannon slot and ground direct-fire guns (GUN1/GUN2/GUN4
    /// helpers, fixed GUN1-4 emplacements).
    pub const CANNON: u8 = 1 << 0;
    /// Unguided rocket lanes (player/NPC rocket stores, WMSL-class rocket
    /// helpers are covered by [`GROUND_MISSILES`] instead).
    pub const ROCKETS: u8 = 1 << 1;
    /// Stinger missile lane.
    pub const STINGERS: u8 = 1 << 2;
    /// Hellfire missile lane.
    pub const HELLFIRES: u8 = 1 << 3;
    /// Sidewinder missile lane.
    pub const SIDEWINDERS: u8 = 1 << 4;
    /// Artillery slot (player loadout class 4).
    pub const ARTILLERY: u8 = 1 << 5;
    /// Ground GUN3 missile/rocket helper (WMSL/TNK2 verbs).
    pub const GROUND_MISSILES: u8 = 1 << 6;
    /// Every defined toggle bit.
    pub const ALL: u8 = CANNON | ROCKETS | STINGERS | HELLFIRES | SIDEWINDERS | ARTILLERY | GROUND_MISSILES;

    /// `(bit, menu label)` pairs in display order.
    pub const LABELS: [(u8, &str); 7] = [
        (CANNON, "Cannon / autocannon"),
        (ROCKETS, "Rockets"),
        (STINGERS, "Stinger missiles"),
        (HELLFIRES, "Hellfire missiles"),
        (SIDEWINDERS, "Sidewinder missiles"),
        (ARTILLERY, "Artillery"),
        (GROUND_MISSILES, "Ground missiles"),
    ];

    /// `(bit, stable config/wire token)` pairs - the tokens are the
    /// persisted spelling used by the host config file, replay specs, and
    /// the multiplayer wire format.
    pub const NAMES: [(u8, &str); 7] = [
        (CANNON, "cannon"),
        (ROCKETS, "rockets"),
        (STINGERS, "stingers"),
        (HELLFIRES, "hellfires"),
        (SIDEWINDERS, "sidewinders"),
        (ARTILLERY, "artillery"),
        (GROUND_MISSILES, "ground_missiles"),
    ];

    /// Stable token for a toggle bit.
    pub fn name(bit: u8) -> Option<&'static str> {
        NAMES
            .iter()
            .find(|(toggle, _)| *toggle == bit)
            .map(|(_, token)| *token)
    }

    /// Toggle bit for a stable token (case-insensitive).
    pub fn bit_for_name(token: &str) -> Option<u8> {
        NAMES
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(token.trim()))
            .map(|(toggle, _)| *toggle)
    }

    /// Toggle bit governing a player weapon slot. `Wingman` is a command
    /// channel, not a weapon - it returns `None` and is never muted. The
    /// clean-room `Coax` class has no oracle toggle bit either; as a
    /// secondary gun it stays always-available like the wingman channel.
    pub fn for_weapon_slot(weapon_slot: crate::weapons::WeaponSlot) -> Option<u8> {
        use crate::weapons::WeaponSlot::*;
        Some(match weapon_slot {
            Cannon => CANNON,
            Rockets => ROCKETS,
            Stingers => STINGERS,
            Hellfires => HELLFIRES,
            Sidewinders => SIDEWINDERS,
            Artillery => ARTILLERY,
            Wingman | Coax => return None,
        })
    }
}

/// Bounded step limits, shared by the Options menu, config validation, and
/// the multiplayer wire validator. Percentages are integer percent
/// (100 = stock) and must land on a 25-point grid.
pub const TUNING_PERCENT_MIN: u16 = 25;
pub const TUNING_PERCENT_MAX: u16 = 400;
pub const TUNING_PERCENT_STEP: u16 = 25;

/// One group's tuning profile. All fields are plain integers; `Default`
/// (and [`GroupTuning::stock`]) is stock behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupTuning {
    /// Hull hit-points multiplier, percent. Applied once at object
    /// construction; the scaled value becomes both initial hull and the
    /// registration's max-health used by respawn/repair paths.
    pub health_percent: u16,
    /// Observer-side targeting/engagement distance multiplier, percent.
    /// Scales the candidate-radius gate of that unit's acquisition scans
    /// and NPC fire-control range decisions - never the target's stored
    /// visibility radius, LOS, classification, or projectile physics.
    pub range_percent: u16,
    /// Finite-ammunition multiplier, percent. Applied once at store
    /// construction with explicit round-half-up integer math and byte
    /// saturation for byte-sized lanes.
    pub ammo_percent: u16,
    /// Set bits disable firing of that weapon category at the unit's fire
    /// acceptance point.
    pub disabled_weapons: u8,
}

impl GroupTuning {
    pub const fn stock() -> Self {
        GroupTuning {
            health_percent: 100,
            range_percent: 100,
            ammo_percent: 100,
            disabled_weapons: 0,
        }
    }

    /// Whether every field is stock. Stock profiles skip all scaling math
    /// so oracle behavior stays byte-identical.
    pub fn is_stock(&self) -> bool {
        *self == GroupTuning::stock()
    }

    /// Field bounds check used by config, CLI, and wire validation.
    /// `health`/`range` accept 25..=400 on a 25 grid; `ammo` additionally
    /// accepts 0. Weapon bits outside [`weapon_toggle::ALL`] are rejected.
    pub fn is_valid(&self) -> bool {
        fn step_ok(value: u16, minimum: u16) -> bool {
            value >= minimum
                && value <= TUNING_PERCENT_MAX
                && (value - minimum) % TUNING_PERCENT_STEP == 0
        }
        // ammo uses its own minimum so 0 is representable.
        let ammo_ok = self.ammo_percent <= TUNING_PERCENT_MAX
            && self.ammo_percent % TUNING_PERCENT_STEP == 0;
        step_ok(self.health_percent, TUNING_PERCENT_MIN)
            && step_ok(self.range_percent, TUNING_PERCENT_MIN)
            && ammo_ok
            && self.disabled_weapons & !weapon_toggle::ALL == 0
    }

    /// Round-half-up percent scaling for a nonnegative count. Used for
    /// hit points and i64 ammunition stores; callers handle domain clamps.
    pub fn scale_count(&self, value: i64, percent: u16) -> i64 {
        if percent == 100 || value <= 0 {
            return value;
        }
        let scaled = (value as i128 * percent as i128 + 50) / 100;
        scaled.clamp(0, i64::MAX as i128) as i64
    }

    /// Hull hit-points scaling. A live object never spawns with zero hull:
    /// positive stock HP clamps to at least 1 after scaling.
    pub fn scale_hit_points(&self, base_value: i64) -> i64 {
        if self.is_stock() || base_value <= 0 {
            return base_value;
        }
        self.scale_count(base_value, self.health_percent).max(1)
    }

    /// Byte-lane ammunition scaling with explicit round-half-up math and
    /// saturation at the byte ceiling - the oracle's non-cannon stores are
    /// byte lanes (FARP resupply reads only the low byte).
    pub fn scale_ammo_byte(&self, base_value: u8) -> u8 {
        if self.is_stock() {
            return base_value;
        }
        ((base_value as u32 * self.ammo_percent as u32 + 50) / 100).min(255) as u8
    }

    /// i64 ammunition store scaling (player loadout counts). Non-cannon
    /// player stores are byte-semantic; callers pass `byte_lane` to clamp.
    pub fn scale_ammo_store(&self, base_value: i64, byte_lane: bool) -> i64 {
        if self.is_stock() || base_value <= 0 {
            return base_value;
        }
        let scaled = self.scale_count(base_value, self.ammo_percent);
        if byte_lane {
            scaled.min(255)
        } else {
            scaled
        }
    }

    /// Observer-side scan-range scaling of a candidate's stored detection
    /// radius. Integer round-half-up; saturates at `u32::MAX`.
    pub fn scale_scan_radius(&self, base_value: u32) -> u32 {
        if self.is_stock() {
            return base_value;
        }
        ((base_value as u64 * self.range_percent as u64 + 50) / 100).min(u32::MAX as u64) as u32
    }

    /// Whether firing `bit` (a [`weapon_toggle`] constant) is disabled.
    pub fn weapon_disabled(&self, bit: u8) -> bool {
        self.disabled_weapons & bit != 0
    }
}

impl Default for GroupTuning {
    fn default() -> Self {
        GroupTuning::stock()
    }
}

/// The complete tuning profile: one [`GroupTuning`] per side plus the
/// hostile-placement density multiplier used by mission construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameplayTuning {
    pub player: GroupTuning,
    pub allies: GroupTuning,
    pub enemies: GroupTuning,
    /// Percentage of the mission's initial hostile POS placements to
    /// instantiate. Values below 100 suppress an evenly distributed subset;
    /// values above 100 replicate an evenly distributed subset near their
    /// original placements. Construction-only and identical on every peer.
    pub enemy_count_percent: u16,
}

impl GameplayTuning {
    pub const fn stock() -> Self {
        GameplayTuning {
            player: GroupTuning::stock(),
            allies: GroupTuning::stock(),
            enemies: GroupTuning::stock(),
            enemy_count_percent: 100,
        }
    }

    pub fn is_stock(&self) -> bool {
        self.player.is_stock()
            && self.allies.is_stock()
            && self.enemies.is_stock()
            && self.enemy_count_percent == 100
    }

    pub fn is_valid(&self) -> bool {
        self.player.is_valid()
            && self.allies.is_valid()
            && self.enemies.is_valid()
            && self.enemy_count_percent >= TUNING_PERCENT_MIN
            && self.enemy_count_percent <= TUNING_PERCENT_MAX
            && (self.enemy_count_percent - TUNING_PERCENT_MIN) % TUNING_PERCENT_STEP == 0
    }

    pub fn group(&self, side: TuningSide) -> &GroupTuning {
        match side {
            TuningSide::Player => &self.player,
            TuningSide::Allies => &self.allies,
            TuningSide::Enemies => &self.enemies,
        }
    }

    pub fn group_mut(&mut self, side: TuningSide) -> &mut GroupTuning {
        match side {
            TuningSide::Player => &mut self.player,
            TuningSide::Allies => &mut self.allies,
            TuningSide::Enemies => &mut self.enemies,
        }
    }

    /// Team-flag classification shared by every consumer: object flags
    /// bit 0x80 is good-team (allies), 0x40 bad-team (enemies); anything
    /// else - including neutral objects - is stock (`None`). Player slots
    /// are resolved by the caller, which owns the slot table.
    pub fn side_for_team_flags(flags: u32) -> Option<TuningSide> {
        if flags & object_flags::GOOD_TEAM_BAD_TARGET != 0 {
            Some(TuningSide::Allies)
        } else if flags & object_flags::BAD_TEAM_GOOD_TARGET != 0 {
            Some(TuningSide::Enemies)
        } else {
            None
        }
    }
}

impl Default for GameplayTuning {
    fn default() -> Self {
        GameplayTuning::stock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_is_identity() {
        let tuning = GameplayTuning::stock();
        assert!(tuning.is_stock());
        assert!(tuning.is_valid());
        assert_eq!(tuning.player.scale_hit_points(100), 100);
        assert_eq!(tuning.player.scale_ammo_byte(38), 38);
        assert_eq!(tuning.player.scale_scan_radius(0x1234), 0x1234);
        assert!(!tuning.player.weapon_disabled(weapon_toggle::CANNON));
    }

    #[test]
    fn hit_points_round_half_up_and_clamp() {
        let boosted = GroupTuning { health_percent: 150, ..GroupTuning::stock() };
        assert_eq!(boosted.scale_hit_points(101), 152); // 151.5 -> 152
        assert_eq!(boosted.scale_hit_points(1), 2);
        let reduced = GroupTuning { health_percent: 25, ..GroupTuning::stock() };
        assert_eq!(reduced.scale_hit_points(3), 1, "positive hull never rounds to zero");
        assert_eq!(reduced.scale_hit_points(0), 0);
    }

    #[test]
    fn ammo_byte_saturates_at_255() {
        let boosted = GroupTuning { ammo_percent: 400, ..GroupTuning::stock() };
        assert_eq!(boosted.scale_ammo_byte(100), 255);
        assert_eq!(boosted.scale_ammo_byte(10), 40);
        let zeroed = GroupTuning { ammo_percent: 0, ..GroupTuning::stock() };
        assert_eq!(zeroed.scale_ammo_byte(200), 0);
        assert!(GroupTuning { ammo_percent: 0, ..GroupTuning::stock() }.is_valid());
    }

    #[test]
    fn validation_rejects_off_grid_and_unknown_bits() {
        assert!(!GroupTuning { health_percent: 30, ..GroupTuning::stock() }.is_valid());
        assert!(!GroupTuning { health_percent: 10, ..GroupTuning::stock() }.is_valid());
        assert!(!GroupTuning { range_percent: 0, ..GroupTuning::stock() }.is_valid());
        assert!(!GroupTuning { ammo_percent: 30, ..GroupTuning::stock() }.is_valid());
        assert!(!GroupTuning { disabled_weapons: 0x80, ..GroupTuning::stock() }.is_valid());
        assert!(GroupTuning { ammo_percent: 400, health_percent: 400, range_percent: 25, disabled_weapons: weapon_toggle::ALL }.is_valid());
    }

    #[test]
    fn team_flags_classify_sides() {
        assert_eq!(GameplayTuning::side_for_team_flags(0x80), Some(TuningSide::Allies));
        assert_eq!(GameplayTuning::side_for_team_flags(0x40), Some(TuningSide::Enemies));
        assert_eq!(GameplayTuning::side_for_team_flags(0x00), None);
        assert_eq!(GameplayTuning::side_for_team_flags(0x20), None, "priority bit alone is neutral");
    }
}
