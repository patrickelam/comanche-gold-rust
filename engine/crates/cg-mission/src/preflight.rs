//! Preflight loadout control model.
//!
//! Oracle anchors: ordnance callbacks 004bddae/004bddba/004bddc6/004bddd2/
//! 004bddde/004bddea, `loadout_control_cycle_state` 004bddf6, reset/
//! initialization 004bdf37, and EFAMS hardpoint-gate callback 004bdec6.
//! Quantity state is byte-wrapping: Hellfires cycle by one, Stingers by two,
//! and rockets by four. Each cycle occupies one hardpoint slot, so the package
//! size is both the ammunition quantum and the per-slot load.

use crate::mis::MissionHeader;

/// Adjustable ordnance families in oracle memory order at
/// DAT_004bc310/314/318.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrdnanceFamily {
    Hellfires,
    Stingers,
    Rockets,
}

impl OrdnanceFamily {
    pub const ALL: [Self; 3] = [Self::Hellfires, Self::Stingers, Self::Rockets];

    fn index(self) -> usize {
        match self {
            Self::Hellfires => 0,
            Self::Stingers => 1,
            Self::Rockets => 2,
        }
    }

    /// Ammunition quantum added or subtracted by one control activation.
    /// Byte-verified from the six small callbacks before 004bddf6.
    pub fn cycle_step(self) -> u8 {
        match self {
            Self::Hellfires => 1,
            Self::Stingers => 2,
            Self::Rockets => 4,
        }
    }
}

/// Packed oracle count lane: low byte current count, next byte target/default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CountCycle {
    current: u8,
    target: u8,
}

impl CountCycle {
    fn new(target: u8) -> Self {
        Self { current: target, target }
    }

    fn packed(self) -> u16 {
        u16::from(self.current) | (u16::from(self.target) << 8)
    }
}

/// Whether a hardpoint belongs to the always-present internal set or the
/// EFAMS external set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardpointArea {
    Internal,
    Efams,
}

/// Static layout slot in the oracle's 640×480 loadout design resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardpointLayout {
    pub x: i16,
    pub y: i16,
    pub area: HardpointArea,
}

/// Oracle hardpoint slot layout from the 14-entry auxiliary control table at
/// DAT_004ba3dc. The first six positions are reachable without EFAMS; the
/// following eight are outside the EFAMS boundary word at DAT_004ba43c.
pub const HARDPOINT_LAYOUT: [HardpointLayout; 14] = [
    HardpointLayout { x: 225, y: 237, area: HardpointArea::Internal },
    HardpointLayout { x: 389, y: 237, area: HardpointArea::Internal },
    HardpointLayout { x: 207, y: 245, area: HardpointArea::Internal },
    HardpointLayout { x: 407, y: 245, area: HardpointArea::Internal },
    HardpointLayout { x: 190, y: 252, area: HardpointArea::Internal },
    HardpointLayout { x: 424, y: 252, area: HardpointArea::Internal },
    HardpointLayout { x: 153, y: 221, area: HardpointArea::Efams },
    HardpointLayout { x: 462, y: 221, area: HardpointArea::Efams },
    HardpointLayout { x: 130, y: 221, area: HardpointArea::Efams },
    HardpointLayout { x: 485, y: 221, area: HardpointArea::Efams },
    HardpointLayout { x: 153, y: 246, area: HardpointArea::Efams },
    HardpointLayout { x: 463, y: 246, area: HardpointArea::Efams },
    HardpointLayout { x: 130, y: 246, area: HardpointArea::Efams },
    HardpointLayout { x: 485, y: 246, area: HardpointArea::Efams },
];

pub const INTERNAL_HARDPOINTS: usize = 6;
pub const TOTAL_HARDPOINTS: usize = 14;

/// Final byte counts copied over the mission-header stores by mission load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadoutStores {
    pub rockets: u8,
    pub stingers: u8,
    pub hellfires: u8,
    pub show_efams: bool,
}

/// Preflight loadout control state. This is the data/logic half of the oracle
/// screen; hit rectangles and drawing remain presentation integration work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadoutState {
    counts: [CountCycle; 3],
    default_show_efams: bool,
    show_efams: bool,
    occupants: [Option<OrdnanceFamily>; TOTAL_HARDPOINTS],
    increments_enabled: bool,
    controls_initialized: bool,
}

