//! Configurable keyboard input and oracle-style control-frame integration.
//!
//! Every semantic input is dispatched through `cg_core::Keybinds`. Physical
//! key names appear here only in the name decoder - never as game-action
//! dispatch. The flight-axis integrator reproduces the oracle mapper's
//! read-clear ratio rather than a long held-time slew:
//!
//! - the oracle's 33 ms multimedia-timer keyboard updater adds 2 to an active
//!   key's seven-bit counter;
//! - the input mapper consumes counters only after its timebase advances at
//!   least 4 units, reads them with `xchg` (clearing them), shifts by 10,
//!   divides by elapsed units, and clamps the internal axis to ±0x3fc;
//! - positive directions dominate opposing directions for that consumption.
//!
//! The exact asynchronous phase of the retail updater and mapper is not
//! reconstructible from a deterministic 60 Hz simulation tick. The deterministic
//! model used here is the closest phase-explicit reconstruction at 60 Hz: the
//! 33 ms updater is represented every 2 ticks and the mapper consumes every
//! 4 ticks. Continuously held input therefore reaches full deflection in one
//! consumption window (at most four simulation ticks), while a press beginning
//! mid-window can produce a half-scale first sample. This removes the incorrect
//! one-second integrator ramp without inventing a scalar multiplier.
//!
//! Release semantics are the marked reconstruction called out in
//! flight-model-spec.md's control-frame corrections ("advances the seven-bit
//! counters by 2 per tick and resets them on release"): a released key's
//! counter resets to zero instead of leaving held-time residue behind for the
//! next read-clear pass. Residue would otherwise re-emit input for up to a
//! full consumption window after the key is physically released - worst at
//! positive-direction dominance boundaries, where a suppressed opposing
//! residue could survive for several windows and surface as a phantom
//! opposite-direction input. Resetting on release makes every released axis
//! reach zero at the first consumption at most four ticks later, while the
//! oracle's no-decay internal-axis persistence between consumptions is kept
//! exactly.

use cg_core::{
    FlightInput, Keybinds, WeaponSlot, WeaponStores, CYCLIC_AFT, CYCLIC_FORWARD, CYCLIC_LEFT,
    CYCLIC_RIGHT, PEDAL_LEFT, PEDAL_RIGHT,
};
use cg_shell::{InputState, Key};
use std::collections::HashMap;

/// Canonical host-key name used in diagnostics. The config parser accepts
/// these winit-style names as well as friendlier aliases (`A`, `Down`, `Esc`).
pub fn key_name(key: Key) -> String {
    format!("{key:?}")
}

/// True for keys that are modifier inputs themselves. Capture editing ignores
/// modifier press events as primary keys so the user can hold them and press
/// the chord's main key; the resulting config chord uses the generic
/// Alt/Ctrl/Shift modifier names when either side is held.
pub fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::AltLeft
            | Key::AltRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::ShiftLeft
            | Key::ShiftRight
    )
}

/// Physical-key byte conversion for oracle text-input lanes. The oracle input
/// queue carries a scan code in its low byte and the keyboard driver's shifted
/// ASCII byte above it. Winit gives the host the same split inversely - a
/// physical `KeyCode` plus the currently held Shift state - so this table is
/// the deterministic US-scan translation rather than localized text input.
pub(crate) fn oracle_scan_ascii(key: Key, shift: bool) -> Option<u8> {
    let unshifted = match key {
        Key::Space => b' ',
        Key::Equal => b'=',
        Key::Minus => b'-',
        Key::Comma => b',',
        Key::Period => b'.',
        Key::Slash => b'/',
        Key::Semicolon => b';',
        Key::Quote => b'\'',
        Key::Backquote => b'`',
        Key::Backslash => b'\\',
        Key::BracketLeft => b'[',
        Key::BracketRight => b']',
        Key::NumpadAdd => b'+',
        Key::NumpadSubtract => b'-',
        Key::NumpadMultiply => b'*',
        Key::NumpadDivide => b'/',
        Key::NumpadDecimal | Key::NumpadComma => b'.',
        Key::NumpadEqual => b'=',
        _ => 0,
    };
    if unshifted != 0 {
        if !shift {
            return Some(unshifted);
        }
        return Some(match unshifted {
            b'=' => b'+',
            b'-' => b'_',
            b',' => b'<',
            b'.' => b'>',
            b'/' => b'?',
            b';' => b':',
            b'\'' => b'"',
            b'`' => b'~',
            b'\\' => b'|',
            b'[' => b'{',
            b']' => b'}',
            other => other,
        });
    }
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key") {
        let mut chars = letter.chars();
        if let (Some(character), None) = (chars.next(), chars.next()) {
            if character.is_ascii_alphabetic() {
                return Some(if shift {
                    character as u8
                } else {
                    character.to_ascii_lowercase() as u8
                });
            }
        }
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        let mut chars = digit.chars();
        if let (Some(character), None) = (chars.next(), chars.next()) {
            if character.is_ascii_digit() {
                if !shift {
                    return Some(character as u8);
                }
                return Some(match character {
                    '1' => b'!',
                    '2' => b'@',
                    '3' => b'#',
                    '4' => b'$',
                    '5' => b'%',
                    '6' => b'^',
                    '7' => b'&',
                    '8' => b'*',
                    '9' => b'(',
                    '0' => b')',
                    _ => unreachable!(),
                });
            }
        }
    }
    if let Some(digit) = name.strip_prefix("Numpad") {
        let mut chars = digit.chars();
        if let (Some(character), None) = (chars.next(), chars.next()) {
            if character.is_ascii_digit() {
                return Some(character as u8);
            }
        }
    }
    None
}

/// Canonical capture text for one non-modifier key event plus the modifiers
/// held in the same input frame. Bare-modifier capture is stateful UI glue
/// above this helper: it is finalized only when the pressed modifier is
/// released without a non-modifier chord target.
pub fn capture_chord(input: &InputState, key: Key) -> Option<String> {
    if is_modifier_key(key) {
        return None;
    }
    let mut parts = Vec::new();
    if input.down(Key::AltLeft) || input.down(Key::AltRight) {
        parts.push("Alt".to_string());
    }
    if input.down(Key::ControlLeft) || input.down(Key::ControlRight) {
        parts.push("Ctrl".to_string());
    }
    if input.down(Key::ShiftLeft) || input.down(Key::ShiftRight) {
        parts.push("Shift".to_string());
    }
    parts.push(config_key_name(key));
    Some(parts.join("+"))
}

/// Human-short key spelling used by capture-generated config text. Every
/// emitted form is accepted by `parse_key`; the shorter spelling simply keeps
/// comanche.cfg close to its hand-written examples (`A`, `5`, `Up`) instead
/// of round-tripping winit diagnostic names (`KeyA`, `Digit5`, `ArrowUp`).
pub fn config_key_name(key: Key) -> String {
    let name = key_name(key);
    if let Some(letter) = name.strip_prefix("Key") {
        if letter.chars().count() == 1 {
            return letter.to_string();
        }
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        if digit.chars().count() == 1 {
            return digit.to_string();
        }
    }
    if let Some(arrow) = name.strip_prefix("Arrow") {
        return arrow.to_string();
    }
    name
}

/// Parse a physical key name. Names are ASCII case-insensitive and ignore
/// spaces, underscores, and hyphens. Both winit physical names (`KeyA`,
/// `ArrowDown`, `Digit5`) and shorter human names (`A`, `Down`, `5`) work.
pub fn parse_key(name: &str) -> Option<Key> {
    let compact: String = name
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    if compact.len() == 1 {
        let c = compact.as_bytes()[0] as char;
        if c.is_ascii_lowercase() {
            return Some(match c {
                'a' => Key::KeyA,
                'b' => Key::KeyB,
                'c' => Key::KeyC,
                'd' => Key::KeyD,
                'e' => Key::KeyE,
                'f' => Key::KeyF,
                'g' => Key::KeyG,
                'h' => Key::KeyH,
                'i' => Key::KeyI,
                'j' => Key::KeyJ,
                'k' => Key::KeyK,
                'l' => Key::KeyL,
                'm' => Key::KeyM,
                'n' => Key::KeyN,
                'o' => Key::KeyO,
                'p' => Key::KeyP,
                'q' => Key::KeyQ,
                'r' => Key::KeyR,
                's' => Key::KeyS,
                't' => Key::KeyT,
                'u' => Key::KeyU,
                'v' => Key::KeyV,
                'w' => Key::KeyW,
                'x' => Key::KeyX,
                'y' => Key::KeyY,
                'z' => Key::KeyZ,
                _ => return None,
            });
        }
        if c.is_ascii_digit() {
            return Some(match c {
                '0' => Key::Digit0,
                '1' => Key::Digit1,
                '2' => Key::Digit2,
                '3' => Key::Digit3,
                '4' => Key::Digit4,
                '5' => Key::Digit5,
                '6' => Key::Digit6,
                '7' => Key::Digit7,
                '8' => Key::Digit8,
                '9' => Key::Digit9,
                _ => return None,
            });
        }
    }
    if let Some(rest) = compact.strip_prefix('f') {
        if let Ok(number) = rest.parse::<u8>() {
            return Some(match number {
                1 => Key::F1,
                2 => Key::F2,
                3 => Key::F3,
                4 => Key::F4,
                5 => Key::F5,
                6 => Key::F6,
                7 => Key::F7,
                8 => Key::F8,
                9 => Key::F9,
                10 => Key::F10,
                11 => Key::F11,
                12 => Key::F12,
                _ => return None,
            });
        }
    }
    if let Some(rest) = compact.strip_prefix("key") {
        if rest.len() == 1 {
            return parse_key(rest);
        }
    }
    if let Some(rest) = compact.strip_prefix("digit") {
        if rest.len() == 1 {
            return parse_key(rest);
        }
    }
    if let Some(rest) = compact.strip_prefix("numpad") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
            return Some(match rest {
                "0" => Key::Numpad0,
                "1" => Key::Numpad1,
                "2" => Key::Numpad2,
                "3" => Key::Numpad3,
                "4" => Key::Numpad4,
                "5" => Key::Numpad5,
                "6" => Key::Numpad6,
                "7" => Key::Numpad7,
                "8" => Key::Numpad8,
                "9" => Key::Numpad9,
                _ => return None,
            });
        }
    }

    Some(match compact.as_str() {
        "up" | "arrowup" => Key::ArrowUp,
        "down" | "arrowdown" => Key::ArrowDown,
        "left" | "arrowleft" => Key::ArrowLeft,
        "right" | "arrowright" => Key::ArrowRight,
        "space" | "spacebar" => Key::Space,
        "enter" | "return" => Key::Enter,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "tab" => Key::Tab,
        "capslock" | "caps" => Key::CapsLock,
        "numlock" => Key::NumLock,
        "pause" | "pausebreak" | "break" => Key::Pause,
        "home" => Key::Home,
        "end" => Key::End,
        "insert" | "ins" => Key::Insert,
        "delete" | "del" => Key::Delete,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "minus" | "hyphen" => Key::Minus,
        "equal" | "equals" => Key::Equal,
        "backquote" | "grave" | "tilde" => Key::Backquote,
        "backslash" => Key::Backslash,
        "bracketleft" | "leftbracket" => Key::BracketLeft,
        "bracketright" | "rightbracket" => Key::BracketRight,
        "semicolon" => Key::Semicolon,
        "quote" | "apostrophe" => Key::Quote,
        "comma" => Key::Comma,
        "period" | "fullstop" => Key::Period,
        "slash" | "forwardslash" => Key::Slash,
        "shiftleft" | "leftshift" => Key::ShiftLeft,
        "shiftright" | "rightshift" => Key::ShiftRight,
        "controlleft" | "ctrlleft" | "leftctrl" | "leftcontrol" => Key::ControlLeft,
        "controlright" | "ctrlright" | "rightctrl" | "rightcontrol" => Key::ControlRight,
        "altleft" | "leftalt" => Key::AltLeft,
        "altright" | "rightalt" => Key::AltRight,
        "numpaddecimal" | "numpadperiod" => Key::NumpadDecimal,
        "numpadadd" | "numpadplus" => Key::NumpadAdd,
        "numpadsubtract" | "numpadminus" => Key::NumpadSubtract,
        "numpadmultiply" | "numpadstar" => Key::NumpadMultiply,
        "numpaddivide" | "numpadslash" => Key::NumpadDivide,
        "numpadenter" => Key::NumpadEnter,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModifierRequirement {
    None,
    Any,
    Left,
    Right,
}

impl ModifierRequirement {
    fn matches(self, input: &InputState, left: Key, right: Key) -> bool {
        match self {
            Self::None => true,
            Self::Any => input.down(left) || input.down(right),
            Self::Left => input.down(left),
            Self::Right => input.down(right),
        }
    }
}

/// A key plus optional modifier requirements. Chords use `Alt+E` style;
/// bare modifier names mean either side, while `LeftAlt`/`RightAlt` and the
/// Ctrl/Shift equivalents can require a specific side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChord {
    pub key: Key,
    alt: ModifierRequirement,
    ctrl: ModifierRequirement,
    shift: ModifierRequirement,
}

fn parse_modifier(token: &str) -> Option<(&'static str, ModifierRequirement)> {
    let compact: String = token
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    Some(match compact.as_str() {
        "alt" => ("alt", ModifierRequirement::Any),
        "leftalt" | "altleft" => ("alt", ModifierRequirement::Left),
        "rightalt" | "altright" => ("alt", ModifierRequirement::Right),
        "ctrl" | "control" => ("ctrl", ModifierRequirement::Any),
        "leftctrl" | "ctrlleft" | "leftcontrol" | "controlleft" => {
            ("ctrl", ModifierRequirement::Left)
        }
        "rightctrl" | "ctrlright" | "rightcontrol" | "controlright" => {
            ("ctrl", ModifierRequirement::Right)
        }
        "shift" => ("shift", ModifierRequirement::Any),
        "leftshift" | "shiftleft" => ("shift", ModifierRequirement::Left),
        "rightshift" | "shiftright" => ("shift", ModifierRequirement::Right),
        _ => return None,
    })
}

/// Parse `Key` or `Modifier+Key` config text. Multiple alternatives are
/// separated at the `Keybinds` level, not here.
pub fn parse_chord(text: &str) -> Option<KeyChord> {
    let parts: Vec<&str> = text
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let (&key_part, modifier_parts) = parts.split_last()?;
    let key = parse_key(key_part)?;
    let mut chord = KeyChord {
        key,
        alt: ModifierRequirement::None,
        ctrl: ModifierRequirement::None,
        shift: ModifierRequirement::None,
    };
    for part in modifier_parts {
        let (family, requirement) = parse_modifier(part)?;
        match family {
            "alt" => chord.alt = requirement,
            "ctrl" => chord.ctrl = requirement,
            "shift" => chord.shift = requirement,
            _ => return None,
        }
    }
    Some(chord)
}

impl KeyChord {
    fn modifiers_down(self, input: &InputState) -> bool {
        self.alt.matches(input, Key::AltLeft, Key::AltRight)
            && self
                .ctrl
                .matches(input, Key::ControlLeft, Key::ControlRight)
            && self.shift.matches(input, Key::ShiftLeft, Key::ShiftRight)
    }

    fn down(self, input: &InputState) -> bool {
        input.down(self.key) && self.modifiers_down(input)
    }

    fn edge(self, input: &InputState) -> bool {
        input.events.contains(&self.key) && self.modifiers_down(input)
    }

    fn event_matches(self, input: &InputState, event: Key) -> bool {
        self.key == event && self.modifiers_down(input)
    }
}

/// One input-source token inside an action's binding list. Action lines are
/// input-type unified: a single comma-separated list mixes keyboard chords,
/// mouse buttons, standard gamepad elements, and raw device buttons, and
/// every source edges/holds the action identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingInput {
    /// Keyboard key or `Modifier+Key` chord.
    Key(KeyChord),
    /// Mouse button bit in the `cg_shell::mouse_button` layout.
    Mouse(u8),
    /// Gamepad button bitmask in the `GamepadState::buttons` layout:
    /// logical elements in the low bits, raw physical buttons (`sdl:bN`)
    /// from `gamepad_button::RAW_BASE` up.
    Pad(u64),
    /// Stick or device-axis deflection as a digital input: the shell
    /// quantizes every axis into direction bits at half travel, so these
    /// tokens edge and hold exactly like buttons. Written
    /// `gamepad:left_y+` / `gamepad:left_y-` for logical stick directions
    /// or `sdl:aN+` / `sdl:aN-` for raw device axes; a bare axis token
    /// activates on either direction.
    PadAxisDigital {
        axis: PadAxis,
        sign: AxisDigitalSign,
    },
}

/// Direction half an axis-digital binding activates on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisDigitalSign {
    Positive,
    Negative,
    Either,
}

/// Direction bits of one axis inside the shell's quantized digital masks:
/// `(levels_mask, events_mask)` selects between the logical and raw masks,
/// and the returned pair is (positive bit, negative bit) within them.
fn axis_digital_bits(axis: PadAxis) -> (bool, u64, u64) {
    let (shift, raw) = match axis {
        PadAxis::LeftX => (0u32, false),
        PadAxis::LeftY => (2, false),
        PadAxis::RightX => (4, false),
        PadAxis::RightY => (6, false),
        PadAxis::LeftTrigger => (8, false),
        PadAxis::RightTrigger => (10, false),
        PadAxis::Raw(index) => (2 * index as u32, true),
        PadAxis::None => (0, false),
    };
    (raw, 1u64 << shift, 1u64 << (shift + 1))
}

/// Held/edge state of one axis-digital token in a sampled frame.
fn axis_digital_active(
    state: &cg_shell::GamepadState,
    axis: PadAxis,
    sign: AxisDigitalSign,
    edge: bool,
) -> bool {
    if !state.connected || axis == PadAxis::None {
        return false;
    }
    let (raw, positive, negative) = axis_digital_bits(axis);
    let levels = match (raw, edge) {
        (false, false) => state.axis_digital,
        (false, true) => state.axis_digital_events,
        (true, false) => state.raw_axis_digital,
        (true, true) => state.raw_axis_digital_events,
    };
    let mask = match sign {
        AxisDigitalSign::Positive => positive,
        AxisDigitalSign::Negative => negative,
        AxisDigitalSign::Either => positive | negative,
    };
    levels & mask != 0
}

/// Parse one mouse-button token body (`left`, `right`, `middle`, `back`,
/// `forward`, plus the common `lmb`/`x1` aliases).
fn parse_mouse_button(name: &str) -> Option<u8> {
    use cg_shell::mouse_button as mb;
    let compact: String = name
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    Some(match compact.as_str() {
        "left" | "lmb" | "button1" => mb::LEFT,
        "right" | "rmb" | "button2" => mb::RIGHT,
        "middle" | "mmb" | "button3" => mb::MIDDLE,
        "back" | "x1" | "button4" => mb::BACK,
        "forward" | "x2" | "button5" => mb::FORWARD,
        _ => return None,
    })
}

/// Parse one unified binding token. Namespaced forms select their input
/// type explicitly: `keyboard:<chord>`, `mouse:<button>`,
/// `gamepad:<element>`, `sdl:bN` for a raw physical device button. A bare
/// token is a keyboard chord (or plain key) for compatibility with the
/// pre-unification config sections - gamepad and mouse inputs always need
/// their namespace so tokens like `south` or `back` can never shadow a
/// keyboard key.
pub fn parse_binding_input(text: &str) -> Option<BindingInput> {
    let trimmed = text.trim();
    let lowered = trimmed.to_ascii_lowercase();
    if let Some(rest) = lowered.strip_prefix("sdl:b") {
        let index: usize = rest.trim().parse().ok()?;
        return Some(BindingInput::Pad(cg_shell::gamepad_button::raw(index)));
    }
    if let Some(rest) = lowered.strip_prefix("sdl:a") {
        let (index, sign) = parse_axis_digital_suffix(rest)?;
        return Some(BindingInput::PadAxisDigital {
            axis: PadAxis::Raw(index),
            sign,
        });
    }
    if let Some(rest) = trimmed.strip_prefix("gamepad:").or_else(|| trimmed.strip_prefix("Gamepad:"))
    {
        let mask = parse_pad_buttons(rest);
        if mask != 0 {
            return Some(BindingInput::Pad(mask));
        }
        // Not a button element: stick-axis directions digitize as
        // `gamepad:left_y+` / `-`, bare names activate on either half.
        let (body, sign) = split_direction_suffix(rest);
        let axis = parse_pad_axis(body)?;
        if matches!(axis, PadAxis::None | PadAxis::Raw(_) | PadAxis::LeftTrigger | PadAxis::RightTrigger)
        {
            // Triggers already digitize as ordinary pad buttons; raw axes
            // must use their `sdl:aN` spelling.
            return None;
        }
        return Some(BindingInput::PadAxisDigital { axis, sign });
    }
    if let Some(rest) = lowered.strip_prefix("mouse:") {
        return parse_mouse_button(rest).map(BindingInput::Mouse);
    }
    if let Some(rest) = lowered.strip_prefix("keyboard:") {
        return parse_chord(&trimmed[trimmed.len() - rest.len()..]).map(BindingInput::Key);
    }
    parse_chord(trimmed).map(BindingInput::Key)
}

