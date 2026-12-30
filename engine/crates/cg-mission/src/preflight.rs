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

/// Screen positions for one airframe's hardpoint geometry. The oracle
/// Comanche geometry returns the captured DAT_004ba3dc table verbatim.
/// Other geometries synthesize a symmetric spread in the same idiom:
/// slots allocated in alternating left/right pairs walking outward from
/// the fuselage, rows alternating like the oracle's EFAMS rows. These
/// positions are cosmetic placeholders until per-aircraft artwork lands;
/// slot ORDER is the gameplay-relevant part and follows the oracle's
/// inner-to-outer allocation.
pub fn hardpoint_layout_for(base: usize, efams: usize) -> Vec<HardpointLayout> {
    if base == INTERNAL_HARDPOINTS && efams == TOTAL_HARDPOINTS - INTERNAL_HARDPOINTS {
        return HARDPOINT_LAYOUT.to_vec();
    }
    let total = (base + efams).min(MAX_HARDPOINTS);
    let mut layout = Vec::with_capacity(total);
    let per_side = total.div_ceil(2);
    for slot in 0..total {
        let side = slot % 2;
        let pair = slot / 2;
        // Pairs spread outward from beside the fuselage (±90) to the wing
        // tips (±175), mirroring the oracle table's x=307 mirror line.
        let offset = if per_side > 1 {
            90 + pair as i16 * 85 / (per_side as i16 - 1)
        } else {
            90
        };
        let x = if side == 0 { 307 - offset } else { 307 + offset };
        let y = if pair % 2 == 0 { 246 } else { 221 };
        let area = if slot < base {
            HardpointArea::Internal
        } else {
            HardpointArea::Efams
        };
        layout.push(HardpointLayout { x, y, area });
    }
    layout
}

