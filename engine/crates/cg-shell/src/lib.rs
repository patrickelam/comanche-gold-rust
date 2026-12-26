//! Presentation shell: window, input, and the swap between the engine's
//! indexed-color framebuffer and the host display.
//!
//! The engine renders indexed frames; the shell is a thin adapter that
//! knows nothing about game semantics. Backend trait exists so the headless
//! harness and the interactive window share one interface - and so a future
//! hardware renderer can slot behind the same boundary.

pub mod frame_diag;

pub use pixels::wgpu;
use pixels::wgpu::util::DeviceExt;
use pixels::{Pixels, PixelsBuilder, SurfaceTexture};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::KeyCode;
use winit::window::{Window, WindowId};

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub use winit::keyboard::KeyCode as Key;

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
/// creates its input backend. `sdl_mappings` are SDL controller-mapping
/// lines for joysticks and HOTAS devices that need physical-element
/// translation before the standard gamepad abstraction can see them.
/// `device` selects one connected device by probe id, name substring, or
/// UUID; absent selects the first connected device.
#[derive(Debug, Clone, Default)]
pub struct GamepadHostConfig {
    pub sdl_mappings: Vec<String>,
    pub device: Option<String>,
}

fn gilrs_button_bit(gamepad: &gilrs::Gamepad, button: gilrs::Button, bit: u64) -> u64 {
    if gamepad.is_pressed(button) {
        bit
    } else {
        0
    }
}

fn create_gilrs(config: &GamepadHostConfig) -> Option<gilrs::Gilrs> {
    let mut builder = gilrs::GilrsBuilder::new();
    if !config.sdl_mappings.is_empty() {
        builder = builder.add_mappings(&config.sdl_mappings.join("\n"));
    }
    builder.build().ok()
}

fn uuid_hex(uuid: [u8; 16]) -> String {
    let mut out = String::with_capacity(32);
    for byte in uuid {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn gamepad_selector_matches(
    id: gilrs::GamepadId,
    gamepad: &gilrs::Gamepad,
    selector: &str,
) -> bool {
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
        return usize::from(id) == index;
    }
    let uuid_selector = selector.replace('-', "").to_ascii_lowercase();
    if uuid_hex(gamepad.uuid()) == uuid_selector {
        return true;
    }
    let needle = selector.to_ascii_lowercase();
    [Some(gamepad.name()), Some(gamepad.os_name()), gamepad.map_name()]
        .into_iter()
        .flatten()
        .any(|name| name.to_ascii_lowercase().contains(&needle))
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
/// selection by UUID, so `[gamepad] device` selects both channels at once.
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

/// Sample the selected connected gamepad through gilrs. `previous_buttons` is
/// the bitmask reported by the previous sample, so press edges can be
/// derived as `current & !previous` regardless of event timing. Returns the
/// state plus the selected device's UUID so the raw channel can match it.
fn sample_gamepad(
    gilrs: &mut gilrs::Gilrs,
    previous_buttons: u64,
    device: Option<&str>,
) -> (GamepadState, Option<[u8; 16]>) {
    // gilrs requires its event pump to stay hot for the state cache to
    // track hardware; the events themselves are not needed because the
    // continuous state plus edge derivation covers both uses.
    while gilrs.next_event().is_some() {}
    let mut selected = None;
    for (id, gamepad) in gilrs.gamepads() {
        if !gamepad.is_connected() {
            continue;
        }
        if device.is_none_or(|selector| {
            gamepad_selector_matches(id, &gamepad, selector)
        }) {
            selected = Some((id, gamepad));
            break;
        }
    }
    let Some((_id, gamepad)) = selected else {
        return (GamepadState::default(), None);
    };
    let uuid = gamepad.uuid();
    let axis = |a: gilrs::Axis| gamepad.axis_data(a).map(|d| d.value()).unwrap_or(0.0);
    // SDL trigger mappings normally point at Button::LeftTrigger2 /
    // RightTrigger2. gilrs stores the normalized analog value on that button
    // state, so use it as the trigger-axis fallback when no LeftZ/RightZ
    // axis mapping exists.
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
    state.button_events = state.buttons & !previous_buttons;
    (state, Some(uuid))
}

#[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd"))]
fn sdl_platform_name() -> &'static str {
    "Linux"
}
#[cfg(target_os = "macos")]
fn sdl_platform_name() -> &'static str {
    "Mac OS X"
}
#[cfg(target_os = "windows")]
fn sdl_platform_name() -> &'static str {
    "Windows"
}
#[cfg(not(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "macos",
    target_os = "windows"
)))]
fn sdl_platform_name() -> &'static str {
    "Unknown"
}

struct ProbeDeviceMaps {
    axes: HashMap<gilrs_core::EvCode, usize>,
    buttons: HashMap<gilrs_core::EvCode, usize>,
}

fn probe_device_maps(gamepad: &gilrs_core::Gamepad) -> ProbeDeviceMaps {
    ProbeDeviceMaps {
        axes: gamepad
            .axes()
            .iter()
            .enumerate()
            .map(|(index, code)| (*code, index))
            .collect(),
        buttons: gamepad
            .buttons()
            .iter()
            .enumerate()
            .map(|(index, code)| (*code, index))
            .collect(),
    }
}

fn print_probe_device(
    gilrs: &gilrs_core::Gilrs,
    id: usize,
    maps: &mut HashMap<usize, ProbeDeviceMaps>,
) {
    let Some(gamepad) = gilrs.gamepad(id) else {
        return;
    };
    if !gamepad.is_connected() {
        return;
    }
    let uuid = uuid_hex(gamepad.uuid());
    println!("device {id}: {}", gamepad.name());
    println!("  name: {}", gamepad.name());
    println!("  uuid: {uuid}");
    if let (Some(vendor), Some(product)) = (gamepad.vendor_id(), gamepad.product_id()) {
        println!("  usb: {vendor:04x}:{product:04x}");
    }
    let mapping_name = gamepad
        .name()
        .replace(',', " ")
        .trim()
        .to_string();
    let mapping_name = if mapping_name.is_empty() {
        "controller".to_string()
    } else {
        mapping_name
    };
    println!(
        "  sdl mapping start: {},{}",
        uuid, mapping_name
    );
    println!("  sdl platform token: platform:{}", sdl_platform_name());
    let axes = gamepad.axes();
    println!("  axes ({}):", axes.len());
    for (index, code) in axes.iter().enumerate() {
        let info = gamepad
            .axis_info(*code)
            .map(|info| {
                format!(
                    " range {}..{} deadzone {:?}",
                    info.min, info.max, info.deadzone
                )
            })
            .unwrap_or_default();
        println!("    a{index} = code {}{info}", code.into_u32());
    }
    let buttons = gamepad.buttons();
    println!("  buttons ({}):", buttons.len());
    for (index, code) in buttons.iter().enumerate() {
        println!("    b{index} = code {}", code.into_u32());
    }
    maps.insert(id, probe_device_maps(gamepad));
}

fn print_connected_probe_devices(
    gilrs: &gilrs_core::Gilrs,
    maps: &mut HashMap<usize, ProbeDeviceMaps>,
) {
    for id in 0..gilrs.last_gamepad_hint() {
        print_probe_device(gilrs, id, maps);
    }
}