/// Split a trailing direction sign off an axis token body. The sign must
/// be the final character so negative numbers or hyphenated names never
/// confuse it.
fn split_direction_suffix(body: &str) -> (&str, AxisDigitalSign) {
    let body = body.trim();
    if let Some(stripped) = body.strip_suffix('+') {
        (stripped, AxisDigitalSign::Positive)
    } else if let Some(stripped) = body.strip_suffix('-') {
        (stripped, AxisDigitalSign::Negative)
    } else {
        (body, AxisDigitalSign::Either)
    }
}

/// Parse the `N`/`N+`/`N-` suffix of an `sdl:a` digital token.
fn parse_axis_digital_suffix(rest: &str) -> Option<(u8, AxisDigitalSign)> {
    let (digits, sign) = split_direction_suffix(rest);
    let index: u8 = digits.trim().parse().ok()?;
    Some((index, sign))
}

pub fn binding_down(input: &InputState, binding: &str) -> bool {
    match parse_binding_input(binding) {
        Some(BindingInput::Key(chord)) => chord.down(input),
        Some(BindingInput::Mouse(bit)) => input.mouse_buttons & bit != 0,
        Some(BindingInput::Pad(mask)) => {
            input.gamepad.connected && input.gamepad.buttons & mask != 0
        }
        Some(BindingInput::PadAxisDigital { axis, sign }) => {
            axis_digital_active(&input.gamepad, axis, sign, false)
        }
        None => false,
    }
}

pub fn binding_edge(input: &InputState, binding: &str) -> bool {
    match parse_binding_input(binding) {
        Some(BindingInput::Key(chord)) => chord.edge(input),
        Some(BindingInput::Mouse(bit)) => input.mouse_button_events & bit != 0,
        Some(BindingInput::Pad(mask)) => {
            input.gamepad.connected && input.gamepad.pressed_edge(mask)
        }
        Some(BindingInput::PadAxisDigital { axis, sign }) => {
            axis_digital_active(&input.gamepad, axis, sign, true)
        }
        None => false,
    }
}

/// Gamepad button bits across every token of an action's binding list -
/// the input the menu translation layer expresses as key events.
pub fn action_pad_mask(keybinds: &Keybinds, action: &str) -> u64 {
    keybinds
        .keys(action)
        .iter()
        .filter_map(|binding| match parse_binding_input(binding) {
            Some(BindingInput::Pad(mask)) => Some(mask),
            _ => None,
        })
        .fold(0u64, |acc, mask| acc | mask)
}

/// Held state of any axis-digital token on an action's binding list. The
/// menu translation layer folds these into its hold-to-scroll activation
/// so a stick direction bound to `menu_up` repeats exactly like a held
/// D-pad button.
pub fn action_axis_digital_down(
    state: &cg_shell::GamepadState,
    keybinds: &Keybinds,
    action: &str,
) -> bool {
    keybinds.keys(action).iter().any(|binding| {
        match parse_binding_input(binding) {
            Some(BindingInput::PadAxisDigital { axis, sign }) => {
                axis_digital_active(state, axis, sign, false)
            }
            _ => false,
        }
    })
}

/// Canonical `gamepad:` token body for a single logical pad button bit -
/// the inverse of the button half of `parse_pad_buttons`, used when
/// capture serializes a pressed element into config text.
pub fn canonical_pad_button_name(bit: u64) -> Option<&'static str> {
    use cg_shell::gamepad_button as gpb;
    Some(match bit {
        gpb::SOUTH => "south",
        gpb::EAST => "east",
        gpb::WEST => "west",
        gpb::NORTH => "north",
        gpb::LEFT_BUMPER => "left_bumper",
        gpb::RIGHT_BUMPER => "right_bumper",
        gpb::BACK => "back",
        gpb::START => "start",
        gpb::DPAD_UP => "dpad_up",
        gpb::DPAD_DOWN => "dpad_down",
        gpb::DPAD_LEFT => "dpad_left",
        gpb::DPAD_RIGHT => "dpad_right",
        gpb::LEFT_TRIGGER => "left_trigger",
        gpb::RIGHT_TRIGGER => "right_trigger",
        _ => return None,
    })
}

/// Canonical `mouse:` token body for one mouse button bit.
pub fn canonical_mouse_button_name(bit: u8) -> Option<&'static str> {
    use cg_shell::mouse_button as mb;
    Some(match bit {
        mb::LEFT => "left",
        mb::RIGHT => "right",
        mb::MIDDLE => "middle",
        mb::BACK => "back",
        mb::FORWARD => "forward",
        _ => return None,
    })
}

/// Canonical axis-digital token for one axis source and direction, the
/// spelling `parse_binding_input` reads back: `gamepad:left_y+` for
/// logical stick directions, `sdl:a3-` for raw device axes.
pub fn canonical_axis_digital_token(axis: PadAxis, positive: bool) -> Option<String> {
    let sign = if positive { "+" } else { "-" };
    let body = match axis {
        PadAxis::LeftX => format!("gamepad:left_x{sign}"),
        PadAxis::LeftY => format!("gamepad:left_y{sign}"),
        PadAxis::RightX => format!("gamepad:right_x{sign}"),
        PadAxis::RightY => format!("gamepad:right_y{sign}"),
        PadAxis::LeftTrigger => "gamepad:left_trigger".to_string(),
        PadAxis::RightTrigger => "gamepad:right_trigger".to_string(),
        PadAxis::Raw(index) => format!("sdl:a{index}{sign}"),
        PadAxis::None => return None,
    };
    Some(body)
}

/// Fraction of the travel available in the moved direction required before
/// capture accepts an axis gesture. The endpoint itself is not required:
/// real sticks and triggers often stop just short of their electrical or
/// mechanical extremes.
const AXIS_CAPTURE_TRAVEL_RATIO: f32 = 0.85;

/// Movement-completion ratio of one axis relative to the position it had
/// when capture opened. The denominator is the travel remaining in the
/// direction of movement, so a centered stick and a trigger resting at an
/// endpoint both require nearly their full intentional throw.
fn axis_capture_movement(
    state: &cg_shell::GamepadState,
    baseline: &cg_shell::GamepadState,
    axis: PadAxis,
) -> Option<(PadAxis, bool, f32)> {
    let start = axis.value(baseline).clamp(-1.0, 1.0);
    let value = axis.value(state).clamp(-1.0, 1.0);
    let delta = value - start;
    if delta == 0.0 {
        return None;
    }
    let positive = delta > 0.0;
    let available = if positive { 1.0 - start } else { start + 1.0 };
    if available <= f32::EPSILON {
        return None;
    }
    let completion = delta.abs() / available;
    (completion >= AXIS_CAPTURE_TRAVEL_RATIO).then_some((axis, positive, completion))
}

/// Dominant sufficiently large axis movement in `axes`, ordered by movement
/// completion rather than absolute normalized deflection.
fn dominant_axis_capture(
    state: &cg_shell::GamepadState,
    baseline: &cg_shell::GamepadState,
    axes: &[PadAxis],
) -> Option<(PadAxis, bool)> {
    let mut best: Option<(PadAxis, bool, f32)> = None;
    for axis in axes.iter().copied() {
        let Some((axis, positive, completion)) = axis_capture_movement(state, baseline, axis)
        else {
            continue;
        };
        if best.is_none_or(|(_, _, best_completion)| completion > best_completion) {
            best = Some((axis, positive, completion));
        }
    }
    best.map(|(axis, positive, _)| (axis, positive))
}

/// Scan a sampled frame for the dominant deliberate axis movement and
/// return its canonical digital token. Capture is movement-relative: the
/// baseline is the position sampled when capture opened, and an axis must
/// complete nearly the full travel available in the direction moved. This
/// keeps resting noise - and unipolar trigger axes whose unsigned hardware
/// range normalizes to -1 at rest - from capturing themselves. Logical
/// stick axes are preferred over raw device axes when both complete a
/// gesture because the raw channel duplicates the same physical stick on a
/// standard gamepad and the logical token is the portable spelling.
pub fn capture_axis_token(
    state: &cg_shell::GamepadState,
    baseline: &cg_shell::GamepadState,
) -> Option<String> {
    if !state.connected {
        return None;
    }
    let logical = [
        PadAxis::LeftX,
        PadAxis::LeftY,
        PadAxis::RightX,
        PadAxis::RightY,
    ];
    if let Some((axis, positive)) = dominant_axis_capture(state, baseline, &logical) {
        return canonical_axis_digital_token(axis, positive);
    }
    let raw: [PadAxis; cg_shell::RAW_AXIS_COUNT] =
        std::array::from_fn(|index| PadAxis::Raw(index as u8));
    let (axis, positive) = dominant_axis_capture(state, baseline, &raw)?;
    canonical_axis_digital_token(axis, positive)
}

/// Scan a sampled frame for the dominant deliberate axis movement and
/// return its canonical bare analog token — the `[gamepad]` axis-assignment
/// spelling without a direction suffix. Unlike the digital capture this
/// covers the triggers, because triggers are legitimate position-style
/// inputs for the collective lever. Movement ordering and the
/// logical-over-raw preference match the digital capture exactly.
pub fn capture_analog_axis_token(
    state: &cg_shell::GamepadState,
    baseline: &cg_shell::GamepadState,
) -> Option<String> {
    if !state.connected {
        return None;
    }
    let logical = [
        PadAxis::LeftX,
        PadAxis::LeftY,
        PadAxis::RightX,
        PadAxis::RightY,
        PadAxis::LeftTrigger,
        PadAxis::RightTrigger,
    ];
    if let Some((axis, _)) = dominant_axis_capture(state, baseline, &logical) {
        return axis.canonical_token();
    }
    let raw: [PadAxis; cg_shell::RAW_AXIS_COUNT] =
        std::array::from_fn(|index| PadAxis::Raw(index as u8));
    let (axis, _) = dominant_axis_capture(state, baseline, &raw)?;
    axis.canonical_token()
}

/// Legacy `[gamepad] button_*` keys and the shared action they migrate
/// into. The unified binding table keeps one line per action; these keys
/// still parse so existing config files keep working, their tokens appended
/// to the action's list as namespaced gamepad alternatives.
pub(crate) const LEGACY_BUTTON_ACTIONS: &[(&str, &str)] = &[
    ("button_fire", "fire"),
    ("button_target_cycle", "target_cycle"),
    ("button_target_break", "target_break"),
    ("button_target_priority", "target_mode_toggle"),
    ("button_weapon_cycle_next", "weapon_cycle_next"),
    ("button_weapon_cycle_previous", "weapon_cycle_previous"),
    ("button_collective_up", "collective_up"),
    ("button_collective_down", "collective_down"),
    ("button_collective_full", "collective_momentary_up"),
    ("button_collective_zero", "collective_momentary_down"),
    ("button_landing_gear", "landing_gear"),
    ("button_bay_doors", "bay_doors"),
    ("button_waypoint_cycle", "waypoint_cycle"),
    ("button_view_cycle_next", "view_cycle_next"),
    ("button_view_cycle_previous", "view_cycle_previous"),
    ("button_mission_exit", "mission_exit"),
    ("button_pause", "sim_pause"),
    ("button_mission_end", "mission_end"),
    ("button_debrief_restart", "debrief_restart"),
    ("button_debrief_exit", "debrief_exit"),
    ("button_mp_respawn", "mp_respawn"),
    ("button_menu_up", "menu_up"),
    ("button_menu_down", "menu_down"),
    ("button_menu_left", "menu_left"),
    ("button_menu_right", "menu_right"),
    ("button_menu_accept", "menu_accept"),
    ("button_menu_back", "menu_back"),
    ("button_menu_tab_left", "menu_tab_left"),
    ("button_menu_tab_right", "menu_tab_right"),
];

/// Canonical namespaced text for one legacy gamepad token. Bare element
/// names and aliases (`south`, `a`, `cross`) normalize to `gamepad:<name>`;
/// `sdl:bN` tokens keep their raw form. Unknown tokens drop out.
fn canonical_pad_token(token: &str) -> Option<String> {
    let compact: String = token
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    if let Some(raw) = compact.strip_prefix("sdl:b") {
        return raw.parse::<usize>().ok().map(|index| format!("sdl:b{index}"));
    }
    let body = compact.strip_prefix("gamepad:").unwrap_or(&compact);
    let canonical = match body {
        "south" | "a" | "cross" => "south",
        "east" | "b" | "circle" => "east",
        "west" | "x" | "square" => "west",
        "north" | "y" | "triangle" => "north",
        "leftbumper" | "lb" => "left_bumper",
        "rightbumper" | "rb" => "right_bumper",
        "back" | "select" => "back",
        "start" => "start",
        "dpadup" => "dpad_up",
        "dpaddown" => "dpad_down",
        "dpadleft" => "dpad_left",
        "dpadright" => "dpad_right",
        "lefttrigger" | "lt" => "left_trigger",
        "righttrigger" | "rt" => "right_trigger",
        _ => return None,
    };
    Some(format!("gamepad:{canonical}"))
}

/// Load the unified binding table: the standard `Keybinds::from_config`
/// sections plus any legacy `[gamepad] button_*` keys folded into their
/// shared actions as namespaced alternatives. New config should bind every
/// input type directly on the action lines; the legacy keys keep working so
/// existing comanche.cfg files do not break.
pub fn unified_keybinds(config: Option<&cg_core::Config>) -> Keybinds {
    let mut keybinds = Keybinds::from_config(config);
    let Some(config) = config else {
        return keybinds;
    };
    for (legacy_key, action) in LEGACY_BUTTON_ACTIONS {
        let Some(value) = config.get("gamepad", legacy_key) else {
            continue;
        };
        // A present legacy key owns the pad portion of its action: pad
        // tokens coming from the compiled defaults are replaced by the
        // migrated legacy tokens, so `button_x = none` still means no pad
        // binding exactly as it did when nothing compiled in. Keyboard and
        // mouse bindings are never legacy-controllable and pass through.
        let mut keys: Vec<String> = keybinds.keys(action).to_vec();
        keys.retain(|key| !key.starts_with("gamepad:") && !key.starts_with("sdl:"));
        for token in value.split(',') {
            let Some(canonical) = canonical_pad_token(token) else {
                continue;
            };
            if !keys.iter().any(|existing| existing == &canonical) {
                keys.push(canonical);
            }
        }
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        keybinds.set_keys(action, &refs);
    }
    keybinds
}

pub fn action_down(input: &InputState, keybinds: &Keybinds, action: &str) -> bool {
    keybinds
        .keys(action)
        .iter()
        .any(|binding| binding_down(input, binding))
}

/// Oracle scan-code normalization folds left Shift (`0x2a`) into the
/// right-Shift slot (`0x36`). When a configurable action is bound to either
/// Shift key, both physical Shift keys therefore feed that action. This does
/// not make Shift immutable: a user binding that removes both Shift keys
/// still removes the oracle-default path.
pub fn action_down_oracle_shift_normalized(
    input: &InputState,
    keybinds: &Keybinds,
    action: &str,
) -> bool {
    if action_down(input, keybinds, action) {
        return true;
    }
    let shift_bound = keybinds.keys(action).iter().any(|binding| {
        parse_chord(binding)
            .is_some_and(|chord| matches!(chord.key, Key::ShiftLeft | Key::ShiftRight))
    });
    shift_bound && (input.down(Key::ShiftLeft) || input.down(Key::ShiftRight))
}

pub fn action_edge(input: &InputState, keybinds: &Keybinds, action: &str) -> bool {
    keybinds
        .keys(action)
        .iter()
        .any(|binding| binding_edge(input, binding))
}

/// Count physical keypress events matching any binding for an action. Each
/// input event contributes at most one semantic count even when multiple
/// chords alias it; typematic repetition remains visible as repeated events.
pub fn action_event_count(input: &InputState, keybinds: &Keybinds, action: &str) -> u32 {
    input
        .events
        .iter()
        .filter(|&&event| action_event_matches(input, keybinds, action, event))
        .count() as u32
}

/// Test one physical keypress event against an action's configured chords.
pub fn action_event_matches(
    input: &InputState,
    keybinds: &Keybinds,
    action: &str,
    event: Key,
) -> bool {
    keybinds
        .keys(action)
        .iter()
        .any(|binding| parse_chord(binding).is_some_and(|chord| chord.event_matches(input, event)))
}

/// Unified per-quantum press count for an action: keyboard typematic events
/// count individually like the oracle's count byte, while gamepad and mouse
/// press edges contribute at most one each per quantum (they have no
/// typematic channel). Multiple simultaneously hit pad bindings still count
/// once - the count is semantic presses, not binding hits.
pub fn action_press_count(input: &InputState, keybinds: &Keybinds, action: &str) -> u32 {
    let count = action_event_count(input, keybinds, action);
    let mut pad_hit = false;
    let mut mouse_hit = false;
    for binding in keybinds.keys(action) {
        match parse_binding_input(binding) {
            Some(BindingInput::Pad(mask)) => {
                if input.gamepad.connected && input.gamepad.pressed_edge(mask) {
                    pad_hit = true;
                }
            }
            Some(BindingInput::Mouse(bit)) => {
                if input.mouse_button_events & bit != 0 {
                    mouse_hit = true;
                }
            }
            Some(BindingInput::PadAxisDigital { axis, sign }) => {
                // Axis-direction digitals have no typematic channel either:
                // one semantic press per quantum like a pad button.
                if axis_digital_active(&input.gamepad, axis, sign, true) {
                    pad_hit = true;
                }
            }
            _ => {}
        }
    }
    count + u32::from(pad_hit) + u32::from(mouse_hit)
}

/// An oracle control-record hit rectangle: the `(x0, y0, x1, y1)` dword quad
/// from the 10-dword menu/loadout control records (spec §5), inclusive on
/// both edges. `ui_mouse_hit_test` (004b85e5) tests `x0 <= x <= x1` and
/// `y0 <= y <= y1`; the shell supplies positions in source-framebuffer
/// coordinates, so rectangles use the same space the screen renders in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl HitRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// The oracle `ui_mouse_hit_test` containment predicate.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.x0 <= x && x <= self.x1 && self.y0 <= y && y <= self.y1
    }

    /// Cursor inside the rectangle right now. The oracle renders no pointer
    /// over letterbox borders, so a `None` position hits nothing.
    pub fn hovered(&self, mouse: &cg_shell::MouseState) -> bool {
        mouse.position.is_some_and(|(x, y)| self.contains(x, y))
    }

    /// A fresh press edge inside the rectangle - the oracle "click dispatches
    /// the control's token" condition (event `0x210` → `thunk_FUN_004dbea0`
    /// hit-dispatch in `FUN_00458911`).
    pub fn click_edge(&self, mouse: &cg_shell::MouseState, button: u8) -> bool {
        mouse.pressed_edge(button) && self.hovered(mouse)
    }
}

/// Oracle `>MATE` order rows, in digit order. These are command labels, not
/// retail-script text: the modal renders the same eight fixed orders even
/// when a line is suppressed by the team-mate state variable.
pub const WINGMAN_ORDER_LABELS: [&str; 8] = [
    "FOLLOW AND ENGAGE",
    "ENGAGE AIR",
    "ENGAGE GROUND",
    "FOLLOW AND EVADE",
    "SCOUT AHEAD",
    "COVER ME",
    "STAY HERE",
    "PATROL BASE",
];

/// Decode the modal's fixed oracle numeric row. Both the top digit row and
/// keypad digits select orders 1..8; digit 9 is deliberately excluded because
/// that byte path is the separate kill-team-mate cheat.
pub fn wingman_order_digit(key: Key) -> Option<u32> {
    Some(match key {
        Key::Digit1 | Key::Numpad1 => 1,
        Key::Digit2 | Key::Numpad2 => 2,
        Key::Digit3 | Key::Numpad3 => 3,
        Key::Digit4 | Key::Numpad4 => 4,
        Key::Digit5 | Key::Numpad5 => 5,
        Key::Digit6 | Key::Numpad6 => 6,
        Key::Digit7 | Key::Numpad7 => 7,
        Key::Digit8 | Key::Numpad8 => 8,
        _ => return None,
    })
}

/// First configured primary key for debug-input synthesis. This is not a
/// gameplay binding path; it lets diagnostics follow the user's config rather
/// than carrying a frozen copy of the defaults.
pub fn first_primary_key(keybinds: &Keybinds, action: &str) -> Option<Key> {
    keybinds
        .keys(action)
        .first()
        .and_then(|binding| parse_chord(binding))
        .map(|chord| chord.key)
}

/// Decode a configured camera-table selection. Modes 0x00..0x17 are each
/// independently bindable; the defaults reproduce the oracle F-key row and
/// Alt/Ctrl-modified second row, but no function key is structurally required.
pub fn camera_mode_event(input: &InputState, keybinds: &Keybinds) -> Option<u8> {
    let mut selected = None;
    for mode in 0..24u8 {
        let action = format!("camera_mode_{mode}");
        if action_edge(input, keybinds, &action) {
            selected = Some(mode);
        }
    }
    selected
}

/// Continuous optical-zoom input state: in, out, fine-step modifier.
pub fn optical_zoom_input(input: &InputState, keybinds: &Keybinds) -> (bool, bool, bool) {
    (
        action_down(input, keybinds, "optical_zoom_in"),
        action_down(input, keybinds, "optical_zoom_out"),
        action_down_oracle_shift_normalized(input, keybinds, "zoom_fine"),
    )
}

