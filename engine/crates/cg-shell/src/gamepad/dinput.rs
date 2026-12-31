//! DirectInput 8 backend for the Windows 7 target.
//!
//! DirectInput is the period-correct API for the legacy HID game
//! controllers this backend exists to reach: joysticks, HOTAS devices,
//! wheels, and pedals that predate (or never adopted) the XInput protocol.
//! It is an in-box Windows 7 component, so the backend adds no runtime
//! dependency and no post-Windows-7 imports. Only non-XInput devices are
//! surfaced — XInput hardware stays with the gilrs XInput backend, both
//! because that behavior is already validated and because DirectInput
//! represents Xbox controllers lossily (merged triggers).
//!
//! Devices are raw-only: there is no portable mapping from arbitrary HID
//! elements onto the standard controller face, so logical channels stay
//! zero and every element is exposed through the physical channel the
//! `sdl:aN`/`sdl:bN` binding tokens resolve against. POV hats have no
//! bitmask channel of their own, so each hat contributes four synthetic
//! buttons — up/down/left/right — appended after the physical buttons in
//! probe order, with diagonals activating both adjacent directions.
//!
//! Element ordering follows the device's own object enumeration order,
//! which is also the order DirectInput's ANYINSTANCE data-format matching
//! assigns objects to `DIJOYSTATE2` fields. The probe prints the same
//! ordering, so probed indexes stay authoritative at runtime.

use std::ffi::c_void;

use web_time::Instant;
use windows::core::{ComInterface, GUID};
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

use super::dinput_logic::{is_xinput_path, normalize_axis, pov_directions, vid_pid_of};
use super::{gamepad_button, BackendDevice, GamepadBackend, GamepadDeviceInfo, GamepadState};
use super::RAW_AXIS_COUNT;

/// DirectInput API version 8.0, passed to `DirectInput8Create`.
const DIRECTINPUT_VERSION: u32 = 0x0800;

/// `DIDFT_OPTIONAL` from dinput.h: format entries for objects a device may
/// not have. Not exported by the windows crate's constant set.
const DIDFT_OPTIONAL: u32 = 0x8000_0000;

/// `DIPH_DEVICE` from dinput.h: the property applies to the whole device.
const DIPH_DEVICE: u32 = 0;

/// Byte offsets inside `DIJOYSTATE2` (`DIJOFS_*` in dinput.h).
const DIJOFS_X: u32 = 0;
const DIJOFS_Y: u32 = 4;
const DIJOFS_Z: u32 = 8;
const DIJOFS_RX: u32 = 12;
const DIJOFS_RY: u32 = 16;
const DIJOFS_RZ: u32 = 20;
const DIJOFS_SLIDER0: u32 = 24;
const DIJOFS_SLIDER1: u32 = 28;

const DIJOYSTATE2_SIZE: u32 = 272;

/// High bit of a `DIJOYSTATE2` button byte while the button is held.
const BUTTON_DOWN: u8 = 0x80;

/// Property identifiers are small integers cast to `REFGUID` in the C API
/// (`MAKE_DIPROP`), so the pointer value itself is the identifier. The
/// windows crate models them as GUID constants whose integer value is the
/// identifier; passing their address would be wrong, so the raw integer
/// goes in as the pointer instead.
fn diprop_identifier(value: u32) -> *const GUID {
    value as usize as *const GUID
}

/// DIPROP_RANGE's MAKE_DIPROP ordinal.
const DIPROP_RANGE_ID: u32 = 4;
/// DIPROP_GUIDANDPATH's MAKE_DIPROP ordinal.
const DIPROP_GUIDANDPATH_ID: u32 = 12;

/// How often the device set is re-enumerated for hotplug. Re-enumeration
/// is cheap when the instance-GUID set is unchanged — the open devices are
/// kept — but it is isolated in one place so it can move to a worker
/// thread if enumeration stalls ever surface on real hardware.
const REENUMERATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