/// Interactive physical gamepad/HOTAS probe. The printed `aN`/`bN` indexes are
/// the exact indexes an SDL mapping string expects for that device, because
/// they come from the same ordered element tables the mapping parser uses.
/// `duration == None` runs until the process is interrupted.
pub fn probe_gamepads(duration: Option<Duration>) {
    let mut gilrs = match gilrs_core::Gilrs::new() {
        Ok(gilrs) => gilrs,
        Err(error) => {
            eprintln!("gamepad probe: could not initialize input backend: {error}");
            return;
        }
    };
    let mut maps = HashMap::new();
    println!("Comanche gamepad probe");
    println!("Move one axis or press one button at a time.");
    println!("Use Ctrl+C to stop. The aN/bN indexes are SDL mapping indexes.");
    print_connected_probe_devices(&gilrs, &mut maps);
    if maps.is_empty() {
        println!("No gamepad is connected yet; waiting for one...");
    }
    let deadline = duration.map(|duration| Instant::now() + duration);
    loop {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
        let Some(event) = gilrs.next_event_blocking(Some(Duration::from_millis(100))) else {
            continue;
        };
        match event.event {
            gilrs_core::EventType::Connected => {
                println!("\nconnected:");
                print_probe_device(&gilrs, event.id, &mut maps);
            }
            gilrs_core::EventType::Disconnected => {
                println!("\ndisconnected: device {}", event.id);
                maps.remove(&event.id);
            }
            gilrs_core::EventType::AxisValueChanged(value, code) => {
                let label = maps
                    .get(&event.id)
                    .and_then(|device| device.axes.get(&code))
                    .map(|index| format!("a{index}"))
                    .unwrap_or_else(|| format!("code {}", code.into_u32()));
                println!("device {} axis {label} = {value}", event.id);
            }
            gilrs_core::EventType::ButtonPressed(code) => {
                let label = maps
                    .get(&event.id)
                    .and_then(|device| device.buttons.get(&code))
                    .map(|index| format!("b{index}"))
                    .unwrap_or_else(|| format!("code {}", code.into_u32()));
                println!("device {} button {label} pressed", event.id);
            }
            gilrs_core::EventType::ButtonReleased(code) => {
                let label = maps
                    .get(&event.id)
                    .and_then(|device| device.buttons.get(&code))
                    .map(|index| format!("b{index}"))
                    .unwrap_or_else(|| format!("code {}", code.into_u32()));
                println!("device {} button {label} released", event.id);
            }
            _ => {}
        }
    }
}

/// Mouse button bit assignments in `MouseState::buttons` and the edge
/// fields. The bit order is the DOS-era pointing-device convention the
/// oracle polls (left = bit0, right = bit1, middle = bit2); the extra
/// navigational buttons ride in the upper bits the oracle never had.
pub mod mouse_button {
    pub const LEFT: u8 = 1 << 0;
    pub const RIGHT: u8 = 1 << 1;
    pub const MIDDLE: u8 = 1 << 2;
    pub const BACK: u8 = 1 << 3;
    pub const FORWARD: u8 = 1 << 4;
}

/// Pointing-device state sampled once per frame, mirroring the keyboard's
/// continuous/edge split. The oracle polls cursor position plus a button
/// bitmask as globals alongside - not inside - its key-event queue, so the
/// shell carries it as a second channel rather than folding it into
/// `InputState`'s key vectors.
///
/// `position` is already converted into source-framebuffer coordinates: the
/// shell maps the physical cursor through the aspect-fit presentation
/// rectangle, so hit rectangles are always in the same coordinate space the
/// `FrameSource` renders (and `None` while the cursor sits in the letterbox
/// border or outside the window). `buttons` is the held bitmask;
/// `press_edges`/`release_edges` are consumed exactly once by the first
/// simulation quantum of a frame, matching `events` semantics; `wheel` is
/// the accumulated scroll delta in line steps for the same window.
#[derive(Default, Clone, Copy)]
pub struct MouseState {
    pub position: Option<(i32, i32)>,
    pub buttons: u8,
    pub press_edges: u8,
    pub release_edges: u8,
    pub wheel: (i32, i32),
}

impl MouseState {
    pub fn down(&self, button: u8) -> bool {
        self.buttons & button != 0
    }

    pub fn pressed_edge(&self, button: u8) -> bool {
        self.press_edges & button != 0
    }

    pub fn released_edge(&self, button: u8) -> bool {
        self.release_edges & button != 0
    }

    /// Cursor inside the oracle-style inclusive rectangle `(x0,y0,x1,y1)`.
    /// The loadout hit test (004b85e5) compares `x0 <= x <= x1`,
    /// `y0 <= y <= y1`; a cursor in the letterbox border hits nothing.
    pub fn inside(&self, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
        self.position.is_some_and(|(x, y)| {
            x0 <= x && x <= x1 && y0 <= y && y <= y1
        })
    }

    /// A fresh press edge whose cursor is inside the rectangle - the oracle
    /// "click on a control" condition.
    pub fn click_edge(&self, button: u8, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
        self.pressed_edge(button) && self.inside(x0, y0, x1, y1)
    }
}

/// Input state sampled once per frame. `pressed` is continuous state for
/// flight controls; `events` is the per-frame keypress-event stream,
/// including typematic repeat events, matching the oracle input count bytes.
/// `mouse_buttons`/`mouse_button_events` mirror the pointing device's held
/// and press-edge bits (the `mouse_button` module layout) so unified action
/// bindings can treat mouse buttons like any other input source; cursor
/// position and scroll stay on the separate `MouseState` pointer channel.
#[derive(Default, Clone)]
pub struct InputState {
    pub pressed: Vec<KeyCode>,
    pub events: Vec<KeyCode>,
    pub quit: bool,
    pub gamepad: GamepadState,
    pub mouse_buttons: u8,
    pub mouse_button_events: u8,
}

impl InputState {
    pub fn down(&self, key: KeyCode) -> bool {
        self.pressed.contains(&key)
    }

    pub fn pressed_edge(&self, key: KeyCode) -> bool {
        self.events.contains(&key)
    }
}

/// Physical presentation rectangle occupied by the source's world viewport.
/// Coordinates are host-surface pixels; the source rectangle is in indexed
/// framebuffer pixels and is retained so GPU presenters can reproduce the
/// source-space aspect/projection rather than inferring it from the scaled
/// host rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuWorldViewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub surface_width: u32,
    pub surface_height: u32,
    pub source_x: i32,
    pub source_y: i32,
    pub source_width: i32,
    pub source_height: i32,
}

/// Hardware presentation capabilities reported by the shell after adapter
/// creation. Sample-count support is queried for the exact swapchain color
/// format intersected with the world renderer's depth format. The shell
/// requests wgpu's native adapter-specific format-feature validation mode
/// when available, because WebGPU's portable baseline otherwise hides 2x
/// MSAA even on hardware that supports it; before a report only the portable
/// 1x/4x baseline is assumed available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuDisplayCapabilities {
    pub msaa_2x: bool,
    pub msaa_4x: bool,
}

impl Default for GpuDisplayCapabilities {
    fn default() -> Self {
        Self {
            msaa_2x: false,
            msaa_4x: true,
        }
    }
}

/// A frame source advances simulation state in fixed 60 Hz quanta and
/// renders the current state into an indexed framebuffer. The shell drives
/// `advance` from a wall-clock accumulator so the simulation rate is
/// decoupled from the render rate: a slow renderer causes multiple
/// simulation quanta per presented frame instead of slowing down time,
/// and a fast renderer simply re-presents identical state less often.
pub trait FrameSource {
    /// Current indexed framebuffer dimensions. Sources may change size when
    /// moving between game phases; the shell resizes its conversion buffer
    /// and pixel texture before the next tick.
    fn frame_size(&self) -> (usize, usize);

    /// Advance the simulation exactly one fixed 60 Hz quantum. Return false
    /// to exit the loop.
    fn advance(&mut self, input: &InputState) -> bool;

    /// Advance one quantum with the complete input frame: keyboard/gamepad
    /// through `input`, the pointing device through `mouse`. The oracle
    /// polls the mouse as cursor/button globals separate from its key queue,
    /// so the channel is a parameter rather than an `InputState` field -
    /// that also keeps every existing `InputState` literal valid for sources
    /// that do not consume pointer input (the default just ignores `mouse`).
    fn advance_pointer(&mut self, input: &InputState, mouse: &MouseState) -> bool {
        let _ = mouse;
        self.advance(input)
    }

    /// Notify the source how many fixed quanta the current presented frame
    /// will consume before the shell starts advancing them. Sources whose
    /// network/presentation service only needs to be visible once per frame
    /// can defer that work to the final quantum while still producing input
    /// for every quantum. The default preserves per-quantum service.
    fn begin_presented_quanta(&mut self, _quanta: u32) {}

    /// Write pixels for the current state into `frame` (width*height
    /// indexed bytes). Must not advance simulation state.
    fn render(&mut self, frame: &mut [u8]);

    /// Consume a request to exclude this presented frame's GPU presentation
    /// interval from fixed-step simulation time. Sources use this only for
    /// deliberate synchronous presentation-backend transitions, such as the
    /// first GPU resource upload after a live CPU/GPU switch. The shell owns
    /// the wall-clock measurement and timebase adjustment; ordinary rendering
    /// cost still feeds the catch-up accumulator.
    fn take_presentation_time_pause(&mut self) -> bool {
        false
    }