/// Continuous freelook input state: yaw left/right, pitch down/up, recenter.
pub fn freelook_input(input: &InputState, keybinds: &Keybinds) -> (bool, bool, bool, bool, bool) {
    (
        action_down(input, keybinds, "freelook_left"),
        action_down(input, keybinds, "freelook_right"),
        action_down(input, keybinds, "freelook_pitch_down"),
        action_down(input, keybinds, "freelook_pitch_up"),
        action_down(input, keybinds, "freelook_recenter"),
    )
}

/// Oracle persistent collective detents in internal 10-bit throttle units.
/// Digit 5 is 0x1ff; the separate keypad-star normal detent is exactly 0x200.
pub const COLLECTIVE_DETENTS: &[(&str, i32)] = &[
    ("collective_preset_0", 0),
    ("collective_preset_10", 102),
    ("collective_preset_20", 204),
    ("collective_preset_30", 306),
    ("collective_preset_40", 409),
    ("collective_preset_50", 511),
    ("collective_preset_60", 613),
    ("collective_preset_70", 716),
    ("collective_preset_80", 818),
    ("collective_preset_90", 920),
    ("collective_preset_100", 1023),
    ("collective_normal_detent", 512),
];

/// Return the configured persistent collective detent selected by one key
/// edge, if any. Chord modifiers are tested against the current frame state.
pub fn collective_detent_event(input: &InputState, keybinds: &Keybinds, event: Key) -> Option<i32> {
    for &(action, value) in COLLECTIVE_DETENTS {
        let matched = keybinds.keys(action).iter().any(|binding| {
            parse_chord(binding).is_some_and(|chord| chord.event_matches(input, event))
        });
        if matched {
            return Some(value);
        }
    }
    None
}

/// Mission-loadout availability for the oracle weapon mapper. The mapper
/// tests the mission header dwords for nonzero, not live per-aircraft
/// ammunition; depletion therefore does not make an originally available
/// class unselectable.
pub fn weapon_available(stores: &WeaponStores, slot: WeaponSlot) -> bool {
    stores.ammunition(slot) != 0
}

/// Oracle bracket-cycle candidate search. Forward (`0x1b`) may test seven
/// candidates, including the starting slot after a full wrap. Backward
/// (`0x1a`) tests at most the six other slots and gives up without reselecting
/// the starting slot. Returns `None` when the byte-exact search finds no
/// nonzero availability entry.
pub fn oracle_weapon_cycle_candidate(
    current: WeaponSlot,
    direction: i32,
    availability: &WeaponStores,
) -> Option<WeaponSlot> {
    // Search widths scale with the slot ring: the oracle's 7-slot ring
    // scanned 7 forward / 6 backward, so the 8-slot ring (the clean-room
    // coax class appended) scans 8 forward / 7 backward to preserve the
    // same full-wrap semantics.
    if direction > 0 {
        let mut candidate = current;
        for _ in 0..8 {
            candidate = candidate.cycle(1);
            if weapon_available(availability, candidate) {
                return Some(candidate);
            }
        }
    } else if direction < 0 {
        let mut candidate = current;
        for _ in 0..7 {
            candidate = candidate.cycle(-1);
            if weapon_available(availability, candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Result of feeding one key event to the altitude-entry modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltitudeEntryResult {
    Open,
    Cancelled,
    Commit(u32),
}

/// Numeric altitude-entry modal shared by Alt+K and Alt+L. The oracle accepts
/// at most four ASCII digits, edits with Backspace, cancels with Escape, and
/// commits with Enter. Digit row and numeric-keypad digit events both map to
/// ASCII digits in the host keyboard layer.
#[derive(Debug, Clone, Default)]
pub struct AltitudeEntryModal {
    digits: String,
}

impl AltitudeEntryModal {
    pub fn handle_key(&mut self, key: Key) -> AltitudeEntryResult {
        match key {
            Key::Escape => return AltitudeEntryResult::Cancelled,
            Key::Enter | Key::NumpadEnter => {
                let value = self.digits.parse::<u32>().unwrap_or(0);
                return AltitudeEntryResult::Commit(value);
            }
            Key::Backspace => {
                self.digits.pop();
                return AltitudeEntryResult::Open;
            }
            _ => {}
        }
        let digit = match key {
            Key::Digit0 | Key::Numpad0 => Some('0'),
            Key::Digit1 | Key::Numpad1 => Some('1'),
            Key::Digit2 | Key::Numpad2 => Some('2'),
            Key::Digit3 | Key::Numpad3 => Some('3'),
            Key::Digit4 | Key::Numpad4 => Some('4'),
            Key::Digit5 | Key::Numpad5 => Some('5'),
            Key::Digit6 | Key::Numpad6 => Some('6'),
            Key::Digit7 | Key::Numpad7 => Some('7'),
            Key::Digit8 | Key::Numpad8 => Some('8'),
            Key::Digit9 | Key::Numpad9 => Some('9'),
            _ => None,
        };
        if let Some(digit) = digit {
            if self.digits.len() < 4 {
                self.digits.push(digit);
            }
        }
        AltitudeEntryResult::Open
    }

    /// Entered digits only. Presentation owns prompt decoration.
    pub fn digits(&self) -> &str {
        &self.digits
    }
}

/// Byte-verified command-0x0d altitude parameter conversion. The modal value
/// is feet above terrain; the oracle adds the same +8 ft bias used by the
/// trigger compiler before scaling by object units per foot.
pub fn altitude_command_parameter(value: u32) -> u32 {
    (value + 8) * (cg_mission::POSITION_UNITS_PER_FOOT as u32)
}

// ---------------------------------------------------------------------------
// Gamepad analog input
//
// The oracle joystick reader (flight-controls-spec §3.10) scales raw 16-bit
// stick axes around centre 0x8000 with a deadzone half-width of 0x800 - a
// 6.25% normalized deadzone - into internal-axis units, then merges axes
// per axis with the keyboard integrator: the keyboard value wins whenever
// nonzero, otherwise the joystick backup is copied in. Its scaler has a
// slope of approximately ±2046 internal units over the post-deadzone travel,
// about 2.005 times the keyboard maximum ±0x3fc. Full digital travel can
// therefore wrap the packed control byte in the oracle. The normalized
// gamepad keeps the oracle's 200% class slope as its default response but
// clamps at the byte-level maximum rather than reproducing that endpoint
// wrap; half stick travel is consequently full deflection. Analog input
// bypasses the held-time ratio integrator with direct proportional control,
// exactly the split the oracle makes between its keyboard updater and
// joystick reader.
// ---------------------------------------------------------------------------

/// Default gamepad response class matching the oracle joystick scaler's
/// approximately 2.005× slope, rounded to the user-facing 200% setting.
/// Output still clamps at ±0x3fc rather than reproducing the oracle's
/// endpoint byte wrap.
const ORACLE_JOYSTICK_RESPONSE_MULTIPLIER: f32 = 2.0;

/// Physical gamepad axis sources selectable in the `[controls]` config
/// section. Stick axes report −1..1 (up/right positive); trigger axes
/// report 0..1 at rest..full. `Raw` is a physical device axis in the
/// probe's `aN` index order — the direct joystick/HOTAS channel that
/// bypasses SDL element translation entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAxis {
    None,
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
    /// Physical axis `aN` of the selected device, normalized to −1..1
    /// across its declared range. Non-centering axes (throttles,
    /// rotaries) therefore read −1 at one end of travel and +1 at the
    /// other; position-style consumers map that onto their full range.
    Raw(u8),
}

impl PadAxis {
    /// Raw normalized value of this axis in one sampled frame.
    pub fn value(self, state: &cg_shell::GamepadState) -> f32 {
        match self {
            PadAxis::None => 0.0,
            PadAxis::LeftX => state.left_stick[0],
            PadAxis::LeftY => state.left_stick[1],
            PadAxis::RightX => state.right_stick[0],
            PadAxis::RightY => state.right_stick[1],
            PadAxis::LeftTrigger => state.left_trigger,
            PadAxis::RightTrigger => state.right_trigger,
            PadAxis::Raw(index) => state
                .raw_axes
                .get(index as usize)
                .copied()
                .unwrap_or(0.0),
        }
    }

    /// Trigger axes are inherently 0..1; sticks and raw device axes are
    /// −1..1. Position-style consumers (the collective lever) use this to
    /// normalize correctly.
    fn is_trigger(self) -> bool {
        matches!(self, PadAxis::LeftTrigger | PadAxis::RightTrigger)
    }

    /// Canonical bare analog spelling of this axis, the form the `[controls]`
    /// axis-assignment keys parse: `gamepad:<element>` for standard mapped
    /// elements, `sdl:aN` for raw device axes. Unlike the digital capture
    /// token there is no direction suffix — analog assignments consume the
    /// axis position itself. `PadAxis::None` has no token.
    pub fn canonical_token(self) -> Option<String> {
        Some(match self {
            PadAxis::LeftX => "gamepad:left_x".to_string(),
            PadAxis::LeftY => "gamepad:left_y".to_string(),
            PadAxis::RightX => "gamepad:right_x".to_string(),
            PadAxis::RightY => "gamepad:right_y".to_string(),
            PadAxis::LeftTrigger => "gamepad:left_trigger".to_string(),
            PadAxis::RightTrigger => "gamepad:right_trigger".to_string(),
            PadAxis::Raw(index) => format!("sdl:a{index}"),
            PadAxis::None => return None,
        })
    }
}

/// Maximum comma-separated axis alternatives in one binding value.
pub const MAX_AXIS_ALTERNATIVES: usize = 4;

/// Ordered axis-source alternatives for one action. Bindings like
/// `collective_axis = gamepad:right_y,sdl:a3` list fallbacks for different
/// device families: at sample time the first alternative deflected beyond
/// the deadzone wins, so a resting stick never shadows a live throttle.
/// When everything reads inside the deadzone the first bound alternative
/// supplies the (zero) value, which keeps position-style normalization on
/// the correct axis type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadAxisBinding {
    alternatives: [PadAxis; MAX_AXIS_ALTERNATIVES],
    count: u8,
}

impl Default for PadAxisBinding {
    fn default() -> Self {
        Self::unbound()
    }
}

impl PadAxisBinding {
    pub fn unbound() -> Self {
        PadAxisBinding {
            alternatives: [PadAxis::None; MAX_AXIS_ALTERNATIVES],
            count: 0,
        }
    }

    pub fn single(axis: PadAxis) -> Self {
        PadAxisBinding {
            alternatives: [axis, PadAxis::None, PadAxis::None, PadAxis::None],
            count: if axis == PadAxis::None { 0 } else { 1 },
        }
    }

    pub fn is_unbound(&self) -> bool {
        self.count == 0
            || self.alternatives[..self.count as usize]
                .iter()
                .all(|a| *a == PadAxis::None)
    }

    fn alternatives(&self) -> &[PadAxis] {
        &self.alternatives[..self.count as usize]
    }

    /// Resolve the active source for one sampled frame: the first
    /// alternative deflected beyond `epsilon`, or the first bound
    /// alternative when everything rests inside it. Returns the winning
    /// source (for axis-type-dependent normalization) and its value.
    pub fn resolve(&self, state: &cg_shell::GamepadState, epsilon: f32) -> Option<(PadAxis, f32)> {
        let bound: Vec<PadAxis> = self
            .alternatives()
            .iter()
            .copied()
            .filter(|a| *a != PadAxis::None)
            .collect();
        let first = *bound.first()?;
        for axis in &bound {
            let value = axis.value(state);
            if value.abs() > epsilon {
                return Some((*axis, value));
            }
        }
        Some((first, first.value(state)))
    }

    /// Canonical comma-separated config text of the ordered alternatives,
    /// empty when unbound. Round-trips through `parse_pad_axis_binding` for
    /// every binding these constructors produce.
    pub fn binding_text(&self) -> String {
        self.alternatives()
            .iter()
            .filter_map(|axis| axis.canonical_token())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// True when `axis` is already one of the ordered alternatives.
    pub fn contains_axis(&self, axis: PadAxis) -> bool {
        self.alternatives().iter().any(|existing| *existing == axis)
    }

    /// Append one axis as a trailing alternative. Duplicates and
    /// `PadAxis::None` are ignored, and the ordered list is capped at
    /// `MAX_AXIS_ALTERNATIVES` — extras silently drop, matching the parser.
    pub fn push_axis(&mut self, axis: PadAxis) {
        if axis == PadAxis::None || self.contains_axis(axis) {
            return;
        }
        if (self.count as usize) < MAX_AXIS_ALTERNATIVES {
            self.alternatives[self.count as usize] = axis;
            self.count += 1;
        }
    }
}

/// Parse one axis token into a `PadAxis`. Tokens are namespaced:
/// `gamepad:<element>` (or a bare element name, for compatibility) selects
/// a standard mapped element — `left_x`, `left_y`, `right_x`, `right_y`,
/// `left_trigger`, `right_trigger` — while `sdl:aN` selects physical
/// device axis `aN` in the probe's element order. Case-insensitive;
/// spaces, underscores, and hyphens are ignored. `none` parses to
/// `PadAxis::None`. Unknown names return `None` so callers can treat the
/// token as absent.
pub fn parse_pad_axis(name: &str) -> Option<PadAxis> {
    let compact: String = name
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    if let Some(raw) = compact.strip_prefix("sdl:a") {
        return raw.parse::<u8>().ok().map(PadAxis::Raw);
    }
    let compact = compact.strip_prefix("gamepad:").unwrap_or(&compact);
    Some(match compact {
        "none" | "unbound" | "off" => PadAxis::None,
        "leftx" | "leftstickx" | "lsx" => PadAxis::LeftX,
        "lefty" | "leftsticky" | "lsy" => PadAxis::LeftY,
        "rightx" | "rightstickx" | "rsx" => PadAxis::RightX,
        "righty" | "rightsticky" | "rsy" => PadAxis::RightY,
        "lefttrigger" | "lt" | "leftz" => PadAxis::LeftTrigger,
        "righttrigger" | "rt" | "rightz" => PadAxis::RightTrigger,
        _ => return None,
    })
}

/// Parse a comma-separated axis binding into ordered alternatives.
/// `none`/`unbound` alone yields an unbound binding; unknown tokens are
/// dropped.
pub fn parse_pad_axis_binding(text: &str) -> PadAxisBinding {
    let mut binding = PadAxisBinding::unbound();
    for token in text.split(',') {
        let Some(axis) = parse_pad_axis(token) else {
            continue;
        };
        if axis == PadAxis::None {
            continue;
        }
        if (binding.count as usize) < MAX_AXIS_ALTERNATIVES {
            binding.alternatives[binding.count as usize] = axis;
            binding.count += 1;
        }
    }
    binding
}

/// Parse a comma-separated gamepad button list into a `GamepadState`
/// button bitmask. Tokens are namespaced like the axis bindings:
/// `gamepad:<element>` (or a bare element name) selects a standard mapped
/// element — `south`/`east`/`west`/`north` for the Xbox A/B/X/Y positions,
/// `left_bumper`/`right_bumper`/`left_trigger`/`right_trigger`, `back`,
/// `start`, and the four `dpad_*` directions — while `sdl:bN` selects
/// physical device button `bN` in the probe's element order. Unknown
/// tokens and `none`/`unbound` contribute no bits, so `none` alone
/// disables the binding.
pub fn parse_pad_buttons(text: &str) -> u64 {
    use cg_shell::gamepad_button as gpb;
    let mut mask = 0u64;
    for token in text.split(',') {
        let compact: String = token
            .trim()
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-'))
            .collect::<String>()
            .to_ascii_lowercase();
        if let Some(raw) = compact.strip_prefix("sdl:b") {
            if let Ok(index) = raw.parse::<usize>() {
                mask |= gpb::raw(index);
            }
            continue;
        }
        let compact = compact.strip_prefix("gamepad:").unwrap_or(&compact);
        mask |= match compact {
            "south" | "a" | "cross" => gpb::SOUTH,
            "east" | "b" | "circle" => gpb::EAST,
            "west" | "x" | "square" => gpb::WEST,
            "north" | "y" | "triangle" => gpb::NORTH,
            "leftbumper" | "lb" => gpb::LEFT_BUMPER,
            "rightbumper" | "rb" => gpb::RIGHT_BUMPER,
            "back" | "select" => gpb::BACK,
            "start" => gpb::START,
            "dpadup" => gpb::DPAD_UP,
            "dpaddown" => gpb::DPAD_DOWN,
            "dpadleft" => gpb::DPAD_LEFT,
            "dpadright" => gpb::DPAD_RIGHT,
            "lefttrigger" | "lt" => gpb::LEFT_TRIGGER,
            "righttrigger" | "rt" => gpb::RIGHT_TRIGGER,
            _ => 0,
        };
    }
    mask
}

/// Build the shell-level gamepad host configuration. `device` selects the
/// connected device by the probe's numeric id, a case-insensitive
/// device-name substring, or a 32-digit UUID without hyphens. Its canonical
/// home is `[controls]`; legacy `[gamepad]` remains a read-only migration
/// source.
pub fn gamepad_host_config(
    config: Option<&cg_core::Config>,
) -> cg_shell::GamepadHostConfig {
    let mut host = cg_shell::GamepadHostConfig::default();
    let Some(config) = config else {
        return host;
    };
    if let Some(value) = controls_value(config, "device") {
        let device = value.trim();
        // Empty, `auto`, and `none` all mean automatic selection of the
        // first connected device, so a fully materialized config can show
        // the key explicitly without pinning a device.
        if !device.is_empty() && !matches!(device.to_ascii_lowercase().as_str(), "auto" | "none") {
            host.device = Some(device.to_string());
        }
    }
    host
}

/// Read a control-tuning key from canonical `[controls]` first, falling
/// back to the legacy `[gamepad]` section of pre-reorganization configs.
fn controls_value<'a>(config: &'a cg_core::Config, key: &str) -> Option<&'a str> {
    config
        .get("controls", key)
        .or_else(|| config.get("gamepad", key))
}

/// Short user-facing names for a configured pad-button bitmask, ordered by
/// the canonical `GamepadState` bit layout. Multi-button chords are shown as
/// alternatives (`A/B`) because the bindings are bitmasks, not chords.
pub fn pad_button_names(mask: u64) -> String {
    use cg_shell::gamepad_button as gpb;
    const NAMES: [(u64, &str); 14] = [
        (gpb::SOUTH, "A"),
        (gpb::EAST, "B"),
        (gpb::WEST, "X"),
        (gpb::NORTH, "Y"),
        (gpb::LEFT_BUMPER, "LB"),
        (gpb::RIGHT_BUMPER, "RB"),
        (gpb::BACK, "Select"),
        (gpb::START, "Start"),
        (gpb::DPAD_UP, "D-Up"),
        (gpb::DPAD_DOWN, "D-Down"),
        (gpb::DPAD_LEFT, "D-Left"),
        (gpb::DPAD_RIGHT, "D-Right"),
        (gpb::LEFT_TRIGGER, "LT"),
        (gpb::RIGHT_TRIGGER, "RT"),
    ];
    let mut names: Vec<String> = NAMES
        .iter()
        .filter_map(|(bit, name)| (mask & *bit != 0).then_some(name.to_string()))
        .collect();
    for index in 0..gpb::RAW_BUTTON_COUNT as usize {
        if mask & gpb::raw(index) != 0 {
            names.push(format!("b{index}"));
        }
    }
    names.join("/")
}

/// Parenthesized prompt suffix for one pad binding, or empty when unbound.
pub fn pad_button_hint(mask: u64) -> String {
    let names = pad_button_names(mask);
    if names.is_empty() {
        String::new()
    } else {
        format!(" ({names})")
    }
}

/// Gamepad inversion selection for one flight axis. `FollowShared` preserves
/// the config-file tri-state: the pad tracks the shared inversion row until
/// the user explicitly chooses a pad-specific direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadInversionMode {
    FollowShared,
    Normal,
    Inverted,
}

impl PadInversionMode {
    pub fn resolve(self, shared_inverted: bool) -> bool {
        match self {
            Self::FollowShared => shared_inverted,
            Self::Normal => false,
            Self::Inverted => true,
        }
    }

    pub fn config_value(self) -> &'static str {
        match self {
            Self::FollowShared => "follow",
            Self::Normal => "false",
            Self::Inverted => "true",
        }
    }

    pub fn menu_label(self) -> &'static str {
        match self {
            Self::FollowShared => "FOLLOW SHARED",
            Self::Normal => "NORMAL",
            Self::Inverted => "REVERSED",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::FollowShared, true) | (Self::Inverted, false) => Self::Normal,
            (Self::Normal, true) | (Self::FollowShared, false) => Self::Inverted,
            (Self::Inverted, true) | (Self::Normal, false) => Self::FollowShared,
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" | "on" | "inverted" | "reverse" | "reversed" => {
                Some(Self::Inverted)
            }
            "false" | "no" | "0" | "off" | "normal" => Some(Self::Normal),
            "follow" | "shared" | "auto" | "inherit" => Some(Self::FollowShared),
            _ => None,
        }
    }
}