fn wide_text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Canonical text form of a GUID without hyphens or braces — the same
/// 32-digit lowercase shape gilrs UUIDs take in `GamepadDeviceInfo::uuid`,
/// so selector matching treats both backends uniformly.
fn guid_hex(guid: &GUID) -> String {
    format!(
        "{:08x}{:04x}{:04x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7]
    )
}

/// Probe-order element table of one device, built from object enumeration.
/// Ordinals per object type mirror the order DirectInput's ANYINSTANCE
/// matching assigns objects to `DIJOYSTATE2` fields, so the offsets and
/// indexes recorded here agree with the state buffer at runtime.
struct ElementTable {
    /// Mappable axes in probe order.
    axes: Vec<AxisElement>,
    /// Physical buttons in probe order: value is the byte index into
    /// `DIJOYSTATE2::rgbButtons` (identical to the probe index).
    buttons: Vec<ButtonElement>,
    /// POV hats in probe order; directions become synthetic buttons.
    povs: Vec<PovElement>,
    /// Count of slider objects already assigned, for ANYINSTANCE ordering.
    slider_ordinal: usize,
    /// Count of button objects already assigned, for ANYINSTANCE ordering.
    button_ordinal: usize,
    /// Count of POV objects already assigned, for ANYINSTANCE ordering.
    pov_ordinal: usize,
}

struct AxisElement {
    /// Byte offset of the axis value inside `DIJOYSTATE2`.
    offset: u32,
    /// Reported logical range, for normalization to −1..1.
    min: i32,
    max: i32,
    name: String,
}

struct ButtonElement {
    state_index: usize,
    name: String,
}

struct PovElement {
    state_index: usize,
    name: String,
}

impl ElementTable {
    fn new() -> Self {
        Self {
            axes: Vec::new(),
            buttons: Vec::new(),
            povs: Vec::new(),
            slider_ordinal: 0,
            button_ordinal: 0,
            pov_ordinal: 0,
        }
    }

    fn add_object(&mut self, object: &DIDEVICEOBJECTINSTANCEW) {
        let name = wide_text(&object.tszName);
        if object.dwType & DIDFT_POV != 0 {
            if self.pov_ordinal < 4 {
                self.povs.push(PovElement {
                    state_index: self.pov_ordinal,
                    name,
                });
            }
            self.pov_ordinal += 1;
        } else if object.dwType & DIDFT_BUTTON != 0 {
            if self.button_ordinal < 128 {
                self.buttons.push(ButtonElement {
                    state_index: self.button_ordinal,
                    name,
                });
            }
            self.button_ordinal += 1;
        } else if object.dwType & DIDFT_AXIS != 0 {
            if let Some(offset) = self.axis_offset(object) {
                self.axes.push(AxisElement {
                    offset,
                    min: 0,
                    max: 0,
                    name,
                });
            }
        }
    }

    /// `DIJOYSTATE2` byte offset for an axis object, mirroring which
    /// ANYINSTANCE format entry the object lands in. Axis GUIDs other than
    /// the classic eight have no format entry and cannot be read, so they
    /// are dropped from the table entirely.
    fn axis_offset(&mut self, object: &DIDEVICEOBJECTINSTANCEW) -> Option<u32> {
        if object.guidType == GUID_XAxis {
            Some(DIJOFS_X)
        } else if object.guidType == GUID_YAxis {
            Some(DIJOFS_Y)
        } else if object.guidType == GUID_ZAxis {
            Some(DIJOFS_Z)
        } else if object.guidType == GUID_RxAxis {
            Some(DIJOFS_RX)
        } else if object.guidType == GUID_RyAxis {
            Some(DIJOFS_RY)
        } else if object.guidType == GUID_RzAxis {
            Some(DIJOFS_RZ)
        } else if object.guidType == GUID_Slider {
            let ordinal = self.slider_ordinal;
            self.slider_ordinal += 1;
            match ordinal {
                0 => Some(DIJOFS_SLIDER0),
                1 => Some(DIJOFS_SLIDER1),
                _ => None,
            }
        } else {
            None
        }
    }
}