impl LoadoutState {
    /// Construct the oracle preflight state from mission-header lines 19/20/21,
    /// 26, and 34. Header integers are byte-truncated into the oracle count
    /// lanes. A zero line-34 byte invokes the reset/initialization pass;
    /// nonzero leaves the fixed training-mission state uninitialized.
    pub fn from_mission_header(header: &MissionHeader) -> Self {
        let mut state = Self {
            counts: [
                CountCycle::new(header.hellfire as u8),
                CountCycle::new(header.stingers as u8),
                CountCycle::new(header.rockets as u8),
            ],
            default_show_efams: header.show_efams,
            show_efams: header.show_efams,
            occupants: [None; TOTAL_HARDPOINTS],
            increments_enabled: true,
            controls_initialized: false,
        };
        if header.fixed_loadout_suppression as u8 == 0 {
            state.reset_to_defaults();
        }
        state
    }

    /// Oracle Reset/entry initialization 004bdf37. Counts restart at zero and
    /// positive cycles run in Hellfire, Stinger, rocket order until each
    /// current byte reaches its target byte or hardpoints are exhausted.
    pub fn reset_to_defaults(&mut self) {
        self.show_efams = self.default_show_efams;
        self.occupants = [None; TOTAL_HARDPOINTS];
        self.increments_enabled = true;
        self.controls_initialized = true;
        for cycle in &mut self.counts {
            cycle.current = 0;
        }
        for family in OrdnanceFamily::ALL {
            while self.count(family) != self.target(family) && self.increments_enabled {
                self.increment(family);
            }
        }
    }

    /// Restore a previously published final store selection. Count lanes are
    /// rebuilt through the same hardpoint allocation path as manual control
    /// activation; values not representable in the active EFAMS boundary
    /// saturate at the available hardpoints exactly as repeated activation
    /// would.
    pub fn apply_stores(&mut self, stores: LoadoutStores) {
        self.show_efams = stores.show_efams;
        self.occupants = [None; TOTAL_HARDPOINTS];
        self.increments_enabled = true;
        self.controls_initialized = true;
        for cycle in &mut self.counts {
            cycle.current = 0;
        }
        for family in OrdnanceFamily::ALL {
            let requested = match family {
                OrdnanceFamily::Hellfires => stores.hellfires,
                OrdnanceFamily::Stingers => stores.stingers,
                OrdnanceFamily::Rockets => stores.rockets,
            };
            for _ in 0..TOTAL_HARDPOINTS {
                if self.count(family) == requested || !self.increment(family) {
                    break;
                }
            }
        }
    }

    /// Whether the oracle initialization pass has run. Training missions with
    /// header line 34 nonzero skip it at screen entry.
    pub fn controls_initialized(&self) -> bool {
        self.controls_initialized
    }

    pub fn show_efams(&self) -> bool {
        self.show_efams
    }

    pub fn count(&self, family: OrdnanceFamily) -> u8 {
        self.counts[family.index()].current
    }

    pub fn target(&self, family: OrdnanceFamily) -> u8 {
        self.counts[family.index()].target
    }

    /// The oracle's packed low-word lane for diagnostic and control-table
    /// integration: low byte current count, high byte target/default count.
    pub fn packed_count(&self, family: OrdnanceFamily) -> u16 {
        self.counts[family.index()].packed()
    }

    pub fn increment_enabled(&self) -> bool {
        self.increments_enabled
    }

    pub fn decrement_enabled(&self, family: OrdnanceFamily) -> bool {
        self.count(family) != 0
    }

    /// Current hardpoint occupants in oracle slot order. `None` is a free
    /// slot; slots outside the active EFAMS boundary remain unoccupied.
    pub fn hardpoint_occupants(&self) -> [Option<OrdnanceFamily>; TOTAL_HARDPOINTS] {
        self.occupants
    }

    fn active_slot_count(&self) -> usize {
        if self.show_efams {
            TOTAL_HARDPOINTS
        } else {
            INTERNAL_HARDPOINTS
        }
    }

    fn first_free_active_slot(&self) -> Option<usize> {
        self.occupants[..self.active_slot_count()]
            .iter()
            .position(Option::is_none)
    }