/// Host-independent gamepad settings, loadable from `[controls]` in
/// comanche.cfg. Every axis assignment, button binding, per-axis
/// sensitivity, and per-axis inversion is data. Sensitivity multiplies
/// post-deadzone travel before the ±0x3fc clamp: values above 1.0
/// saturate earlier, below 1.0 never reach full deflection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GamepadSettings {
    /// Normalized deadzone half-width, 0..1. Oracle default 0x800/0x8000.
    pub deadzone: f32,
    /// Global post-deadzone response multiplier - the fallback for the
    /// per-axis sensitivities.
    pub sensitivity: f32,
    /// Per-axis post-deadzone response multipliers.
    pub pitch_sensitivity: f32,
    pub roll_sensitivity: f32,
    pub yaw_sensitivity: f32,
    /// Gamepad-specific axis inversion. `FollowShared` tracks the shared
    /// inversion flags so one inversion setup covers keyboard and pad unless
    /// the user overrides the pad separately.
    pub invert_pitch: PadInversionMode,
    pub invert_roll: PadInversionMode,
    pub invert_yaw: PadInversionMode,
    /// Physical axis assignments for the semantic flight axes. Each is an
    /// ordered alternative list: `gamepad:` elements and raw `sdl:aN`
    /// device axes can both appear, and the first deflected source wins.
    pub pitch_axis: PadAxisBinding,
    pub roll_axis: PadAxisBinding,
    pub yaw_axis: PadAxisBinding,
    /// Optional position-style collective lever axis. Unbound leaves the
    /// persistent lever to the detents and the rate buttons.
    pub collective_axis: PadAxisBinding,
    /// Normalized endpoint saturation width for the collective axis, as a
    /// fraction of total lever travel. The symmetric margins preserve the
    /// exact half-lever centre position.
    pub collective_endpoint_margin: f32,
    /// Reverse the collective axis travel direction.
    pub invert_collective: bool,
    /// Collective lever rate in 10-bit units per tick at full adjustment.
    pub collective_rate: i32,
    /// Analog axis whose vertical travel steps the menu selection. Stick
    /// axes report up positive, matching the `menu_up` direction.
    pub menu_axis: PadAxisBinding,
}

impl Default for GamepadSettings {
    /// The shipped pad layout is the standard Xbox-style controller face:
    /// left stick flies the cyclic, right stick works pedals (horizontal)
    /// and collective (vertical), and the left stick also steps menu
    /// selections. A `[controls]` key written into comanche.cfg overrides
    /// the matching row wholesale, so HOTAS users reassign axes exactly as
    /// before. Tuning parameters (deadzone, sensitivity, inversion) carry
    /// oracle-derived defaults.
    fn default() -> Self {
        GamepadSettings {
            deadzone: 0.0625,
            sensitivity: ORACLE_JOYSTICK_RESPONSE_MULTIPLIER,
            pitch_sensitivity: ORACLE_JOYSTICK_RESPONSE_MULTIPLIER,
            roll_sensitivity: ORACLE_JOYSTICK_RESPONSE_MULTIPLIER,
            yaw_sensitivity: ORACLE_JOYSTICK_RESPONSE_MULTIPLIER,
            invert_pitch: PadInversionMode::FollowShared,
            invert_roll: PadInversionMode::FollowShared,
            invert_yaw: PadInversionMode::FollowShared,
            pitch_axis: PadAxisBinding::single(PadAxis::LeftY),
            roll_axis: PadAxisBinding::single(PadAxis::LeftX),
            yaw_axis: PadAxisBinding::single(PadAxis::RightX),
            collective_axis: PadAxisBinding::single(PadAxis::RightY),
            collective_endpoint_margin: 0.05,
            invert_collective: false,
            collective_rate: 8,
            menu_axis: PadAxisBinding::single(PadAxis::LeftY),
        }
    }
}

impl GamepadSettings {
    fn axis_or(config: &cg_core::Config, key: &str, default: PadAxisBinding) -> PadAxisBinding {
        match controls_value(config, key) {
            Some(text) => {
                let parsed = parse_pad_axis_binding(text);
                if !parsed.is_unbound() {
                    return parsed;
                }
                // Only an explicit none/unbound/off token disables the axis.
                // Text with no recognizable token at all is garbage - a typo
                // must not silently disable the control, so the compiled
                // default survives instead.
                let explicit_disable = text
                    .split(',')
                    .any(|token| parse_pad_axis(token) == Some(PadAxis::None));
                if explicit_disable { parsed } else { default }
            }
            None => default,
        }
    }

    pub fn from_config(config: Option<&cg_core::Config>) -> Self {
        let mut settings = Self::default();
        if let Some(c) = config {
            // Percent values parse as floats so exact ratios like the oracle
            // deadzone 6.25% round-trip losslessly; integer forms keep working.
            let percent = |key: &str, fallback: f32| -> f32 {
                controls_value(c, key)
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|p| p / 100.0)
                    .unwrap_or(fallback)
            };
            settings.deadzone = percent("deadzone_percent", settings.deadzone).clamp(0.0, 0.9);
            settings.sensitivity =
                percent("sensitivity_percent", settings.sensitivity).clamp(0.05, 4.0);
            let per_axis = |key: &str, fallback: f32| percent(key, fallback).clamp(0.05, 4.0);
            settings.pitch_sensitivity =
                per_axis("pitch_sensitivity_percent", settings.sensitivity);
            settings.roll_sensitivity = per_axis("roll_sensitivity_percent", settings.sensitivity);
            settings.yaw_sensitivity = per_axis("yaw_sensitivity_percent", settings.sensitivity);
            // Gamepad inversion is tri-state. Canonical `pad_invert_*` in
            // `[controls]` wins; legacy `[gamepad] invert_*` is the migration
            // source. Missing keys and the explicit `follow` value both track
            // the shared inversion rows dynamically when the axes are read.
            let pad_override = |pad_key: &str, legacy_key: &str| -> PadInversionMode {
                if let Some(value) = c.get("controls", pad_key) {
                    PadInversionMode::parse(value).unwrap_or(PadInversionMode::FollowShared)
                } else if let Some(value) = c.get("gamepad", legacy_key) {
                    PadInversionMode::parse(value).unwrap_or(PadInversionMode::FollowShared)
                } else {
                    PadInversionMode::FollowShared
                }
            };
            settings.invert_pitch = pad_override("pad_invert_pitch", "invert_pitch");
            settings.invert_roll = pad_override("pad_invert_roll", "invert_roll");
            settings.invert_yaw = pad_override("pad_invert_yaw", "invert_yaw");
            settings.invert_collective = controls_value(c, "invert_collective")
                .map(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on"))
                .unwrap_or(settings.invert_collective);
            settings.pitch_axis = Self::axis_or(c, "cyclic_pitch_axis", settings.pitch_axis);
            settings.roll_axis = Self::axis_or(c, "cyclic_roll_axis", settings.roll_axis);
            settings.yaw_axis = Self::axis_or(c, "pedals_axis", settings.yaw_axis);
            settings.collective_axis =
                Self::axis_or(c, "collective_axis", settings.collective_axis);
            settings.collective_endpoint_margin =
                percent("collective_endpoint_margin_percent", settings.collective_endpoint_margin)
                    .clamp(0.0, 0.45);
            settings.collective_rate = controls_value(c, "collective_rate")
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(settings.collective_rate)
                .max(1);
            settings.menu_axis = Self::axis_or(c, "menu_axis", settings.menu_axis);
        }
        settings
    }
}

/// One analog axis assignment editable in the key-bindings table. `action`
/// is the `[controls]` config key and the row label, so the table row reads
/// exactly like the file line it writes. The accessors map the row onto its
/// `GamepadSettings` field without duplicating the table's knowledge at the
/// call sites.
#[derive(Debug, Clone, Copy)]
pub struct AxisRowSpec {
    pub action: &'static str,
    pub get: fn(&GamepadSettings) -> PadAxisBinding,
    pub set: fn(&mut GamepadSettings, PadAxisBinding),
}

/// Every analog axis assignment row, in table order. These are positional
/// axis bindings rather than digital actions, so they live outside
/// `KEYBIND_SPECS`; the keybind editor appends them after the digital rows.
pub const AXIS_ROW_SPECS: &[AxisRowSpec] = &[
    AxisRowSpec {
        action: "cyclic_pitch_axis",
        get: |settings| settings.pitch_axis,
        set: |settings, binding| settings.pitch_axis = binding,
    },
    AxisRowSpec {
        action: "cyclic_roll_axis",
        get: |settings| settings.roll_axis,
        set: |settings, binding| settings.roll_axis = binding,
    },
    AxisRowSpec {
        action: "pedals_axis",
        get: |settings| settings.yaw_axis,
        set: |settings, binding| settings.yaw_axis = binding,
    },
    AxisRowSpec {
        action: "collective_axis",
        get: |settings| settings.collective_axis,
        set: |settings, binding| settings.collective_axis = binding,
    },
    AxisRowSpec {
        action: "menu_axis",
        get: |settings| settings.menu_axis,
        set: |settings, binding| settings.menu_axis = binding,
    },
];

/// Position-style collective lever sample in oracle 10-bit units, or `None`
/// when no collective axis is configured (or the pad is inactive). Stick
/// axes map −1..1 onto 0..0x3ff with centre at the half-lever position;
/// trigger axes map their natural 0..1 travel onto the full lever range.
/// The configured endpoint margin saturates the outer lever travel exactly
/// to zero/full while preserving centre at half lever.
pub fn gamepad_collective_lever(
    state: &cg_shell::GamepadState,
    settings: &GamepadSettings,
) -> Option<i32> {
    if !state.connected || settings.collective_axis.is_unbound() {
        return None;
    }
    let (axis, raw) = settings.collective_axis.resolve(state, settings.deadzone)?;
    let mut position = if axis.is_trigger() {
        raw.clamp(0.0, 1.0)
    } else {
        ((raw.clamp(-1.0, 1.0) + 1.0) / 2.0).clamp(0.0, 1.0)
    };
    let margin = settings.collective_endpoint_margin.clamp(0.0, 0.45);
    if margin != 0.0 {
        position = ((position - margin) / (1.0 - 2.0 * margin)).clamp(0.0, 1.0);
    }
    if settings.invert_collective {
        position = 1.0 - position;
    }
    Some((position * 1023.0).round() as i32)
}

/// Scale one normalized stick axis (−1..1) into oracle internal-axis units
/// with the configured deadzone. Displacement inside the deadzone is zero;
/// outside it the remaining travel is renormalized linearly so the deadzone
/// edge is exactly zero and full stick travel is exactly ±0x3fc times the
/// sensitivity multiplier, clamped to the byte-level maximum ±0x3fc.
pub fn analog_axis_to_internal(value: f32, deadzone: f32, sensitivity: f32) -> i32 {
    let magnitude = value.abs();
    if magnitude <= deadzone {
        return 0;
    }
    let travel = (magnitude - deadzone) / (1.0 - deadzone);
    let scaled = travel.min(1.0) * sensitivity * ORACLE_INTERNAL_LIMIT as f32;
    let clamped = scaled.min(ORACLE_INTERNAL_LIMIT as f32);
    (clamped * value.signum()) as i32
}

/// Oracle per-axis merge at 004ad4da..004ad4fb: the keyboard integrator
/// value wins whenever nonzero; otherwise the gamepad axis is copied in.
/// They are never summed.
pub fn merge_axis(keyboard: i32, gamepad: i32) -> i32 {
    if keyboard != 0 {
        keyboard
    } else {
        gamepad
    }
}

/// Gamepad analog axes for one tick, in oracle internal-axis units.
/// Default layout: left stick is cyclic (X roll, Y pitch with up =
/// forward/nose-down positive), right stick X is the fantail/pedal axis
/// (right = nose-right positive). Every assignment, sensitivity, and
/// inversion comes from `GamepadSettings`; inversion applies after the
/// semantic axis forms, matching the keyboard path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GamepadAxes {
    pub pitch: i32,
    pub roll: i32,
    pub yaw: i32,
}

pub fn gamepad_axes(
    state: &cg_shell::GamepadState,
    settings: &GamepadSettings,
    keybinds: &Keybinds,
) -> GamepadAxes {
    if !state.connected {
        return GamepadAxes::default();
    }
    let scale = |binding: PadAxisBinding, sensitivity: f32| {
        match binding.resolve(state, settings.deadzone) {
            Some((_axis, value)) => {
                analog_axis_to_internal(value, settings.deadzone, sensitivity)
            }
            None => 0,
        }
    };
    // gilrs stick-up is positive Y, and FlightInput pitch positive is
    // forward/nose-down, so pitch forward maps directly from stick up.
    let mut axes = GamepadAxes {
        pitch: scale(settings.pitch_axis, settings.pitch_sensitivity),
        roll: scale(settings.roll_axis, settings.roll_sensitivity),
        yaw: scale(settings.yaw_axis, settings.yaw_sensitivity),
    };
    if settings.invert_pitch.resolve(keybinds.invert_pitch) {
        axes.pitch = -axes.pitch;
    }
    if settings.invert_roll.resolve(keybinds.invert_roll) {
        axes.roll = -axes.roll;
    }
    if settings.invert_yaw.resolve(keybinds.invert_yaw) {
        axes.yaw = -axes.yaw;
    }
    axes
}

/// Menu-navigation edges synthesized from one sampled gamepad frame.
/// Buttons contribute their press edges; the
/// configured analog axis contributes a direction edge when the quantized
/// travel first crosses the threshold (or reverses), re-arming only after
/// the axis returns inside it - holding the stick never auto-repeats.
#[derive(Debug, Default, Clone, Copy)]
pub struct MenuPadEdges {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub accept: bool,
    pub back: bool,
    /// BAR0 category steps. These never fold into the shared arrow-key
    /// translation; the escape overlay consumes them directly.
    pub tab_left: bool,
    pub tab_right: bool,
}

/// Half-deflection threshold for menu axis navigation. The flight deadzone
/// is tuned for analog control fidelity; menu stepping wants a firmer
/// throw so resting stick drift cannot move the selection.
const MENU_AXIS_THRESHOLD: f32 = 0.5;

/// Hold-to-scroll timing for menu navigation: the first step is immediate,
/// the input then rests quiet for the delay, and further steps repeat at
/// the rate while the input stays held. At 60 Hz this is a 400 ms delay
/// and a step every 133 ms - the keyboard typematic channel produces a
/// comparable cadence through the OS, so pad and keyboard long-list
/// scrolling feel alike.
const MENU_NAV_DELAY_TICKS: u16 = 24;
const MENU_NAV_RATE_TICKS: u16 = 8;

/// Menu-navigation direction indexes in the hold counter table.
const DIR_UP: usize = 0;
const DIR_DOWN: usize = 1;
const DIR_LEFT: usize = 2;
const DIR_RIGHT: usize = 3;
const DIR_TAB_LEFT: usize = 4;
const DIR_TAB_RIGHT: usize = 5;

/// Caller-held menu-navigation state: one hold counter per direction,
/// driving the delay-then-repeat scroll cadence. The pad has no typematic
/// channel of its own, so the repetition is synthesized here from the held
/// level; keyboard navigation repeats through the OS typematic events in
/// the ordinary key stream.
#[derive(Debug, Default, Clone, Copy)]
pub struct MenuPadNav {
    hold: [u16; 6],
}

impl MenuPadNav {
    /// Advance one direction's hold counter and report whether it produces
    /// a navigation step this quantum: immediately on activation, then
    /// every `MENU_NAV_RATE_TICKS` once past `MENU_NAV_DELAY_TICKS`.
    fn step(&mut self, direction: usize, active: bool) -> bool {
        if !active {
            self.hold[direction] = 0;
            return false;
        }
        let held = self.hold[direction];
        self.hold[direction] = held.saturating_add(1);
        held == 0 || (held >= MENU_NAV_DELAY_TICKS && (held - MENU_NAV_DELAY_TICKS) % MENU_NAV_RATE_TICKS == 0)
    }
}

/// Quantize the configured menu axis into the up/down activation pair and
/// edge every direction through the caller's hold-to-scroll state. Button
/// activations come from the unified binding table: whatever gamepad
/// tokens the `menu_*` actions carry are the pad's menu navigation.
pub fn menu_pad_edges(
    state: &cg_shell::GamepadState,
    keybinds: &Keybinds,
    settings: &GamepadSettings,
    nav: &mut MenuPadNav,
) -> MenuPadEdges {
    let mut edges = MenuPadEdges::default();
    if !state.connected {
        *nav = MenuPadNav::default();
        return edges;
    }
    // The menu axis rides the same hold-to-scroll state as the buttons:
    // deflection past the threshold activates up/down exactly like a held
    // D-pad direction. Stick axes report up positive, so +1 is menu-up.
    let mut axis_up = false;
    let mut axis_down = false;
    if let Some((_axis, value)) = settings
        .menu_axis
        .resolve(state, MENU_AXIS_THRESHOLD)
    {
        axis_up = value >= MENU_AXIS_THRESHOLD;
        axis_down = value <= -MENU_AXIS_THRESHOLD;
    }
    let held = state.buttons;
    let events = state.button_events;
    let direction_active = |action: &str| {
        held & action_pad_mask(keybinds, action) != 0
            || action_axis_digital_down(state, keybinds, action)
    };
    edges.up = nav.step(DIR_UP, direction_active("menu_up") || axis_up);
    edges.down = nav.step(DIR_DOWN, direction_active("menu_down") || axis_down);
    edges.left = nav.step(DIR_LEFT, direction_active("menu_left"));
    edges.right = nav.step(DIR_RIGHT, direction_active("menu_right"));
    edges.tab_left = nav.step(DIR_TAB_LEFT, direction_active("menu_tab_left"));
    edges.tab_right = nav.step(DIR_TAB_RIGHT, direction_active("menu_tab_right"));
    // Accept/back are activation inputs, not scroll directions: they fire
    // on the press edge only, with no auto-repeat.
    edges.accept = events & action_pad_mask(keybinds, "menu_accept") != 0;
    edges.back = events & action_pad_mask(keybinds, "menu_back") != 0;
    edges
}

impl MenuPadEdges {
    /// Edges that fold into the shared arrow/Enter/Escape key translation.
    /// The BAR0-only `tab_*` fields are consumed as raw edges instead.
    fn any(self) -> bool {
        self.up || self.down || self.left || self.right || self.accept || self.back
    }

    /// Horizontal edges BAR0 consumes directly: the D-pad value pair plus
    /// the shoulder tab steps. Vertical/accept/back edges already arrive as
    /// ordinary key events, so they never need the raw-edge path.
    pub fn has_horizontal(self) -> bool {
        self.left || self.right || self.tab_left || self.tab_right
    }
}

/// Express menu-navigation pad edges as the same key events the default
/// keyboard `menu_*` bindings produce. This keeps every keybind-driven menu
/// surface on one input path while the pad bindings remain independently
/// configurable through the unified keybind table.
fn push_menu_pad_key_events(events: &mut Vec<Key>, edges: MenuPadEdges, horizontal: bool) {
    if edges.up {
        events.push(Key::ArrowUp);
    }
    if edges.down {
        events.push(Key::ArrowDown);
    }
    if horizontal {
        if edges.left {
            events.push(Key::ArrowLeft);
        }
        if edges.right {
            events.push(Key::ArrowRight);
        }
    }
    if edges.accept {
        events.push(Key::Enter);
    }
    if edges.back {
        events.push(Key::Escape);
    }
}

/// Frontend gamepad translation: while a menu owns the frame, configured pad
/// navigation is folded into the key-event stream. Returns `None` when the
/// pad contributed no edges so idle frames skip the clone.
pub fn menu_gamepad_input(
    input: &InputState,
    keybinds: &Keybinds,
    settings: &GamepadSettings,
    nav: &mut MenuPadNav,
) -> Option<InputState> {
    let edges = menu_pad_edges(&input.gamepad, keybinds, settings, nav);
    if !edges.any() {
        return None;
    }
    let mut events = input.events.clone();
    push_menu_pad_key_events(&mut events, edges, true);
    Some(InputState {
        pressed: input.pressed.clone(),
        events,
        quit: input.quit,
        gamepad: input.gamepad,
        mouse_buttons: input.mouse_buttons,
        mouse_button_events: input.mouse_button_events,
    })
}

/// Mission gamepad menu translation. The configured mission-exit pad edge
/// (Xbox Start by default) is always expressed as Escape so the ordinary
/// BAR0 open/close path consumes it; navigation edges are translated only
/// while the escape overlay is open, leaving those buttons free for flight
/// controls the rest of the time. BAR0's horizontal pad edges are returned
/// untranslated: the overlay needs the D-pad's left/right pair for tab
/// steps on the category bar and option values inside the submenu, plus
/// the shoulder buttons as an additional tab-step shortcut, which the
/// shared arrow-key stream cannot express.
pub fn mission_menu_gamepad_input(
    input: &InputState,
    keybinds: &Keybinds,
    settings: &GamepadSettings,
    nav: &mut MenuPadNav,
    menu_open: bool,
) -> (Option<InputState>, MenuPadEdges) {
    let mut edges = MenuPadEdges::default();
    if !input.gamepad.connected {
        *nav = MenuPadNav::default();
        return (None, edges);
    }
    let mut events: Option<Vec<Key>> = None;
    if input
        .gamepad
        .pressed_edge(action_pad_mask(keybinds, "mission_exit"))
    {
        events
            .get_or_insert_with(|| input.events.clone())
            .push(Key::Escape);
    }
    if menu_open {
        edges = menu_pad_edges(&input.gamepad, keybinds, settings, nav);
        if edges.up || edges.down || edges.accept || edges.back {
            let events = events.get_or_insert_with(|| input.events.clone());
            push_menu_pad_key_events(events, edges, false);
        }
    }
    (
        events.map(|events| InputState {
            pressed: input.pressed.clone(),
            events,
            quit: input.quit,
            gamepad: input.gamepad,
            mouse_buttons: input.mouse_buttons,
            mouse_button_events: input.mouse_button_events,
        }),
        edges,
    )
}