fn axis_value(state: &DIJOYSTATE2, offset: u32) -> i32 {
    match offset {
        DIJOFS_X => state.lX,
        DIJOFS_Y => state.lY,
        DIJOFS_Z => state.lZ,
        DIJOFS_RX => state.lRx,
        DIJOFS_RY => state.lRy,
        DIJOFS_RZ => state.lRz,
        DIJOFS_SLIDER0 => state.rglSlider[0],
        DIJOFS_SLIDER1 => state.rglSlider[1],
        _ => 0,
    }
}

/// One open DirectInput device with its probe-order element table.
struct DinputDevice {
    handle: IDirectInputDevice8W,
    guid_instance: GUID,
    name: String,
    instance_name: String,
    vid_pid: Option<(u16, u16)>,
    table: ElementTable,
    connected: bool,
}

unsafe extern "system" fn enum_devices_callback(
    instance: *mut DIDEVICEINSTANCEW,
    context: *mut c_void,
) -> BOOL {
    // DirectInput invokes this callback synchronously inside EnumDevices on
    // the same thread; the context is the Vec the caller set up.
    let instances = &mut *(context as *mut Vec<DIDEVICEINSTANCEW>);
    instances.push(*instance);
    BOOL(1) // DIENUM_CONTINUE
}

unsafe extern "system" fn enum_objects_callback(
    object: *mut DIDEVICEOBJECTINSTANCEW,
    context: *mut c_void,
) -> BOOL {
    let table = &mut *(context as *mut ElementTable);
    table.add_object(&*object);
    BOOL(1) // DIENUM_CONTINUE
}

/// The shared joystick data format's object array: same shape as the
/// classic `c_dfDIJoystick2` — six axes, two sliders, four POVs, 128
/// buttons, all optional, absolute axes. `dxguid`'s data export cannot be
/// linked through the windows crate, so the format is constructed here.
/// DirectInput does not document copying the object array out of
/// `SetDataFormat`, so one process-wide allocation backs every device and
/// every backend instance — the array is immutable after construction,
/// making the shared ownership trivially safe.
fn joystick_format_objects() -> &'static [DIOBJECTDATAFORMAT] {
    // The object entries are plain data except for `pguid` pointers into
    // the windows crate's 'static GUID constants, and the table is never
    // mutated after construction, so sharing it across threads is sound.
    // (`*const GUID` is not Sync, so the bare Vec cannot sit in a static.)
    struct FormatObjects(Vec<DIOBJECTDATAFORMAT>);
    unsafe impl Sync for FormatObjects {}
    unsafe impl Send for FormatObjects {}
    static OBJECTS: std::sync::OnceLock<FormatObjects> = std::sync::OnceLock::new();
    &OBJECTS.get_or_init(|| FormatObjects(build_joystick_format_objects())).0
}

