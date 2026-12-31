//! Configuration loading - tuning and keybinds as data, never compiled-in
//! constants. Per the architecture's configurable-difficulty principle:
//! balance values live in loadable documents; the defaults are the
//! original game's values.
//!
//! Format is deliberately trivial: `key = value` lines, `#` comments,
//! sections as `[section]`. No external dependencies - the format is ours,
//! small, and exact. Menu editors use the same document model through the
//! preserving `update_text` transform rather than a parallel settings store.

use std::collections::HashMap;

/// A parsed config document: section → key → value string.
pub struct Config {
    values: HashMap<String, HashMap<String, String>>,
}

impl Config {
    pub fn parse(text: &str) -> Config {
        let mut values: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut section = String::new();
        for raw in text.lines() {
            let line = match raw.find('#') {
                Some(i) => &raw[..i],
                None => raw,
            }
            .trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            if let Some(eq) = line.find('=') {
                let key = line[..eq].trim().to_string();
                let val = line[eq + 1..].trim().to_string();
                values
                    .entry(section.clone())
                    .or_default()
                    .insert(key, val);
            }
        }
        Config { values }
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.values.get(section)?.get(key).map(|s| s.as_str())
    }

    /// Integer value with default - tuning lookups never fail hard;
    /// missing keys fall back to compiled-in ORACLE defaults, which are
    /// the documented original-game values.
    pub fn int_or(&self, section: &str, key: &str, default: i32) -> i32 {
        self.get(section, key)
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(default)
    }

    /// Boolean value with default - true/yes/1/on count as true.
    pub fn bool_or(&self, section: &str, key: &str, default: bool) -> bool {
        match self.get(section, key) {
            Some(v) => matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on"),
            None => default,
        }
    }

    pub fn get_or<'a>(&'a self, section: &str, key: &str, default: &'a str) -> &'a str {
        self.get(section, key).unwrap_or(default)
    }

    /// Every section name present in the document, sorted for deterministic
    /// enumeration. Section order is not preserved by the parse table, so
    /// callers that need a stable ordering (menus, registries) get it here.
    pub fn section_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.values.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }
}

/// Apply `section/key = value` edits to config text while preserving all
/// unrelated lines, ordering, comments, and section structure. Existing keys
/// are edited in place, keeping inline comments and the whitespace before
/// them. Missing keys are appended to the end of their existing section when
/// possible; missing sections are appended to the document. Every duplicate
/// occurrence of a key is rewritten to the same value, because
/// `Config::parse` otherwise lets the last duplicate win over the edit.
///
/// This is deliberately a pure text transform: host code owns file IO and
/// cg-core remains a deterministic parser/serializer model.
pub fn update_text(text: &str, edits: &[(&str, &str, &str)]) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut replaced = vec![false; edits.len()];
    let mut rewritten = String::with_capacity(text.len() + 128);
    let mut section = String::new();

    for raw in text.split_inclusive('\n') {
        let (body, ending) = if let Some(body) = raw.strip_suffix("\r\n") {
            (body, "\r\n")
        } else if let Some(body) = raw.strip_suffix('\n') {
            (body, "\n")
        } else {
            (raw, "")
        };
        let code_end = body.find('#').unwrap_or(body.len());
        let code = body[..code_end].trim();
        if code.starts_with('[') && code.ends_with(']') {
            section = code[1..code.len() - 1].trim().to_string();
            rewritten.push_str(raw);
            continue;
        }
        let mut edited_line = false;
        if let Some(eq) = body[..code_end].find('=') {
            let key = body[..eq].trim();
            for (index, (edit_section, edit_key, value)) in edits.iter().enumerate() {
                if *edit_section != section || *edit_key != key {
                    continue;
                }
                let mut prefix_end = eq + 1;
                while prefix_end < code_end && body.as_bytes()[prefix_end].is_ascii_whitespace() {
                    prefix_end += 1;
                }
                let mut suffix_start = code_end;
                while suffix_start > prefix_end && body.as_bytes()[suffix_start - 1].is_ascii_whitespace() {
                    suffix_start -= 1;
                }
                rewritten.push_str(&body[..prefix_end]);
                rewritten.push_str(value);
                rewritten.push_str(&body[suffix_start..]);
                rewritten.push_str(ending);
                replaced[index] = true;
                edited_line = true;
                break;
            }
        }
        if !edited_line {
            rewritten.push_str(raw);
        }
    }

    fn flush_section(
        out: &mut String,
        section: &str,
        edits: &[(&str, &str, &str)],
        replaced: &mut [bool],
        newline: &str,
    ) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        for (index, (edit_section, key, value)) in edits.iter().enumerate() {
            if !replaced[index] && *edit_section == section {
                out.push_str(key);
                out.push_str(" = ");
                out.push_str(value);
                out.push_str(newline);
                replaced[index] = true;
            }
        }
    }

    // Insert missing keys into their existing sections. Scanning the already
    // rewritten text keeps replacements stable and preserves every unrelated
    // byte; insertion happens immediately before the next section header.
    let mut final_text = String::with_capacity(rewritten.len() + 256);
    // The unsectioned prefix is the parser's empty-string root section. It
    // exists conceptually even when the document starts with a header.
    let mut current_section: Option<String> = Some(String::new());
    let mut seen_sections = std::collections::HashSet::new();
    seen_sections.insert(String::new());
    for raw in rewritten.split_inclusive('\n') {
        let body = raw.trim_end_matches(|ch| ch == '\r' || ch == '\n');
        let code_end = body.find('#').unwrap_or(body.len());
        let code = body[..code_end].trim();
        let is_section = code.starts_with('[') && code.ends_with(']');
        if is_section {
            if let Some(previous) = current_section.as_deref() {
                flush_section(&mut final_text, previous, edits, &mut replaced, newline);
            }
            let name = code[1..code.len() - 1].trim().to_string();
            seen_sections.insert(name.clone());
            current_section = Some(name);
        }
        final_text.push_str(raw);
    }
    if let Some(previous) = current_section.as_deref() {
        flush_section(&mut final_text, previous, edits, &mut replaced, newline);
    } else {
        flush_section(&mut final_text, "", edits, &mut replaced, newline);
    }

    // Sections absent from the original document are appended in edit order.
    for (index, (section, key, value)) in edits.iter().enumerate() {
        if replaced[index] {
            continue;
        }
        if !final_text.is_empty() && !final_text.ends_with('\n') {
            final_text.push_str(newline);
        }
        if !seen_sections.contains(*section) {
            if !final_text.is_empty() {
                final_text.push_str(newline);
            }
            final_text.push('[');
            final_text.push_str(section);
            final_text.push(']');
            final_text.push_str(newline);
            seen_sections.insert((*section).to_string());
        }
        final_text.push_str(key);
        final_text.push_str(" = ");
        final_text.push_str(value);
        final_text.push_str(newline);
        replaced[index] = true;
    }
    final_text
}

