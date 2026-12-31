//! gilrs backend: the standard gamepad channel used on every target.
//!
//! gilrs supplies the logical standard-controller element mapping, while a
//! parallel gilrs-core instance tracks the same physical devices element
//! by element so raw `sdl:aN`/`sdl:bN` bindings resolve against probe
//! indexes. The two channels are joined by device UUID inside this
//! backend, exactly as the pre-extraction shell did.

use std::collections::HashMap;

use super::{gamepad_button, BackendDevice, GamepadBackend, GamepadDeviceInfo, GamepadState};
use super::{uuid_hex, RAW_AXIS_COUNT};

fn gilrs_button_bit(gamepad: &gilrs::Gamepad, button: gilrs::Button, bit: u64) -> u64 {
    if gamepad.is_pressed(button) {
        bit
    } else {
        0
    }
}

/// Raw physical element state for one connected device, indexed by the
/// probe's `aN`/`bN` element order. The gilrs-core element tables are the
/// same ordered tables the `gamepad-probe` subcommand prints, so a config
/// binding written against probe output resolves against these indexes.
struct RawDeviceState {
    /// EvCode u32 per probe axis index, parallel to `axis_ranges` and
    /// `axis_values`.
    axis_codes: Vec<u32>,
    /// Declared min/max per axis, for normalization to −1..1.
    axis_ranges: Vec<(i32, i32)>,
    /// EvCode u32 per probe button index.
    button_codes: Vec<u32>,
    /// Normalized axis values in probe index order.
    axis_values: Vec<f32>,
    /// Pressed state per probe button index, bit N = button bN.
    button_bits: u64,
}

impl RawDeviceState {
    fn from_gamepad(gamepad: &gilrs_core::Gamepad) -> Self {
        let axis_codes: Vec<u32> = gamepad.axes().iter().map(|code| code.into_u32()).collect();
        let axis_ranges: Vec<(i32, i32)> = gamepad
            .axes()
            .iter()
            .map(|code| {
                gamepad
                    .axis_info(*code)
                    .map(|info| (info.min, info.max))
                    .unwrap_or((i16::MIN as i32, i16::MAX as i32))
            })
            .collect();
        let button_codes: Vec<u32> = gamepad
            .buttons()
            .iter()
            .map(|code| code.into_u32())
            .collect();
        RawDeviceState {
            axis_values: vec![0.0; axis_codes.len()],
            axis_codes,
            axis_ranges,
            button_codes,
            button_bits: 0,
        }
    }

    fn set_axis(&mut self, code: u32, value: i32) {
        let Some(index) = self.axis_codes.iter().position(|c| *c == code) else {
            return;
        };
        let (min, max) = self.axis_ranges[index];
        let span = (max - min).max(1) as f64;
        let normalized = ((value - min) as f64 / span) * 2.0 - 1.0;
        self.axis_values[index] = normalized.clamp(-1.0, 1.0) as f32;
    }

    fn set_button(&mut self, code: u32, pressed: bool) {
        let Some(index) = self.button_codes.iter().position(|c| *c == code) else {
            return;
        };
        if index < 64 {
            if pressed {
                self.button_bits |= 1u64 << index;
            } else {
                self.button_bits &= !(1u64 << index);
            }
        }
    }
}

/// Raw physical input channel running a gilrs-core backend beside the
/// logical gilrs one. Raw state is what `sdl:` config bindings resolve
/// against: physical element indexes straight from the probe, with no SDL
/// mapping translation in between. Devices are matched to the logical
/// selection by UUID, so `[controls] device` selects both channels at once.
struct RawGamepadInput {
    core: gilrs_core::Gilrs,
    devices: HashMap<usize, RawDeviceState>,
}

impl RawGamepadInput {
    fn new() -> Option<Self> {
        gilrs_core::Gilrs::new()
            .ok()
            .map(|core| RawGamepadInput {
                core,
                devices: HashMap::new(),
            })
    }

    /// Pump pending events and refresh the per-device element tables.
    /// Devices already connected at startup produce no Connected event, so
    /// the scan also adopts any table-less connected device.
    fn pump(&mut self) {
        for id in 0..self.core.last_gamepad_hint() {
            let missing = !self.devices.contains_key(&id);
            if missing {
                if let Some(gamepad) = self.core.gamepad(id) {
                    if gamepad.is_connected() {
                        self.devices.insert(id, RawDeviceState::from_gamepad(gamepad));
                    }
                }
            }
        }
        while let Some(event) = self.core.next_event() {
            match event.event {
                gilrs_core::EventType::Connected => {
                    if let Some(gamepad) = self.core.gamepad(event.id) {
                        self.devices
                            .insert(event.id, RawDeviceState::from_gamepad(gamepad));
                    }
                }
                gilrs_core::EventType::Disconnected => {
                    self.devices.remove(&event.id);
                }
                gilrs_core::EventType::AxisValueChanged(value, code) => {
                    if let Some(device) = self.devices.get_mut(&event.id) {
                        device.set_axis(code.into_u32(), value);
                    }
                }
                gilrs_core::EventType::ButtonPressed(code) => {
                    if let Some(device) = self.devices.get_mut(&event.id) {
                        device.set_button(code.into_u32(), true);
                    }
                }
                gilrs_core::EventType::ButtonReleased(code) => {
                    if let Some(device) = self.devices.get_mut(&event.id) {
                        device.set_button(code.into_u32(), false);
                    }
                }
                _ => {}
            }
        }
    }