fn build_joystick_format_objects() -> Vec<DIOBJECTDATAFORMAT> {
    let mut objects = Vec::with_capacity(140);
    let axis = |guid: &GUID, offset: u32| DIOBJECTDATAFORMAT {
        pguid: guid,
        dwOfs: offset,
        dwType: DIDFT_AXIS | DIDFT_ANYINSTANCE | DIDFT_OPTIONAL,
        dwFlags: 0,
    };
    objects.push(axis(&GUID_XAxis, DIJOFS_X));
    objects.push(axis(&GUID_YAxis, DIJOFS_Y));
    objects.push(axis(&GUID_ZAxis, DIJOFS_Z));
    objects.push(axis(&GUID_RxAxis, DIJOFS_RX));
    objects.push(axis(&GUID_RyAxis, DIJOFS_RY));
    objects.push(axis(&GUID_RzAxis, DIJOFS_RZ));
    objects.push(axis(&GUID_Slider, DIJOFS_SLIDER0));
    objects.push(axis(&GUID_Slider, DIJOFS_SLIDER1));
    for pov in 0..4u32 {
        objects.push(DIOBJECTDATAFORMAT {
            pguid: &GUID_POV,
            dwOfs: 32 + pov * 4,
            dwType: DIDFT_POV | DIDFT_ANYINSTANCE | DIDFT_OPTIONAL,
            dwFlags: 0,
        });
    }
    for button in 0..128u32 {
        objects.push(DIOBJECTDATAFORMAT {
            pguid: std::ptr::null(),
            dwOfs: 48 + button,
            dwType: DIDFT_BUTTON | DIDFT_ANYINSTANCE | DIDFT_OPTIONAL,
            dwFlags: 0,
        });
    }
    objects
}

impl DinputDevice {
    /// Open and configure one enumerated device, or None when the device
    /// is an XInput controller, fails setup, or exposes no readable
    /// elements. `format` is the backend's shared joystick data format.
    fn open(
        di: &IDirectInput8W,
        instance: &DIDEVICEINSTANCEW,
        format: &DIDATAFORMAT,
    ) -> Option<Self> {
        unsafe {
            let mut handle: Option<IDirectInputDevice8W> = None;
            di.CreateDevice(&instance.guidInstance, &mut handle, None)
                .ok()?;
            let handle = handle?;

            // XInput controllers stay with the gilrs XInput backend. The
            // device path is also the vid/pid source for probe display.
            let mut class_and_path = DIPROPGUIDANDPATH {
                diph: DIPROPHEADER {
                    dwSize: std::mem::size_of::<DIPROPGUIDANDPATH>() as u32,
                    dwHeaderSize: std::mem::size_of::<DIPROPHEADER>() as u32,
                    dwObj: 0,
                    dwHow: DIPH_DEVICE,
                },
                ..DIPROPGUIDANDPATH::default()
            };
            let mut vid_pid = None;
            if handle
                .GetProperty(
                    diprop_identifier(DIPROP_GUIDANDPATH_ID),
                    &mut class_and_path.diph,
                )
                .is_ok()
            {
                let path = wide_text(&class_and_path.wszPath);
                if is_xinput_path(&path) {
                    return None;
                }
                vid_pid = vid_pid_of(&path);
            }

            // A null window handle is valid for background non-exclusive
            // access — the mode every level-based joystick consumer uses.
            handle
                .SetDataFormat(format as *const DIDATAFORMAT as *mut DIDATAFORMAT)
                .ok()?;
            handle
                .SetCooperativeLevel(HWND::default(), DISCL_NONEXCLUSIVE | DISCL_BACKGROUND)
                .ok()?;

            let mut table = ElementTable::new();
            handle
                .EnumObjects(
                    Some(enum_objects_callback),
                    &mut table as *mut ElementTable as *mut c_void,
                    DIDFT_ALL,
                )
                .ok()?;
            if table.axes.is_empty() && table.buttons.is_empty() {
                return None;
            }

            // Logical ranges normalize each axis to −1..1. They are queried
            // by state-buffer offset, which is only meaningful after the
            // data format is set. A failed query falls back to the signed
            // 16-bit span, matching the gilrs raw channel's fallback.
            for axis in &mut table.axes {
                let mut range = DIPROPRANGE {
                    diph: DIPROPHEADER {
                        dwSize: std::mem::size_of::<DIPROPRANGE>() as u32,
                        dwHeaderSize: std::mem::size_of::<DIPROPHEADER>() as u32,
                        dwObj: axis.offset,
                        dwHow: DIPH_BYOFFSET,
                    },
                    ..DIPROPRANGE::default()
                };
                if handle
                    .GetProperty(diprop_identifier(DIPROP_RANGE_ID), &mut range.diph)
                    .is_ok()
                {
                    axis.min = range.lMin;
                    axis.max = range.lMax;
                } else {
                    axis.min = i16::MIN as i32;
                    axis.max = i16::MAX as i32;
                }
            }

            // Acquisition is retried per frame on input-lost errors, so a
            // failure here does not reject the device.
            let _ = handle.Acquire();

            let product = wide_text(&instance.tszProductName);
            let instance_name = wide_text(&instance.tszInstanceName);
            Some(DinputDevice {
                handle,
                guid_instance: instance.guidInstance,
                name: if product.is_empty() {
                    instance_name.clone()
                } else {
                    product
                },
                instance_name,
                vid_pid,
                table,
                connected: true,
            })
        }
    }