/// Easy/Advanced flight-model selector - the oracle menu variable `I`
/// (`DAT_00412634`). Both modes run the same caseD physics integrator;
/// the selector changes input-layer processing, damping response, and
/// whether pilot assists are forced on or optional. Spec:
/// `docs/specs/flight-controls-spec.md` §9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlightModel {
    /// Menu value 0: stronger damping response, byte6 assist bits
    /// 0x20/0x40 forced on, overtorque collective cap unconditional.
    Easy,
    /// Menu value 1: gentler damping response (control byte 7 bit 0x08),
    /// assists strictly optional per the configuration bits.
    Advanced,
}

impl FlightModel {
    pub fn parse(text: &str) -> Option<FlightModel> {
        match text.to_ascii_lowercase().as_str() {
            "easy" | "0" => Some(FlightModel::Easy),
            "advanced" | "1" => Some(FlightModel::Advanced),
            _ => None,
        }
    }
}

/// The five configurable pilot-assist bits - the oracle's configuration
/// byte `DAT_0041263c` / menu variable `Q`. These are INPUT-layer
/// processing options, not physics switches: they reshape the control
/// bytes before the shared caseD integrator consumes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PilotAssists {
    /// Q.0 / bit 0x01: control[2] = clamp(control[2] + control[0], ±0x7f).
    pub fantail_mix_cyclic: bool,
    /// Q.1 / bit 0x02: cyclic bytes scaled to 3/8 unless Right Shift
    /// momentarily reverses the state.
    pub limit_cyclic_range: bool,
    /// Q.3 / bit 0x08: cap collective at 0xcc when stress >= 0x190.
    /// In Easy mode the cap applies unconditionally regardless of this bit.
    pub limit_collective_overtorque: bool,
    /// Q.4 / bit 0x10: centred-stick horizontal damping assist (byte6 0x40).
    pub hover_hold: bool,
    /// Q.5 / bit 0x20: collective commands target altitude (byte6 0x20).
    pub vertical_stabilizer: bool,
}

impl PilotAssists {
    /// The oracle `EASY` menu token executes `or byte [cfg], 0x3b` -
    /// exactly these five bits together.
    pub const EASY_MASK: u32 = (1 << 0) | (1 << 1) | (1 << 3) | (1 << 4) | (1 << 5);

    pub fn bits(&self) -> u32 {
        (self.fantail_mix_cyclic as u32)
            | (self.limit_cyclic_range as u32) << 1
            | (self.limit_collective_overtorque as u32) << 3
            | (self.hover_hold as u32) << 4
            | (self.vertical_stabilizer as u32) << 5
    }

    pub fn from_bits(bits: u32) -> PilotAssists {
        PilotAssists {
            fantail_mix_cyclic: bits & 1 != 0,
            limit_cyclic_range: bits & (1 << 1) != 0,
            limit_collective_overtorque: bits & (1 << 3) != 0,
            hover_hold: bits & (1 << 4) != 0,
            vertical_stabilizer: bits & (1 << 5) != 0,
        }
    }

    /// Oracle defaults: every assist off except the Vertical Stabilizer,
    /// matching the long-standing shipped tuning default.
    pub fn oracle() -> PilotAssists {
        PilotAssists {
            fantail_mix_cyclic: false,
            limit_cyclic_range: false,
            limit_collective_overtorque: false,
            hover_hold: false,
            vertical_stabilizer: true,
        }
    }