    /// Raw state of the device with the given UUID, if connected. Applies
    /// the raw element state onto `state`: axes into `raw_axes` in probe
    /// order, buttons into the raw bit range of the shared bitmask.
    fn apply(&self, uuid: [u8; 16], state: &mut GamepadState) {
        let mut found = None;
        for id in 0..self.core.last_gamepad_hint() {
            if let Some(gamepad) = self.core.gamepad(id) {
                if gamepad.is_connected() && gamepad.uuid() == uuid {
                    found = self.devices.get(&id);
                    break;
                }
            }
        }
        let Some(device) = found else {
            return;
        };
        for (index, value) in device.axis_values.iter().enumerate() {
            if index < RAW_AXIS_COUNT {
                state.raw_axes[index] = *value;
            }
        }
        for index in 0..64usize {
            if device.button_bits & (1u64 << index) != 0 {
                state.buttons |= gamepad_button::raw(index);
            }
        }
    }
}

/// gilrs logical+raw backend. `key` is the gilrs gamepad id.
pub(crate) struct GilrsBackend {
    gilrs: gilrs::Gilrs,
    raw: Option<RawGamepadInput>,
}

impl GilrsBackend {
    pub(crate) fn new() -> Option<Self> {
        gilrs::GilrsBuilder::new().build().ok().map(|gilrs| Self {
            gilrs,
            raw: RawGamepadInput::new(),
        })
    }

    /// gilrs requires its event pump to stay hot for the state cache to
    /// track hardware; the events themselves are not needed because the
    /// continuous state plus edge derivation covers both uses.
    fn pump(&mut self) {
        while self.gilrs.next_event().is_some() {}
        if let Some(raw) = self.raw.as_mut() {
            raw.pump();
        }
    }
}

impl GamepadBackend for GilrsBackend {
    fn devices(&mut self) -> Vec<BackendDevice> {
        self.pump();
        self.gilrs
            .gamepads()
            .filter_map(|(id, gamepad)| {
                gamepad.is_connected().then(|| BackendDevice {
                    key: usize::from(id),
                    info: GamepadDeviceInfo {
                        id: usize::from(id),
                        uuid: uuid_hex(gamepad.uuid()),
                        name: gamepad.name().to_string(),
                        os_name: gamepad.os_name().to_string(),
                        map_name: gamepad.map_name().map(str::to_string),
                    },
                })
            })
            .collect()
    }

    fn sample(&mut self, key: usize) -> GamepadState {
        self.pump();
        let Some((_, gamepad)) = self
            .gilrs
            .gamepads()
            .find(|(id, gamepad)| usize::from(*id) == key && gamepad.is_connected())
        else {
            return GamepadState::default();
        };
        let uuid = gamepad.uuid();
        let axis = |a: gilrs::Axis| gamepad.axis_data(a).map(|d| d.value()).unwrap_or(0.0);
        // SDL trigger mappings normally point at Button::LeftTrigger2 /
        // RightTrigger2. gilrs stores the normalized analog value on that
        // button state, so use it as the trigger-axis fallback when no
        // LeftZ/RightZ axis mapping exists.
        let trigger = |a: gilrs::Axis, button: gilrs::Button| {
            gamepad
                .axis_data(a)
                .map(|data| data.value())
                .or_else(|| gamepad.button_data(button).map(|data| data.value()))
                .unwrap_or(0.0)
                .max(0.0)
        };
        let mut buttons = 0u64;
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::South, gamepad_button::SOUTH);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::East, gamepad_button::EAST);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::West, gamepad_button::WEST);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::North, gamepad_button::NORTH);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::LeftTrigger, gamepad_button::LEFT_BUMPER);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::RightTrigger, gamepad_button::RIGHT_BUMPER);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::Select, gamepad_button::BACK);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::Start, gamepad_button::START);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::DPadUp, gamepad_button::DPAD_UP);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::DPadDown, gamepad_button::DPAD_DOWN);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::DPadLeft, gamepad_button::DPAD_LEFT);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::DPadRight, gamepad_button::DPAD_RIGHT);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::LeftTrigger2, gamepad_button::LEFT_TRIGGER);
        buttons |= gilrs_button_bit(&gamepad, gilrs::Button::RightTrigger2, gamepad_button::RIGHT_TRIGGER);
        let mut state = GamepadState {
            connected: gamepad.is_connected(),
            left_stick: [axis(gilrs::Axis::LeftStickX), axis(gilrs::Axis::LeftStickY)],
            right_stick: [axis(gilrs::Axis::RightStickX), axis(gilrs::Axis::RightStickY)],
            left_trigger: trigger(gilrs::Axis::LeftZ, gilrs::Button::LeftTrigger2),
            right_trigger: trigger(gilrs::Axis::RightZ, gilrs::Button::RightTrigger2),
            buttons,
            button_events: 0,
            raw_axes: [0.0; RAW_AXIS_COUNT],
            axis_digital: 0,
            axis_digital_events: 0,
            raw_axis_digital: 0,
            raw_axis_digital_events: 0,
        };
        // Raw physical elements merge into the same bitmask and axis frame
        // before edge derivation, so `sdl:` bindings edge exactly like
        // logical ones.
        if let Some(raw) = self.raw.as_ref() {
            raw.apply(uuid, &mut state);
        }
        state
    }
}