    /// Poll the current hardware state. Errors split three ways:
    /// input-lost/not-acquired triggers one reacquire attempt and yields
    /// no sample this frame; unplugged marks the device disconnected;
    /// anything else also yields no sample.
    fn poll(&mut self) -> Option<DIJOYSTATE2> {
        if !self.connected {
            return None;
        }
        unsafe {
            let _ = self.handle.Poll();
            let mut state = DIJOYSTATE2::default();
            match self
                .handle
                .GetDeviceState(DIJOYSTATE2_SIZE, &mut state as *mut DIJOYSTATE2 as *mut c_void)
            {
                Ok(()) => Some(state),
                Err(error) => {
                    let code = error.code();
                    if code == DIERR_INPUTLOST || code == DIERR_NOTACQUIRED {
                        let _ = self.handle.Acquire();
                    } else if code.0 == DIERR_UNPLUGGED {
                        self.connected = false;
                    }
                    None
                }
            }
        }
    }

    /// Continuous levels in the backend-neutral model: raw axes normalized
    /// in probe order, physical buttons in the raw bit range, POV
    /// directions as synthetic buttons appended after them. Logical
    /// channels stay zero — DirectInput carries no standard-face mapping.
    fn apply_state(&self, raw: &DIJOYSTATE2, state: &mut GamepadState) {
        state.connected = true;
        for (index, axis) in self.table.axes.iter().enumerate().take(RAW_AXIS_COUNT) {
            state.raw_axes[index] = normalize_axis(axis_value(raw, axis.offset), axis.min, axis.max);
        }
        for (index, button) in self.table.buttons.iter().enumerate() {
            if raw.rgbButtons[button.state_index] & BUTTON_DOWN != 0 {
                state.buttons |= gamepad_button::raw(index);
            }
        }
        for (pov_index, pov) in self.table.povs.iter().enumerate() {
            let directions = pov_directions(raw.rgdwPOV[pov.state_index]);
            for (direction, active) in directions.iter().enumerate() {
                if *active {
                    let button_index = self.table.buttons.len() + pov_index * 4 + direction;
                    state.buttons |= gamepad_button::raw(button_index);
                }
            }
        }
    }
}

/// DirectInput backend. `key` is the index into the current device vector.
///
/// Hotplug: the instance-GUID set is re-enumerated on a coarse timer. As
/// long as the set is unchanged the open devices (and therefore probe
/// indexes and backend keys) are kept; only a changed set rebuilds the
/// device list, so steady-state enumeration is a lightweight operation.
pub(crate) struct DinputBackend {
    di: IDirectInput8W,
    devices: Vec<DinputDevice>,
    format: DIDATAFORMAT,
    next_enumeration: Instant,
    /// Instance-GUID set of the last completed enumeration, for change
    /// detection. Includes XInput devices even though they are filtered
    /// out of `devices`.
    last_guid_set: Vec<GUID>,
}

