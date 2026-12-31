//! Gamepad/joystick input backends and the backend-neutral state they
//! produce.
//!
//! The shell samples input through the [`GamepadInput`] driver, which owns
//! an ordered list of backend implementations behind the common
//! [`GamepadBackend`] interface. Every backend reports the same continuous
//! level model — logical elements, raw physical elements in probe order —
//! so binding resolution above the shell never knows which backend produced
//! a sample. Edge derivation against the previous sample lives in the
//! presentation loop, not in the backends.
//!
//! Backend order defines enumeration and auto-selection order. On most
//! targets gilrs is the only backend; the Windows 7 build adds a
//! DirectInput backend after it for the legacy HID joysticks and HOTAS
//! devices XInput cannot see.

mod gilrs_backend;
mod probe;
#[cfg(any(test, all(target_os = "windows", target_vendor = "win7")))]
mod dinput_logic;
#[cfg(all(target_os = "windows", target_vendor = "win7"))]
mod dinput;

pub use probe::probe_gamepads;

/// Gamepad button bit assignments in `GamepadState::buttons`. The layout
/// follows the standard XInput-style controller face: South is the bottom
/// face button (Xbox A), East right (Xbox B), West left (Xbox X), North top
/// (Xbox Y). Bits 0..=13 are these logical elements; raw physical buttons
/// of the selected device occupy bits `RAW_BASE + index`, where the index
/// is the probe's `bN` element index, so joystick and HOTAS buttons can be
/// bound directly without an SDL mapping. Bits 14-15 are reserved.
pub mod gamepad_button {
    pub const SOUTH: u64 = 1 << 0;
    pub const EAST: u64 = 1 << 1;
    pub const WEST: u64 = 1 << 2;
    pub const NORTH: u64 = 1 << 3;
    pub const LEFT_BUMPER: u64 = 1 << 4;
    pub const RIGHT_BUMPER: u64 = 1 << 5;
    pub const BACK: u64 = 1 << 6;
    pub const START: u64 = 1 << 7;
    pub const DPAD_UP: u64 = 1 << 8;
    pub const DPAD_DOWN: u64 = 1 << 9;
    pub const DPAD_LEFT: u64 = 1 << 10;
    pub const DPAD_RIGHT: u64 = 1 << 11;
    pub const LEFT_TRIGGER: u64 = 1 << 12;
    pub const RIGHT_TRIGGER: u64 = 1 << 13;
    /// First bit position of the raw physical button range. Raw button
    /// `bN` of the probe's element table sits at bit `RAW_BASE + N`;
    /// indexes at or beyond `RAW_BUTTON_COUNT` are dropped.
    pub const RAW_BASE: u32 = 16;
    /// Number of raw physical buttons carried in the bitmask.
    pub const RAW_BUTTON_COUNT: u32 = 64 - RAW_BASE;

    /// Bit for raw physical button `index` (`bN` in the probe's table),
    /// or zero when the index does not fit the bitmask.
    pub fn raw(index: usize) -> u64 {
        if (index as u32) < RAW_BUTTON_COUNT {
            1u64 << (RAW_BASE + index as u32)
        } else {
            0
        }
    }
}

/// Number of raw physical axes carried in `GamepadState::raw_axes`,
/// indexed by the probe's `aN` element indexes.
pub const RAW_AXIS_COUNT: usize = 32;

/// Gamepad state sampled once per frame, mirroring the keyboard split
/// between continuous held state (`buttons`) and per-frame press edges
/// (`button_events`). Stick and trigger axes are normalized floats:
/// sticks −1..1 (stick up/right positive), triggers 0..1. `raw_axes`
/// carries the selected device's physical axes normalized to −1..1 across
/// their declared min/max range, indexed by the probe's `aN` order; entries
/// beyond the device's axis count stay zero. `buttons` combines the
/// logical element bits 0..=13 with the raw physical button bits starting
/// at `gamepad_button::RAW_BASE` so a single edge/held test covers both.
#[derive(Default, Clone, Copy)]
pub struct GamepadState {
    pub connected: bool,
    pub left_stick: [f32; 2],
    pub right_stick: [f32; 2],
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub buttons: u64,
    pub button_events: u64,
    pub raw_axes: [f32; RAW_AXIS_COUNT],
    /// Logical stick/trigger axes quantized as digital directions: bit
    /// pairs per axis, even bit positive deflection, odd bit negative.
    /// Order: left X bits 0/1, left Y 2/3, right X 4/5, right Y 6/7,
    /// left trigger 8, right trigger 10 (triggers are 0..1, positive
    /// only). Derived at [`AXIS_DIGITAL_THRESHOLD`] deflection so
    /// `gamepad:<axis>+`/`-` binding tokens edge and hold exactly like
    /// buttons.
    pub axis_digital: u64,
    /// Press edges of `axis_digital`, derived against the previous sample
    /// like `button_events`.
    pub axis_digital_events: u64,
    /// Raw physical axes quantized the same way: axis `aN` occupies bits
    /// `2N` (positive) and `2N+1` (negative), covering all 32 raw axes.
    pub raw_axis_digital: u64,
    /// Press edges of `raw_axis_digital`.
    pub raw_axis_digital_events: u64,
}