    /// Combined advance+render convenience for headless harness paths that
    /// drive fixed-step tick/frame pairs. Equivalent to `advance` followed
    /// by `render`.
    fn tick(&mut self, input: &InputState, frame: &mut [u8]) -> bool {
        let running = self.advance(input);
        self.render(frame);
        running
    }

    /// Dynamic indexed palette for the current game phase. Returning None
    /// uses the startup palette supplied to `run_windowed`.
    fn palette(&self) -> Option<&[[u8; 3]; 256]> {
        None
    }

    /// Host-supplied gamepad device selection and SDL mapping lines. The
    /// shell consumes this once when it creates the input backend; the
    /// default connects the first unconfigured gamepad.
    fn gamepad_host_config(&self) -> GamepadHostConfig {
        GamepadHostConfig::default()
    }

    /// Desired fullscreen presentation state, polled once per presented
    /// frame. BAR6's `|Y.0` "Full Screen" row is the oracle consumer; the
    /// default is windowed. The shell applies transitions through
    /// `Window::set_fullscreen`, so this is presentation only.
    fn fullscreen(&self) -> bool {
        false
    }

    /// Whether the host OS cursor should stay visible, polled once per
    /// presented frame. Screens that draw their own software cursor (the
    /// preflight modal's `DAT_004b88a0` sprite) return false so the two
    /// cursors do not double-draw; the default keeps the OS cursor.
    fn os_cursor_visible(&self) -> bool {
        true
    }

    /// Report the active adapter's presentation capabilities. The shell
    /// calls this once after adapter/surface creation; nested game modes are
    /// responsible for forwarding the value into any later mission session.
    fn set_gpu_display_capabilities(&mut self, _capabilities: GpuDisplayCapabilities) {}

    /// Whether this source wants the experimental GPU world path for the
    /// current frame. CPU rendering remains the default implementation of
    /// `render`; GPU-capable sources still produce the same indexed frame so
    /// cockpit/HUD/menu chrome can be composited over the hardware world.
    fn gpu_world_requested(&self) -> bool {
        false
    }

    /// Source-framebuffer world aperture in indexed pixels. `None` means the
    /// GPU world, when requested, occupies the whole indexed framebuffer.
    fn gpu_world_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        None
    }

    /// Source-framebuffer sensor/TADS inset, when the current overlay
    /// contains one. The hardware world renderer may draw a second scissored
    /// world scene into this rectangle.
    fn gpu_inset_source_viewport(&self) -> Option<(i32, i32, i32, i32)> {
        None
    }

    /// Whether one indexed-overlay pixel must be transparent so the GPU
    /// world below it remains visible. Sources that do not implement the GPU
    /// world path never make overlay pixels transparent.
    fn gpu_overlay_transparent(&self, _x: usize, _y: usize, _index: u8) -> bool {
        false
    }

    /// Render the world into the swapchain target before the indexed overlay
    /// scaler. `viewport` is the physical aspect-fit rectangle corresponding
    /// to [`Self::gpu_world_source_viewport`]. Return false when no GPU world
    /// was drawn; sources are responsible for reporting backend failures and
    /// disabling future GPU attempts when they fall back to CPU.
    fn render_gpu_world(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _encoder: &mut wgpu::CommandEncoder,
        _target: &wgpu::TextureView,
        _format: wgpu::TextureFormat,
        _viewport: GpuWorldViewport,
        _tads_viewport: Option<GpuWorldViewport>,
        _palette: &[[u8; 3]; 256],
    ) -> bool {
        false
    }

    /// CPU-side stage durations for the presented frame that just finished.
    /// Sources may surface these in diagnostic overlays; the default ignores
    /// them. `present` includes `gpu_world`: the hook encodes inside the
    /// present closure, and the remainder of `present` is overlay encode,
    /// submit, and the swapchain present call. All values are CPU time in
    /// the named call, not GPU execution or scanout time.
    fn note_frame_timing(&mut self, _timing: PresentedFrameTiming) {}
}

/// CPU-side per-stage durations of one presented frame, measured by the
/// shell and reported through [`FrameSource::note_frame_timing`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PresentedFrameTiming {
    /// Fixed-step simulation advance across all quanta of this frame.
    pub advance: std::time::Duration,
    /// Host indexed-frame render (`FrameSource::render`).
    pub render: std::time::Duration,
    /// GPU world encode hook (`FrameSource::render_gpu_world`), a CPU-side
    /// subset of `present`.
    pub gpu_world: std::time::Duration,
    /// Indexed-frame conversion/texture upload.
    pub convert_upload: std::time::Duration,
    /// Whole present closure including `gpu_world`, overlay encode, submit,
    /// and the swapchain present call.
    pub present: std::time::Duration,
    /// Whole presented frame from loop start to present completion.
    pub total: std::time::Duration,
}

struct App<S: FrameSource> {
    width: usize,
    height: usize,
    palette: Box<[[u8; 3]; 256]>,
    source: S,
    scale: usize,
    initial_window_size: Option<(usize, usize)>,
    title: String,
    window: Option<std::sync::Arc<Window>>,
    pixels: Option<Pixels<'static>>,
    renderer: Option<FitRenderer>,
    input: InputState,
    mouse_position: Option<(i32, i32)>,
    mouse_buttons: u8,
    mouse_pending_press: u8,
    mouse_pending_release: u8,
    /// Accumulated scroll in line units, fractional - smooth-scroll devices
    /// emit sub-line deltas that must carry between frames rather than
    /// truncate per event. Whole lines are delivered in `MouseState::wheel`.
    mouse_pending_wheel: (f32, f32),
    gilrs: Option<gilrs::Gilrs>,
    raw_gamepads: Option<RawGamepadInput>,
    gamepad_device_selector: Option<String>,
    gamepad_prev_buttons: u64,
    gamepad_pending_events: u64,
    gamepad_prev_axis_digital: u64,
    gamepad_prev_raw_axis_digital: u64,
    gamepad_pending_axis_digital_events: u64,
    gamepad_pending_raw_axis_digital_events: u64,
    indexed: Vec<u8>,
    last_frame: std::time::Instant,
    accumulator: std::time::Duration,
    redraw_deadline: std::time::Instant,
    timing: ShellTiming,
    frame_diag_id: u64,
    last_presented_redraw: Option<std::time::Instant>,
}

/// Presentation-loop timing breakdown, permanently disabled: the counters
/// were a transient diagnostic and the env-gated stderr printout outlived
/// its usefulness. Counters cover only frames that consume at least
/// one simulation quantum and therefore present new state; idle waits are the
/// frame pacer doing its job rather than workload.
struct ShellTiming {
    enabled: bool,
    window_start: std::time::Instant,
    frames: u32,
    quanta: u32,
    advance: std::time::Duration,
    render: std::time::Duration,
    convert: std::time::Duration,
    present: std::time::Duration,
    total: std::time::Duration,
}

impl ShellTiming {
    fn new() -> Self {
        Self {
            enabled: false,
            window_start: std::time::Instant::now(),
            frames: 0,
            quanta: 0,
            advance: std::time::Duration::ZERO,
            render: std::time::Duration::ZERO,
            convert: std::time::Duration::ZERO,
            present: std::time::Duration::ZERO,
            total: std::time::Duration::ZERO,
        }
    }

    fn record(
        &mut self,
        quanta: u32,
        advance: std::time::Duration,
        render: std::time::Duration,
        convert: std::time::Duration,
        present: std::time::Duration,
        total: std::time::Duration,
    ) {
        if !self.enabled {
            return;
        }
        self.frames += 1;
        self.quanta += quanta;
        self.advance += advance;
        self.render += render;
        self.convert += convert;
        self.present += present;
        self.total += total;
        if self.frames < 120 {
            return;
        }
        let frames = self.frames as f64;
        let micros = |duration: std::time::Duration| duration.as_secs_f64() * 1e6 / frames;
        let wall = self.window_start.elapsed().as_secs_f64().max(0.000_001);
        eprintln!(
            "shell timing avg us: total={:.1} advance={:.1} render={:.1} convert={:.1} present={:.1} fps={:.1} quanta/frame={:.2}",
            micros(self.total),
            micros(self.advance),
            micros(self.render),
            micros(self.convert),
            micros(self.present),
            frames / wall,
            self.quanta as f64 / frames,
        );
        self.window_start = std::time::Instant::now();
        self.frames = 0;
        self.quanta = 0;
        self.advance = std::time::Duration::ZERO;
        self.render = std::time::Duration::ZERO;
        self.convert = std::time::Duration::ZERO;
        self.present = std::time::Duration::ZERO;
        self.total = std::time::Duration::ZERO;
    }
}