    pub fn from_config(config: Option<&Config>) -> PilotAssists {
        let mut a = Self::oracle();
        if let Some(c) = config {
            // Canonical section is `[flight-assists]`, matching the Options
            // menu page. Legacy `[assist]` keys and the older `[flight]`
            // hover/vertical spellings remain read-only migration sources:
            // the first section that defines a key wins in that order.
            let assist_bool = |key: &str, default: bool| -> bool {
                for section in ["flight-assists", "assist", "flight"] {
                    if let Some(value) = c.get(section, key) {
                        return matches!(
                            value.to_ascii_lowercase().as_str(),
                            "true" | "yes" | "1" | "on"
                        );
                    }
                }
                default
            };
            a.fantail_mix_cyclic = assist_bool("fantail_mix_cyclic", a.fantail_mix_cyclic);
            a.limit_cyclic_range = assist_bool("limit_cyclic_range", a.limit_cyclic_range);
            a.limit_collective_overtorque =
                assist_bool("limit_collective_overtorque", a.limit_collective_overtorque);
            a.hover_hold = assist_bool("hover_hold", a.hover_hold);
            a.vertical_stabilizer = assist_bool("vertical_stabilizer", a.vertical_stabilizer);
        }
        a
    }
}

/// Flight tuning - the user-facing flight options. The oracle's internal
/// control-unit magnitudes are compiled constants of the legacy case-1
/// prototype in `crate::flight`, not user configuration: they were never
/// meaningful player settings, and the live caseD path does not consume
/// them at all.
#[derive(Debug, Clone, Copy)]
pub struct FlightTuning {
    /// Easy/Advanced selector - oracle menu variable `I`. Its static
    /// default in the oracle is zero (Easy).
    pub flight_model: FlightModel,
    /// The five configurable input-layer assist bits - oracle menu
    /// variable `Q`. Easy mode forces the byte6 stabilizer bits on top
    /// of these; see helicopter_dynamics::process_controls.
    pub assists: PilotAssists,
}

impl FlightTuning {
    /// Oracle defaults - the original game's values exactly as decoded.
    pub fn oracle() -> Self {
        FlightTuning {
            flight_model: FlightModel::Easy,
            assists: PilotAssists::oracle(),
        }
    }

    pub fn from_config(config: Option<&Config>) -> Self {
        let mut t = Self::oracle();
        if let Some(c) = config {
            // Canonical section is `[flight-assists]`; legacy `[flight]`
            // remains a read-only migration source.
            let model_text = c
                .get("flight-assists", "flight_model")
                .or_else(|| c.get("flight", "flight_model"));
            if let Some(model) = model_text.and_then(FlightModel::parse) {
                t.flight_model = model;
            }
            t.assists = PilotAssists::from_config(config);
        }
        t
    }
}

/// One configurable input action. `default` and `oracle` are comma-separated
/// binding lists. A binding is either a key name (`Down`, `A`, `F1`) or a
/// chord (`Alt+E`, `Ctrl+F1`); the input crate owns translation to host key
/// codes so cg-core remains presentation-independent.
#[derive(Debug, Clone, Copy)]
pub struct KeybindSpec {
    pub action: &'static str,
    pub section: &'static str,
    pub default: &'static str,
    pub oracle: &'static str,
}

pub const CYCLIC_FORWARD: &str = "cyclic_forward";
pub const CYCLIC_AFT: &str = "cyclic_aft";
pub const CYCLIC_LEFT: &str = "cyclic_left";
pub const CYCLIC_RIGHT: &str = "cyclic_right";
pub const PEDAL_LEFT: &str = "pedal_left";
pub const PEDAL_RIGHT: &str = "pedal_right";
pub const CYCLIC_LIMIT_OVERRIDE: &str = "cyclic_limit_override";
pub const FIRE: &str = "fire";
pub const TARGET_CYCLE: &str = "target_cycle";
pub const TARGET_BREAK: &str = "target_break";
pub const MENU_UP: &str = "menu_up";
pub const MENU_DOWN: &str = "menu_down";
pub const MENU_LEFT: &str = "menu_left";
pub const MENU_RIGHT: &str = "menu_right";
pub const MENU_ACCEPT: &str = "menu_accept";
pub const MENU_BACK: &str = "menu_back";
pub const MISSION_EXIT: &str = "mission_exit";
pub const MISSION_END: &str = "mission_end";
pub const DEBRIEF_RESTART: &str = "debrief_restart";
pub const DEBRIEF_EXIT: &str = "debrief_exit";
pub const DEBRIEF_PLAYBACK: &str = "debrief_playback";
pub const REPLAY_TAKEOVER: &str = "replay_takeover";
pub const MP_RESPAWN: &str = "mp_respawn";
pub const TEAM_MATE_ORDERS: &str = "team_mate_orders";
pub const CHAT_CHEAT: &str = "chat_cheat";
pub const SIM_PAUSE: &str = "sim_pause";
pub const ALTITUDE_LOCK_ENTRY: &str = "altitude_lock_entry";
pub const MENU_DECREMENT: &str = "menu_decrement";
pub const MENU_INCREMENT: &str = "menu_increment";
pub const VEHICLE_FORWARD: &str = "vehicle_forward";
pub const VEHICLE_REVERSE: &str = "vehicle_reverse";
pub const VEHICLE_STEER_LEFT: &str = "vehicle_steer_left";
pub const VEHICLE_STEER_RIGHT: &str = "vehicle_steer_right";
pub const VEHICLE_BRAKE: &str = "vehicle_brake";
pub const TURRET_LEFT: &str = "turret_left";
pub const TURRET_RIGHT: &str = "turret_right";
pub const TURRET_UP: &str = "turret_up";
pub const TURRET_DOWN: &str = "turret_down";
pub const TURRET_RECENTER: &str = "turret_recenter";