/// Deflection magnitude at which a stick or trigger axis activates its
/// digital direction bit. Half travel matches the menu-navigation throw:
/// firm enough that resting drift never trips a digital binding.
pub const AXIS_DIGITAL_THRESHOLD: f32 = 0.5;

/// Quantize one axis value into its positive/negative direction bits.
fn axis_digital_pair(value: f32) -> u64 {
    if value >= AXIS_DIGITAL_THRESHOLD {
        1
    } else if value <= -AXIS_DIGITAL_THRESHOLD {
        2
    } else {
        0
    }
}

/// Logical-axis digital levels for one sample: stick pairs plus the
/// positive-only trigger bits.
pub fn logical_axis_digital(state: &GamepadState) -> u64 {
    let mut bits = 0u64;
    bits |= axis_digital_pair(state.left_stick[0]);
    bits |= axis_digital_pair(state.left_stick[1]) << 2;
    bits |= axis_digital_pair(state.right_stick[0]) << 4;
    bits |= axis_digital_pair(state.right_stick[1]) << 6;
    if state.left_trigger >= AXIS_DIGITAL_THRESHOLD {
        bits |= 1 << 8;
    }
    if state.right_trigger >= AXIS_DIGITAL_THRESHOLD {
        bits |= 1 << 10;
    }
    bits
}

/// Raw-axis digital levels for one sample: axis `aN` at bits `2N`/`2N+1`.
pub fn raw_axis_digital_levels(raw_axes: &[f32; RAW_AXIS_COUNT]) -> u64 {
    let mut bits = 0u64;
    for (index, value) in raw_axes.iter().enumerate() {
        bits |= axis_digital_pair(*value) << (2 * index);
    }
    bits
}

impl GamepadState {
    pub fn down(&self, button: u64) -> bool {
        self.buttons & button != 0
    }

    pub fn pressed_edge(&self, button: u64) -> bool {
        self.button_events & button != 0
    }
}

/// Host-side gamepad device configuration consumed once when the shell
/// creates its input backend. `device` selects one connected device by
/// probe id, name substring, or UUID; absent selects the first connected
/// device.
#[derive(Debug, Clone, Default)]
pub struct GamepadHostConfig {
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadDeviceInfo {
    pub id: usize,
    pub uuid: String,
    pub name: String,
    pub os_name: String,
    pub map_name: Option<String>,
}

impl GamepadDeviceInfo {
    pub fn matches_selector(&self, selector: &str) -> bool {
        let selector = selector.trim();
        if selector.is_empty() {
            return false;
        }
        if let Ok(index) = selector.parse::<usize>() {
            return index == self.id;
        }
        if selector.replace('-', "").eq_ignore_ascii_case(&self.uuid) {
            return true;
        }
        let needle = selector.to_ascii_lowercase();
        [Some(self.name.as_str()), Some(self.os_name.as_str()), self.map_name.as_deref()]
            .into_iter()
            .flatten()
            .any(|name| name.to_ascii_lowercase().contains(&needle))
    }