/// Fixed simulation quantum: the oracle's 60 Hz tick.
const TICK: std::time::Duration = std::time::Duration::from_nanos(1_000_000_000 / 60);

/// Maximum catch-up quanta per presented frame. Beyond this the backlog is
/// dropped - under extreme render cost the sim degrades to slow motion
/// rather than entering a catch-up spiral that starves rendering entirely.
const MAX_STEPS_PER_FRAME: u32 = 6;

/// Aspect-preserving presentation rectangle and GPU transform for one
/// indexed framebuffer size and one host surface size. `scale` is the ideal
/// continuous source-to-destination scale; the integer rectangle is that fit
/// rounded to physical pixels and centered.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FitGeometry {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    scale: f64,
    transform: [f32; 4],
}

/// Compute the largest aspect-preserving rectangle for `source` inside
/// `target`. Integer presentation necessarily rounds fractional edges, but
/// the limiting dimension always fills the target exactly; black space can
/// remain only on the non-limiting axis when the aspect ratios differ.
fn fit_geometry(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> Option<FitGeometry> {
    if source_width == 0 || source_height == 0 || target_width == 0 || target_height == 0 {
        return None;
    }

    let scale = (target_width as f64 / source_width as f64)
        .min(target_height as f64 / source_height as f64);

    // Compare the aspect ratios in exact integer arithmetic. Rounding the
    // non-limiting dimension to the nearest physical pixel keeps the visible
    // rectangle centered while never exceeding the target bounds.
    let width_limited = target_width as u64 * source_height as u64
        <= target_height as u64 * source_width as u64;
    let (width, height) = if width_limited {
        let rounded = (source_height as u64 * target_width as u64 + source_width as u64 / 2)
            / source_width as u64;
        (target_width, rounded.clamp(1, target_height as u64) as u32)
    } else {
        let rounded = (source_width as u64 * target_height as u64 + source_height as u64 / 2)
            / source_height as u64;
        (rounded.clamp(1, target_width as u64) as u32, target_height)
    };

    let x = (target_width - width) / 2;
    let y = (target_height - height) / 2;
    // The shader draws a unit clip-space quad. Scale gives that quad the
    // pixel-rounded rectangle's fractional surface size, and translation
    // moves its center onto the integer rectangle's exact center. Keeping
    // the half-pixel case here matters when target and fitted width differ
    // by an odd number of physical pixels.
    let center_x = ((x as f32 + width as f32 * 0.5) / target_width as f32) * 2.0 - 1.0;
    let center_y = 1.0 - ((y as f32 + height as f32 * 0.5) / target_height as f32) * 2.0;

    Some(FitGeometry {
        x,
        y,
        width,
        height,
        scale,
        transform: [
            width as f32 / target_width as f32,
            height as f32 / target_height as f32,
            center_x,
            center_y,
        ],
    })
}

/// Map a physical cursor position through the aspect-fit presentation
/// rectangle into source-framebuffer coordinates. `None` while the cursor is
/// inside the letterbox border (or the fit renderer has not been built yet):
/// nothing in the source framebuffer exists at that spot, so hit tests must
/// not see a position at all.
fn cursor_to_source(
    renderer: Option<&FitRenderer>,
    position: winit::dpi::PhysicalPosition<f64>,
) -> Option<(i32, i32)> {
    let renderer = renderer?;
    let geometry = renderer.geometry;
    if position.x < geometry.x as f64
        || position.y < geometry.y as f64
        || position.x >= (geometry.x + geometry.width) as f64
        || position.y >= (geometry.y + geometry.height) as f64
    {
        return None;
    }
    let x = (position.x - geometry.x as f64) * renderer.texture_width as f64
        / geometry.width as f64;
    let y = (position.y - geometry.y as f64) * renderer.texture_height as f64
        / geometry.height as f64;
    Some((
        (x as i32).clamp(0, renderer.texture_width.saturating_sub(1) as i32),
        (y as i32).clamp(0, renderer.texture_height.saturating_sub(1) as i32),
    ))
}

/// Convert the source-space world aperture into the physical host-surface
/// rectangle inside the aspect-fit presentation area. Edges are rounded
/// independently so a full-frame aperture exactly equals the fit rectangle.
fn gpu_world_viewport(
    renderer: &FitRenderer,
    source_viewport: Option<(i32, i32, i32, i32)>,
) -> Option<GpuWorldViewport> {
    let texture_width = renderer.texture_width as i32;
    let texture_height = renderer.texture_height as i32;
    let (mut x, mut y, mut width, mut height) = source_viewport
        .unwrap_or((0, 0, texture_width, texture_height));
    let x1 = (x + width).clamp(0, texture_width);
    let y1 = (y + height).clamp(0, texture_height);
    x = x.clamp(0, texture_width);
    y = y.clamp(0, texture_height);
    width = x1 - x;
    height = y1 - y;
    if width <= 0 || height <= 0 {
        return None;
    }
    let scale_x = renderer.geometry.width as f64 / renderer.texture_width as f64;
    let scale_y = renderer.geometry.height as f64 / renderer.texture_height as f64;
    let px0 = renderer.geometry.x + (x as f64 * scale_x).round() as u32;
    let py0 = renderer.geometry.y + (y as f64 * scale_y).round() as u32;
    let px1 = renderer.geometry.x + ((x + width) as f64 * scale_x).round() as u32;
    let py1 = renderer.geometry.y + ((y + height) as f64 * scale_y).round() as u32;
    if px1 <= px0 || py1 <= py0 {
        return None;
    }
    Some(GpuWorldViewport {
        x: px0,
        y: py0,
        width: px1 - px0,
        height: py1 - py0,
        surface_width: renderer.surface_width,
        surface_height: renderer.surface_height,
        source_x: x,
        source_y: y,
        source_width: width,
        source_height: height,
    })
}

fn uniform_bytes(values: [f32; 16]) -> [u8; 64] {
    let mut bytes = [0u8; 64];
    for (index, value) in values.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

fn rect_uniform(rect: Option<(i32, i32, i32, i32)>) -> [f32; 4] {
    rect.map(|(x, y, width, height)| {
        [x as f32, y as f32, width as f32, height as f32]
    })
    .unwrap_or([0.0, 0.0, 0.0, 0.0])
}

/// Full-window scaling renderer. The `pixels` crate's built-in scaler
/// deliberately floors to integer scale factors, which is correct for pixel
/// art demos but wrong here: a 1024×640 window presenting a 320×200 frame
/// floor-scales to 960×600 and leaves thick borders. This renderer uses the
/// continuous aspect-preserving fit computed by `fit_geometry`, so matching
/// aspect ratios fill exactly and smaller windows scale down instead of
/// cropping or pinning the image at 1×.
///
/// The source frame remains indexed all the way to the GPU. Palette
/// expansion and GPU-world overlay transparency are fragment-shader work;
/// converting a million indexed bytes to four million RGBA bytes on the CPU
/// every frame cost more time than the cockpit overlay render itself.
struct FitRenderer {
    uniform_buffer: wgpu::Buffer,
    uniform_values: [f32; 16],
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    palette_texture: wgpu::Texture,
    render_pipeline: wgpu::RenderPipeline,
    texture_width: u32,
    texture_height: u32,
    surface_width: u32,
    surface_height: u32,
    geometry: FitGeometry,
}

impl FitRenderer {
    const SHADER: &'static str = r#"
struct VertexOutput {
    @location(0) tex_coord: vec2<f32>,
    @builtin(position) position: vec4<f32>,
}

struct Locals {
    transform: vec4<f32>,
    world_rect: vec4<f32>,
    inset_rect: vec4<f32>,
    params: vec4<f32>,
}
@group(0) @binding(2) var<uniform> r_locals: Locals;

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    // Two triangles forming a bounded unit quad. Unlike the usual oversized
    // fullscreen triangle, this geometry has both left/right and top/bottom
    // edges, so scaling it produces the complete aspect-fitted rectangle
    // rather than only moving the edges that happen to lie inside clip space.
    var position = vec2<f32>(-1.0, -1.0);
    if vertex_index == 1u || vertex_index == 4u {
        position = vec2<f32>(1.0, -1.0);
    } else if vertex_index == 2u || vertex_index == 3u {
        position = vec2<f32>(-1.0, 1.0);
    } else if vertex_index == 5u {
        position = vec2<f32>(1.0, 1.0);
    }

    var out: VertexOutput;
    out.tex_coord = position * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    out.position = vec4<f32>(
        position * r_locals.transform.xy + r_locals.transform.zw,
        0.0,
        1.0
    );
    return out;
}

@group(0) @binding(0) var r_tex_indices: texture_2d<f32>;
@group(0) @binding(1) var r_tex_palette: texture_2d<f32>;

fn rect_contains(rect: vec4<f32>, x: f32, y: f32) -> bool {
    return rect.z > 0.0
        && rect.w > 0.0
        && x >= rect.x
        && y >= rect.y
        && x < rect.x + rect.z
        && y < rect.y + rect.w;
}

@fragment
fn fs_main(@location(0) tex_coord: vec2<f32>) -> @location(0) vec4<f32> {
    let dimensions_u = textureDimensions(r_tex_indices);
    let dimensions = vec2<f32>(dimensions_u);
    let maximum = vec2<i32>(i32(dimensions_u.x) - 1, i32(dimensions_u.y) - 1);
    let texel = clamp(
        vec2<i32>(floor(tex_coord * dimensions)),
        vec2<i32>(0, 0),
        maximum
    );
    let encoded_index = textureLoad(r_tex_indices, texel, 0).r;
    let index = u32(floor(encoded_index * 255.0 + 0.5));
    let color = textureLoad(r_tex_palette, vec2<i32>(i32(index), 0), 0);
    var alpha = color.a;
    if r_locals.params.z > 0.5 && index == 0u {
        let x = f32(texel.x);
        let y = f32(texel.y);
        if rect_contains(r_locals.world_rect, x, y)
            || rect_contains(r_locals.inset_rect, x, y) {
            alpha = 0.0;
        }
    }
    return vec4<f32>(color.rgb, alpha);
}
"#;

    fn create_palette_texture(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cg_shell_indexed_palette"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn new(
        device: &wgpu::Device,
        texture: &wgpu::Texture,
        texture_width: u32,
        texture_height: u32,
        surface_width: u32,
        surface_height: u32,
        render_texture_format: wgpu::TextureFormat,
    ) -> Self {
        let geometry = fit_geometry(texture_width, texture_height, surface_width, surface_height)
            .expect("window surface and framebuffer dimensions are nonzero");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cg_shell_fit_shader"),
            source: wgpu::ShaderSource::Wgsl(Self::SHADER.into()),
        });
        let mut uniform_values = [0.0f32; 16];
        uniform_values[..4].copy_from_slice(&geometry.transform);
        let transform_bytes = uniform_bytes(uniform_values);
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cg_shell_fit_uniform_buffer"),
            contents: &transform_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cg_shell_fit_bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(transform_bytes.len() as u64),
                    },
                    count: None,
                },
            ],
        });
        let palette_texture = Self::create_palette_texture(device);
        let bind_group = Self::create_bind_group(
            device,
            &bind_group_layout,
            &uniform_buffer,
            texture,
            &palette_texture,
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cg_shell_fit_pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cg_shell_fit_render_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format: render_texture_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
        });

        Self {
            uniform_buffer,
            uniform_values,
            bind_group_layout,
            bind_group,
            palette_texture,
            render_pipeline,
            texture_width,
            texture_height,
            surface_width,
            surface_height,
            geometry,
        }
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform_buffer: &wgpu::Buffer,
        indexed_texture: &wgpu::Texture,
        palette_texture: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let indexed_view = indexed_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let palette_view = palette_texture.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cg_shell_fit_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&indexed_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn update_geometry(&mut self, queue: &wgpu::Queue) {
        if let Some(geometry) = fit_geometry(
            self.texture_width,
            self.texture_height,
            self.surface_width,
            self.surface_height,
        ) {
            self.geometry = geometry;
            self.uniform_values[..4].copy_from_slice(&geometry.transform);
            queue.write_buffer(
                &self.uniform_buffer,
                0,
                &uniform_bytes(self.uniform_values),
            );
        }
    }

    fn resize_surface(&mut self, queue: &wgpu::Queue, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.surface_width = width;
        self.surface_height = height;
        self.update_geometry(queue);
    }

    fn resize_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) {
        self.texture_width = width;
        self.texture_height = height;
        self.bind_group = Self::create_bind_group(
            device,
            &self.bind_group_layout,
            &self.uniform_buffer,
            texture,
            &self.palette_texture,
        );
        self.update_geometry(queue);
    }

    /// Upload the dynamic palette and overlay aperture rectangles. The
    /// indexed frame itself travels through the `pixels` backing texture;
    /// palette expansion and zero-index transparency remain fragment-shader
    /// work instead of a full-frame CPU conversion pass.
    fn write_overlay(
        &mut self,
        queue: &wgpu::Queue,
        palette: &[[u8; 3]; 256],
        world_viewport: Option<(i32, i32, i32, i32)>,
        inset_viewport: Option<(i32, i32, i32, i32)>,
        gpu_world_requested: bool,
    ) {
        let mut palette_rgba = [0u8; 1024];
        for (index, color) in palette.iter().enumerate() {
            let offset = index * 4;
            palette_rgba[offset] = color[0];
            palette_rgba[offset + 1] = color[1];
            palette_rgba[offset + 2] = color[2];
            palette_rgba[offset + 3] = u8::MAX;
        }
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.palette_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &palette_rgba,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(1024),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );

        let full_world = (0, 0, self.texture_width as i32, self.texture_height as i32);
        let active_world = gpu_world_requested.then(|| world_viewport.unwrap_or(full_world));
        let active_inset = gpu_world_requested.then_some(inset_viewport).flatten();
        self.uniform_values[4..8].copy_from_slice(&rect_uniform(active_world));
        self.uniform_values[8..12].copy_from_slice(&rect_uniform(active_inset));
        self.uniform_values[12] = self.texture_width as f32;
        self.uniform_values[13] = self.texture_height as f32;
        self.uniform_values[14] = if gpu_world_requested { 1.0 } else { 0.0 };
        self.uniform_values[15] = 0.0;
        queue.write_buffer(
            &self.uniform_buffer,
            0,
            &uniform_bytes(self.uniform_values),
        );
    }

    fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        render_target: &wgpu::TextureView,
        clear_target: bool,
    ) {
        let load = if clear_target {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        } else {
            wgpu::LoadOp::Load
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cg_shell_fit_render_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: render_target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_scissor_rect(
            self.geometry.x,
            self.geometry.y,
            self.geometry.width,
            self.geometry.height,
        );
        pass.draw(0..6, 0..1);
    }
}

