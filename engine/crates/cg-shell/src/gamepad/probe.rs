//! Interactive physical gamepad/HOTAS probe. The printed `aN`/`bN` indexes
//! are the exact indexes runtime `sdl:` binding tokens resolve against,
//! because both come from the same backend element tables.
//!
//! Most targets probe through gilrs-core alone, whose blocking event
//! stream drives the printout. The Windows 7 build probes a composite:
//! gilrs-core still reports XInput devices, and the DirectInput backend
//! reports legacy HID devices, polled and diffed since DirectInput is a
//! level-based API.

use std::collections::HashMap;
use std::time::Duration;
use web_time::Instant;

use super::uuid_hex;

fn sdl_platform_name() -> &'static str {
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd"))]
    {
        "Linux"
    }
    #[cfg(target_os = "macos")]
    {
        "Mac OS X"
    }
    #[cfg(target_os = "windows")]
    {
        "Windows"
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "macos",
        target_os = "windows"
    )))]
    {
        "Unknown"
    }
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
    let mapping_name = gamepad.name().replace(',', " ").trim().to_string();
    let mapping_name = if mapping_name.is_empty() {
        "controller".to_string()
    } else {
        mapping_name
    };
    println!("  sdl mapping start: {},{}", uuid, mapping_name);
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

fn print_probe_banner() {
    println!("Comanche gamepad probe");
    println!("Move one axis or press one button at a time.");
    println!("Use Ctrl+C to stop. The aN/bN indexes are SDL mapping indexes.");
}

fn print_axis_event(maps: &HashMap<usize, ProbeDeviceMaps>, id: usize, value: i32, code: gilrs_core::EvCode) {
    let label = maps
        .get(&id)
        .and_then(|device| device.axes.get(&code))
        .map(|index| format!("a{index}"))
        .unwrap_or_else(|| format!("code {}", code.into_u32()));
    println!("device {} axis {label} = {value}", id);
}

fn print_button_event(
    maps: &HashMap<usize, ProbeDeviceMaps>,
    id: usize,
    pressed: bool,
    code: gilrs_core::EvCode,
) {
    let label = maps
        .get(&id)
        .and_then(|device| device.buttons.get(&code))
        .map(|index| format!("b{index}"))
        .unwrap_or_else(|| format!("code {}", code.into_u32()));
    let verb = if pressed { "pressed" } else { "released" };
    println!("device {} button {label} {verb}", id);
}

/// Interactive physical gamepad/HOTAS probe. The printed `aN`/`bN` indexes are
/// the exact indexes an SDL mapping string expects for that device, because
/// they come from the same ordered element tables the mapping parser uses.
/// `duration == None` runs until the process is interrupted.
#[cfg(not(all(target_os = "windows", target_vendor = "win7")))]
pub fn probe_gamepads(duration: Option<Duration>) {
    let mut gilrs = match gilrs_core::Gilrs::new() {
        Ok(gilrs) => gilrs,
        Err(error) => {
            eprintln!("gamepad probe: could not initialize input backend: {error}");
            return;
        }
    };
    let mut maps = HashMap::new();
    print_probe_banner();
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
                print_axis_event(&maps, event.id, value, code);
            }
            gilrs_core::EventType::ButtonPressed(code) => {
                print_button_event(&maps, event.id, true, code);
            }
            gilrs_core::EventType::ButtonReleased(code) => {
                print_button_event(&maps, event.id, false, code);
            }
            _ => {}
        }
    }
}

/// Windows 7 composite probe: XInput devices through gilrs-core exactly as
/// on other targets, plus legacy HID devices through the DirectInput
/// backend. Unified device ids resequence across the two backends in the
/// same order the runtime driver uses, so a numeric `[controls] device`
/// selector written against this output selects the same hardware in game.
#[cfg(all(target_os = "windows", target_vendor = "win7"))]
pub fn probe_gamepads(duration: Option<Duration>) {
    let mut gilrs = match gilrs_core::Gilrs::new() {
        Ok(gilrs) => gilrs,
        Err(error) => {
            eprintln!("gamepad probe: could not initialize input backend: {error}");
            return;
        }
    };
    let mut maps = HashMap::new();
    print_probe_banner();
    print_connected_probe_devices(&gilrs, &mut maps);
    // gilrs-core ids on the XInput backend are contiguous from zero, so
    // DirectInput devices continue the unified numbering after them.
    let dinput_base = gilrs.last_gamepad_hint();
    let mut dinput = super::dinput::DinputProbe::open(dinput_base);
    if maps.is_empty() && dinput.device_count() == 0 {
        println!("No gamepad is connected yet; waiting for one...");
    }
    let deadline = duration.map(|duration| Instant::now() + duration);
    loop {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
        // gilrs-core events print exactly as on other targets; the pump is
        // nonblocking here because the DirectInput half of the probe shares
        // the loop and DirectInput is a level-based API.
        while let Some(event) = gilrs.next_event() {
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
                    print_axis_event(&maps, event.id, value, code);
                }
                gilrs_core::EventType::ButtonPressed(code) => {
                    print_button_event(&maps, event.id, true, code);
                }
                gilrs_core::EventType::ButtonReleased(code) => {
                    print_button_event(&maps, event.id, false, code);
                }
                _ => {}
            }
        }
        dinput.poll_and_print_changes();
        std::thread::sleep(Duration::from_millis(10));
    }
}