/// Dominant-axis pan direction for the configured menu stick pair, used by
/// the preflight map page where held deflection expresses the same arrow
/// keys the oracle edge strips answer. The stick is the physical pair of
/// `menu_axis` (left stick for `left_*`, right for `right_*`); triggers and
/// `none` disable stick pan just as they disable stick navigation. Both
/// axes threshold at [`MENU_AXIS_THRESHOLD`], and when both qualify the
/// larger raw deflection wins so a diagonal flick picks one direction -
/// the oracle dispatches one pan callback per tick, never a diagonal sum.
/// Stick-up is menu-up, matching `menu_pad_edges`.
pub fn menu_stick_pan_dir(state: &cg_shell::GamepadState, settings: &GamepadSettings) -> (i8, i8) {
    if !state.connected {
        return (0, 0);
    }
    let (x_axis, y_axis) = match settings.menu_axis.resolve(state, MENU_AXIS_THRESHOLD) {
        Some((PadAxis::LeftX, _)) | Some((PadAxis::LeftY, _)) => (PadAxis::LeftX, PadAxis::LeftY),
        Some((PadAxis::RightX, _)) | Some((PadAxis::RightY, _)) => {
            (PadAxis::RightX, PadAxis::RightY)
        }
        _ => return (0, 0),
    };
    let raw_x = x_axis.value(state);
    let raw_y = y_axis.value(state);
    let quantize = |value: f32| {
        if value >= MENU_AXIS_THRESHOLD {
            1
        } else if value <= -MENU_AXIS_THRESHOLD {
            -1
        } else {
            0
        }
    };
    let (dx, dy) = (quantize(raw_x), quantize(raw_y));
    match (dx, dy) {
        (0, 0) => (0, 0),
        (0, _) => (0, dy),
        (_, 0) => (dx, 0),
        _ if raw_x.abs() >= raw_y.abs() => (dx, 0),
        _ => (0, dy),
    }
}

const HELD_MASK: u8 = (1 << 7) - 1;
const HELD_STEP: u8 = 2;
const ORACLE_INTERNAL_LIMIT: i32 = 1_020;
const UPDATER_PERIOD_TICKS: u8 = 2;
const MAPPER_MIN_ELAPSED: i32 = 4;

const FLIGHT_DIRECTIONS: &[&str] = &[
    CYCLIC_FORWARD,
    CYCLIC_AFT,
    CYCLIC_LEFT,
    CYCLIC_RIGHT,
    PEDAL_LEFT,
    PEDAL_RIGHT,
];

fn advance_counter(counter: u8) -> u8 {
    // Byte-exact oracle updater shape: add two and mask to seven bits.
    // Consumption every four ticks in this reconstruction means the mask
    // cannot wrap in normal operation, but the byte behavior is retained.
    counter.wrapping_add(HELD_STEP) & HELD_MASK
}

/// Stateful oracle read-clear keyboard integrator for cyclic and pedals.
/// Internal axes persist between mapper consumptions exactly like the oracle's
/// `DAT_0040d584..58c` mapper state; they are ±0x3fc internal-axis units, not
/// normalized joystick units.
pub struct FlightInputIntegrator {
    // Logical-direction counters, keyed as (action, configured binding). A
    // diagonal key therefore feeds both cyclic axes independently even when
    // the same configured key name appears in both direction actions.
    counters: HashMap<(String, String), u8>,
    updater_phase: u8,
    mapper_elapsed: i32,
    timebase: i64,
    pedal_positive_timestamp: i64,
    pedal_negative_timestamp: i64,
    pitch: i32,
    roll: i32,
    yaw: i32,
}

impl Default for FlightInputIntegrator {
    fn default() -> Self {
        Self {
            counters: HashMap::new(),
            updater_phase: 0,
            mapper_elapsed: 0,
            timebase: 0,
            pedal_positive_timestamp: -120,
            pedal_negative_timestamp: -120,
            pitch: 0,
            roll: 0,
            yaw: 0,
        }
    }
}

impl FlightInputIntegrator {
    fn counter_or(&self, keybinds: &Keybinds, action: &str) -> u8 {
        keybinds.keys(action).iter().fold(0u8, |combined, binding| {
            combined
                | self
                    .counters
                    .get(&(action.to_string(), binding.clone()))
                    .copied()
                    .unwrap_or(0)
        })
    }

    fn clear_direction(&mut self, keybinds: &Keybinds, action: &str) {
        for binding in keybinds.keys(action) {
            self.counters
                .insert((action.to_string(), binding.clone()), 0);
        }
    }

    fn consume_direction(
        &mut self,
        keybinds: &Keybinds,
        positive_action: &str,
        negative_action: &str,
        elapsed: i32,
    ) -> i32 {
        let positive = self.counter_or(keybinds, positive_action);
        if positive != 0 {
            self.clear_direction(keybinds, positive_action);
            return (((positive as i32) << 10) / elapsed).min(ORACLE_INTERNAL_LIMIT);
        }
        let negative = self.counter_or(keybinds, negative_action);
        self.clear_direction(keybinds, negative_action);
        if negative != 0 {
            -(((negative as i32) << 10) / elapsed).min(ORACLE_INTERNAL_LIMIT)
        } else {
            0
        }
    }

    /// Fantail counter scaling. Unlike cyclic, each pedal side has a small-
    /// input timestamp: when its ORed held-time counter is below the mapper
    /// elapsed interval, that timestamp is refreshed; for the following
    /// `0x78` timebase units the side shifts by 9 instead of 10. Positive
    /// and negative timestamps are independent in the oracle.
    fn pedal_counter_value(&mut self, positive_side: bool, counter: u8, elapsed: i32) -> i32 {
        let timestamp = if positive_side {
            &mut self.pedal_positive_timestamp
        } else {
            &mut self.pedal_negative_timestamp
        };
        if i32::from(counter) < elapsed {
            *timestamp = self.timebase;
        }
        let shift = if self.timebase.wrapping_sub(*timestamp) < 120 {
            9
        } else {
            10
        };
        (((counter as i32) << shift) / elapsed).min(ORACLE_INTERNAL_LIMIT)
    }

    fn consume_pedals(&mut self, keybinds: &Keybinds, elapsed: i32) -> i32 {
        let positive = self.counter_or(keybinds, PEDAL_RIGHT);
        if positive != 0 {
            self.clear_direction(keybinds, PEDAL_RIGHT);
            return self.pedal_counter_value(true, positive, elapsed);
        }
        let negative = self.counter_or(keybinds, PEDAL_LEFT);
        self.clear_direction(keybinds, PEDAL_LEFT);
        if negative != 0 {
            -self.pedal_counter_value(false, negative, elapsed)
        } else {
            0
        }
    }

    /// Advance the deterministic updater/mapper reconstruction by one 60 Hz
    /// simulation tick and return semantic flight axes in oracle internal-axis
    /// magnitude units. Configured inversion is applied after the semantic
    /// axis has been formed and before cg-core converts it to control bytes.
    pub fn update(&mut self, input: &InputState, keybinds: &Keybinds) -> FlightInput {
        // Track every configured binding, including bindings not currently
        // pressed, so release/residual consumption is deterministic.
        for action in FLIGHT_DIRECTIONS {
            for binding in keybinds.keys(action) {
                self.counters
                    .entry(((*action).to_string(), binding.clone()))
                    .or_insert(0);
            }
        }

        let updater_due = self.updater_phase == 0;
        self.updater_phase = (self.updater_phase + 1) % UPDATER_PERIOD_TICKS;
        for action in FLIGHT_DIRECTIONS {
            for binding in keybinds.keys(action) {
                let active = binding_down(input, binding);
                let counter = self
                    .counters
                    .entry(((*action).to_string(), binding.clone()))
                    .or_insert(0);
                if active {
                    if updater_due {
                        *counter = advance_counter(*counter);
                    }
                } else {
                    // Release resets the held-time counter immediately (the
                    // spec's marked reconstruction) rather than leaving
                    // residue for the next read-clear pass. The reset runs
                    // every tick, not only on updater steps, so the very
                    // first mapper consumption after release always sees a
                    // zero counter for the released key.
                    *counter = 0;
                }
            }
        }

        self.mapper_elapsed += 1;
        self.timebase = self.timebase.wrapping_add(1);
        if self.mapper_elapsed >= MAPPER_MIN_ELAPSED {
            let elapsed = std::mem::replace(&mut self.mapper_elapsed, 0);
            self.roll = self.consume_direction(keybinds, CYCLIC_RIGHT, CYCLIC_LEFT, elapsed);
            self.pitch = self.consume_direction(keybinds, CYCLIC_FORWARD, CYCLIC_AFT, elapsed);
            self.yaw = self.consume_pedals(keybinds, elapsed);
        }

        let pitch = if keybinds.invert_pitch {
            -self.pitch
        } else {
            self.pitch
        };
        let roll = if keybinds.invert_roll {
            -self.roll
        } else {
            self.roll
        };
        let yaw = if keybinds.invert_yaw {
            -self.yaw
        } else {
            self.yaw
        };
        FlightInput {
            pitch,
            roll,
            yaw,
            collective: 0,
            right_shift: false,
        }
    }
}

/// Sample the ground-vehicle driving controls (player-ground-vehicles spec
/// §2.1/§3). Unlike the helicopter cyclic integrator there is no oracle
/// keyboard behavior to reproduce - the oracle never had player-driven
/// vehicles - so these are direct arcade readings in oracle internal-axis
/// magnitude units (±1020): a held direction is full deflection, opposed
/// directions cancel, and keyboard wins over the gamepad exactly like the
/// flight-axis merge. Left stick drives throttle/steering and right-stick X
/// slews the turret; turret pitch and the brake/recenter levels are
/// keyboard-only in this pass.
pub fn ground_control_input(
    input: &InputState,
    keybinds: &Keybinds,
    gamepad_settings: &GamepadSettings,
) -> cg_core::GroundControlInput {
    let direction = |positive: &str, negative: &str| -> i32 {
        let positive_down = action_down(input, keybinds, positive);
        let negative_down = action_down(input, keybinds, negative);
        match (positive_down, negative_down) {
            (true, false) => ORACLE_INTERNAL_LIMIT,
            (false, true) => -ORACLE_INTERNAL_LIMIT,
            _ => 0,
        }
    };
    let mut throttle = direction(cg_core::VEHICLE_FORWARD, cg_core::VEHICLE_REVERSE);
    let mut steering = direction(cg_core::VEHICLE_STEER_RIGHT, cg_core::VEHICLE_STEER_LEFT);
    let mut turret_yaw = direction(cg_core::TURRET_RIGHT, cg_core::TURRET_LEFT);
    // The barrel pitch lane binds both the dedicated turret keys and the
    // helicopter collective actions: the collective has no meaning on a
    // ground platform, so its physical controls (keys or lever axis) are
    // the natural elevation input by default.
    let mut turret_pitch = direction(cg_core::TURRET_UP, cg_core::TURRET_DOWN);
    let collective_pitch = direction("collective_up", "collective_down");
    if turret_pitch == 0 {
        turret_pitch = collective_pitch;
    }
    if input.gamepad.connected {
        let axes = gamepad_axes(&input.gamepad, gamepad_settings, keybinds);
        // gilrs stick-up is positive pitch travel (see gamepad_axes) and
        // positive throttle is forward motion, so the lanes share sign.
        throttle = merge_axis(throttle, axes.pitch);
        steering = merge_axis(steering, axes.roll);
        // The tail-yaw axis is positive in the helicopter nose-right
        // convention; hull-relative turret yaw counts the opposite way,
        // so an unflipped merge turns the turret against the stick.
        turret_yaw = merge_axis(turret_yaw, -axes.yaw);
        // Position-style collective lever: deflection from the half-lever
        // centre is the elevation rate. A self-centering stick assigned as
        // the collective therefore slews the barrel naturally; a true
        // lever parks at centre for zero rate.
        if turret_pitch == 0 {
            if let Some(lever) = gamepad_collective_lever(&input.gamepad, gamepad_settings) {
                let deflection = lever - 512;
                turret_pitch = (deflection * 2).clamp(-ORACLE_INTERNAL_LIMIT, ORACLE_INTERNAL_LIMIT);
            }
        }
    }
    cg_core::GroundControlInput {
        throttle,
        steering,
        turret_yaw,
        turret_pitch,
        brake: action_down(input, keybinds, cg_core::VEHICLE_BRAKE),
        recenter_turret: action_down(input, keybinds, cg_core::TURRET_RECENTER),
    }
}

/// The standard-gamepad tuning layout: stick axes on the left stick and
/// right-stick X. Behavioral tests wire the layout explicitly so they do
/// not implicitly depend on the compiled defaults.
#[cfg(test)]
pub(crate) fn stock_gamepad_settings() -> GamepadSettings {
    GamepadSettings {
        pitch_axis: PadAxisBinding::single(PadAxis::LeftY),
        roll_axis: PadAxisBinding::single(PadAxis::LeftX),
        yaw_axis: PadAxisBinding::single(PadAxis::RightX),
        menu_axis: PadAxisBinding::single(PadAxis::LeftY),
        ..GamepadSettings::default()
    }
}