/// Build the indexed-presenter swapchain wrapper, optionally enabling
/// wgpu's native adapter-specific format-feature validation. Native desktop
/// backends expose that feature broadly; it is required for 2x MSAA because
/// the portable WebGPU baseline guarantees only 1x/4x sample counts. The
/// caller retries without the feature so an adapter/backend that cannot
/// grant it still starts with conservative capabilities.
fn build_pixels(
    window: &std::sync::Arc<Window>,
    width: u32,
    height: u32,
    adapter_specific_format_features: bool,
) -> Result<Pixels<'static>, pixels::Error> {
    let size = window.inner_size();
    let surface = SurfaceTexture::new(size.width, size.height, window.clone());
    let builder = PixelsBuilder::new(width, height, surface)
        .texture_format(wgpu::TextureFormat::R8Unorm);
    if adapter_specific_format_features {
        builder
            .device_descriptor(wgpu::DeviceDescriptor {
                required_features: wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
                ..wgpu::DeviceDescriptor::default()
            })
            .build()
    } else {
        builder.build()
    }
}

/// Effective format flags for render-pipeline validation. With the native
/// adapter-specific feature (or on a downlevel backend, where wgpu already
/// consults native capabilities) the adapter's exact flags are valid.
/// Otherwise pipeline validation uses the portable WebGPU guarantees rather
/// than the adapter's richer native table.
fn pipeline_format_flags(
    adapter: &wgpu::Adapter,
    format: wgpu::TextureFormat,
    adapter_specific_format_features: bool,
) -> wgpu::TextureFormatFeatureFlags {
    if adapter_specific_format_features
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT)
    {
        adapter.get_texture_format_features(format).flags
    } else {
        format
            .guaranteed_format_features(wgpu::Features::empty())
            .flags
    }
}