impl DinputBackend {
    pub(crate) fn new() -> Option<Self> {
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let mut di: Option<IDirectInput8W> = None;
            DirectInput8Create(
                windows::Win32::Foundation::HINSTANCE(module.0),
                DIRECTINPUT_VERSION,
                &IDirectInput8W::IID,
                &mut di as *mut Option<IDirectInput8W> as *mut *mut c_void,
                None,
            )
            .ok()?;
            let di = di?;
            let format_objects = joystick_format_objects();
            let format = DIDATAFORMAT {
                dwSize: std::mem::size_of::<DIDATAFORMAT>() as u32,
                dwObjSize: std::mem::size_of::<DIOBJECTDATAFORMAT>() as u32,
                dwFlags: DIDF_ABSAXIS,
                dwDataSize: DIJOYSTATE2_SIZE,
                dwNumObjs: format_objects.len() as u32,
                rgodf: format_objects.as_ptr() as *mut DIOBJECTDATAFORMAT,
            };
            let mut backend = Self {
                di,
                devices: Vec::new(),
                format,
                next_enumeration: Instant::now(),
                last_guid_set: Vec::new(),
            };
            backend.rebuild_devices();
            backend.last_guid_set = backend.enumerated_instance_guids();
            backend.next_enumeration = Instant::now() + REENUMERATE_INTERVAL;
            Some(backend)
        }
    }

    /// Instance GUIDs of everything the game-controller class currently
    /// enumerates, XInput devices included — the cheap change-detection
    /// half of enumeration.
    fn enumerated_instance_guids(&self) -> Vec<GUID> {
        unsafe {
            let mut instances: Vec<DIDEVICEINSTANCEW> = Vec::new();
            if self
                .di
                .EnumDevices(
                    DI8DEVCLASS_GAMECTRL,
                    Some(enum_devices_callback),
                    &mut instances as *mut Vec<DIDEVICEINSTANCEW> as *mut c_void,
                    DIEDFL_ATTACHEDONLY,
                )
                .is_err()
            {
                return Vec::new();
            }
            instances.iter().map(|instance| instance.guidInstance).collect()
        }
    }

    /// Rebuild the open-device list from the current enumeration.
    fn rebuild_devices(&mut self) {
        unsafe {
            let mut instances: Vec<DIDEVICEINSTANCEW> = Vec::new();
            if self
                .di
                .EnumDevices(
                    DI8DEVCLASS_GAMECTRL,
                    Some(enum_devices_callback),
                    &mut instances as *mut Vec<DIDEVICEINSTANCEW> as *mut c_void,
                    DIEDFL_ATTACHEDONLY,
                )
                .is_err()
            {
                return;
            }
            let mut devices = Vec::new();
            for instance in &instances {
                if let Some(device) = DinputDevice::open(&self.di, instance, &self.format) {
                    devices.push(device);
                }
            }
            self.devices = devices;
        }
    }

    /// Coarse hotplug maintenance: re-enumerate the instance-GUID set on
    /// the timer, rebuild only when the set changed. The comparison is
    /// against the previous raw enumeration rather than the open-device
    /// list, so XInput devices — filtered out of the device list but
    /// present in the enumeration — do not force a rebuild every cycle.
    fn refresh_devices(&mut self) {
        if Instant::now() < self.next_enumeration {
            return;
        }
        self.next_enumeration = Instant::now() + REENUMERATE_INTERVAL;
        let current = self.enumerated_instance_guids();
        if current == self.last_guid_set {
            return;
        }
        self.last_guid_set = current;
        self.rebuild_devices();
    }
}

impl GamepadBackend for DinputBackend {
    fn devices(&mut self) -> Vec<BackendDevice> {
        self.refresh_devices();
        self.devices
            .iter()
            .enumerate()
            .filter(|(_, device)| device.connected)
            .map(|(index, device)| BackendDevice {
                key: index,
                info: GamepadDeviceInfo {
                    id: index,
                    uuid: guid_hex(&device.guid_instance),
                    name: device.name.clone(),
                    os_name: device.instance_name.clone(),
                    map_name: None,
                },
            })
            .collect()
    }