/// A standard-gamepad button layout as unified action bindings, expressed
/// as `gamepad:` tokens appended to the oracle keyboard defaults.
/// Behavioral tests wire the layout explicitly - independent of the
/// compiled default layout - wherever the pre-unification suite wired
/// `button_*` masks.
#[cfg(test)]
pub(crate) fn stock_unified_keybinds() -> Keybinds {
    let mut keybinds = Keybinds::defaults();
    for (action, pads) in [
        ("fire", "gamepad:right_trigger,gamepad:south"),
        ("target_cycle", "gamepad:west"),
        ("target_break", "gamepad:east"),
        ("target_mode_toggle", "gamepad:dpad_left"),
        ("weapon_cycle_next", "gamepad:north"),
        ("weapon_cycle_previous", "gamepad:back"),
        ("collective_momentary_up", "gamepad:dpad_up"),
        ("collective_momentary_down", "gamepad:dpad_down"),
        ("view_cycle_next", "gamepad:right_bumper"),
        ("view_cycle_previous", "gamepad:left_bumper"),
        ("mission_exit", "gamepad:start"),
        ("sim_pause", "gamepad:back"),
        ("mission_end", "gamepad:south"),
        ("debrief_restart", "gamepad:south"),
        ("debrief_exit", "gamepad:east"),
        ("mp_respawn", "gamepad:south"),
        ("menu_up", "gamepad:dpad_up"),
        ("menu_down", "gamepad:dpad_down"),
        ("menu_left", "gamepad:dpad_left"),
        ("menu_right", "gamepad:dpad_right"),
        ("menu_accept", "gamepad:south"),
        ("menu_back", "gamepad:east"),
        ("menu_tab_left", "gamepad:left_bumper"),
        ("menu_tab_right", "gamepad:right_bumper"),
    ] {
        let mut keys: Vec<String> = keybinds.keys(action).to_vec();
        keys.extend(pads.split(',').map(str::to_string));
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        keybinds.set_keys(action, &refs);
    }
    keybinds
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_core::{Config, MENU_ACCEPT};

    fn pressed(keys: &[Key]) -> InputState {
        InputState {
            pressed: keys.to_vec(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    fn edge(keys: &[Key], events: &[Key]) -> InputState {
        InputState {
            pressed: keys.to_vec(),
            events: events.to_vec(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    fn run_ticks(
        integrator: &mut FlightInputIntegrator,
        input: &InputState,
        keybinds: &Keybinds,
        ticks: usize,
    ) -> FlightInput {
        let mut axes = FlightInput::default();
        for _ in 0..ticks {
            axes = integrator.update(input, keybinds);
        }
        axes
    }

    #[test]
    fn hit_rect_matches_oracle_inclusive_end_containment() {
        let rect = HitRect::new(10, 20, 30, 40);
        assert!(rect.contains(10, 20));
        assert!(rect.contains(30, 40));
        assert!(rect.contains(20, 30));
        assert!(!rect.contains(9, 20));
        assert!(!rect.contains(31, 40));
        assert!(!rect.contains(20, 19));
    }

    #[test]
    fn click_edge_requires_a_fresh_press_inside_the_rect() {
        let rect = HitRect::new(10, 10, 20, 20);
        let click = cg_shell::MouseState {
            position: Some((15, 15)),
            buttons: cg_shell::mouse_button::LEFT,
            press_edges: cg_shell::mouse_button::LEFT,
            release_edges: 0,
            wheel: (0, 0),
        };
        assert!(rect.click_edge(&click, cg_shell::mouse_button::LEFT));
        // Held without a new press edge is not a fresh click.
        let held = cg_shell::MouseState {
            press_edges: 0,
            ..click
        };
        assert!(!rect.click_edge(&held, cg_shell::mouse_button::LEFT));
        // A press outside the rectangle hits nothing.
        let outside = cg_shell::MouseState {
            position: Some((5, 15)),
            ..click
        };
        assert!(!outside.inside(10, 10, 20, 20));
        assert!(!rect.click_edge(&outside, cg_shell::mouse_button::LEFT));
        // A cursor in the letterbox border carries no position.
        let letterboxed = cg_shell::MouseState {
            position: None,
            ..click
        };
        assert!(!rect.click_edge(&letterboxed, cg_shell::mouse_button::LEFT));
    }

    #[test]
    fn parser_accepts_human_names_winit_names_and_chords() {
        assert_eq!(parse_key("A"), Some(Key::KeyA));
        assert_eq!(parse_key("KeyA"), Some(Key::KeyA));
        assert_eq!(parse_key("down"), Some(Key::ArrowDown));
        assert_eq!(parse_key("Arrow Down"), Some(Key::ArrowDown));
        assert_eq!(parse_key("5"), Some(Key::Digit5));
        assert_eq!(parse_key("Numpad Decimal"), Some(Key::NumpadDecimal));
        let chord = parse_chord("Alt+E").expect("chord");
        assert_eq!(chord.key, Key::KeyE);
        let input = pressed(&[Key::AltLeft, Key::KeyE]);
        assert!(chord.down(&input));
        assert!(!chord.down(&pressed(&[Key::KeyE])));
    }

    #[test]
    fn capture_generated_key_names_round_trip_through_parser() {
        for (key, expected) in [
            (Key::KeyA, "A"),
            (Key::Digit7, "7"),
            (Key::ArrowUp, "Up"),
            (Key::Numpad2, "Numpad2"),
        ] {
            let rendered = config_key_name(key);
            assert_eq!(rendered, expected);
            assert_eq!(parse_key(&rendered), Some(key));
        }
    }

    #[test]
    fn capture_chord_emits_config_spelling_for_plain_keys_and_modifier_chords() {
        let plain = edge(&[Key::KeyE], &[Key::KeyE]);
        assert_eq!(capture_chord(&plain, Key::KeyE).as_deref(), Some("E"));
        let chord = edge(&[Key::AltLeft, Key::KeyE], &[Key::KeyE]);
        assert_eq!(capture_chord(&chord, Key::KeyE).as_deref(), Some("Alt+E"));
        assert_eq!(capture_chord(&chord, Key::AltLeft), None);
    }

    #[test]
    fn action_event_count_preserves_typematic_repeat_events() {
        let keybinds = Keybinds::defaults();
        let input = edge(&[Key::Space], &[Key::Space, Key::Space]);
        assert_eq!(action_event_count(&input, &keybinds, cg_core::FIRE), 2);
        assert!(action_edge(&input, &keybinds, cg_core::FIRE));
        let neutral = edge(&[], &[Key::KeyX]);
        assert_eq!(action_event_count(&neutral, &keybinds, cg_core::FIRE), 0);
    }

    #[test]
    fn camera_modes_are_configurable_without_function_keys() {
        let mut keybinds = Keybinds::defaults();
        keybinds.set_keys("camera_mode_5", &["Y"]);
        keybinds.set_keys("camera_mode_21", &["Ctrl+Y"]);
        let input = edge(&[Key::KeyY], &[Key::KeyY]);
        assert_eq!(camera_mode_event(&input, &keybinds), Some(5));
        let input = edge(&[Key::ControlLeft, Key::KeyY], &[Key::KeyY]);
        assert_eq!(camera_mode_event(&input, &keybinds), Some(0x15));
    }

    #[test]
    fn zoom_and_freelook_use_configured_actions() {
        let mut keybinds = Keybinds::defaults();
        keybinds.set_keys("optical_zoom_in", &["I"]);
        keybinds.set_keys("optical_zoom_out", &["O"]);
        keybinds.set_keys("zoom_fine", &["P"]);
        keybinds.set_keys("freelook_left", &["J"]);
        keybinds.set_keys("freelook_recenter", &["K"]);
        let input = pressed(&[Key::KeyI, Key::KeyP, Key::KeyJ, Key::KeyK]);
        assert_eq!(optical_zoom_input(&input, &keybinds), (true, false, true));
        assert_eq!(
            freelook_input(&input, &keybinds),
            (true, false, false, false, true)
        );
        let input = pressed(&[Key::KeyO]);
        assert_eq!(optical_zoom_input(&input, &keybinds), (false, true, false));
    }

    #[test]
    fn continuous_input_reaches_full_deflection_in_first_read_clear_window() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let down = pressed(&[Key::ArrowDown]);
        assert_eq!(integrator.update(&down, &keybinds).pitch, 0);
        assert_eq!(integrator.update(&down, &keybinds).pitch, 0);
        assert_eq!(integrator.update(&down, &keybinds).pitch, 0);
        assert_eq!(
            integrator.update(&down, &keybinds).pitch,
            -ORACLE_INTERNAL_LIMIT
        );
    }

    #[test]
    fn mid_window_press_can_produce_half_scale_first_sample() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let neutral = pressed(&[]);
        let down = pressed(&[Key::ArrowDown]);
        integrator.update(&neutral, &keybinds);
        integrator.update(&down, &keybinds);
        integrator.update(&down, &keybinds);
        // Only one 33 ms updater step was visible in this four-tick mapper
        // window: (2 << 10) / 4 = 512 internal units.
        assert_eq!(integrator.update(&down, &keybinds).pitch, -512);
    }

    #[test]
    fn release_residual_clears_on_next_mapper_consumption() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let down = pressed(&[Key::ArrowDown]);
        let neutral = pressed(&[]);
        run_ticks(&mut integrator, &down, &keybinds, 4);
        // The previous internal axis persists until the mapper's next
        // read-clear pass; there is no exponential return-to-center decay.
        assert_eq!(
            integrator.update(&neutral, &keybinds).pitch,
            -ORACLE_INTERNAL_LIMIT
        );
        assert_eq!(
            integrator.update(&neutral, &keybinds).pitch,
            -ORACLE_INTERNAL_LIMIT
        );
        assert_eq!(
            integrator.update(&neutral, &keybinds).pitch,
            -ORACLE_INTERNAL_LIMIT
        );
        assert_eq!(integrator.update(&neutral, &keybinds).pitch, 0);
    }

    #[test]
    fn release_never_reemits_input_regardless_of_hold_phase() {
        // Brute-force every hold length across the updater/mapper phase
        // space: once the key is released, the axis must reach zero at the
        // first consumption (at most MAPPER_MIN_ELAPSED ticks later) and
        // must never emit input of either sign again. Before the reset-on-
        // release reconstruction, held-time residue survived the physical
        // release and re-emitted up to full-scale input for whole windows.
        let keybinds = Keybinds::defaults();
        for hold_ticks in 1..16usize {
            let mut integrator = FlightInputIntegrator::default();
            let down = pressed(&[Key::ArrowRight]);
            let neutral = pressed(&[]);
            for _ in 0..hold_ticks {
                integrator.update(&down, &keybinds);
            }
            // The internal axis is allowed to persist unchanged until the
            // mapper's next read-clear pass - but no longer than that.
            let mut zero_at = None;
            for tick_after_release in 1..=8usize {
                let axes = integrator.update(&neutral, &keybinds);
                if axes.roll == 0 && zero_at.is_none() {
                    zero_at = Some(tick_after_release);
                }
                if let Some(first_zero) = zero_at {
                    assert_eq!(
                        axes.roll, 0,
                        "hold {hold_ticks}: axis re-emitted {} ticks after release \
                         (first zeroed at {first_zero})",
                        tick_after_release
                    );
                }
            }
            assert!(
                zero_at.is_some_and(|t| t <= 4),
                "hold {hold_ticks}: axis failed to re-center within one consumption window"
            );
        }
    }

    #[test]
    fn released_opposing_direction_leaves_no_phantom_residue() {
        // Hold the positive direction, tap the negative direction once,
        // then release everything. Positive dominance suppresses the
        // negative read-clear while positive input is present; with
        // reset-on-release the tapped negative counter cannot survive its
        // physical release to surface as phantom opposite input later.
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let right = pressed(&[Key::ArrowRight]);
        let both = pressed(&[Key::ArrowRight, Key::ArrowLeft]);
        let neutral = pressed(&[]);
        run_ticks(&mut integrator, &right, &keybinds, 4);
        // One-tick negative tap overlaid on the held positive key.
        integrator.update(&both, &keybinds);
        run_ticks(&mut integrator, &right, &keybinds, 6);
        run_ticks(&mut integrator, &neutral, &keybinds, 4);
        for _ in 0..8 {
            let axes = integrator.update(&neutral, &keybinds);
            assert_eq!(axes.roll, 0, "phantom opposing-direction residue");
        }
    }

    #[test]
    fn positive_direction_dominates_and_negative_counter_remains_pending() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let both = pressed(&[Key::ArrowDown, Key::ArrowUp]);
        assert_eq!(
            run_ticks(&mut integrator, &both, &keybinds, 4).pitch,
            ORACLE_INTERNAL_LIMIT
        );
        let back_only = pressed(&[Key::ArrowUp]);
        assert_eq!(
            run_ticks(&mut integrator, &back_only, &keybinds, 4).pitch,
            ORACLE_INTERNAL_LIMIT
        );
    }

    #[test]
    fn diagonal_numpad_binding_feeds_both_cyclic_axes_through_config_data() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let axes = run_ticks(&mut integrator, &pressed(&[Key::Numpad3]), &keybinds, 4);
        assert_eq!(axes.pitch, -ORACLE_INTERNAL_LIMIT);
        assert_eq!(axes.roll, ORACLE_INTERNAL_LIMIT);
        assert_eq!(axes.yaw, 0);
    }

    #[test]
    fn released_right_cyclic_zeroes_byte0_end_to_end_and_attitude_recovers() {
        // End-to-end input integrator → oracle control byte → assist mapper →
        // caseD dynamics trace for the release complaint. Right cyclic is
        // held for 60 ticks, then physically released for 60 more.
        use cg_core::helicopter_dynamics::{
            integrate_airframe, oracle_axis_control_byte, process_controls, HelicopterDynamics,
            RawControlInput,
        };
        use cg_core::object::{Behavior, Object};
        use cg_core::{FlightModel, PilotAssists, SinTable};

        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let right = pressed(&[Key::ArrowRight]);
        let neutral = pressed(&[]);
        let table = SinTable::new();
        let mut obj = Object {
            generation: 0,
            alive: true,
            behavior: Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: 0x80000 * 80,
            flags: 0x20,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0,
            vz: 0x9000,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: HelicopterDynamics::default(),
        };
        let mut st = HelicopterDynamics::default();
        st.rotor_rail = 0x4000_0000;
        st.rotor_out = 0x4000_0000;
        let assists = PilotAssists::oracle();
        let mut release_roll = None;
        let mut final_byte0 = 1;
        let mut first_zero_tick = None;
        for tick in 0..120i64 {
            let input_state = if tick < 60 { &right } else { &neutral };
            let axes = integrator.update(input_state, &keybinds);
            let raw = RawControlInput {
                roll_cyclic: oracle_axis_control_byte(axes.roll),
                pitch_cyclic: oracle_axis_control_byte(axes.pitch),
                pedal: oracle_axis_control_byte(axes.yaw),
                collective: 0x80,
                right_shift_held: false,
                altitude_lock: false,
            };
            let ctrl = process_controls(raw, FlightModel::Easy, &assists, st.stress);
            if tick >= 60 && ctrl.roll_cyclic == 0 && first_zero_tick.is_none() {
                first_zero_tick = Some(tick);
                release_roll = Some(obj.roll as i32);
            }
            final_byte0 = ctrl.roll_cyclic;
            integrate_airframe(
                &mut obj,
                &mut st,
                &ctrl,
                tick,
                0,
                true,
                |a| table.sin(a),
                |a| table.cos(a),
            );
            if tick % 10 == 0 || (58..65).contains(&tick) {
                eprintln!(
                    "e2e-release t={:3} axis={:5} byte0={:4} R={:#010x} W={:#010x} Y={:#010x}",
                    tick, axes.roll, ctrl.roll_cyclic, obj.roll as i32, st.yaw_rate, obj.yaw
                );
            }
        }
        assert!(
            first_zero_tick.is_some_and(|t| t <= 64),
            "byte0 must reach zero within one read-clear window after release: {first_zero_tick:?}"
        );
        assert_eq!(final_byte0, 0, "control byte0 remains centred");
        let release_roll = release_roll.expect("byte0 zeroed after release");
        assert!(
            (obj.roll as i32).abs() < release_roll.abs(),
            "attitude spring must reduce bank after byte0 centres: release={release_roll:#x} final={:#x}",
            obj.roll as i32
        );
    }

    #[test]
    fn oracle_fantail_sign_a_is_negative_nose_left_and_s_positive_nose_right() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        assert_eq!(
            run_ticks(&mut integrator, &pressed(&[Key::KeyA]), &keybinds, 4).yaw,
            -ORACLE_INTERNAL_LIMIT,
            "scan 0x1e/A is nose-left, negative oracle pedal units"
        );
        let mut integrator = FlightInputIntegrator::default();
        assert_eq!(
            run_ticks(&mut integrator, &pressed(&[Key::KeyS]), &keybinds, 4).yaw,
            ORACLE_INTERNAL_LIMIT,
            "scan 0x1f/S is nose-right, positive oracle pedal units"
        );
    }

    #[test]
    fn axis_inversion_reverses_completed_semantic_axis() {
        let mut keybinds = Keybinds::defaults();
        keybinds.invert_pitch = true;
        keybinds.invert_yaw = true;
        let mut integrator = FlightInputIntegrator::default();
        let axes = run_ticks(
            &mut integrator,
            &pressed(&[Key::ArrowDown, Key::KeyA]),
            &keybinds,
            4,
        );
        assert_eq!(axes.pitch, ORACLE_INTERNAL_LIMIT);
        assert_eq!(axes.yaw, ORACLE_INTERNAL_LIMIT);
    }

    #[test]
    fn oracle_physical_keys_are_not_immutable_when_user_rebinds() {
        // User-driven remapping is absolute: because the pedal actions are
        // explicitly unbound here, A can become pure cyclic-left. This is the
        // inverse of the old auxiliary/immutable-oracle-key behavior.
        let mut keybinds = Keybinds::defaults();
        keybinds.set_keys(PEDAL_LEFT, &[]);
        keybinds.set_keys(PEDAL_RIGHT, &[]);
        keybinds.set_keys(CYCLIC_LEFT, &["A"]);
        keybinds.set_keys(CYCLIC_RIGHT, &[]);
        let mut integrator = FlightInputIntegrator::default();
        let axes = run_ticks(&mut integrator, &pressed(&[Key::KeyA]), &keybinds, 4);
        assert_eq!(axes.roll, -ORACLE_INTERNAL_LIMIT);
        assert_eq!(axes.yaw, 0);
    }

    #[test]
    fn collective_detents_are_configurable_and_byte_exact() {
        let mut keybinds = Keybinds::defaults();
        keybinds.set_keys("collective_preset_70", &["Y"]);
        let input = edge(&[Key::KeyY], &[Key::KeyY]);
        assert_eq!(
            collective_detent_event(&input, &keybinds, Key::KeyY),
            Some(0x2cc)
        );
        let input = edge(&[Key::Digit5], &[Key::Digit5]);
        assert_eq!(
            collective_detent_event(&input, &keybinds, Key::Digit5),
            Some(0x1ff)
        );
    }

    #[test]
    fn every_config_action_round_trips_through_the_binding_table() {
        let mut text = String::new();
        for spec in cg_core::config::KEYBIND_SPECS {
            text.push_str(&format!("[{}]\n{} = Y\n", spec.section, spec.action));
        }
        let config = Config::parse(&text);
        let keybinds = Keybinds::from_config(Some(&config));
        for action in Keybinds::action_names() {
            assert_eq!(keybinds.keys(action), &["Y".to_string()], "{action}");
        }
        assert!(keybinds.keys(MENU_ACCEPT).len() == 1);
    }

    #[test]
    fn example_config_covers_every_bindable_action_exactly_once() {
        let text = include_str!("../../../comanche.cfg.example");
        let config = Config::parse(text);
        for spec in cg_core::config::KEYBIND_SPECS {
            assert!(
                config.get(spec.section, spec.action).is_some(),
                "[{}] {} missing from shipped config",
                spec.section,
                spec.action
            );
        }
    }

    #[test]
    fn small_pedal_input_uses_shift9_hysteresis_window() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let neutral = pressed(&[]);
        let pedal = pressed(&[Key::KeyS]);
        integrator.update(&neutral, &keybinds);
        integrator.update(&pedal, &keybinds);
        integrator.update(&pedal, &keybinds);
        // One updater step in a four-unit mapper window: cyclic scaling would
        // be (2<<10)/4=512, but the small-input pedal timestamp selects shift9.
        assert_eq!(integrator.update(&pedal, &keybinds).yaw, 256);
        // The hysteresis persists beyond the first consumption even when the
        // next held counter is no longer below the elapsed interval.
        let axes = run_ticks(&mut integrator, &pedal, &keybinds, 4);
        assert_eq!(axes.yaw, 512);
    }

    #[test]
    fn pedal_hysteresis_timestamps_are_independent_per_side() {
        let keybinds = Keybinds::defaults();
        let mut integrator = FlightInputIntegrator::default();
        let neutral = pressed(&[]);
        let right = pressed(&[Key::KeyS]);
        integrator.update(&neutral, &keybinds);
        integrator.update(&right, &keybinds);
        integrator.update(&right, &keybinds);
        assert_eq!(integrator.update(&right, &keybinds).yaw, 256);
        // Opposite-direction input has not had a small-input timestamp; a
        // full-strength four-unit counter uses the ordinary shift10 path.
        let left = pressed(&[Key::KeyA]);
        assert_eq!(
            run_ticks(&mut integrator, &left, &keybinds, 4).yaw,
            -ORACLE_INTERNAL_LIMIT
        );
    }

    #[test]
    fn weapon_cycle_skips_unavailable_slots_and_preserves_oracle_asymmetry() {
        let stores = WeaponStores {
            cannon: 1,
            rockets: 0,
            stingers: 0,
            hellfires: 0,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            coax: 0,
        };
        assert_eq!(
            oracle_weapon_cycle_candidate(WeaponSlot::Cannon, 1, &stores),
            Some(WeaponSlot::Cannon)
        );
        assert_eq!(
            oracle_weapon_cycle_candidate(WeaponSlot::Cannon, -1, &stores),
            None
        );

        let mixed = WeaponStores {
            rockets: 2,
            hellfires: 4,
            ..stores
        };
        assert_eq!(
            oracle_weapon_cycle_candidate(WeaponSlot::Cannon, 1, &mixed),
            Some(WeaponSlot::Rockets)
        );
        assert_eq!(
            oracle_weapon_cycle_candidate(WeaponSlot::Cannon, -1, &mixed),
            Some(WeaponSlot::Hellfires)
        );
        assert!(weapon_available(&mixed, WeaponSlot::Hellfires));
        assert!(!weapon_available(&mixed, WeaponSlot::Stingers));
    }

    #[test]
    fn chained_weapon_cycles_produce_distinct_slots_when_latchfed() {
        // The cycle base is the last packed selection latch, so
        // each successive press must chain off the previous press's result.
        // This mirrors the multiplayer input-path contract: feeding the
        // candidate back as the next base must walk distinct valid slots
        // rather than recomputing the same neighbor of a frozen base.
        let stores = WeaponStores {
            cannon: 1,
            rockets: 2,
            stingers: 0,
            hellfires: 4,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            coax: 0,
        };
        let mut base = WeaponSlot::Cannon;
        let mut chain = vec![base];
        for _ in 0..3 {
            let next = oracle_weapon_cycle_candidate(base, 1, &stores).expect("cycle target");
            assert!(weapon_available(&stores, next), "chained press selected an unavailable slot");
            assert_ne!(next, base, "chained press failed to advance the selection");
            chain.push(next);
            base = next;
        }
        assert_eq!(chain.len(), 4);
        for pair in chain.windows(2) {
            assert_ne!(pair[0], pair[1], "successive chained presses must move: {chain:?}");
        }
        assert!(
            chain[1] != chain[2] && chain[2] != chain[3] && chain[1] != chain[3],
            "chained presses must reach distinct slots rather than oscillating: {chain:?}"
        );
        // Backward chaining reverses the walk exactly: availability is static
        // mission loadout, so the inverse search retraces the forward chain.
        for expected in chain[..3].iter().rev() {
            let prev = oracle_weapon_cycle_candidate(base, -1, &stores).expect("reverse target");
            assert_eq!(&prev, expected, "reverse chain must retrace the forward walk");
            base = prev;
        }
    }

    #[test]
    fn either_shift_feeds_oracle_normalized_shift_binding() {
        let keybinds = Keybinds::defaults();
        assert!(action_down_oracle_shift_normalized(
            &pressed(&[Key::ShiftLeft]),
            &keybinds,
            "zoom_fine"
        ));
        assert!(action_down_oracle_shift_normalized(
            &pressed(&[Key::ShiftRight]),
            &keybinds,
            "zoom_fine"
        ));
        assert!(!action_down_oracle_shift_normalized(
            &pressed(&[]),
            &keybinds,
            "zoom_fine"
        ));
    }

    #[test]
    fn altitude_modal_edits_caps_cancels_and_commits_oracle_parameter() {
        let mut modal = AltitudeEntryModal::default();
        for key in [
            Key::Digit1,
            Key::Digit2,
            Key::Digit3,
            Key::Digit4,
            Key::Digit5,
        ] {
            assert_eq!(modal.handle_key(key), AltitudeEntryResult::Open);
        }
        assert_eq!(
            modal.digits(),
            "1234",
            "fifth digit is rejected by the four-digit cap"
        );
        assert_eq!(modal.handle_key(Key::Backspace), AltitudeEntryResult::Open);
        assert_eq!(modal.digits(), "123");
        assert_eq!(
            modal.handle_key(Key::Enter),
            AltitudeEntryResult::Commit(123)
        );
        assert_eq!(altitude_command_parameter(123), (123 + 8) * 87_381);

        let mut modal = AltitudeEntryModal::default();
        modal.handle_key(Key::Digit9);
        assert_eq!(
            modal.handle_key(Key::Escape),
            AltitudeEntryResult::Cancelled
        );
    }

    #[test]
    fn axis_digital_tokens_parse_evaluate_and_roundtrip() {
        // Signed halves, bare either-direction forms, and raw axes all
        // parse into the axis-digital variant.
        assert_eq!(
            parse_binding_input("gamepad:left_y+"),
            Some(BindingInput::PadAxisDigital {
                axis: PadAxis::LeftY,
                sign: AxisDigitalSign::Positive,
            })
        );
        assert_eq!(
            parse_binding_input("gamepad:right_x-"),
            Some(BindingInput::PadAxisDigital {
                axis: PadAxis::RightX,
                sign: AxisDigitalSign::Negative,
            })
        );
        assert_eq!(
            parse_binding_input("sdl:a3-"),
            Some(BindingInput::PadAxisDigital {
                axis: PadAxis::Raw(3),
                sign: AxisDigitalSign::Negative,
            })
        );
        assert_eq!(
            parse_binding_input("sdl:a0"),
            Some(BindingInput::PadAxisDigital {
                axis: PadAxis::Raw(0),
                sign: AxisDigitalSign::Either,
            })
        );
        // Triggers stay ordinary pad buttons, and canonical capture text
        // parses back to the same token.
        assert!(matches!(
            parse_binding_input("gamepad:right_trigger"),
            Some(BindingInput::Pad(_))
        ));
        for token in ["gamepad:left_y+", "gamepad:left_x-", "sdl:a2+", "sdl:a5-"] {
            let Some(BindingInput::PadAxisDigital { axis, sign }) = parse_binding_input(token)
            else {
                panic!("{token} must parse as an axis digital");
            };
            let positive = sign != AxisDigitalSign::Negative;
            let canonical = canonical_axis_digital_token(axis, positive).unwrap();
            assert_eq!(
                parse_binding_input(&canonical),
                parse_binding_input(token),
                "{token} round-trips through {canonical}"
            );
        }
        // Evaluation rides the shell's quantized digital levels, so held
        // and edge state behave exactly like buttons.
        let input = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                axis_digital: 1 << 2, // left_y positive
                axis_digital_events: 1 << 2,
                raw_axis_digital: 1 << (2 * 3 + 1), // raw a3 negative
                raw_axis_digital_events: 1 << (2 * 3 + 1),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(binding_down(&input, "gamepad:left_y+"));
        assert!(binding_edge(&input, "gamepad:left_y+"));
        assert!(!binding_down(&input, "gamepad:left_y-"));
        assert!(binding_down(&input, "sdl:a3-"));
        assert!(binding_edge(&input, "sdl:a3-"));
        assert!(!binding_down(&input, "sdl:a3+"));
    }

    #[test]
    fn capture_axis_token_requires_deliberate_movement_and_picks_dominant() {
        let baseline = cg_shell::GamepadState::default();
        // Small absolute positions are not gestures without movement from
        // the capture-entry baseline.
        let quiet = cg_shell::GamepadState {
            connected: true,
            left_stick: [0.2, -0.15],
            ..Default::default()
        };
        assert_eq!(capture_axis_token(&quiet, &baseline), None);
        // A near-full push captures; among moving directions the greatest
        // completion ratio wins the diagonal.
        let push = cg_shell::GamepadState {
            connected: true,
            left_stick: [0.55, -0.9],
            ..Default::default()
        };
        assert_eq!(
            capture_axis_token(&push, &baseline),
            Some("gamepad:left_y-".to_string())
        );
        // Raw-only devices fall to the raw channel with the same rule.
        let mut raw = cg_shell::GamepadState {
            connected: true,
            ..Default::default()
        };
        raw.raw_axes[3] = 0.9;
        assert_eq!(capture_axis_token(&raw, &baseline), Some("sdl:a3+".to_string()));
        // Logical wins when both channels complete a gesture - the portable
        // token.
        let mut both = raw;
        both.left_stick = [0.0, 0.9];
        assert_eq!(
            capture_axis_token(&both, &baseline),
            Some("gamepad:left_y+".to_string())
        );
    }

    #[test]
    fn capture_axis_token_resting_raw_trigger_is_not_a_gesture() {
        // macOS Xbox triggers expose an unsigned 0..1023 hardware range.
        // Normalized across that range, rest is -1; merely sitting there
        // must not capture the negative half when the rebind dialog opens.
        let mut baseline = cg_shell::GamepadState::default();
        baseline.raw_axes[4] = -1.0;
        let mut resting = cg_shell::GamepadState {
            connected: true,
            ..Default::default()
        };
        resting.raw_axes[4] = -1.0;
        assert_eq!(capture_axis_token(&resting, &baseline), None);
        let mut partial = resting;
        partial.raw_axes[4] = 0.6;
        assert_eq!(capture_axis_token(&partial, &baseline), None);
        let mut pulled = resting;
        pulled.raw_axes[4] = 0.8;
        assert_eq!(
            capture_axis_token(&pulled, &baseline),
            Some("sdl:a4+".to_string())
        );
    }

    #[test]
    fn analog_axis_tokens_roundtrip_through_parse_pad_axis() {
        for axis in [
            PadAxis::LeftX,
            PadAxis::LeftY,
            PadAxis::RightX,
            PadAxis::RightY,
            PadAxis::LeftTrigger,
            PadAxis::RightTrigger,
            PadAxis::Raw(0),
            PadAxis::Raw(31),
        ] {
            let token = axis.canonical_token().unwrap();
            assert_eq!(parse_pad_axis(&token), Some(axis), "{token}");
        }
        assert_eq!(PadAxis::None.canonical_token(), None);
    }

    #[test]
    fn pad_axis_binding_text_roundtrips_and_caps() {
        let mut binding = PadAxisBinding::unbound();
        assert_eq!(binding.binding_text(), "");
        binding.push_axis(PadAxis::RightY);
        binding.push_axis(PadAxis::Raw(3));
        assert_eq!(binding.binding_text(), "gamepad:right_y,sdl:a3");
        assert_eq!(parse_pad_axis_binding(&binding.binding_text()), binding);
        // Duplicates and None never join the list.
        binding.push_axis(PadAxis::RightY);
        binding.push_axis(PadAxis::None);
        assert_eq!(binding.binding_text(), "gamepad:right_y,sdl:a3");
    }

    #[test]
    fn capture_analog_axis_token_bare_spelling_and_trigger_coverage() {
        let baseline = cg_shell::GamepadState::default();
        // Sticks capture without a direction suffix.
        let stick = cg_shell::GamepadState {
            connected: true,
            left_stick: [0.0, -0.9],
            ..Default::default()
        };
        assert_eq!(
            capture_analog_axis_token(&stick, &baseline),
            Some("gamepad:left_y".to_string())
        );
        // Triggers are legitimate analog inputs for the collective lever.
        let trigger = cg_shell::GamepadState {
            connected: true,
            right_trigger: 0.9,
            ..Default::default()
        };
        assert_eq!(
            capture_analog_axis_token(&trigger, &baseline),
            Some("gamepad:right_trigger".to_string())
        );
        // Raw-only devices fall to the bare sdl spelling; sub-threshold
        // wobble never captures.
        let quiet = cg_shell::GamepadState {
            connected: true,
            left_stick: [0.2, 0.0],
            ..Default::default()
        };
        assert_eq!(capture_analog_axis_token(&quiet, &baseline), None);
        let mut raw = cg_shell::GamepadState {
            connected: true,
            ..Default::default()
        };
        raw.raw_axes[3] = -0.9;
        assert_eq!(
            capture_analog_axis_token(&raw, &baseline),
            Some("sdl:a3".to_string())
        );
    }

    #[test]
    fn capture_analog_axis_token_resting_raw_trigger_is_not_a_gesture() {
        let mut baseline = cg_shell::GamepadState::default();
        baseline.raw_axes[4] = -1.0;
        let mut resting = cg_shell::GamepadState {
            connected: true,
            ..Default::default()
        };
        resting.raw_axes[4] = -1.0;
        assert_eq!(capture_analog_axis_token(&resting, &baseline), None);
        let mut pulled = resting;
        pulled.raw_axes[4] = 0.8;
        assert_eq!(
            capture_analog_axis_token(&pulled, &baseline),
            Some("sdl:a4".to_string())
        );
    }

    #[test]
    fn structural_audit_main_has_no_physical_game_key_dispatch() {
        // Input dispatch must be action-table driven. These physical-key
        // patterns were the former hard-coded weapon/collective/camera paths
        // in main.rs; the debug-input synthesizer now resolves keys through
        // first_primary_key instead of matching them directly.
        let main = include_str!("main.rs");
        for forbidden in [
            "Key::KeyZ =>",
            "Key::KeyX =>",
            "Key::KeyC =>",
            "Key::KeyV =>",
            "Key::KeyB =>",
            "Key::KeyN =>",
            "Key::Enter =>",
            "Key::Backspace =>",
            "input.down(Key::Space)",
            "input.down(Key::Escape)",
            "input.pressed_edge(Key::ArrowUp)",
            "input.pressed_edge(Key::Enter)",
        ] {
            assert!(
                !main.contains(forbidden),
                "hard-coded input path remains: {forbidden}"
            );
        }
    }

    #[test]
    fn analog_axis_zero_inside_deadzone_and_full_at_travel() {
        // Oracle deadzone ratio 0x800/0x8000 = 6.25%: anything inside it is
        // centred, full travel reaches exactly the byte-level maximum ±0x3fc.
        assert_eq!(analog_axis_to_internal(0.0, 0.0625, 1.0), 0);
        assert_eq!(analog_axis_to_internal(0.05, 0.0625, 1.0), 0);
        assert_eq!(analog_axis_to_internal(-0.0625, 0.0625, 1.0), 0);
        assert_eq!(
            analog_axis_to_internal(1.0, 0.0625, 1.0),
            ORACLE_INTERNAL_LIMIT
        );
        assert_eq!(
            analog_axis_to_internal(-1.0, 0.0625, 1.0),
            -ORACLE_INTERNAL_LIMIT
        );
    }

    #[test]
    fn analog_axis_is_proportional_and_monotonic_between_deadzone_and_full() {
        let quarter = analog_axis_to_internal(0.25, 0.0625, 1.0);
        let half = analog_axis_to_internal(0.5, 0.0625, 1.0);
        let three_quarter = analog_axis_to_internal(0.75, 0.0625, 1.0);
        assert!(quarter > 0 && quarter < half);
        assert!(half < three_quarter);
        assert!(three_quarter < ORACLE_INTERNAL_LIMIT);
        // Renormalized linear response: half the post-deadzone travel is
        // half the maximum output.
        let mid = (0.0625 + (1.0 - 0.0625) / 2.0) as f32;
        let mid_out = analog_axis_to_internal(mid, 0.0625, 1.0);
        assert!((mid_out - ORACLE_INTERNAL_LIMIT / 2).abs() <= 1);
    }

    #[test]
    fn analog_axis_sensitivity_scales_and_clamps() {
        // Sensitivity 2.0 saturates at half travel but never exceeds the
        // byte-level maximum; 0.5 never reaches it.
        let half = 0.0625 + (1.0 - 0.0625) / 2.0;
        assert_eq!(
            analog_axis_to_internal(half, 0.0625, 2.0),
            ORACLE_INTERNAL_LIMIT
        );
        assert_eq!(
            analog_axis_to_internal(1.0, 0.0625, 2.0),
            ORACLE_INTERNAL_LIMIT
        );
        let gentle = analog_axis_to_internal(1.0, 0.0625, 0.5);
        assert!((gentle - ORACLE_INTERNAL_LIMIT / 2).abs() <= 1);
    }

    #[test]
    fn default_gamepad_response_matches_oracle_joystick_scaler_class() {
        // At 0040d7f1 the oracle scaler reaches about 511 internal units at
        // 25% of post-deadzone positive travel and about 1022 at 50%, twice
        // the keyboard-limit class response. The reimplementation keeps that
        // slope but clamps instead of reproducing the oracle endpoint wrap.
        let settings = GamepadSettings::default();
        assert_eq!(settings.sensitivity, ORACLE_JOYSTICK_RESPONSE_MULTIPLIER);
        let dz = settings.deadzone;
        let physical_input = |post_deadzone_travel: f32| dz + (1.0 - dz) * post_deadzone_travel;
        let quarter = analog_axis_to_internal(physical_input(0.25), dz, settings.sensitivity);
        assert!((quarter - ORACLE_INTERNAL_LIMIT / 2).abs() <= 1);
        assert_eq!(
            cg_core::helicopter_dynamics::oracle_axis_control_byte(quarter),
            64,
            "25% post-deadzone travel reaches the oracle byte-64 class"
        );
        let half = analog_axis_to_internal(physical_input(0.5), dz, settings.sensitivity);
        assert_eq!(half, ORACLE_INTERNAL_LIMIT);
        assert_eq!(
            cg_core::helicopter_dynamics::oracle_axis_control_byte(half),
            127,
            "50% post-deadzone travel reaches full byte-level deflection"
        );
        assert_eq!(
            analog_axis_to_internal(1.0, dz, settings.sensitivity),
            ORACLE_INTERNAL_LIMIT
        );
    }

    #[test]
    fn oracle_merge_keyboard_wins_when_nonzero_never_sums() {
        assert_eq!(merge_axis(100, 200), 100);
        assert_eq!(merge_axis(-50, 200), -50);
        assert_eq!(merge_axis(0, 200), 200);
        assert_eq!(merge_axis(0, 0), 0);
    }

    #[test]
    fn gamepad_axes_layout_and_inversion() {
        use cg_shell::GamepadState;
        let settings = stock_gamepad_settings();
        let state = GamepadState {
            connected: true,
            left_stick: [1.0, -1.0],
            right_stick: [0.5, 0.0],
            ..Default::default()
        };
        let keybinds = Keybinds::defaults();
        let axes = gamepad_axes(&state, &settings, &keybinds);
        assert_eq!(
            axes.roll, ORACLE_INTERNAL_LIMIT,
            "left stick right = roll right"
        );
        assert_eq!(
            axes.pitch, -ORACLE_INTERNAL_LIMIT,
            "left stick down = aft cyclic"
        );
        assert!(axes.yaw > 0 && axes.yaw < ORACLE_INTERNAL_LIMIT);
        let mut shared_inverted = keybinds.clone();
        shared_inverted.invert_pitch = true;
        let axes = gamepad_axes(&state, &settings, &shared_inverted);
        assert_eq!(
            axes.pitch, ORACLE_INTERNAL_LIMIT,
            "follow-shared pad inversion tracks the shared pitch row"
        );
        let inverted = GamepadSettings {
            invert_pitch: PadInversionMode::Inverted,
            invert_roll: PadInversionMode::Inverted,
            invert_yaw: PadInversionMode::Inverted,
            ..stock_gamepad_settings()
        };
        let axes = gamepad_axes(&state, &inverted, &keybinds);
        assert_eq!(axes.roll, -ORACLE_INTERNAL_LIMIT);
        assert_eq!(axes.pitch, ORACLE_INTERNAL_LIMIT);
        assert!(axes.yaw < 0);
    }

    #[test]
    fn gamepad_axes_zero_when_disconnected() {
        use cg_shell::GamepadState;
        let state = GamepadState {
            connected: false,
            left_stick: [1.0, 1.0],
            ..Default::default()
        };
        assert_eq!(
            gamepad_axes(
                &state,
                &GamepadSettings::default(),
                &Keybinds::defaults(),
            ),
            GamepadAxes::default()
        );
    }

    #[test]
    fn gamepad_settings_load_from_config() {
        let config = cg_core::Config::parse(
            "[gamepad]\ndeadzone_percent = 10\nsensitivity_percent = 150\ncollective_endpoint_margin_percent = 7\ncollective_rate = 5\n",
        );
        let settings = GamepadSettings::from_config(Some(&config));
        assert!((settings.deadzone - 0.10).abs() < f32::EPSILON);
        assert!((settings.sensitivity - 1.5).abs() < f32::EPSILON);
        // Per-axis sensitivities fall back to the global sensitivity.
        assert!((settings.pitch_sensitivity - 1.5).abs() < f32::EPSILON);
        assert!((settings.roll_sensitivity - 1.5).abs() < f32::EPSILON);
        assert!((settings.yaw_sensitivity - 1.5).abs() < f32::EPSILON);
        assert!((settings.collective_endpoint_margin - 0.07).abs() < f32::EPSILON);
        assert_eq!(settings.collective_rate, 5);
        assert_eq!(
            GamepadSettings::from_config(None),
            GamepadSettings::default()
        );
    }

    #[test]
    fn gamepad_config_full_mapping_round_trip() {
        let config = cg_core::Config::parse(
            "[gamepad]\n\
             cyclic_pitch_axis = right_y\n\
             cyclic_roll_axis = right_x\n\
             pedals_axis = left_x\n\
             collective_axis = left_trigger\n\
             invert_collective = true\n\
             invert_pitch = true\n\
             pitch_sensitivity_percent = 200\n",
        );
        let settings = GamepadSettings::from_config(Some(&config));
        assert_eq!(settings.pitch_axis, PadAxisBinding::single(PadAxis::RightY));
        assert_eq!(settings.roll_axis, PadAxisBinding::single(PadAxis::RightX));
        assert_eq!(settings.yaw_axis, PadAxisBinding::single(PadAxis::LeftX));
        assert_eq!(
            settings.collective_axis,
            PadAxisBinding::single(PadAxis::LeftTrigger)
        );
        assert!(settings.invert_collective);
        assert_eq!(settings.invert_pitch, PadInversionMode::Inverted);
        assert_eq!(
            settings.invert_roll,
            PadInversionMode::FollowShared,
            "absent keys follow the shared inversion rows"
        );
        assert!((settings.pitch_sensitivity - 2.0).abs() < f32::EPSILON);
        assert!(
            (settings.roll_sensitivity - ORACLE_JOYSTICK_RESPONSE_MULTIPLIER).abs() < f32::EPSILON
        );
    }

    #[test]
    fn legacy_button_keys_migrate_into_unified_actions() {
        use cg_shell::gamepad_button as gpb;
        let config = cg_core::Config::parse(
            "[gamepad]\n\
             button_fire = west,north\n\
             button_target_cycle = dpad_left\n\
             button_collective_up = dpad_up\n\
             button_collective_full = left_bumper\n\
             button_landing_gear = sdl:b5\n\
             button_menu_tab_right = right_bumper\n",
        );
        let keybinds = unified_keybinds(Some(&config));
        // Legacy tokens append to the shared action as namespaced gamepad
        // alternatives alongside the oracle keyboard defaults.
        let fire = keybinds.keys("fire");
        assert!(fire.iter().any(|key| key == "Space"));
        assert!(fire.iter().any(|key| key == "gamepad:west"));
        assert!(fire.iter().any(|key| key == "gamepad:north"));
        assert!(keybinds.keys("target_cycle").iter().any(|key| key == "gamepad:dpad_left"));
        assert!(keybinds.keys("collective_up").iter().any(|key| key == "gamepad:dpad_up"));
        assert!(
            keybinds
                .keys("collective_momentary_up")
                .iter()
                .any(|key| key == "gamepad:left_bumper")
        );
        assert!(keybinds.keys("landing_gear").iter().any(|key| key == "sdl:b5"));
        assert!(
            keybinds
                .keys("menu_tab_right")
                .iter()
                .any(|key| key == "gamepad:right_bumper")
        );
        // The migrated tokens are live pad bindings in the unified queries.
        assert_eq!(action_pad_mask(&keybinds, "fire"), gpb::WEST | gpb::NORTH);
        // A present legacy key owns the pad portion of its action: the
        // compiled default pad token is replaced, not merged.
        assert!(!fire.iter().any(|key| key == "gamepad:right_trigger"));
        // Without legacy keys the actions stay at their compiled defaults,
        // which bind the standard pad layout out of the box.
        let plain = unified_keybinds(None);
        assert!(plain.keys("fire").iter().any(|key| key == "gamepad:right_trigger"));
        // An explicit `none` strips the pad portion entirely, preserving the
        // pre-default meaning of a written unbinding.
        let stripped = unified_keybinds(Some(&cg_core::Config::parse(
            "[gamepad]\nbutton_fire = none\n",
        )));
        assert!(!stripped.keys("fire").iter().any(|key| key.starts_with("gamepad:")));
    }

    #[test]
    fn unified_action_lines_mix_keyboard_mouse_and_gamepad() {
        use cg_shell::gamepad_button as gpb;
        let keybinds = unified_keybinds(Some(&cg_core::Config::parse(
            "[weapons]\nfire = keyboard:Space,mouse:left,gamepad:right_trigger,sdl:b0\n",
        )));
        assert_eq!(keybinds.keys("fire").len(), 4);
        assert_eq!(action_pad_mask(&keybinds, "fire"), gpb::RIGHT_TRIGGER | gpb::raw(0));

        let mut input = edge(&[Key::Space], &[Key::Space]);
        assert!(action_edge(&input, &keybinds, "fire"));
        input.events.clear();
        input.pressed.clear();
        assert!(!action_edge(&input, &keybinds, "fire"));
        input.mouse_button_events = cg_shell::mouse_button::LEFT;
        assert!(action_edge(&input, &keybinds, "fire"));
        input.mouse_button_events = 0;
        input.gamepad = cg_shell::GamepadState {
            connected: true,
            buttons: gpb::RIGHT_TRIGGER,
            button_events: gpb::RIGHT_TRIGGER,
            ..Default::default()
        };
        assert!(action_edge(&input, &keybinds, "fire"));
        assert!(action_down(&input, &keybinds, "fire"));
        input.gamepad.button_events = 0;
        assert!(!action_edge(&input, &keybinds, "fire"), "held is not a fresh edge");
        assert!(action_down(&input, &keybinds, "fire"));
        // A raw-device button edges exactly like a logical element.
        input.gamepad.buttons = gpb::raw(0);
        input.gamepad.button_events = gpb::raw(0);
        assert!(action_edge(&input, &keybinds, "fire"));
        // A disconnected pad never fires pad tokens.
        input.gamepad.connected = false;
        assert!(!action_edge(&input, &keybinds, "fire"));
    }

    #[test]
    fn gamepad_config_unknown_keys_and_garbage_values_fall_back_to_defaults() {
        let config = cg_core::Config::parse(
            "[gamepad]\n\
             totally_unknown_key = 42\n\
             cyclic_pitch_axis = not_an_axis\n\
             deadzone_percent = banana\n\
             sensitivity_percent = banana\n",
        );
        let settings = GamepadSettings::from_config(Some(&config));
        // Unknown keys are ignored wholesale; unparsable values keep the
        // compiled defaults rather than disabling the control.
        assert_eq!(settings, GamepadSettings::default());
    }

    #[test]
    fn gamepad_config_partial_section_merges_with_defaults() {
        let config = cg_core::Config::parse("[gamepad]\ndeadzone_percent = 20\n");
        let settings = GamepadSettings::from_config(Some(&config));
        let expected = GamepadSettings {
            deadzone: 0.20,
            ..GamepadSettings::default()
        };
        assert_eq!(settings, expected);
    }

    #[test]
    fn gamepad_inversion_defaults_follow_shared_rows_dynamically() {
        let config = cg_core::Config::parse("[axes]\ninvert_pitch = true\ninvert_yaw = true\n");
        let settings = GamepadSettings::from_config(Some(&config));
        assert_eq!(settings.invert_pitch, PadInversionMode::FollowShared);
        assert_eq!(settings.invert_roll, PadInversionMode::FollowShared);
        assert!(settings.invert_pitch.resolve(true));
        assert!(!settings.invert_roll.resolve(false));
        assert!(settings.invert_yaw.resolve(true));
        // An explicit gamepad key wins over the shared inversion state.
        let config = cg_core::Config::parse(
            "[axes]\ninvert_pitch = true\n[gamepad]\ninvert_pitch = false\n",
        );
        let settings = GamepadSettings::from_config(Some(&config));
        assert_eq!(settings.invert_pitch, PadInversionMode::Normal);
        assert!(!settings.invert_pitch.resolve(true));
        // Canonical `follow` is the explicit form of the absent-key state.
        let config = cg_core::Config::parse("[controls]\npad_invert_pitch = follow\n");
        let settings = GamepadSettings::from_config(Some(&config));
        assert_eq!(settings.invert_pitch, PadInversionMode::FollowShared);
        assert!(settings.invert_pitch.resolve(true));
    }

    #[test]
    fn gamepad_buttons_parse_none_and_aliases() {
        use cg_shell::gamepad_button as gpb;
        assert_eq!(parse_pad_buttons("none"), 0);
        assert_eq!(parse_pad_buttons("unbound"), 0);
        assert_eq!(parse_pad_buttons(""), 0);
        assert_eq!(parse_pad_buttons("bogus"), 0);
        assert_eq!(parse_pad_buttons("rt"), gpb::RIGHT_TRIGGER);
        assert_eq!(
            parse_pad_buttons("Right Trigger, South"),
            gpb::RIGHT_TRIGGER | gpb::SOUTH
        );
        assert_eq!(
            parse_pad_buttons("a,b,x,y"),
            gpb::SOUTH | gpb::EAST | gpb::WEST | gpb::NORTH
        );
        // Explicitly configured `none` must not resurrect defaults.
        let config = cg_core::Config::parse("[gamepad]\nbutton_fire = none\n");
        let keybinds = unified_keybinds(Some(&config));
        assert!(!keybinds.keys("fire").iter().any(|key| key.starts_with("gamepad:")));
    }

    #[test]
    fn pad_button_hints_use_xbox_face_names_and_pad_edges_require_active_input() {
        use cg_shell::gamepad_button as gpb;
        assert_eq!(pad_button_hint(gpb::SOUTH), " (A)");
        assert_eq!(pad_button_hint(gpb::BACK), " (Select)");
        assert_eq!(pad_button_hint(gpb::SOUTH | gpb::EAST), " (A/B)");
        assert_eq!(pad_button_hint(0), "");

        let keybinds = stock_unified_keybinds();
        let mut input = edge(&[], &[]);
        input.gamepad = cg_shell::GamepadState {
            connected: true,
            buttons: gpb::BACK,
            button_events: gpb::BACK,
            ..Default::default()
        };
        assert!(action_edge(&input, &keybinds, "sim_pause"));
        assert!(!action_edge(&input, &keybinds, "mission_exit"));
        input.gamepad.connected = false;
        assert!(!action_edge(&input, &keybinds, "sim_pause"));
    }

    #[test]
    fn gamepad_axis_remapping_feeds_semantic_axes() {
        use cg_shell::GamepadState;
        let settings = GamepadSettings {
            pitch_axis: PadAxisBinding::single(PadAxis::RightY),
            roll_axis: PadAxisBinding::unbound(),
            yaw_axis: PadAxisBinding::single(PadAxis::LeftX),
            ..GamepadSettings::default()
        };
        let state = GamepadState {
            connected: true,
            left_stick: [0.5, 1.0],
            right_stick: [0.0, 1.0],
            ..Default::default()
        };
        let axes = gamepad_axes(&state, &settings, &Keybinds::defaults());
        assert_eq!(
            axes.pitch, ORACLE_INTERNAL_LIMIT,
            "pitch now follows right stick Y"
        );
        assert_eq!(
            axes.roll, 0,
            "unbound roll axis is centred regardless of stick"
        );
        assert!(
            axes.yaw > 0 && axes.yaw < ORACLE_INTERNAL_LIMIT,
            "yaw now follows left stick X"
        );
    }

    #[test]
    fn gamepad_per_axis_sensitivity_scales_independently() {
        use cg_shell::GamepadState;
        let settings = GamepadSettings {
            pitch_sensitivity: 0.5,
            roll_sensitivity: 2.0,
            ..stock_gamepad_settings()
        };
        let half_travel = 0.0625 + (1.0 - 0.0625) / 2.0;
        let state = GamepadState {
            connected: true,
            left_stick: [half_travel, 1.0],
            ..Default::default()
        };
        let axes = gamepad_axes(&state, &settings, &Keybinds::defaults());
        // Pitch at full travel with 0.5 sensitivity reaches only half scale.
        assert!((axes.pitch - ORACLE_INTERNAL_LIMIT / 2).abs() <= 1);
        // Roll at half travel with 2.0 sensitivity saturates at full scale.
        assert_eq!(axes.roll, ORACLE_INTERNAL_LIMIT);
    }

    #[test]
    fn gamepad_collective_lever_position_semantics() {
        use cg_shell::GamepadState;
        let settings = GamepadSettings {
            collective_axis: PadAxisBinding::single(PadAxis::RightY),
            ..GamepadSettings::default()
        };
        let state = GamepadState {
            connected: true,
            right_stick: [0.0, 1.0],
            ..Default::default()
        };
        assert_eq!(gamepad_collective_lever(&state, &settings), Some(0x3ff));
        let centre = GamepadState {
            right_stick: [0.0, 0.0],
            ..state
        };
        let mid = gamepad_collective_lever(&centre, &settings).expect("lever");
        assert!(
            (mid - 0x200).abs() <= 1,
            "stick centre is half lever: {mid:#x}"
        );
        let down = GamepadState {
            right_stick: [0.0, -1.0],
            ..state
        };
        assert_eq!(gamepad_collective_lever(&down, &settings), Some(0));
        // Trigger axes map their natural 0..1 travel across the full range.
        let trigger = GamepadSettings {
            collective_axis: PadAxisBinding::single(PadAxis::RightTrigger),
            ..settings
        };
        let rest = GamepadState {
            connected: true,
            right_trigger: 0.0,
            ..Default::default()
        };
        let full = GamepadState {
            connected: true,
            right_trigger: 1.0,
            ..Default::default()
        };
        assert_eq!(gamepad_collective_lever(&rest, &trigger), Some(0));
        assert_eq!(gamepad_collective_lever(&full, &trigger), Some(0x3ff));
        // Inversion flips the travel direction.
        let inverted = GamepadSettings {
            invert_collective: true,
            ..trigger
        };
        assert_eq!(gamepad_collective_lever(&rest, &inverted), Some(0x3ff));
        // No configured axis (or inactive pad) yields no override.
        let unbound = GamepadSettings {
            collective_axis: PadAxisBinding::unbound(),
            ..GamepadSettings::default()
        };
        assert_eq!(gamepad_collective_lever(&state, &unbound), None);
        let disconnected = GamepadState {
            connected: false,
            ..state
        };
        assert_eq!(gamepad_collective_lever(&disconnected, &settings), None);
    }

    #[test]
    fn gamepad_collective_endpoint_margin_saturates_before_physical_extremes() {
        use cg_shell::GamepadState;
        let settings = GamepadSettings {
            collective_axis: PadAxisBinding::single(PadAxis::RightY),
            collective_endpoint_margin: 0.05,
            ..GamepadSettings::default()
        };
        let state = |y: f32| GamepadState {
            connected: true,
            right_stick: [0.0, y],
            ..Default::default()
        };
        // Five percent of total lever travel corresponds to the outer ten
        // percent of each centered stick half-axis.
        assert_eq!(gamepad_collective_lever(&state(0.91), &settings), Some(0x3ff));
        assert_eq!(gamepad_collective_lever(&state(-0.91), &settings), Some(0));
        let centre = gamepad_collective_lever(&state(0.0), &settings).expect("lever");
        assert!(
            (centre - 0x200).abs() <= 1,
            "symmetric endpoint margins preserve half lever: {centre:#x}"
        );
        let middle = gamepad_collective_lever(&state(0.5), &settings).expect("lever");
        assert!(
            middle > 0x200 && middle < 0x3ff,
            "middle travel remains proportional: {middle:#x}"
        );
    }

    #[test]
    fn gamepad_menu_bindings_load_from_config() {
        use cg_shell::gamepad_button as gpb;
        let config = cg_core::Config::parse(
            "[gamepad]\n\
             button_menu_accept = north,west\n\
             button_menu_back = none\n\
             button_menu_tab_left = west\n\
             menu_axis = right_y\n",
        );
        let settings = GamepadSettings::from_config(Some(&config));
        assert_eq!(settings.menu_axis, PadAxisBinding::single(PadAxis::RightY));
        let keybinds = unified_keybinds(Some(&config));
        assert_eq!(action_pad_mask(&keybinds, "menu_accept"), gpb::NORTH | gpb::WEST);
        assert_eq!(action_pad_mask(&keybinds, "menu_back"), 0, "`none` disables the binding");
        assert_eq!(action_pad_mask(&keybinds, "menu_tab_left"), gpb::WEST);
        assert_eq!(
            action_pad_mask(&keybinds, "menu_tab_right"),
            gpb::RIGHT_BUMPER,
            "absent keys keep the compiled default pad binding"
        );
        assert_eq!(
            action_pad_mask(&keybinds, "menu_up"),
            gpb::DPAD_UP,
            "absent keys keep the compiled default pad binding"
        );
        let defaults = GamepadSettings::default();
        assert_eq!(defaults.menu_axis, PadAxisBinding::single(PadAxis::LeftY));
        assert_eq!(defaults.pitch_axis, PadAxisBinding::single(PadAxis::LeftY));
        assert_eq!(defaults.roll_axis, PadAxisBinding::single(PadAxis::LeftX));
        assert_eq!(defaults.yaw_axis, PadAxisBinding::single(PadAxis::RightX));
        assert_eq!(defaults.collective_axis, PadAxisBinding::single(PadAxis::RightY));
        let default_keybinds = Keybinds::defaults();
        assert_eq!(action_pad_mask(&default_keybinds, "menu_accept"), gpb::SOUTH);
        assert_eq!(action_pad_mask(&default_keybinds, "mission_exit"), gpb::START);
        assert_eq!(action_pad_mask(&default_keybinds, "fire"), gpb::RIGHT_TRIGGER);
    }

    #[test]
    fn menu_pad_edges_buttons_and_axis() {
        use cg_shell::gamepad_button as gpb;
        let settings = stock_gamepad_settings();
        let keybinds = stock_unified_keybinds();
        let mut nav = MenuPadNav::default();
        let state = |buttons: u64, events: u64, ly: f32| cg_shell::GamepadState {
            connected: true,
            left_stick: [0.0, ly],
            buttons,
            button_events: events,
            ..Default::default()
        };
        // Button activations map to their configured directions.
        let edges = menu_pad_edges(
            &state(gpb::DPAD_DOWN | gpb::SOUTH, gpb::DPAD_DOWN | gpb::SOUTH, 0.0),
            &keybinds,
            &settings,
            &mut nav,
        );
        assert!(edges.down && edges.accept);
        assert!(!edges.up && !edges.left && !edges.right && !edges.back);
        let bumpers = menu_pad_edges(
            &state(
                gpb::LEFT_BUMPER | gpb::RIGHT_BUMPER,
                gpb::LEFT_BUMPER | gpb::RIGHT_BUMPER,
                0.0,
            ),
            &keybinds,
            &settings,
            &mut nav,
        );
        assert!(bumpers.tab_left && bumpers.tab_right);
        assert!(
            !bumpers.up && !bumpers.down && !bumpers.accept && !bumpers.back,
            "tab edges never fold into arrow-key translation"
        );
        // A fresh activation steps immediately.
        let mut nav = MenuPadNav::default();
        let up = menu_pad_edges(&state(0, 0, 0.8), &keybinds, &settings, &mut nav);
        assert!(up.up && !up.down);
        // Holding stays quiet through the delay, then repeats at the rate.
        let mut steps = 0;
        for tick in 1..60 {
            let edges = menu_pad_edges(&state(0, 0, 0.8), &keybinds, &settings, &mut nav);
            if edges.up {
                steps += 1;
                assert!(
                    tick >= MENU_NAV_DELAY_TICKS,
                    "no repeat before the delay: tick {tick}"
                );
            }
        }
        assert!(steps >= 3, "held input repeats after the delay: {steps}");
        // Re-centring re-arms; a reversal activates the opposite direction.
        let mut nav = MenuPadNav::default();
        menu_pad_edges(&state(0, 0, 0.8), &keybinds, &settings, &mut nav);
        menu_pad_edges(&state(0, 0, 0.0), &keybinds, &settings, &mut nav);
        let down = menu_pad_edges(&state(0, 0, -0.8), &keybinds, &settings, &mut nav);
        assert!(down.down && !down.up);
        // Sub-threshold travel and inactive pads produce no edges.
        let mut nav = MenuPadNav::default();
        assert!(!menu_pad_edges(&state(0, 0, 0.4), &keybinds, &settings, &mut nav).up);
        let disconnected = cg_shell::GamepadState {
            connected: false,
            ..state(gpb::DPAD_UP, gpb::DPAD_UP, 0.9)
        };
        assert!(!menu_pad_edges(&disconnected, &keybinds, &settings, &mut nav).up);
    }

    #[test]
    fn menu_gamepad_input_preserves_keyboard_events_and_appends_translated_edges() {
        use cg_shell::gamepad_button as gpb;
        let settings = stock_gamepad_settings();
        let keybinds = stock_unified_keybinds();
        let mut nav = MenuPadNav::default();
        let host_input = InputState {
            pressed: Vec::new(),
            events: vec![Key::Space],
            quit: false,
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: gpb::DPAD_RIGHT | gpb::SOUTH,
                button_events: gpb::DPAD_RIGHT | gpb::SOUTH,
                ..Default::default()
            },
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let translated =
            menu_gamepad_input(&host_input, &keybinds, &settings, &mut nav).expect("edges");
        assert_eq!(
            translated.events,
            vec![Key::Space, Key::ArrowRight, Key::Enter]
        );
    }

    #[test]
    fn mission_gamepad_input_translates_start_and_scopes_navigation_to_open_menu() {
        use cg_shell::gamepad_button as gpb;
        let settings = stock_gamepad_settings();
        let keybinds = stock_unified_keybinds();
        let mut nav = MenuPadNav::default();
        let host_input = |button_events| InputState {
            pressed: Vec::new(),
            events: vec![Key::Space],
            quit: false,
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: button_events,
                button_events,
                ..Default::default()
            },
            mouse_buttons: 0,
            mouse_button_events: 0,
        };

        let start_input = host_input(gpb::START);
        let (translated, _) =
            mission_menu_gamepad_input(&start_input, &keybinds, &settings, &mut nav, false);
        assert_eq!(
            translated.expect("start edge").events,
            vec![Key::Space, Key::Escape]
        );

        let dpad_input = host_input(gpb::DPAD_DOWN);
        assert!(
            mission_menu_gamepad_input(&dpad_input, &keybinds, &settings, &mut nav, false)
                .0
                .is_none(),
            "navigation buttons stay available to flight controls while BAR0 is closed"
        );
        let nav_input = host_input(gpb::DPAD_DOWN | gpb::SOUTH);
        let (translated, edges) =
            mission_menu_gamepad_input(&nav_input, &keybinds, &settings, &mut nav, true);
        assert_eq!(
            translated.expect("menu edges").events,
            vec![Key::Space, Key::ArrowDown, Key::Enter]
        );
        assert!(edges.down && edges.accept);
        let back_input = host_input(gpb::EAST);
        let (translated, _) =
            mission_menu_gamepad_input(&back_input, &keybinds, &settings, &mut nav, true);
        assert_eq!(
            translated.expect("back edge").events,
            vec![Key::Space, Key::Escape]
        );
    }

    #[test]
    fn mission_gamepad_input_returns_bar0_horizontal_edges_without_arrow_keys() {
        use cg_shell::gamepad_button as gpb;
        let settings = stock_gamepad_settings();
        let keybinds = stock_unified_keybinds();
        let mut nav = MenuPadNav::default();
        let host_input = |button_events| InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: cg_shell::GamepadState {
                connected: true,
                buttons: button_events,
                button_events,
                ..Default::default()
            },
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        // D-pad left/right and the bumpers all stay on raw edges: none of
        // them may leak into the shared arrow-key stream.
        let horizontal = host_input(gpb::DPAD_LEFT | gpb::RIGHT_BUMPER);
        let (translated, edges) =
            mission_menu_gamepad_input(&horizontal, &keybinds, &settings, &mut nav, true);
        assert!(
            translated.is_none(),
            "horizontal edges produce no key events"
        );
        assert!(edges.left && edges.tab_right && !edges.right && !edges.tab_left);
    }

    #[test]
    fn menu_stick_pan_dir_thresholds_and_dominant_axis() {
        let settings = stock_gamepad_settings();
        let state = |lx: f32, ly: f32| cg_shell::GamepadState {
            connected: true,
            left_stick: [lx, ly],
            ..Default::default()
        };
        // Each stick axis reports its own direction past the threshold.
        assert_eq!(menu_stick_pan_dir(&state(0.0, 0.8), &settings), (0, 1));
        assert_eq!(menu_stick_pan_dir(&state(0.0, -0.8), &settings), (0, -1));
        assert_eq!(menu_stick_pan_dir(&state(0.8, 0.0), &settings), (1, 0));
        assert_eq!(menu_stick_pan_dir(&state(-0.8, 0.0), &settings), (-1, 0));
        // Diagonal deflection resolves to the dominant axis only.
        assert_eq!(menu_stick_pan_dir(&state(0.9, 0.6), &settings), (1, 0));
        assert_eq!(menu_stick_pan_dir(&state(0.6, -0.9), &settings), (0, -1));
        // Sub-threshold travel and disconnected pads produce no direction.
        assert_eq!(menu_stick_pan_dir(&state(0.4, 0.4), &settings), (0, 0));
        let disconnected = cg_shell::GamepadState {
            connected: false,
            ..state(0.9, 0.9)
        };
        assert_eq!(menu_stick_pan_dir(&disconnected, &settings), (0, 0));
        // The configured menu_axis picks the physical stick: right_y moves
        // the pan to the right stick, and `none` disables stick pan.
        let right = GamepadSettings {
            menu_axis: PadAxisBinding::single(PadAxis::RightY),
            ..GamepadSettings::default()
        };
        let right_state = |rx: f32, ry: f32| cg_shell::GamepadState {
            connected: true,
            right_stick: [rx, ry],
            ..Default::default()
        };
        assert_eq!(menu_stick_pan_dir(&right_state(0.9, 0.0), &right), (1, 0));
        // The left stick is inert while menu_axis names the right one.
        let mut left_only = right_state(0.0, 0.0);
        left_only.left_stick = [0.9, 0.9];
        assert_eq!(menu_stick_pan_dir(&left_only, &right), (0, 0));
        let none = GamepadSettings {
            menu_axis: PadAxisBinding::unbound(),
            ..GamepadSettings::default()
        };
        assert_eq!(menu_stick_pan_dir(&state(0.9, 0.9), &none), (0, 0));
    }

    #[test]
    fn gamepad_host_config_parses_device_with_legacy_migration() {
        let canonical = Config::parse("[controls]\ndevice = My HOTAS\n");
        assert_eq!(
            gamepad_host_config(Some(&canonical)).device.as_deref(),
            Some("My HOTAS")
        );
        // Legacy `[gamepad]` remains a read-only migration source.
        let legacy = Config::parse("[gamepad]\ndevice = Extreme 3D\n");
        assert_eq!(
            gamepad_host_config(Some(&legacy)).device.as_deref(),
            Some("Extreme 3D")
        );
        assert!(gamepad_host_config(None).device.is_none());
    }

    #[test]
    fn example_config_gamepad_section_matches_compiled_defaults() {
        let text = include_str!("../../../comanche.cfg.example");
        let config = Config::parse(text);
        // The portable example is the canonical user-facing reference: every
        // documented key parses into a valid value and the merge produces a
        // coherent settings struct.
        let settings = GamepadSettings::from_config(Some(&config));
        assert!(settings.deadzone > 0.0);
        assert!(settings.collective_rate > 0);
        // Every documented key is present so users can see and edit it.
        // Button bindings are not `[controls]` keys at all in the unified
        // table - they are `gamepad:`/`sdl:bN` tokens on the action lines.
        for key in [
            "pad_invert_pitch",
            "pad_invert_roll",
            "pad_invert_yaw",
            "deadzone_percent",
            "sensitivity_percent",
            "pitch_sensitivity_percent",
            "roll_sensitivity_percent",
            "yaw_sensitivity_percent",
            "cyclic_pitch_axis",
            "cyclic_roll_axis",
            "pedals_axis",
            "collective_axis",
            "collective_endpoint_margin_percent",
            "invert_collective",
            "collective_rate",
            "menu_axis",
        ] {
            assert!(
                config.get("controls", key).is_some(),
                "[controls] {key} missing"
            );
        }
    }

    #[test]
    fn ground_control_stick_up_is_positive_throttle() {
        // gilrs stick-up is positive Y, and the sim's throttle lane is
        // positive-forward; the merge must not flip the sign.
        let settings = stock_gamepad_settings();
        let keybinds = Keybinds::defaults();
        let input = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: cg_shell::GamepadState {
                connected: true,
                left_stick: [0.0, 1.0],
                ..Default::default()
            },
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let control = ground_control_input(&input, &keybinds, &settings);
        assert_eq!(
            control.throttle, ORACLE_INTERNAL_LIMIT,
            "stick fully up must command full forward throttle"
        );
        let input = InputState {
            gamepad: cg_shell::GamepadState {
                connected: true,
                left_stick: [0.0, -1.0],
                ..Default::default()
            },
            ..input
        };
        let control = ground_control_input(&input, &keybinds, &settings);
        assert_eq!(
            control.throttle, -ORACLE_INTERNAL_LIMIT,
            "stick fully down must command full reverse throttle"
        );
    }
}