/// Every bindable input action in the game. The shipped config contains one
/// explicitly labeled entry for each row; missing entries fall back to these
/// oracle-derived defaults. Keeping the table as data is also the regression
/// audit: input dispatch is not allowed to invent additional physical-key
/// paths outside these actions.
pub const KEYBIND_SPECS: &[KeybindSpec] = &[
    // Cyclic - the oracle's arrows/numpad layout, including diagonal keys
    // feeding both axes.
    KeybindSpec { action: CYCLIC_FORWARD, section: "cyclic", default: "Up,Numpad8,Numpad9,Numpad7", oracle: "Up,Numpad8,Numpad9,Numpad7" },
    KeybindSpec { action: CYCLIC_AFT, section: "cyclic", default: "Down,Numpad2,Numpad3,Numpad1", oracle: "Down,Numpad2,Numpad3,Numpad1" },
    KeybindSpec { action: CYCLIC_LEFT, section: "cyclic", default: "Left,Numpad4,Numpad7,Numpad1,gamepad:left_x-", oracle: "Left,Numpad4,Numpad7,Numpad1" },
    KeybindSpec { action: CYCLIC_RIGHT, section: "cyclic", default: "Right,Numpad6,Numpad9,Numpad3,gamepad:left_x+", oracle: "Right,Numpad6,Numpad9,Numpad3" },
    KeybindSpec { action: CYCLIC_LIMIT_OVERRIDE, section: "cyclic", default: "RightShift", oracle: "RightShift" },

    // Fantail pedals - positive is S/nose-right in the oracle control byte.
    KeybindSpec { action: PEDAL_LEFT, section: "pedals", default: "A,Numpad0", oracle: "A,Numpad0" },
    KeybindSpec { action: PEDAL_RIGHT, section: "pedals", default: "S,NumpadDecimal", oracle: "S,NumpadDecimal" },

    // Persistent collective detents plus the momentary endpoint overrides.
    KeybindSpec { action: "collective_preset_0", section: "collective", default: "Backquote,NumLock", oracle: "Backquote,NumLock" },
    KeybindSpec { action: "collective_preset_10", section: "collective", default: "1", oracle: "1" },
    KeybindSpec { action: "collective_preset_20", section: "collective", default: "2", oracle: "2" },
    KeybindSpec { action: "collective_preset_30", section: "collective", default: "3", oracle: "3" },
    KeybindSpec { action: "collective_preset_40", section: "collective", default: "4", oracle: "4" },
    KeybindSpec { action: "collective_preset_50", section: "collective", default: "5", oracle: "5" },
    KeybindSpec { action: "collective_normal_detent", section: "collective", default: "NumpadMultiply", oracle: "NumpadMultiply" },
    KeybindSpec { action: "collective_preset_60", section: "collective", default: "6", oracle: "6" },
    KeybindSpec { action: "collective_preset_70", section: "collective", default: "7", oracle: "7" },
    KeybindSpec { action: "collective_preset_80", section: "collective", default: "8", oracle: "8" },
    KeybindSpec { action: "collective_preset_90", section: "collective", default: "9", oracle: "9" },
    KeybindSpec { action: "collective_preset_100", section: "collective", default: "0,NumpadDivide", oracle: "0,NumpadDivide" },
    KeybindSpec { action: "collective_momentary_up", section: "collective", default: "Equal,NumpadAdd", oracle: "Equal,NumpadAdd" },
    KeybindSpec { action: "collective_momentary_down", section: "collective", default: "Minus,NumpadSubtract", oracle: "Minus,NumpadSubtract" },
    // Momentary rate adjustment of the persistent collective lever. The
    // oracle keyboard scheme has no rate keys (detents and endpoint
    // overrides only), so the oracle-reset column clears them; the shipped
    // defaults put them on the gamepad shoulder buttons.
    KeybindSpec { action: "collective_up", section: "collective", default: "gamepad:right_bumper", oracle: "" },
    KeybindSpec { action: "collective_down", section: "collective", default: "gamepad:left_bumper", oracle: "" },

    // Flight-system and actuator keys. The rotor, gear, and bay actions are
    // edge-triggered actuator pulses; the airframe owns their travel state.
    KeybindSpec { action: "landing_gear", section: "flight-system", default: "G,gamepad:dpad_down", oracle: "G" },
    KeybindSpec { action: "bay_doors", section: "flight-system", default: "F,Backslash,gamepad:dpad_up", oracle: "F,Backslash" },
    KeybindSpec { action: "rotor_engine", section: "flight-system", default: "Alt+E", oracle: "Alt+E" },
    KeybindSpec { action: "hover_hold_toggle", section: "flight-system", default: "J", oracle: "J" },
    KeybindSpec { action: "altitude_lock_set", section: "flight-system", default: "K", oracle: "K" },
    KeybindSpec { action: "altitude_lock_toggle", section: "flight-system", default: "L", oracle: "L" },
    KeybindSpec { action: ALTITUDE_LOCK_ENTRY, section: "flight-system", default: "Alt+K,Alt+L", oracle: "Alt+K,Alt+L" },

    // Weapons.
    KeybindSpec { action: FIRE, section: "weapons", default: "Space,Numpad5,gamepad:right_trigger", oracle: "Space,Numpad5" },
    KeybindSpec { action: "select_cannon", section: "weapons", default: "Z", oracle: "Z" },
    KeybindSpec { action: "select_rockets", section: "weapons", default: "X", oracle: "X" },
    KeybindSpec { action: "select_stingers", section: "weapons", default: "C", oracle: "C" },
    KeybindSpec { action: "select_hellfires", section: "weapons", default: "V", oracle: "V" },
    KeybindSpec { action: "select_artillery", section: "weapons", default: "B", oracle: "B" },
    KeybindSpec { action: "select_wingman", section: "weapons", default: "N", oracle: "N" },
    KeybindSpec { action: "weapon_cycle_previous", section: "weapons", default: "BracketLeft,gamepad:back", oracle: "BracketLeft" },
    KeybindSpec { action: "weapon_cycle_next", section: "weapons", default: "BracketRight,gamepad:west", oracle: "BracketRight" },
    // Non-oracle convenience: steps the host-side rocket burst-mode input
    // preset (1x/2x/4x/8x/auto). The oracle has no such control, so the row
    // ships unbound and oracle-reset clears it. It is deliberately not a
    // chord on X: plain bindings are modifier-tolerant, so Ctrl+X would
    // also re-trigger select_rockets on every step.
    KeybindSpec { action: "rocket_burst_cycle", section: "weapons", default: "unbound", oracle: "" },

    // Targeting and navigation.
    KeybindSpec { action: TARGET_CYCLE, section: "targeting", default: "Enter,CapsLock,gamepad:north", oracle: "Enter,CapsLock" },
    KeybindSpec { action: TARGET_BREAK, section: "targeting", default: "Backspace,gamepad:east", oracle: "Backspace" },
    KeybindSpec { action: "target_hold", section: "targeting", default: "Tab", oracle: "Tab" },
    KeybindSpec { action: "target_memory_mode", section: "targeting", default: "Ctrl+Tab,Alt+Tab", oracle: "Ctrl+Tab,Alt+Tab" },
    KeybindSpec { action: "target_mode_toggle", section: "targeting", default: "Q,gamepad:dpad_left", oracle: "Q" },
    KeybindSpec { action: "waypoint_cycle", section: "targeting", default: "W,gamepad:dpad_right", oracle: "W" },
    KeybindSpec { action: "target_memory_heading", section: "targeting", default: "O", oracle: "O" },
    KeybindSpec { action: "target_memory_priority", section: "targeting", default: "P", oracle: "P" },
    KeybindSpec { action: "object_view_cycle", section: "targeting", default: "U", oracle: "U" },

    // Camera table row 0x00..0x0b - the oracle's unmodified F-key row.
    KeybindSpec { action: "camera_mode_0", section: "camera", default: "F1", oracle: "F1" },
    KeybindSpec { action: "camera_mode_1", section: "camera", default: "F2", oracle: "F2" },
    KeybindSpec { action: "camera_mode_2", section: "camera", default: "F3", oracle: "F3" },
    KeybindSpec { action: "camera_mode_3", section: "camera", default: "F4", oracle: "F4" },
    KeybindSpec { action: "camera_mode_4", section: "camera", default: "F5", oracle: "F5" },
    KeybindSpec { action: "camera_mode_5", section: "camera", default: "F6", oracle: "F6" },
    KeybindSpec { action: "camera_mode_6", section: "camera", default: "F7", oracle: "F7" },
    KeybindSpec { action: "camera_mode_7", section: "camera", default: "F8", oracle: "F8" },
    KeybindSpec { action: "camera_mode_8", section: "camera", default: "F9", oracle: "F9" },
    KeybindSpec { action: "camera_mode_9", section: "camera", default: "F10", oracle: "F10" },
    KeybindSpec { action: "camera_mode_10", section: "camera", default: "F11", oracle: "F11" },
    KeybindSpec { action: "camera_mode_11", section: "camera", default: "F12", oracle: "F12" },
    // Camera table row 0x0c..0x17 - the oracle's Alt/Ctrl-modified row.
    KeybindSpec { action: "camera_mode_12", section: "camera", default: "Alt+F1,Ctrl+F1", oracle: "Alt+F1,Ctrl+F1" },
    KeybindSpec { action: "camera_mode_13", section: "camera", default: "Alt+F2,Ctrl+F2", oracle: "Alt+F2,Ctrl+F2" },
    KeybindSpec { action: "camera_mode_14", section: "camera", default: "Alt+F3,Ctrl+F3", oracle: "Alt+F3,Ctrl+F3" },
    KeybindSpec { action: "camera_mode_15", section: "camera", default: "Alt+F4,Ctrl+F4", oracle: "Alt+F4,Ctrl+F4" },
    KeybindSpec { action: "camera_mode_16", section: "camera", default: "Alt+F5,Ctrl+F5", oracle: "Alt+F5,Ctrl+F5" },
    KeybindSpec { action: "camera_mode_17", section: "camera", default: "Alt+F6,Ctrl+F6", oracle: "Alt+F6,Ctrl+F6" },
    KeybindSpec { action: "camera_mode_18", section: "camera", default: "Alt+F7,Ctrl+F7", oracle: "Alt+F7,Ctrl+F7" },
    KeybindSpec { action: "camera_mode_19", section: "camera", default: "Alt+F8,Ctrl+F8", oracle: "Alt+F8,Ctrl+F8" },
    KeybindSpec { action: "camera_mode_20", section: "camera", default: "Alt+F9,Ctrl+F9", oracle: "Alt+F9,Ctrl+F9" },
    KeybindSpec { action: "camera_mode_21", section: "camera", default: "Alt+F10,Ctrl+F10", oracle: "Alt+F10,Ctrl+F10" },
    KeybindSpec { action: "camera_mode_22", section: "camera", default: "Alt+F11,Ctrl+F11", oracle: "Alt+F11,Ctrl+F11" },
    KeybindSpec { action: "camera_mode_23", section: "camera", default: "Alt+F12,Ctrl+F12", oracle: "Alt+F12,Ctrl+F12" },
    // View-cycle stepping through the configured `[camera] view_cycle` list.
    // Non-oracle convenience actions: the oracle has no cycle command, so
    // oracle-reset clears them; the shipped defaults use the shoulder
    // buttons (shared with the collective slew, matching the shipped
    // [collective] rows).
    KeybindSpec { action: "view_cycle_next", section: "camera", default: "gamepad:right_bumper", oracle: "" },
    KeybindSpec { action: "view_cycle_previous", section: "camera", default: "gamepad:left_bumper", oracle: "" },

    // Freelook and zoom.
    KeybindSpec { action: "freelook_left", section: "freelook", default: "Home", oracle: "Home" },
    KeybindSpec { action: "freelook_right", section: "freelook", default: "End", oracle: "End" },
    KeybindSpec { action: "freelook_pitch_down", section: "freelook", default: "Delete", oracle: "Delete" },
    KeybindSpec { action: "freelook_pitch_up", section: "freelook", default: "PageDown", oracle: "PageDown" },
    KeybindSpec { action: "freelook_recenter", section: "freelook", default: "Insert,PageUp", oracle: "Insert,PageUp" },
    KeybindSpec { action: "optical_zoom_in", section: "zoom", default: "Semicolon", oracle: "Semicolon" },
    KeybindSpec { action: "optical_zoom_out", section: "zoom", default: "Quote", oracle: "Quote" },
    KeybindSpec { action: "zoom_fine", section: "zoom", default: "RightShift", oracle: "RightShift" },
    KeybindSpec { action: "mfd_zoom_in", section: "zoom", default: "Period", oracle: "Period" },
    KeybindSpec { action: "mfd_zoom_out", section: "zoom", default: "Comma", oracle: "Comma" },
    // Zoom-preset stepping - a non-oracle convenience input like the view
    // cycle, so it ships unbound. Each press selects the next entry of the
    // `[zoom] zoom_presets` percentage list.
    KeybindSpec { action: "zoom_preset_step", section: "zoom", default: "unbound", oracle: "" },

    // HUD, map, and help.
    KeybindSpec { action: "hud_detail", section: "hud", default: "D", oracle: "D" },
    KeybindSpec { action: "hud_color", section: "hud", default: "H", oracle: "H" },
    KeybindSpec { action: "map_detail", section: "hud", default: "I", oracle: "I" },
    KeybindSpec { action: "help_overlay", section: "hud", default: "Slash", oracle: "Slash" },

    // In-flight team-mate orders modal. The oracle M-scan handler opens the
    // `>MATE` FONTMGR record; the digit keys are captured inside that modal
    // and are not separately bindable actions.
    KeybindSpec { action: TEAM_MATE_ORDERS, section: "team-mate", default: "M", oracle: "M" },

    // Menu shell and mission exit.
    KeybindSpec { action: MENU_UP, section: "menu", default: "Up,gamepad:dpad_up", oracle: "Up" },
    KeybindSpec { action: MENU_DOWN, section: "menu", default: "Down,gamepad:dpad_down", oracle: "Down" },
    KeybindSpec { action: MENU_LEFT, section: "menu", default: "Left,gamepad:dpad_left", oracle: "Left" },
    KeybindSpec { action: MENU_RIGHT, section: "menu", default: "Right,gamepad:dpad_right", oracle: "Right" },
    KeybindSpec { action: MENU_ACCEPT, section: "menu", default: "Enter,gamepad:south", oracle: "Enter" },
    KeybindSpec { action: MENU_BACK, section: "menu", default: "Escape,gamepad:east", oracle: "Escape" },
    // BAR0 options rows: oracle decrement/increment keys for cyclic values.
    KeybindSpec { action: MENU_DECREMENT, section: "menu", default: "Minus,NumpadSubtract", oracle: "Minus,NumpadSubtract" },
    KeybindSpec { action: MENU_INCREMENT, section: "menu", default: "Equal,NumpadAdd", oracle: "Equal,NumpadAdd" },
    // BAR0 options-overlay category steps - a non-oracle convenience pair
    // so shoulder buttons (or any input) can step tabs alongside the
    // left/right navigation pair. Oracle-reset clears them.
    KeybindSpec { action: "menu_tab_left", section: "menu", default: "gamepad:left_bumper", oracle: "" },
    KeybindSpec { action: "menu_tab_right", section: "menu", default: "gamepad:right_bumper", oracle: "" },
    KeybindSpec { action: MISSION_EXIT, section: "menu", default: "Escape,gamepad:start", oracle: "Escape" },
    // Oracle pause key ( Pause / NumLock-adjacent hardware key).
    KeybindSpec { action: SIM_PAUSE, section: "menu", default: "Pause,gamepad:back", oracle: "Pause" },
    // Oracle chat/cheat line key.
    KeybindSpec { action: CHAT_CHEAT, section: "menu", default: "R", oracle: "R" },
    // Oracle end-of-mission keys. Unmodified scan 0x12 (E) injects pending
    // command 0x0f only while a win/lose latch is nonzero. In the resulting
    // debrief the digit row is scanned by physical scancode: digit 1 restarts,
    // digit 2 emits exit command 0x0e, and digit 3 enters playback.
    KeybindSpec { action: MISSION_END, section: "menu", default: "E,gamepad:south", oracle: "E" },
    KeybindSpec { action: DEBRIEF_RESTART, section: "menu", default: "1,gamepad:south", oracle: "1" },
    KeybindSpec { action: DEBRIEF_EXIT, section: "menu", default: "2,gamepad:east", oracle: "2" },
    KeybindSpec { action: DEBRIEF_PLAYBACK, section: "menu", default: "3", oracle: "3" },
    // TAKE/Alt+T converts active playback into recording at the cut point.
    KeybindSpec { action: REPLAY_TAKEOVER, section: "menu", default: "Alt+T", oracle: "Alt+T" },
    // Multiplayer-only respawn request under the `manual_respawn` death
    // policy - packed as control command 0x04 on the dead lane's record.
    KeybindSpec { action: MP_RESPAWN, section: "menu", default: "T,gamepad:south", oracle: "T" },

    // Ground-vehicle driving (player-ground-vehicles spec §2.1). These are
    // new arcade actions with no oracle counterpart: the oracle never had
    // player-driven vehicles, so the oracle-reset column ships unbound.
    // Defaults reuse the cyclic/pedal physical keys - those helicopter
    // systems have no meaning on a ground platform, so the overlap never
    // fires in practice.
    KeybindSpec { action: VEHICLE_FORWARD, section: "vehicle", default: "Up,Numpad8", oracle: "" },
    KeybindSpec { action: VEHICLE_REVERSE, section: "vehicle", default: "Down,Numpad2", oracle: "" },
    KeybindSpec { action: VEHICLE_STEER_LEFT, section: "vehicle", default: "Left,Numpad4", oracle: "" },
    KeybindSpec { action: VEHICLE_STEER_RIGHT, section: "vehicle", default: "Right,Numpad6", oracle: "" },
    KeybindSpec { action: VEHICLE_BRAKE, section: "vehicle", default: "LeftShift", oracle: "" },

    // Manual turret slew. J/L/I/K sit on helicopter flight-system keys
    // that are inert on a ground platform; the recenter action shares the
    // multiplayer respawn key, which is meaningful only while dead.
    KeybindSpec { action: TURRET_LEFT, section: "turret", default: "J", oracle: "" },
    KeybindSpec { action: TURRET_RIGHT, section: "turret", default: "L", oracle: "" },
    KeybindSpec { action: TURRET_UP, section: "turret", default: "I", oracle: "" },
    KeybindSpec { action: TURRET_DOWN, section: "turret", default: "K", oracle: "" },
    KeybindSpec { action: TURRET_RECENTER, section: "turret", default: "T", oracle: "" },
];