    fn sample(&mut self, key: usize) -> GamepadState {
        self.refresh_devices();
        let mut state = GamepadState::default();
        let Some(device) = self.devices.get_mut(key) else {
            return state;
        };
        if let Some(raw) = device.poll() {
            device.apply_state(&raw, &mut state);
        }
        state
    }
}

// ---------------------------------------------------------------------------
// Probe support
// ---------------------------------------------------------------------------

/// Probe-side view of the DirectInput device set: prints element tables in
/// the same style as the gilrs probe and diffs polled state into change
/// lines. Owns its own backend instance, separate from any runtime driver.
pub(crate) struct DinputProbe {
    /// None when DirectInput itself failed to initialize; the probe still
    /// reports the gilrs/XInput side in that case.
    backend: Option<DinputBackend>,
    /// Unified id of the first DirectInput device (XInput devices occupy
    /// the ids before it), matching the runtime driver ordering.
    base_id: usize,
    /// Per-device previous diff state: raw axis values plus a bit per
    /// physical or synthetic button.
    previous: Vec<(Vec<i32>, u128)>,
}

impl DinputProbe {
    pub(crate) fn open(base_id: usize) -> Self {
        let mut probe = Self {
            backend: DinputBackend::new(),
            base_id,
            previous: Vec::new(),
        };
        let count = probe.device_count();
        for index in 0..count {
            probe.print_device_table(index);
            probe.previous.push((Vec::new(), 0));
        }
        probe
    }

    pub(crate) fn device_count(&self) -> usize {
        self.backend
            .as_ref()
            .map(|backend| backend.devices.len())
            .unwrap_or(0)
    }

    fn print_device_table(&self, index: usize) {
        let Some(backend) = self.backend.as_ref() else {
            return;
        };
        let device = &backend.devices[index];
        let id = self.base_id + index;
        println!("device {id}: {}", device.name);
        println!("  backend: directinput");
        println!("  name: {}", device.name);
        println!("  uuid: {}", guid_hex(&device.guid_instance));
        if let Some((vid, pid)) = device.vid_pid {
            println!("  usb: {vid:04x}:{pid:04x}");
        }
        println!("  axes ({}):", device.table.axes.len());
        for (axis_index, axis) in device.table.axes.iter().enumerate() {
            println!(
                "    a{axis_index} = {} range {}..{}",
                axis.name, axis.min, axis.max
            );
        }
        println!("  buttons ({}):", device.table.buttons.len());
        for (button_index, button) in device.table.buttons.iter().enumerate() {
            println!("    b{button_index} = {}", button.name);
        }
        for (pov_index, pov) in device.table.povs.iter().enumerate() {
            let first = device.table.buttons.len() + pov_index * 4;
            println!(
                "  pov {pov_index} ({}): directions as buttons b{first} up, b{} down, b{} left, b{} right",
                pov.name,
                first + 1,
                first + 2,
                first + 3
            );
        }
    }