    /// Positive ordnance control activation. One activation adds the family
    /// quantum with byte wrapping and consumes the first free active slot.
    /// When no active slot remains, all three family increment controls enter
    /// the oracle's disabled high-bit state.
    pub fn increment(&mut self, family: OrdnanceFamily) -> bool {
        if !self.increments_enabled {
            return false;
        }
        let Some(slot) = self.first_free_active_slot() else {
            self.increments_enabled = false;
            return false;
        };
        let cycle = &mut self.counts[family.index()];
        cycle.current = cycle.current.wrapping_add(family.cycle_step());
        self.occupants[slot] = Some(family);
        if self.first_free_active_slot().is_none() {
            self.increments_enabled = false;
        }
        true
    }

    /// Negative ordnance control activation. The oracle subtracts the family
    /// quantum with byte wrapping, frees the last slot occupied by that
    /// family in reverse slot order, and re-enables all increment controls.
    pub fn decrement(&mut self, family: OrdnanceFamily) -> bool {
        if !self.decrement_enabled(family) {
            return false;
        }
        let cycle = &mut self.counts[family.index()];
        cycle.current = cycle.current.wrapping_sub(family.cycle_step());
        if let Some(slot) = self
            .occupants
            .iter()
            .rposition(|occupant| *occupant == Some(family))
        {
            self.occupants[slot] = None;
        }
        self.increments_enabled = true;
        true
    }

    /// EFAMS boundary toggle callback 004bdec6. Turning EFAMS off walks the
    /// eight external slots and decrements away their occupants before the
    /// boundary closes; turning it on exposes those slots as free capacity.
    /// The toggle does not restore ordnance when EFAMS is turned back on.
    pub fn toggle_efams(&mut self) {
        if self.show_efams {
            let external: Vec<OrdnanceFamily> = self.occupants[INTERNAL_HARDPOINTS..]
                .iter()
                .flatten()
                .copied()
                .collect();
            for family in external {
                self.decrement(family);
            }
            self.show_efams = false;
            // The oracle's closing scan disables all increment controls only
            // when every internal slot is occupied. Any free internal slot
            // leaves them enabled after the external deallocation pass.
            self.increments_enabled = self.occupants[..INTERNAL_HARDPOINTS]
                .iter()
                .any(Option::is_none);
        } else {
            self.show_efams = true;
            self.increments_enabled = true;
        }
    }

    /// Values copied over mission-header stores before object initialization.
    /// Cannon, artillery, wingmen, and sidewinders are not preflight-adjusted
    /// by this oracle path.
    pub fn stores(&self) -> LoadoutStores {
        LoadoutStores {
            rockets: self.count(OrdnanceFamily::Rockets),
            stingers: self.count(OrdnanceFamily::Stingers),
            hellfires: self.count(OrdnanceFamily::Hellfires),
            show_efams: self.show_efams,
        }
    }
}

/// Parsed preflight resources plus the mutable loadout state for one mission.
#[derive(Debug, Clone)]
pub struct PreflightMission {
    pub ord: Option<crate::ord::OrdFile>,
    pub jim: Option<crate::jim::JimFile>,
    pub loadout: LoadoutState,
}

impl PreflightMission {
    pub fn new(
        header: &MissionHeader,
        ord: Option<crate::ord::OrdFile>,
        jim: Option<crate::jim::JimFile>,
    ) -> Self {
        Self {
            ord,
            jim,
            loadout: LoadoutState::from_mission_header(header),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(hellfires: i32, stingers: i32, rockets: i32, show_efams: bool, fixed_loadout_suppression: i32) -> MissionHeader {
        MissionHeader {
            terrain_camo: String::new(),
            color_map: String::new(),
            elevation_map: String::new(),
            character_map: String::new(),
            char_displacement: String::new(),
            char_shader: String::new(),
            char_color: String::new(),
            cloud_layer: String::new(),
            sky_gradient: String::new(),
            sun_object: String::new(),
            star_field: String::new(),
            sun_slope: 0,
            lowest_elevation: 0,
            cloud_layer_feet: 0,
            terrain_scale_bits: 0,
            gamma: 0,
            saturation: 0,
            rgb: [0; 3],
            cannon_rounds: 0,
            rockets,
            stingers,
            hellfire: hellfires,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            line_of_sight: false,
            line_of_sight_byte: 0,
            show_efams,
            music: String::new(),
            mission_type: 0,
            copilot: false,
            copilot_byte: 0,
            ideal_altitude: 0,
            magic_pal: 0,
            obj_weight: 0,
            snowfall: 0,
            fixed_loadout_suppression,
        }
    }

    #[test]
    fn initialization_uses_package_steps_and_all_fourteen_efams_slots() {
        let state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 2);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 2);
        assert_eq!(state.count(OrdnanceFamily::Rockets), 44);
        assert_eq!(state.packed_count(OrdnanceFamily::Rockets), 44 | (44 << 8));
        assert!(!state.increment_enabled(), "2+1+11 hardpoint loads fill all 14 slots");
        let occupants = state.hardpoint_occupants();
        assert_eq!(occupants[0], Some(OrdnanceFamily::Hellfires));
        assert_eq!(occupants[1], Some(OrdnanceFamily::Hellfires));
        assert_eq!(occupants[2], Some(OrdnanceFamily::Stingers));
        assert!(occupants[3..].iter().all(|slot| *slot == Some(OrdnanceFamily::Rockets)));
        assert_eq!(
            state.stores(),
            LoadoutStores { rockets: 44, stingers: 2, hellfires: 2, show_efams: true }
        );
    }