/// Fixed-timestep accumulator math: consume whole 60 Hz quanta from
/// `accumulator`, returning the quantum count to advance this frame and the
/// remaining accumulator. Catch-up is capped at `max_steps`; when the cap is
/// hit the backlog is dropped so render cost can never spiral. Fractional
/// remainder time is preserved across frames, which is what makes the
/// long-run simulation rate exactly 60 Hz even when the frame rate does not
/// divide it evenly (e.g. a 16 ms frame cadence alternates 1/0/1/1 quanta
/// rather than biasing to 62.5 Hz).
pub fn consume_quanta(
    accumulator: std::time::Duration,
    max_steps: u32,
) -> (u32, std::time::Duration) {
    let mut steps = (accumulator.as_nanos() / TICK.as_nanos()) as u32;
    let mut remainder = accumulator;
    if steps >= max_steps {
        steps = max_steps;
        remainder = std::time::Duration::ZERO;
    } else {
        remainder -= TICK * steps;
    }
    (steps, remainder)
}

impl<S: FrameSource> ApplicationHandler for App<S> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (initial_width, initial_height) = self
            .initial_window_size
            .unwrap_or((self.width * self.scale, self.height * self.scale));
        let attrs = Window::default_attributes()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(initial_width as f64, initial_height as f64));
        let window = std::sync::Arc::new(event_loop.create_window(attrs).expect("window"));
        let size = window.inner_size();
        // Arc<Window> gives the surface texture an owned handle, so no
        // lifetime entanglement between window and pixels. The backing texture
        // is one byte per source pixel: the shell uploads indexed frames
        // directly and leaves palette expansion to the fit shader.
        let (pixels, adapter_specific_format_features) = match build_pixels(
            &window,
            self.width as u32,
            self.height as u32,
            true,
        ) {
            Ok(pixels) => (pixels, true),
            Err(_) => (
                build_pixels(&window, self.width as u32, self.height as u32, false)
                    .expect("pixels"),
                false,
            ),
        };
        let extent = pixels.context().texture_extent;
        let renderer = FitRenderer::new(
            pixels.device(),
            pixels.texture(),
            extent.width,
            extent.height,
            size.width,
            size.height,
            pixels.render_texture_format(),
        );
        let color_format_flags = pipeline_format_flags(
            pixels.adapter(),
            pixels.render_texture_format(),
            adapter_specific_format_features,
        );
        let depth_format_flags = pipeline_format_flags(
            pixels.adapter(),
            wgpu::TextureFormat::Depth32Float,
            adapter_specific_format_features,
        );
        let sample_count_supported = |count| {
            color_format_flags.sample_count_supported(count)
                && depth_format_flags.sample_count_supported(count)
        };
        self.source
            .set_gpu_display_capabilities(GpuDisplayCapabilities {
                msaa_2x: sample_count_supported(2),
                msaa_4x: sample_count_supported(4),
            });
        self.renderer = Some(renderer);
        self.pixels = Some(pixels);
        window.request_redraw(); // kick the draw cycle - nothing else will
        self.window = Some(window);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event: key, .. } => {
                if let winit::keyboard::PhysicalKey::Code(code) = key.physical_key {
                    match key.state {
                        winit::event::ElementState::Pressed => {
                            // Do not drop `key.repeat`: DOS keyboard typematic
                            // repetition produced further keypress count events,
                            // and the oracle fire quantum accumulator consumes
                            // those counts independently of the held level.
                            self.input.events.push(code);
                            if !self.input.pressed.contains(&code) {
                                self.input.pressed.push(code);
                            }
                        }
                        winit::event::ElementState::Released => {
                            self.input.pressed.retain(|&k| k != code);
                        }
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_position = cursor_to_source(self.renderer.as_ref(), position);
            }
            WindowEvent::CursorLeft { .. } => {
                self.mouse_position = None;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let bit = match button {
                    winit::event::MouseButton::Left => mouse_button::LEFT,
                    winit::event::MouseButton::Right => mouse_button::RIGHT,
                    winit::event::MouseButton::Middle => mouse_button::MIDDLE,
                    winit::event::MouseButton::Back => mouse_button::BACK,
                    winit::event::MouseButton::Forward => mouse_button::FORWARD,
                    winit::event::MouseButton::Other(_) => 0,
                };
                if bit != 0 {
                    match state {
                        winit::event::ElementState::Pressed => {
                            self.mouse_buttons |= bit;
                            self.mouse_pending_press |= bit;
                        }
                        winit::event::ElementState::Released => {
                            self.mouse_buttons &= !bit;
                            self.mouse_pending_release |= bit;
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Menu consumers read line steps. Pixel deltas arrive from
                // touch-precision devices and fold in at the conventional
                // 53-pixel line unit; sub-line fractions carry between
                // frames in the accumulator.
                let (dx, dy) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (x, y),
                    winit::event::MouseScrollDelta::PixelDelta(pos) => {
                        (pos.x as f32 / 53.0, pos.y as f32 / 53.0)
                    }
                };
                self.mouse_pending_wheel.0 += dx;
                self.mouse_pending_wheel.1 += dy;
            }
            WindowEvent::Resized(size) => {
                if size.width != 0 && size.height != 0 {
                    if let Some(pixels) = self.pixels.as_mut() {
                        if pixels.resize_surface(size.width, size.height).is_ok() {
                            if let Some(renderer) = self.renderer.as_mut() {
                                renderer.resize_surface(pixels.queue(), size.width, size.height);
                            }
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                // Fixed-timestep decoupling: wall-clock elapsed time feeds an
                // accumulator, and whole 60 Hz quanta are consumed as
                // simulation advances. Rendering happens at most once per
                // presented frame no matter how many quanta were consumed,
                // so a slow software rasterizer can never slow down
                // simulation time - it only coarsens visual update rate.
                let now = std::time::Instant::now();
                let elapsed = now
                    .duration_since(self.last_frame)
                    .min(std::time::Duration::from_millis(250));
                self.last_frame = now;
                self.accumulator += elapsed;

                if self.input.quit {
                    event_loop.exit();
                    return;
                }

                // Gamepad state is resampled once per presented frame, with
                // press edges derived against the previously reported button
                // bitmask - the same continuous/edge split as the keyboard.
                // Edges accumulate in `gamepad_pending_events` until a
                // simulation quantum consumes them, so a press arriving on a
                // frame that consumes no quanta is not lost.
                if let Some(gilrs) = self.gilrs.as_mut() {
                    let (mut sample, uuid) = sample_gamepad(
                        gilrs,
                        self.gamepad_prev_buttons,
                        self.gamepad_device_selector.as_deref(),
                    );
                    // Raw physical elements merge into the same bitmask and
                    // axis frame before edge derivation, so `sdl:` bindings
                    // edge exactly like logical ones.
                    if let (Some(raw), Some(uuid)) = (self.raw_gamepads.as_mut(), uuid) {
                        raw.pump();
                        raw.apply(uuid, &mut sample);
                    }
                    sample.button_events = sample.buttons & !self.gamepad_prev_buttons;
                    self.gamepad_prev_buttons = sample.buttons;
                    self.gamepad_pending_events |= sample.button_events;
                    // Axis-direction digitals quantize and edge exactly like
                    // the buttons, after the raw merge so `sdl:aN` deflections
                    // participate. Logical and raw levels live in separate
                    // masks; both accumulate edges until a quantum consumes
                    // them.
                    sample.axis_digital = logical_axis_digital(&sample);
                    sample.raw_axis_digital = raw_axis_digital_levels(&sample.raw_axes);
                    sample.axis_digital_events =
                        sample.axis_digital & !self.gamepad_prev_axis_digital;
                    sample.raw_axis_digital_events =
                        sample.raw_axis_digital & !self.gamepad_prev_raw_axis_digital;
                    self.gamepad_prev_axis_digital = sample.axis_digital;
                    self.gamepad_prev_raw_axis_digital = sample.raw_axis_digital;
                    self.gamepad_pending_axis_digital_events |= sample.axis_digital_events;
                    self.gamepad_pending_raw_axis_digital_events |= sample.raw_axis_digital_events;
                    self.input.gamepad = sample;
                    self.input.gamepad.button_events = self.gamepad_pending_events;
                    self.input.gamepad.axis_digital_events =
                        self.gamepad_pending_axis_digital_events;
                    self.input.gamepad.raw_axis_digital_events =
                        self.gamepad_pending_raw_axis_digital_events;
                }

                // Edge-triggered input events are consumed exactly once, by
                // the first quantum of the frame; continuous key state
                // applies to every quantum. Events arriving on a frame that
                // consumes no quanta are not cleared, so they cannot be lost.
                let (steps, remainder) = consume_quanta(self.accumulator, MAX_STEPS_PER_FRAME);
                self.accumulator = remainder;
                // The next frame can contain new simulation state only when
                // the remainder reaches one complete quantum. Remember that
                // absolute boundary before doing render work: if rendering
                // overruns it, `about_to_wait` presents immediately rather
                // than adding timer latency to an already slow frame.
                self.redraw_deadline = now + TICK.saturating_sub(remainder);
                if steps == 0 {
                    // No quantum elapsed: the simulation state is unchanged,
                    // so the previously presented frame is still exact.
                    return;
                }
                self.frame_diag_id = self.frame_diag_id.saturating_add(1);
                frame_diag::begin_frame(self.frame_diag_id);
                let presented_interval_us = self
                    .last_presented_redraw
                    .map(|previous| now.duration_since(previous).as_micros() as u64)
                    .unwrap_or(0);
                self.last_presented_redraw = Some(now);
                self.source.begin_presented_quanta(steps);
                self.input.mouse_buttons = self.mouse_buttons;
                self.input.mouse_button_events = self.mouse_pending_press;
                let mut step_input = self.input.clone();
                let delivered_wheel = (
                    self.mouse_pending_wheel.0.trunc() as i32,
                    self.mouse_pending_wheel.1.trunc() as i32,
                );
                let mut step_mouse = MouseState {
                    position: self.mouse_position,
                    buttons: self.mouse_buttons,
                    press_edges: self.mouse_pending_press,
                    release_edges: self.mouse_pending_release,
                    wheel: delivered_wheel,
                };
                let advance_start = std::time::Instant::now();
                for step in 0..steps {
                    if step != 0 {
                        step_input.events.clear();
                        step_input.gamepad.button_events = 0;
                        step_input.gamepad.axis_digital_events = 0;
                        step_input.gamepad.raw_axis_digital_events = 0;
                        step_input.mouse_button_events = 0;
                        step_mouse.press_edges = 0;
                        step_mouse.release_edges = 0;
                        step_mouse.wheel = (0, 0);
                    }
                    if !self.source.advance_pointer(&step_input, &step_mouse) {
                        event_loop.exit();
                        return;
                    }
                }
                let advance_elapsed = advance_start.elapsed();
                self.input.events.clear();
                self.gamepad_pending_events = 0;
                self.gamepad_pending_axis_digital_events = 0;
                self.gamepad_pending_raw_axis_digital_events = 0;
                self.mouse_pending_press = 0;
                self.mouse_pending_release = 0;
                // Delivered whole lines are consumed; the sub-line remainder
                // carries into the next frame's accumulator.
                self.mouse_pending_wheel.0 -= delivered_wheel.0 as f32;
                self.mouse_pending_wheel.1 -= delivered_wheel.1 as f32;

                // Presentation-state requests the source wants applied to the
                // host window (BAR6's Full Screen row flips `fullscreen`).
                if let Some(window) = self.window.as_ref() {
                    let want = self.source.fullscreen();
                    if want != window.fullscreen().is_some() {
                        window.set_fullscreen(
                            want.then(|| winit::window::Fullscreen::Borderless(None)),
                        );
                    }
                    window.set_cursor_visible(self.source.os_cursor_visible());
                }

                let (source_w, source_h) = self.source.frame_size();
                if source_w != self.width || source_h != self.height {
                    self.width = source_w;
                    self.height = source_h;
                    self.indexed.resize(source_w * source_h, 0);
                    if let Some(pixels) = self.pixels.as_mut() {
                        if pixels.resize_buffer(source_w as u32, source_h as u32).is_err() {
                            event_loop.exit();
                            return;
                        }
                        if let Some(renderer) = self.renderer.as_mut() {
                            renderer.resize_texture(
                                pixels.device(),
                                pixels.queue(),
                                pixels.texture(),
                                source_w as u32,
                                source_h as u32,
                            );
                        }
                    }
                }
                let render_start = std::time::Instant::now();
                self.source.render(&mut self.indexed);
                let gpu_world_requested = self.source.gpu_world_requested();
                let render_elapsed = render_start.elapsed();
                let mut convert_elapsed = std::time::Duration::ZERO;
                let mut present_elapsed = std::time::Duration::ZERO;
                let mut gpu_world_elapsed = std::time::Duration::ZERO;
                if let (Some(pixels), Some(renderer)) =
                    (self.pixels.as_mut(), self.renderer.as_mut())
                {
                    let palette: [[u8; 3]; 256] = self
                        .source
                        .palette()
                        .copied()
                        .unwrap_or_else(|| *self.palette);
                    let world_source_viewport = self.source.gpu_world_source_viewport();
                    let inset_source_viewport = self.source.gpu_inset_source_viewport();
                    let convert_start = std::time::Instant::now();
                    // Copy the indexed frame as one byte per pixel. The
                    // backing-texture upload, palette expansion, and
                    // zero-index aperture transparency are GPU work rather
                    // than a full-frame CPU conversion loop.
                    pixels.frame_mut().copy_from_slice(&self.indexed);
                    renderer.write_overlay(
                        pixels.queue(),
                        &palette,
                        world_source_viewport,
                        inset_source_viewport,
                        gpu_world_requested,
                    );
                    convert_elapsed = convert_start.elapsed();
                    let present_start = std::time::Instant::now();
                    if pixels
                        .render_with(|encoder, render_target, _context| {
                            let mut gpu_world_drawn = false;
                            if gpu_world_requested {
                                if let Some(viewport) =
                                    gpu_world_viewport(renderer, world_source_viewport)
                                {
                                    let inset_viewport =
                                        gpu_world_viewport(renderer, inset_source_viewport);
                                    let gpu_world_start = std::time::Instant::now();
                                    gpu_world_drawn = self.source.render_gpu_world(
                                        pixels.device(),
                                        pixels.queue(),
                                        encoder,
                                        render_target,
                                        pixels.render_texture_format(),
                                        viewport,
                                        inset_viewport,
                                        &palette,
                                    );
                                    gpu_world_elapsed = gpu_world_start.elapsed();
                                }
                            }
                            renderer.render(encoder, render_target, !gpu_world_drawn);
                            Ok(())
                        })
                        .is_err()
                    {
                        event_loop.exit();
                        return;
                    }
                    present_elapsed = present_start.elapsed();
                }
                let frame_timing = PresentedFrameTiming {
                    advance: advance_elapsed,
                    render: render_elapsed,
                    gpu_world: gpu_world_elapsed,
                    convert_upload: convert_elapsed,
                    present: present_elapsed,
                    total: now.elapsed(),
                };
                self.source.note_frame_timing(frame_timing);
                if self.source.take_presentation_time_pause() {
                    // The requested backend-transition pause covers the GPU
                    // upload/present interval only. Advancing the timebase by
                    // that measured interval means the next frame does not
                    // interpret upload time as gameplay time and does not
                    // burst catch-up quanta after the hitch. The accumulator
                    // itself is unchanged: the interval has not been added to
                    // it yet because `last_frame` was captured before render.
                    let presentation_pause = convert_elapsed + present_elapsed;
                    self.last_frame += presentation_pause;
                    self.redraw_deadline += presentation_pause;
                }
                let frame_total = now.elapsed();
                self.timing.record(
                    steps,
                    advance_elapsed,
                    render_elapsed,
                    convert_elapsed,
                    present_elapsed,
                    frame_total,
                );
                frame_diag::finish_frame(frame_diag::ShellFrameTiming {
                    interval_us: presented_interval_us,
                    total_us: frame_total.as_micros() as u64,
                    quanta: steps,
                    catchup_quanta: steps.saturating_sub(1),
                    advance: advance_elapsed,
                    render: render_elapsed,
                    convert_upload: convert_elapsed,
                    gpu_world: gpu_world_elapsed,
                    present: present_elapsed,
                });
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        if std::time::Instant::now() >= self.redraw_deadline {
            // A slow render has already crossed the next quantum boundary:
            // present as soon as the event loop turns, exactly as the old
            // polling loop did. The Poll mode is revised to a timed wait by
            // the next idle iteration after redraw scheduling catches up.
            window.request_redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else {
            // Frames consuming zero quanta cannot contain new state. Sleep
            // the event loop until the next quantum boundary instead of
            // busy-polling input/gamepad state and burning a core while the
            // software renderer and audio device need those cycles.
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.redraw_deadline));
        }
    }
}

/// Run an interactive windowed session. `scale` only chooses the initial
/// window size as an integer multiple of the starting indexed frame. During
/// presentation the current indexed frame is continuously aspect-fit to the
/// actual window: matching aspect ratios fill exactly, while differing
/// aspect ratios receive only the minimum centered letterbox or pillarbox.
pub fn run_windowed(
    title: &str,
    width: usize,
    height: usize,
    scale: usize,
    palette: Box<[[u8; 3]; 256]>,
    source: impl FrameSource,
) {
    run_windowed_with_initial_size(title, width, height, scale, palette, source, None);
}

/// Run a windowed session whose initial host window size is independent of
/// the starting indexed framebuffer. This is for frontends that render a
/// low-resolution logical menu but should open at the user's configured
/// desktop/mission size; presentation still aspect-fits dynamically.
pub fn run_windowed_with_initial_size(
    title: &str,
    width: usize,
    height: usize,
    scale: usize,
    palette: Box<[[u8; 3]; 256]>,
    source: impl FrameSource,
    initial_window_size: Option<(usize, usize)>,
) {
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    if let Some(path) = frame_diag::initialize_from_process_args() {
        eprintln!("frame diagnostics: {}", path.display());
    }
    let start_time = std::time::Instant::now();
    let gamepad_host_config = source.gamepad_host_config();
    let gilrs = create_gilrs(&gamepad_host_config);
    let gamepad_device_selector = gamepad_host_config.device;
    let mut app = App {
        width,
        height,
        palette,
        source,
        scale,
        initial_window_size,
        title: title.to_string(),
        window: None,
        pixels: None,
        renderer: None,
        input: InputState::default(),
        mouse_position: None,
        mouse_buttons: 0,
        mouse_pending_press: 0,
        mouse_pending_release: 0,
        mouse_pending_wheel: (0.0, 0.0),
        gilrs,
        raw_gamepads: RawGamepadInput::new(),
        gamepad_device_selector,
        gamepad_prev_buttons: 0,
        gamepad_pending_events: 0,
        gamepad_prev_axis_digital: 0,
        gamepad_prev_raw_axis_digital: 0,
        gamepad_pending_axis_digital_events: 0,
        gamepad_pending_raw_axis_digital_events: 0,
        indexed: vec![0u8; width * height],
        last_frame: start_time,
        accumulator: std::time::Duration::ZERO,
        redraw_deadline: start_time,
        timing: ShellTiming::new(),
        frame_diag_id: 0,
        last_presented_redraw: None,
    };
    let _ = event_loop.run_app(&mut app);
    frame_diag::finish_session();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn exact_60hz_frames_consume_one_quantum_each() {
        let mut acc = Duration::ZERO;
        for _ in 0..10 {
            acc += TICK;
            let (steps, remainder) = consume_quanta(acc, MAX_STEPS_PER_FRAME);
            assert_eq!(steps, 1);
            acc = remainder;
        }
        assert_eq!(acc, Duration::ZERO);
    }

    #[test]
    fn slow_frames_consume_multiple_quanta_and_preserve_fraction() {
        // 40 ms frames (25 fps render) must advance 2.4 quanta on average:
        // the fractional remainder carries forward instead of truncating the
        // sim to 50 Hz wall-clock.
        let frame = Duration::from_millis(40);
        let mut acc = Duration::ZERO;
        let mut total = 0u32;
        for _ in 0..60 {
            acc += frame;
            let (steps, remainder) = consume_quanta(acc, MAX_STEPS_PER_FRAME);
            total += steps;
            acc = remainder;
        }
        // 2400 ms of wall clock at 60 Hz is exactly 144 quanta.
        assert_eq!(total, 144);
    }

    #[test]
    fn fast_frames_run_zero_quanta_without_losing_time() {
        // A 120 Hz-capable renderer presents frames every 8 ms: alternate
        // zero/one quanta while the average rate stays 60 Hz.
        let frame = Duration::from_millis(8);
        let mut acc = Duration::ZERO;
        let mut total = 0u32;
        for _ in 0..750 {
            acc += frame;
            let (steps, remainder) = consume_quanta(acc, MAX_STEPS_PER_FRAME);
            assert!(steps <= 1);
            total += steps;
            acc = remainder;
        }
        // 6000 ms of wall clock at 60 Hz is exactly 360 quanta.
        assert_eq!(total, 360);
    }

    #[test]
    fn extreme_backlog_is_capped_and_dropped() {
        let (steps, remainder) = consume_quanta(Duration::from_millis(250), MAX_STEPS_PER_FRAME);
        assert_eq!(steps, MAX_STEPS_PER_FRAME);
        assert_eq!(remainder, Duration::ZERO);
    }

    #[test]
    fn matching_aspect_ratio_fills_window_exactly() {
        let fit = fit_geometry(320, 200, 1024, 640).unwrap();
        assert!((fit.scale - 3.2).abs() < f64::EPSILON * 8.0);
        assert_eq!((fit.x, fit.y, fit.width, fit.height), (0, 0, 1024, 640));
        assert_eq!(fit.transform, [1.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn wider_window_gets_minimal_centered_pillarbox() {
        let fit = fit_geometry(320, 200, 1200, 600).unwrap();
        assert!((fit.scale - 3.0).abs() < f64::EPSILON * 8.0);
        assert_eq!((fit.x, fit.y, fit.width, fit.height), (120, 0, 960, 600));
        assert_eq!(fit.transform, [0.8, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn odd_centering_remainder_is_encoded_in_the_clip_space_translation() {
        let fit = fit_geometry(320, 200, 1201, 600).unwrap();
        assert_eq!((fit.x, fit.y, fit.width, fit.height), (120, 0, 960, 600));
        assert!((fit.transform[0] - 960.0 / 1201.0).abs() < f32::EPSILON);
        assert!((fit.transform[2] - (-1.0 / 1201.0)).abs() < f32::EPSILON);
        assert_eq!(fit.transform[3], 0.0);
    }

    #[test]
    fn taller_window_gets_minimal_centered_letterbox() {
        let fit = fit_geometry(320, 200, 800, 700).unwrap();
        assert!((fit.scale - 2.5).abs() < f64::EPSILON * 8.0);
        assert_eq!((fit.x, fit.y, fit.width, fit.height), (0, 100, 800, 500));
        assert_eq!(fit.transform[0], 1.0);
        assert!((fit.transform[1] - 500.0 / 700.0).abs() < f32::EPSILON);
    }

    #[test]
    fn smaller_window_scales_down_instead_of_clipping() {
        let fit = fit_geometry(1900, 1200, 1024, 640).unwrap();
        assert!((fit.scale - (640.0 / 1200.0)).abs() < f64::EPSILON * 8.0);
        assert_eq!(fit.height, 640);
        assert_eq!(fit.width, 1013);
        assert_eq!(fit.x, 5);
        assert_eq!(fit.y, 0);
        assert!(fit.width <= 1024);
    }

    #[test]
    fn zero_sizes_have_no_fit() {
        assert_eq!(fit_geometry(0, 200, 1024, 640), None);
        assert_eq!(fit_geometry(320, 0, 1024, 640), None);
        assert_eq!(fit_geometry(320, 200, 0, 640), None);
        assert_eq!(fit_geometry(320, 200, 1024, 0), None);
    }
}