    /// Poll every device, print table lines for newly arrived devices, and
    /// print one line per element that changed since the previous poll.
    /// The first successful poll of a device primes the axis baseline
    /// silently so resting positions do not print as changes.
    pub(crate) fn poll_and_print_changes(&mut self) {
        if let Some(backend) = self.backend.as_mut() {
            backend.refresh_devices();
        }
        while self.previous.len() < self.device_count() {
            let index = self.previous.len();
            self.print_device_table(index);
            self.previous.push((Vec::new(), 0));
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        for index in 0..backend.devices.len() {
            let id = self.base_id + index;
            let Some(raw) = backend.devices[index].poll() else {
                continue;
            };
            let device = &backend.devices[index];
            let axes: Vec<i32> = device
                .table
                .axes
                .iter()
                .map(|axis| axis_value(&raw, axis.offset))
                .collect();
            let mut buttons: u128 = 0;
            for (button_index, button) in device.table.buttons.iter().enumerate() {
                if raw.rgbButtons[button.state_index] & BUTTON_DOWN != 0 && button_index < 128 {
                    buttons |= 1u128 << button_index;
                }
            }
            for (pov_index, pov) in device.table.povs.iter().enumerate() {
                let directions = pov_directions(raw.rgdwPOV[pov.state_index]);
                for (direction, active) in directions.iter().enumerate() {
                    if *active {
                        let bit = device.table.buttons.len() + pov_index * 4 + direction;
                        if bit < 128 {
                            buttons |= 1u128 << bit;
                        }
                    }
                }
            }
            let (previous_axes, previous_buttons) = &mut self.previous[index];
            if previous_axes.is_empty() {
                *previous_axes = axes.clone();
            }
            for (axis_index, value) in axes.iter().enumerate() {
                if previous_axes[axis_index] != *value {
                    println!("device {id} axis a{axis_index} = {value}");
                    previous_axes[axis_index] = *value;
                }
            }
            let changed = buttons ^ *previous_buttons;
            for bit in 0..128u32 {
                if changed & (1u128 << bit) != 0 {
                    let verb = if buttons & (1u128 << bit) != 0 {
                        "pressed"
                    } else {
                        "released"
                    };
                    println!("device {id} button b{bit} {verb}");
                }
            }
            *previous_buttons = buttons;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_and_invalid_pov_has_no_direction() {
        assert_eq!(pov_directions(u32::MAX), [false; 4]);
        assert_eq!(pov_directions(0xffff), [false; 4]);
        assert_eq!(pov_directions(36000), [false; 4]);
    }

    #[test]
    fn cardinal_directions_activate_within_45_degrees() {
        assert_eq!(pov_directions(0), [true, false, false, false]);
        assert_eq!(pov_directions(9000), [false, false, false, true]);
        assert_eq!(pov_directions(18000), [false, true, false, false]);
        assert_eq!(pov_directions(27000), [false, false, true, false]);
        // Just inside the 45-degree cone still counts as the cardinal.
        assert_eq!(pov_directions(4499), [true, false, false, false]);
        assert_eq!(pov_directions(31501), [true, false, false, false]);
    }

    #[test]
    fn diagonals_activate_both_adjacent_directions() {
        assert_eq!(pov_directions(4500), [true, false, false, true]);
        assert_eq!(pov_directions(13500), [false, true, false, true]);
        assert_eq!(pov_directions(22500), [false, true, true, false]);
        assert_eq!(pov_directions(31500), [true, false, true, false]);
    }

    #[test]
    fn axis_normalization_spans_declared_range() {
        assert_eq!(normalize_axis(0, 0, 65535), -1.0);
        assert_eq!(normalize_axis(65535, 0, 65535), 1.0);
        let center = normalize_axis(32768, 0, 65535);
        assert!(center.abs() < 0.001, "center must land near zero: {center}");
        // Signed ranges center exactly.
        assert_eq!(normalize_axis(0, -1000, 1000), 0.0);
        // Values outside the range clamp instead of wrapping.
        assert_eq!(normalize_axis(70000, 0, 65535), 1.0);
    }

    #[test]
    fn xinput_device_paths_are_detected_case_insensitively() {
        assert!(is_xinput_path(
            "\\\\?\\hid#vid_045e&pid_028e&ig_00#abc"
        ));
        assert!(is_xinput_path("hid#vid_045e&IG_00"));
        assert!(!is_xinput_path("\\\\?\\hid#vid_045e&pid_001b#abc"));
    }

    #[test]
    fn vid_pid_parse_from_device_path() {
        assert_eq!(
            vid_pid_of("\\\\?\\HID#VID_045E&PID_001B#7&abc#{guid}"),
            Some((0x045e, 0x001b))
        );
        assert_eq!(vid_pid_of("no identifiers here"), None);
    }
}