    #[test]
    fn internal_only_capacity_clips_initialization_when_slots_fill() {
        let state = LoadoutState::from_mission_header(&header(0, 0, 56, false, 0));
        assert_eq!(state.count(OrdnanceFamily::Rockets), 24);
        assert!(!state.increment_enabled());
        assert!(state.hardpoint_occupants()[..INTERNAL_HARDPOINTS]
            .iter()
            .all(|slot| *slot == Some(OrdnanceFamily::Rockets)));
    }

    #[test]
    fn decrement_and_increment_move_in_family_quanta() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        assert!(state.decrement(OrdnanceFamily::Rockets));
        assert_eq!(state.count(OrdnanceFamily::Rockets), 40);
        assert!(state.increment_enabled());
        assert_eq!(state.hardpoint_occupants()[13], None);
        assert!(state.increment(OrdnanceFamily::Rockets));
        assert_eq!(state.count(OrdnanceFamily::Rockets), 44);
        assert!(!state.increment_enabled());

        assert!(state.decrement(OrdnanceFamily::Stingers));
        assert_eq!(state.count(OrdnanceFamily::Stingers), 0);
        assert!(!state.decrement_enabled(OrdnanceFamily::Stingers));
        assert!(state.increment(OrdnanceFamily::Stingers));
        assert_eq!(state.count(OrdnanceFamily::Stingers), 2);
    }

    #[test]
    fn closing_efams_deallocates_external_ordnance_without_restoring_it() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        state.toggle_efams();
        assert!(!state.show_efams());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 12);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 2);
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 2);
        assert!(state.hardpoint_occupants()[INTERNAL_HARDPOINTS..]
            .iter()
            .all(Option::is_none));
        assert!(!state.increment_enabled(), "the six internal slots remain full");

        state.toggle_efams();
        assert!(state.show_efams());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 12);
        assert!(state.increment_enabled(), "external slots return empty");
    }

    #[test]
    fn internal_partial_load_leaves_increment_enabled_after_efams_closes() {
        let mut state = LoadoutState::from_mission_header(&header(1, 0, 8, true, 0));
        state.toggle_efams();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 8);
        assert!(state.increment_enabled());
    }

    #[test]
    fn training_gate_skips_control_initialization_but_preserves_defaults() {
        let state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 1));
        assert!(!state.controls_initialized());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 44);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 2);
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 2);
        assert!(state.hardpoint_occupants().iter().all(Option::is_none));
    }

    #[test]
    fn reset_restores_header_defaults_and_efams_boundary() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        state.toggle_efams();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 12);
        state.reset_to_defaults();
        assert!(state.show_efams());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 44);
        assert!(!state.increment_enabled());
    }

    #[test]
    fn apply_stores_rebuilds_a_prior_selection_through_hardpoints() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        let stores = LoadoutStores {
            rockets: 8,
            stingers: 2,
            hellfires: 3,
            show_efams: false,
        };
        state.apply_stores(stores);
        assert_eq!(state.stores(), stores);
        assert_eq!(
            state
                .hardpoint_occupants()
                .iter()
                .flatten()
                .count(),
            2 + 1 + 3,
            "one hardpoint per family quantum"
        );
        assert!(state.hardpoint_occupants()[INTERNAL_HARDPOINTS..]
            .iter()
            .all(Option::is_none));
    }
}