fn parse_binding_list(value: &str) -> Vec<String> {
    if matches!(value.trim().to_ascii_lowercase().as_str(), "" | "none" | "unbound") {
        return Vec::new();
    }
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// Complete input binding table plus user axis-inversion preferences. Every
/// gameplay, camera, HUD, weapon, targeting, collective, and menu input is
/// represented here; runtime dispatch must consume actions from this table
/// rather than hard-coded physical keys.
#[derive(Debug, Clone)]
pub struct Keybinds {
    bindings: HashMap<String, Vec<String>>,
    /// Reverse longitudinal cyclic after the semantic input is formed and
    /// before conversion into oracle control bytes. Oracle default false: Up
    /// is forward/nose-down and Down is aft/nose-up.
    pub invert_pitch: bool,
    /// Reverse lateral cyclic. Oracle default false.
    pub invert_roll: bool,
    /// Reverse pedal direction. Oracle default false: A is nose-left and S
    /// is nose-right.
    pub invert_yaw: bool,
}

impl Keybinds {
    pub fn defaults() -> Self {
        let bindings = KEYBIND_SPECS
            .iter()
            .map(|spec| (spec.action.to_string(), parse_binding_list(spec.default)))
            .collect();
        Keybinds {
            bindings,
            invert_pitch: false,
            invert_roll: false,
            invert_yaw: false,
        }
    }

    pub fn from_config(config: Option<&Config>) -> Self {
        let mut k = Self::defaults();
        if let Some(c) = config {
            for spec in KEYBIND_SPECS {
                if let Some(value) = c.get(spec.section, spec.action) {
                    k.bindings
                        .insert(spec.action.to_string(), parse_binding_list(value));
                }
            }
            // Canonical section is `[controls]`, matching the Options menu
            // page; legacy `[axes]` remains a read-only migration source.
            let inversion = |key: &str, default: bool| -> bool {
                if let Some(value) = c.get("controls", key) {
                    matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on")
                } else {
                    c.bool_or("axes", key, default)
                }
            };
            k.invert_pitch = inversion("invert_pitch", k.invert_pitch);
            k.invert_roll = inversion("invert_roll", k.invert_roll);
            k.invert_yaw = inversion("invert_yaw", k.invert_yaw);
        }
        k
    }

    pub fn keys(&self, action: &str) -> &[String] {
        self.bindings.get(action).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Canonical comma-separated binding text for config serialization.
    pub fn binding_text(&self, action: &str) -> String {
        let keys = self.keys(action);
        if keys.is_empty() {
            "unbound".to_string()
        } else {
            keys.join(",")
        }
    }

    pub fn spec(action: &str) -> Option<&'static KeybindSpec> {
        KEYBIND_SPECS.iter().find(|spec| spec.action == action)
    }

    pub fn set_keys(&mut self, action: &str, keys: &[&str]) {
        self.bindings.insert(
            action.to_string(),
            keys.iter().map(|key| (*key).to_string()).collect(),
        );
    }

    pub fn action_names() -> impl Iterator<Item = &'static str> {
        KEYBIND_SPECS.iter().map(|spec| spec.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_comments() {
        let c = Config::parse("[flight]\ngravity = 512 # per tick\n\n[keys]\nforward = KeyI\n");
        assert_eq!(c.int_or("flight", "gravity", 0), 512);
        assert_eq!(c.get_or("keys", "forward", "KeyW"), "KeyI");
    }

    #[test]
    fn missing_keys_fall_back_to_oracle_defaults() {
        let t = FlightTuning::from_config(None);
        assert_eq!(t.flight_model, FlightModel::Easy);
        assert!(t.assists.vertical_stabilizer);
        // Canonical `[flight-assists]` wins; legacy `[flight]` migrates.
        let canonical = Config::parse("[flight-assists]\nflight_model = advanced\n");
        assert_eq!(
            FlightTuning::from_config(Some(&canonical)).flight_model,
            FlightModel::Advanced
        );
        let legacy = Config::parse("[flight]\nflight_model = advanced\nhover_hold = true\n");
        let migrated = FlightTuning::from_config(Some(&legacy));
        assert_eq!(migrated.flight_model, FlightModel::Advanced);
        assert!(migrated.assists.hover_hold);
        let both = Config::parse(
            "[flight-assists]\nflight_model = easy\n[flight]\nflight_model = advanced\n",
        );
        assert_eq!(
            FlightTuning::from_config(Some(&both)).flight_model,
            FlightModel::Easy,
            "the canonical section wins over the legacy migration source"
        );
        // Legacy `[assist]` keys still migrate.
        let legacy_assist = Config::parse("[assist]\nlimit_cyclic_range = true\n");
        assert!(FlightTuning::from_config(Some(&legacy_assist))
            .assists
            .limit_cyclic_range);
    }

    #[test]
    fn update_text_rewrites_values_without_losing_comments_or_unknown_lines() {
        let source = "# heading\n[video]\nresolution = 1280x800       # internal size\ncustom = keep\n\n[axes]\ninvert_pitch = false\n";
        let edited = update_text(
            source,
            &[
                ("video", "resolution", "1900x1200"),
                ("axes", "invert_pitch", "true"),
                ("axes", "invert_roll", "true"),
            ],
        );
        assert!(edited.contains("# heading"));
        assert!(edited.contains("resolution = 1900x1200       # internal size"));
        assert!(edited.contains("custom = keep"));
        assert!(edited.contains("invert_pitch = true"));
        assert!(edited.contains("invert_roll = true"));
        let parsed = Config::parse(&edited);
        assert_eq!(parsed.get("video", "resolution"), Some("1900x1200"));
        assert_eq!(parsed.get("axes", "invert_roll"), Some("true"));
    }

    #[test]
    fn update_text_rewrites_every_duplicate_so_the_parser_cannot_revive_a_stale_value() {
        let edited = update_text(
            "[axes]\ninvert_pitch = false\ninvert_pitch = false # user override\n",
            &[("axes", "invert_pitch", "true")],
        );
        assert!(edited.contains("invert_pitch = true\n"));
        assert!(edited.contains("invert_pitch = true # user override"));
        assert_eq!(Config::parse(&edited).get("axes", "invert_pitch"), Some("true"));
    }

    #[test]
    fn update_text_inserts_missing_root_keys_without_inventing_an_empty_section_header() {
        let edited = update_text("rooted = keep\n[video]\nresolution = 640x480\n", &[("", "root_new", "1")]);
        assert!(edited.contains("rooted = keep\nroot_new = 1\n[video]"));
        assert!(!edited.contains("[]"));
        assert_eq!(Config::parse(&edited).get("", "root_new"), Some("1"));
    }

    #[test]
    fn update_text_separates_insertions_from_a_final_line_without_newline() {
        let edited = update_text("[video]\nresolution = 640x480", &[("video", "gamma", "2")]);
        assert!(edited.contains("resolution = 640x480\ngamma = 2\n"));
        assert_eq!(Config::parse(&edited).get("video", "gamma"), Some("2"));
    }

    #[test]
    fn update_text_appends_missing_sections() {
        let edited = update_text("[video]\nresolution = 640x480\n", &[("axes", "invert_yaw", "true")]);
        assert!(edited.contains("[video]\nresolution = 640x480\n"));
        assert!(edited.contains("[axes]\ninvert_yaw = true\n"));
    }
}