    pub fn display_name(&self) -> String {
        format!("#{} {}", self.id, self.name)
    }
}

fn uuid_hex(uuid: [u8; 16]) -> String {
    let mut out = String::with_capacity(32);
    for byte in uuid {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// One connected device as a backend reports it. `key` is the backend's
/// opaque local device handle (stable within one enumeration); `info.id`
/// is backend-local and gets resequenced into the unified enumeration by
/// the driver before selector matching or display.
pub(crate) struct BackendDevice {
    pub key: usize,
    pub info: GamepadDeviceInfo,
}

/// The common interface every input backend implements. Backends report
/// continuous levels only — press edges are derived by the presentation
/// loop against the previous sample, so implementations never track event
/// timing.
pub(crate) trait GamepadBackend {
    /// Connected devices in this backend's enumeration order.
    fn devices(&mut self) -> Vec<BackendDevice>;

    /// Continuous input levels of the device with this backend-local key.
    /// A device that disconnected since enumeration yields the default
    /// (unconnected) state. Logical channels stay zero for devices a
    /// backend cannot map onto the standard controller face — raw physical
    /// elements are always populated when the hardware exposes them.
    fn sample(&mut self, key: usize) -> GamepadState;
}

/// Runtime selector matching, mirroring the historic gilrs selection
/// semantics exactly: empty or keyword selectors match everything (so the
/// first connected device wins), a bare number matches the unified probe
/// id, a 32-digit hex string matches the UUID, and anything else is a
/// case-insensitive substring across the device's reported names.
fn selector_matches(info: &GamepadDeviceInfo, selector: &str) -> bool {
    let selector = selector.trim();
    if selector.is_empty()
        || matches!(
            selector.to_ascii_lowercase().as_str(),
            "none" | "unbound" | "off" | "first"
        )
    {
        return true;
    }
    if let Ok(index) = selector.parse::<usize>() {
        return index == info.id;
    }
    if selector.replace('-', "").eq_ignore_ascii_case(&info.uuid) {
        return true;
    }
    let needle = selector.to_ascii_lowercase();
    [Some(info.name.as_str()), Some(info.os_name.as_str()), info.map_name.as_deref()]
        .into_iter()
        .flatten()
        .any(|name| name.to_ascii_lowercase().contains(&needle))
}

/// The shell's input driver: an ordered list of backends behind one
/// selection/sampling interface. Unified device ids are resequenced across
/// the ordered backends — gilrs devices first, then any platform-specific
/// supplementary backends — so probe output, the options menu, and runtime
/// selection all speak the same numbering.
pub(crate) struct GamepadInput {
    backends: Vec<Box<dyn GamepadBackend>>,
}

impl GamepadInput {
    pub(crate) fn new() -> Option<Self> {
        let mut backends: Vec<Box<dyn GamepadBackend>> = Vec::new();
        if let Some(gilrs) = gilrs_backend::GilrsBackend::new() {
            backends.push(Box::new(gilrs));
        }
        #[cfg(all(target_os = "windows", target_vendor = "win7"))]
        if let Some(dinput) = dinput::DinputBackend::new() {
            backends.push(Box::new(dinput));
        }
        if backends.is_empty() {
            None
        } else {
            Some(Self { backends })
        }
    }

    /// Unified enumeration with resequenced ids plus each device's owning
    /// backend and backend-local key.
    fn enumerate(&mut self) -> Vec<(usize, BackendDevice)> {
        let mut out = Vec::new();
        let mut next_id = 0;
        for (backend_index, backend) in self.backends.iter_mut().enumerate() {
            for mut device in backend.devices() {
                device.info.id = next_id;
                next_id += 1;
                out.push((backend_index, device));
            }
        }
        out
    }

    /// Unified connected-device list for the options menu's device picker.
    pub(crate) fn devices(&mut self) -> Vec<GamepadDeviceInfo> {
        self.enumerate()
            .into_iter()
            .map(|(_, device)| device.info)
            .collect()
    }

    /// Continuous levels of the first device matching `selector` (or the
    /// first connected device when no selector is configured). Returns the
    /// default unconnected state when nothing matches.
    pub(crate) fn sample(&mut self, selector: Option<&str>) -> GamepadState {
        let devices = self.enumerate();
        let selected = devices.iter().find(|(_, device)| {
            selector.is_none_or(|selector| selector_matches(&device.info, selector))
        });
        let Some(&(backend_index, ref device)) = selected else {
            return GamepadState::default();
        };
        self.backends[backend_index].sample(device.key)
    }
}

/// Connected devices across every input backend, for the options menu's
/// device picker. Enumerates through the same driver the presentation loop
/// samples with, so the displayed ids and names match runtime selection.
pub fn connected_gamepad_devices() -> Vec<GamepadDeviceInfo> {
    let Some(mut input) = GamepadInput::new() else {
        return Vec::new();
    };
    input.devices()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: usize, uuid: &str, name: &str) -> GamepadDeviceInfo {
        GamepadDeviceInfo {
            id,
            uuid: uuid.to_string(),
            name: name.to_string(),
            os_name: name.to_string(),
            map_name: None,
        }
    }

    #[test]
    fn keyword_selectors_match_the_first_device() {
        let info = device(0, "00", "Alpha");
        for keyword in ["", "none", "unbound", "off", "first", "NONE", " First "] {
            assert!(selector_matches(&info, keyword), "{keyword:?} must match");
        }
        assert!(!selector_matches(&device(0, "00", "Alpha"), "auto"));
    }

    #[test]
    fn numeric_selector_matches_unified_id() {
        assert!(selector_matches(&device(3, "00", "Alpha"), "3"));
        assert!(!selector_matches(&device(3, "00", "Alpha"), "2"));
    }

    #[test]
    fn uuid_selector_ignores_hyphens_and_case() {
        let info = device(0, "00112233445566778899aabbccddeeff", "Alpha");
        assert!(selector_matches(&info, "00112233445566778899AABBCCDDEEFf"));
        assert!(selector_matches(
            &info,
            "00112233-4455-6677-8899-aabbccddeeff"
        ));
        assert!(!selector_matches(&info, "00112233445566778899aabbccddeef0"));
    }

    #[test]
    fn name_selector_is_case_insensitive_substring() {
        let info = device(0, "00", "SideWinder Precision 2");
        assert!(selector_matches(&info, "sidewinder"));
        assert!(selector_matches(&info, "PRECISION 2"));
        assert!(!selector_matches(&info, "thrustmaster"));
    }

    /// Two mock backends verify the driver's cross-backend ordering: ids
    /// resequence across the boundary and selection walks backend order.
    struct MockBackend {
        devices: Vec<BackendDevice>,
        sampled_keys: std::cell::RefCell<Vec<usize>>,
    }

    impl MockBackend {
        fn new(devices: Vec<BackendDevice>) -> Self {
            Self {
                devices,
                sampled_keys: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl GamepadBackend for MockBackend {
        fn devices(&mut self) -> Vec<BackendDevice> {
            self.devices
                .iter()
                .map(|device| BackendDevice {
                    key: device.key,
                    info: device.info.clone(),
                })
                .collect()
        }

        fn sample(&mut self, key: usize) -> GamepadState {
            self.sampled_keys.borrow_mut().push(key);
            let mut state = GamepadState::default();
            state.connected = true;
            state
        }
    }

    fn backend_device(key: usize, uuid: &str, name: &str) -> BackendDevice {
        BackendDevice {
            key,
            info: device(key, uuid, name),
        }
    }

    fn mock_input(first: Vec<BackendDevice>, second: Vec<BackendDevice>) -> GamepadInput {
        GamepadInput {
            backends: vec![
                Box::new(MockBackend::new(first)),
                Box::new(MockBackend::new(second)),
            ],
        }
    }

    #[test]
    fn unified_ids_resequence_across_backends() {
        let mut input = mock_input(
            vec![
                backend_device(0, "aa", "XInput Pad"),
                backend_device(1, "bb", "Second Pad"),
            ],
            vec![
                backend_device(0, "cc", "SideWinder"),
                backend_device(1, "dd", "Pedals"),
            ],
        );
        let devices = input.devices();
        let ids: Vec<usize> = devices.iter().map(|device| device.id).collect();
        assert_eq!(ids, vec![0, 1, 2, 3]);
        assert_eq!(devices[2].name, "SideWinder");
        assert_eq!(devices[3].name, "Pedals");
    }

    #[test]
    fn selection_prefers_backend_order_and_dispatches_by_key() {
        let mut input = mock_input(
            vec![backend_device(7, "aa", "XInput Pad")],
            vec![backend_device(3, "cc", "SideWinder")],
        );
        // No selector: the first backend's first device wins, sampled by
        // its backend-local key rather than the unified id.
        let state = input.sample(None);
        assert!(state.connected);
        assert_eq!(input.backends[0].devices().len(), 1);
        // UUID selection routes to the second backend with its local key.
        let state = input.sample(Some("cc"));
        assert!(state.connected);
        // A selector matching nothing yields the unconnected default.
        assert!(!input.sample(Some("thrustmaster")).connected);
    }

    #[test]
    fn numeric_selection_uses_resequenced_ids() {
        let mut input = mock_input(
            vec![backend_device(0, "aa", "XInput Pad")],
            vec![backend_device(0, "cc", "SideWinder")],
        );
        // Both backends report local id 0; after resequencing the
        // DirectInput device is unified id 1.
        assert!(input.sample(Some("1")).connected);
        let devices = input.devices();
        assert_eq!(devices[1].name, "SideWinder");
    }
}