pub const INTERNAL_HARDPOINTS: usize = 6;
pub const TOTAL_HARDPOINTS: usize = 14;
/// Storage width of the occupants table: the largest hardpoint geometry any
/// flyable airframe exposes. The oracle Comanche uses 14 of the slots; the
/// Apache's four quad-rail pylons want 16. The Soviet rocket-truck fits go
/// much wider - the Mi-8's forty-eight stations realize the historical
/// 192-round UB-32 volume at the 4-per-slot quantum. Slots past what the
/// loadout artwork visualizes still allocate and fire; slot ORDER is the
/// gameplay-relevant part and follows the oracle's inner-to-outer
/// allocation.
pub const MAX_HARDPOINTS: usize = 48;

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
    /// Mission-header default targets in family index order. Aircraft-specific
    /// targets can replace the active count lanes, but switching back to an
    /// aircraft without its own default restores these originals.
    mission_targets: [u8; 3],
    default_show_efams: bool,
    show_efams: bool,
    occupants: [Option<OrdnanceFamily>; MAX_HARDPOINTS],
    increments_enabled: bool,
    controls_initialized: bool,
    /// Host deviation: airframes without EFAMS capability (every helicopter
    /// except the Comanche) never expose the external slots. The oracle
    /// knows only the Comanche, so the flag defaults to capable and the
    /// host clamps it when a non-EFAMS aircraft is selected.
    efams_capable: bool,
    /// Host deviation: per-airframe hardpoint geometry. `base_slots` is the
    /// always-present set (the oracle's six internal bays on the Comanche,
    /// the sixteen stub-wing pylons on the Apache); `efams_slots` is the
    /// additional capacity the EFAMS boundary exposes. Both default to the
    /// oracle Comanche geometry, keeping oracle allocation order identical.
    base_slots: usize,
    efams_slots: usize,
    /// Host deviation: per-family store caps in rounds, indexed like the
    /// count lanes (Hellfires, Stingers, Rockets). The oracle knows no
    /// caps - u16::MAX never binds, so the stock path is bit-exact. A
    /// capped family refuses increments past the cap even while hardpoint
    /// slots remain free.
    caps: [u16; 3],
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
            mission_targets: [header.hellfire as u8, header.stingers as u8, header.rockets as u8],
            default_show_efams: header.show_efams,
            show_efams: header.show_efams,
            occupants: [None; MAX_HARDPOINTS],
            increments_enabled: true,
            controls_initialized: false,
            efams_capable: true,
            base_slots: INTERNAL_HARDPOINTS,
            efams_slots: TOTAL_HARDPOINTS - INTERNAL_HARDPOINTS,
            caps: [u16::MAX; 3],
        };
        if header.fixed_loadout_suppression as u8 == 0 {
            state.reset_to_defaults();
        }
        state
    }

    /// Clamp EFAMS capability for the selected airframe. Dropping capability
    /// runs the same external-deallocation pass the oracle toggle uses, so
    /// ordnance never sits in slots the aircraft does not have. Restoring
    /// capability only re-exposes the toggle; slots stay empty until the
    /// pilot fills them, matching the oracle's no-restore semantics.
    pub fn set_efams_capable(&mut self, capable: bool) {
        if self.efams_capable == capable {
            return;
        }
        self.efams_capable = capable;
        if !capable && self.show_efams {
            self.toggle_efams();
        }
    }

    pub fn efams_capable(&self) -> bool {
        self.efams_capable
    }

    /// Install active default targets in family order. The next
    /// `reset_to_defaults` allocates toward these counts; manual edits after
    /// that reset still belong to the pilot.
    pub fn set_default_targets(&mut self, hellfires: u8, stingers: u8, rockets: u8) {
        self.counts[0].target = hellfires;
        self.counts[1].target = stingers;
        self.counts[2].target = rockets;
    }

    /// Restore the mission-header targets after an aircraft-specific default
    /// was active. This preserves the oracle behavior of aircraft such as the
    /// Comanche family that have no authored ordnance override.
    pub fn restore_mission_default_targets(&mut self) {
        self.set_default_targets(
            self.mission_targets[0],
            self.mission_targets[1],
            self.mission_targets[2],
        );
    }

    /// Oracle Reset/entry initialization 004bdf37. Counts restart at zero and
    /// positive cycles run in Hellfire, Stinger, rocket order until each
    /// current byte reaches its target byte or hardpoints are exhausted.
    pub fn reset_to_defaults(&mut self) {
        self.show_efams = self.default_show_efams && self.efams_capable;
        self.occupants = [None; MAX_HARDPOINTS];
        self.increments_enabled = true;
        self.controls_initialized = true;
        for cycle in &mut self.counts {
            cycle.current = 0;
        }
        for family in OrdnanceFamily::ALL {
            while self.count(family) != self.target(family) && self.increments_enabled {
                // A false return means the family is blocked - slots full
                // or a store cap below the target. Without the break a
                // capped family would loop forever chasing an unreachable
                // target byte.
                if !self.increment(family) {
                    break;
                }
            }
        }
    }

    /// Restore a previously published final store selection. Count lanes are
    /// rebuilt through the same hardpoint allocation path as manual control
    /// activation; values not representable in the active EFAMS boundary
    /// saturate at the available hardpoints exactly as repeated activation
    /// would.
    pub fn apply_stores(&mut self, stores: LoadoutStores) {
        self.show_efams = stores.show_efams && self.efams_capable;
        self.occupants = [None; MAX_HARDPOINTS];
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
            for _ in 0..MAX_HARDPOINTS {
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
    /// slot; slots outside the active EFAMS boundary remain unoccupied. The
    /// table is MAX_HARDPOINTS wide; entries past the airframe's geometry
    /// are always `None`.
    pub fn hardpoint_occupants(&self) -> [Option<OrdnanceFamily>; MAX_HARDPOINTS] {
        self.occupants
    }

    /// Slot counts the active airframe exposes: (always-present base,
    /// additional EFAMS-boundary slots).
    pub fn hardpoint_geometry(&self) -> (usize, usize) {
        (self.base_slots, self.efams_slots)
    }

    /// Host deviation: install the selected airframe's hardpoint geometry.
    /// Occupants past the new active boundary deallocate through the same
    /// decrement path the EFAMS closing scan uses, so the family count lanes
    /// stay consistent with the slot table. Geometry matching the current
    /// values is a no-op, keeping the oracle Comanche path bit-exact.
    pub fn set_hardpoint_geometry(&mut self, base: usize, efams: usize) {
        let base = base.min(MAX_HARDPOINTS);
        let efams = efams.min(MAX_HARDPOINTS - base);
        if base == self.base_slots && efams == self.efams_slots {
            return;
        }
        self.base_slots = base;
        self.efams_slots = efams;
        let active = self.active_slot_count();
        let dead: Vec<OrdnanceFamily> = self.occupants[active..]
            .iter()
            .flatten()
            .copied()
            .collect();
        for family in dead {
            self.decrement(family);
        }
        self.increments_enabled = self.occupants[..active].iter().any(Option::is_none);
    }

    /// Host deviation: install per-family store caps in rounds (Hellfires,
    /// Stingers, Rockets; u16::MAX uncapped). Counts past a new cap are
    /// clipped down through the ordinary decrement path - freeing their
    /// hardpoint slots in reverse order - so switching airframes never
    /// leaves ordnance aboard that the new mount cannot carry.
    pub fn set_store_caps(&mut self, caps: [u16; 3]) {
        self.caps = caps;
        for family in OrdnanceFamily::ALL {
            while u16::from(self.count(family)) > caps[family.index()] {
                if !self.decrement(family) {
                    break;
                }
            }
        }
    }

    /// Per-family cap in rounds; u16::MAX is uncapped (oracle stock).
    pub fn store_cap(&self, family: OrdnanceFamily) -> u16 {
        self.caps[family.index()]
    }

    /// Host deviation: overwrite the working count targets (Hellfires,
    /// Stingers, Rockets order). Platform selection installs the selected
    /// vehicle's authored default fit so the reset control and the entry
    /// initialization pass converge on that fit rather than the mission
    /// header's helicopter-authored bytes.
    pub fn set_target_counts(&mut self, targets: [u8; 3]) {
        for (cycle, target) in self.counts.iter_mut().zip(targets) {
            cycle.target = target;
        }
    }

    /// Restore the mission-header targets captured at construction - the
    /// aircraft-selection counterpart of [`Self::set_target_counts`].
    pub fn restore_mission_targets(&mut self) {
        self.set_target_counts(self.mission_targets);
    }

    fn active_slot_count(&self) -> usize {
        if self.show_efams {
            self.base_slots + self.efams_slots
        } else {
            self.base_slots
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
    /// the oracle's disabled high-bit state. A family at its per-aircraft
    /// store cap refuses the activation without disturbing the shared
    /// control state - other families may still have headroom.
    pub fn increment(&mut self, family: OrdnanceFamily) -> bool {
        if !self.increments_enabled {
            return false;
        }
        let cycle = &self.counts[family.index()];
        if u16::from(cycle.current) + u16::from(family.cycle_step()) > self.caps[family.index()] {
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
            let external: Vec<OrdnanceFamily> = self.occupants[self.base_slots..]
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
            self.increments_enabled = self.occupants[..self.base_slots]
                .iter()
                .any(Option::is_none);
        } else if self.efams_capable {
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
        assert!(occupants[3..TOTAL_HARDPOINTS]
            .iter()
            .all(|slot| *slot == Some(OrdnanceFamily::Rockets)));
        assert!(occupants[TOTAL_HARDPOINTS..].iter().all(Option::is_none));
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
    fn ground_fit_seeds_roster_defaults_through_targets_and_caps() {
        // The menu-layer ground sequence: hardpoint geometry with no EFAMS
        // boundary, a zero cap on the disallowed family, roster-default
        // targets, then the apply-stores seed. A mixed four-slot fit with
        // two slots of rockets (8 rounds) and two of stingers (4) fills
        // exactly.
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        state.set_efams_capable(false);
        state.set_hardpoint_geometry(4, 0);
        state.set_store_caps([0, u16::MAX, u16::MAX]);
        state.set_target_counts([0, 4, 8]);
        state.apply_stores(LoadoutStores { rockets: 8, stingers: 4, hellfires: 0, show_efams: false });
        assert_eq!(state.count(OrdnanceFamily::Rockets), 8);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 4);
        assert!(!state.increment_enabled(), "the default fit fills all four slots");
        // Reset converges on the roster fit rather than the header bytes.
        state.decrement(OrdnanceFamily::Rockets);
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 8);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 4);
        // Hellfires are unreachable on a ground fit even with free slots.
        state.decrement(OrdnanceFamily::Rockets);
        state.decrement(OrdnanceFamily::Rockets);
        assert!(!state.increment(OrdnanceFamily::Hellfires));
        // Restoring the mission targets re-arms the aircraft semantics;
        // the menu layer lifts the family caps at the same time.
        state.set_store_caps([u16::MAX; 3]);
        state.restore_mission_targets();
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 2);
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
    fn efams_incapable_airframe_drops_external_ordnance_and_stays_closed() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        assert!(state.efams_capable());
        // Dropping capability runs the same deallocation the oracle toggle
        // does: external slots empty and counts saturate at the internal
        // boundary.
        state.set_efams_capable(false);
        assert!(!state.show_efams());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 12);
        assert!(state.hardpoint_occupants()[INTERNAL_HARDPOINTS..]
            .iter()
            .all(Option::is_none));
        // The toggle cannot reopen the boundary while incapable.
        state.toggle_efams();
        assert!(!state.show_efams());
        // Reset and stores-restore paths clamp to the boundary too.
        state.reset_to_defaults();
        assert!(!state.show_efams());
        assert_eq!(state.count(OrdnanceFamily::Rockets), 12);
        state.apply_stores(LoadoutStores {
            rockets: 8,
            stingers: 2,
            hellfires: 3,
            show_efams: true,
        });
        assert!(!state.show_efams());
        // Restoring capability leaves the boundary closed until the pilot
        // reopens it, matching the oracle's no-restore semantics.
        state.set_efams_capable(true);
        assert!(!state.show_efams());
        state.toggle_efams();
        assert!(state.show_efams());
    }

    #[test]
    fn store_caps_gate_increments_clip_on_install_and_never_bind_uncapped() {
        // Cap below the target byte: initialization saturates at the cap
        // instead of chasing the unreachable target forever.
        let mut state = LoadoutState::from_mission_header(&header(4, 0, 56, true, 0));
        state.set_store_caps([u16::MAX, u16::MAX, 24]);
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 24, "cap wins over the target");
        assert!(state.increment_enabled(), "slots remain free past the cap");
        // Manual activation cannot cross the cap even with free slots.
        assert!(!state.increment(OrdnanceFamily::Rockets));
        // Installing a tighter cap clips the load through the decrement
        // path, freeing slots; other families are undisturbed.
        state.set_store_caps([u16::MAX, u16::MAX, 8]);
        assert_eq!(state.count(OrdnanceFamily::Rockets), 8);
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 4);
        // The uncapped oracle lane never binds: u16::MAX admits the full
        // hardpoint-fill exactly like the pre-cap build - four hellfire
        // slots plus ten rocket slots (40 rounds) exhaust the table before
        // the 56-round target.
        state.set_store_caps([u16::MAX; 3]);
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 40);
        assert!(!state.increment_enabled());
    }

    #[test]
    fn sixteen_pylon_geometry_extends_capacity_past_the_oracle_table() {
        let mut state = LoadoutState::from_mission_header(&header(0, 0, 56, false, 0));
        state.set_hardpoint_geometry(16, 0);
        assert_eq!(state.hardpoint_geometry(), (16, 0));
        // Reset refills against the wider table: sixteen rocket slots at
        // the 4-per-slot quantum saturate at the 56-round target without
        // exhausting hardpoints.
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Rockets), 56);
        assert!(state.increment_enabled(), "14 of 16 slots filled");
        let occupants = state.hardpoint_occupants();
        assert_eq!(
            occupants.iter().filter(|slot| slot.is_some()).count(),
            14
        );
        // Shrinking back to the oracle geometry deallocates the overflow
        // through the decrement path, counts staying lane-consistent.
        state.set_hardpoint_geometry(INTERNAL_HARDPOINTS, 8);
        assert!(state.hardpoint_occupants()[TOTAL_HARDPOINTS..]
            .iter()
            .all(Option::is_none));
        assert!(state.count(OrdnanceFamily::Rockets) <= 44);
        // A no-op geometry write preserves the occupants exactly.
        let before = state.hardpoint_occupants();
        state.set_hardpoint_geometry(INTERNAL_HARDPOINTS, 8);
        assert_eq!(state.hardpoint_occupants(), before);
    }

    #[test]
    fn generated_layout_is_symmetric_pairs_walking_outward() {
        // The oracle geometry returns the captured table verbatim.
        assert_eq!(
            hardpoint_layout_for(INTERNAL_HARDPOINTS, 8).as_slice(),
            HARDPOINT_LAYOUT.as_slice()
        );
        let layout = hardpoint_layout_for(16, 0);
        assert_eq!(layout.len(), 16);
        for pair in layout.chunks_exact(2) {
            // Every left/right pair mirrors across the oracle's x=307 line.
            assert_eq!(pair[0].x + pair[1].x, 307 * 2);
            assert_eq!(pair[0].y, pair[1].y);
            assert!(pair[0].x < 307 && pair[1].x > 307);
        }
        // Allocation walks outward: each successive pair starts farther
        // from the fuselage center line.
        assert!(layout[2].x < layout[0].x);
        assert!(layout.iter().all(|slot| slot.area == HardpointArea::Internal));
    }

    #[test]
    fn aircraft_default_targets_replace_and_restore_mission_targets() {
        let mut state = LoadoutState::from_mission_header(&header(2, 2, 44, true, 0));
        state.set_efams_capable(false);
        state.set_hardpoint_geometry(16, 0);
        state.set_store_caps([16, u16::MAX, 76]);
        state.set_default_targets(16, 0, 0);
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 16);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 0);
        assert_eq!(state.count(OrdnanceFamily::Rockets), 0);
        assert!(!state.increment_enabled(), "sixteen Hellfire packages fill the Apache pylons");

        state.restore_mission_default_targets();
        state.reset_to_defaults();
        assert_eq!(state.count(OrdnanceFamily::Hellfires), 2);
        assert_eq!(state.count(OrdnanceFamily::Stingers), 2);
        assert_eq!(state.count(OrdnanceFamily::Rockets), 44);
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
