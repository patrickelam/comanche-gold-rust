# Controls

This is the player-facing input reference. It describes the configurable actions in `comanche.cfg` and the retail-compatible defaults in [`engine/comanche.cfg.example`](../engine/comanche.cfg.example).

Keys are not hard-reserved. Arrows, letters, function keys, numpad keys, Escape, and weapon keys can all be rebound or unbound.

Byte-level input decoding and the original joystick behavior are documented in [`specs/flight-controls-spec.md`](specs/flight-controls-spec.md); this file does not repeat that material.

## Configuration file

Bindings use sections and comma-separated alternatives:

```ini
[section]
action_name = Key,Alternate Key,Modifier+Chord
```

Examples of accepted key names:

- `A` or `KeyA`
- `5` or `Digit5`
- `Down` or `ArrowDown`
- `Esc` or `Escape`
- `Alt+E`, `Ctrl+Tab`, `Ctrl+F1`

Generic `Alt`, `Ctrl`, and `Shift` accept either side. `LeftAlt`, `RightAlt`, `LeftCtrl`, `RightCtrl`, `LeftShift`, and `RightShift` select a specific side. Use `none` or `unbound` to remove a binding.

Example:

```ini
[camera]
camera_mode_0 = F1,Y
camera_mode_1 = F2,U
camera_mode_5 = unbound
```

If two actions share a key, both can match. Plain bindings are modifier-tolerant: if `E` and `Alt+E` are different actions, pressing `Alt+E` can match both. Avoid overlaps when the commands must be exclusive.

## Flight axes

Retail axis directions are preserved internally. Inversion only changes player input preference; it does not change the simulation's control-byte signs.

```ini
[axes]
invert_pitch = false
invert_roll = false
invert_yaw = false
```

### Cyclic

| Action | Default | Meaning |
|---|---|---|
| `cyclic_forward` | `Up,Numpad8,Numpad9,Numpad7` | forward cyclic / nose-down |
| `cyclic_aft` | `Down,Numpad2,Numpad3,Numpad1` | aft cyclic / nose-up |
| `cyclic_left` | `Left,Numpad4,Numpad7,Numpad1` | left cyclic / bank left |
| `cyclic_right` | `Right,Numpad6,Numpad9,Numpad3` | right cyclic / bank right |
| `cyclic_limit_override` | `RightShift` | momentarily reverses Limit Cyclic Range |

Numpad 1/3/7/9 are diagonals and feed both cyclic axes.

### Pedals

| Action | Default | Meaning |
|---|---|---|
| `pedal_left` | `A,Numpad0` | yaw nose left |
| `pedal_right` | `S,NumpadDecimal` | yaw nose right |

The pedals control yaw rate only. They do not directly roll or pitch the helicopter. The numpad keys are the non-extended numpad keys, not the editing-cluster Insert/Delete keys.

### Collective

Collective presets are persistent lever positions. Digit keys do not nudge the lever up or down; they select detents.

| Action | Default | Lever |
|---|---|---:|
| `collective_preset_0` | `Backquote,NumLock` | 0% |
| `collective_preset_10` through `collective_preset_90` | `1` through `9` | 10% through 90% |
| `collective_preset_100` | `0,NumpadDivide` | 100% |
| `collective_normal_detent` | `NumpadMultiply` | 50% normal detent |
| `collective_momentary_up` | `Equal,NumpadAdd` | maximum while held |
| `collective_momentary_down` | `Minus,NumpadSubtract` | minimum while held |

The momentary-down input wins if both momentary endpoints are held.

## Flight systems

| Action | Default | Meaning |
|---|---|---|
| `landing_gear` | `G` | landing-gear actuator |
| `bay_doors` | `F,Backslash` | weapon-bay actuator |
| `rotor_engine` | `Alt+E` | rotor/engine actuator |
| `hover_hold_toggle` | `J` | toggle Hover Hold |
| `altitude_lock_set` | `K` | set altitude lock |
| `altitude_lock_toggle` | `L` | toggle altitude lock |
| `altitude_lock_entry` | `Alt+K,Alt+L` | numeric altitude entry |

Unmodified `E` is not the rotor control. It belongs to the mission-end path.

For numeric altitude entry, type up to four digits, use Backspace to edit or Escape to cancel, and press Enter to accept.

## Weapons

| Action | Default | Meaning |
|---|---|---|
| `fire` | `Space,Numpad5` | fire selected weapon |
| `select_cannon` | `Z` | select cannon |
| `select_rockets` | `X` | select rockets |
| `select_stingers` | `C` | select Stingers |
| `select_hellfires` | `V` | select Hellfires |
| `select_artillery` | `B` | select artillery |
| `select_wingman` | `N` | wingman/team weapon handoff |
| `weapon_cycle_previous` | `BracketLeft` | previous available weapon |
| `weapon_cycle_next` | `BracketRight` | next available weapon |

Direct selection works only for weapons in the mission inventory. Sidewinders are reached through the weapon-cycle actions.

Ctrl is not part of the retail fire path used by Space and numpad 5, so it is not in the default binding. It can still be bound manually as `ControlLeft` or `ControlRight`.

## Targeting and navigation

| Action | Default | Meaning |
|---|---|---|
| `target_cycle` | `Enter,CapsLock` | cycle targets / request scan |
| `target_break` | `Backspace` | break target lock |
| `target_hold` | `Tab` | target-memory mode plus immediate rebuild |
| `target_memory_mode` | `Ctrl+Tab,Alt+Tab` | target-memory mode without immediate rebuild |
| `target_mode_toggle` | `Q` | toggle target-acquisition mode |
| `waypoint_cycle` | `W` | cycle waypoint |
| `target_memory_heading` | `O` | heading memory mode |
| `target_memory_priority` | `P` | priority memory mode |
| `object_view_cycle` | `U` | cycle external viewed object |

Plain `U` is a convenience binding. The decoded retail shell path used modified Ctrl/Alt+U chords, so exact retail behavior can be restored by rebinding the action.

## Cameras

Every camera row is independently bindable as `camera_mode_0` through `camera_mode_23` in the `[camera]` section. Function keys are not required.

| Action | Default | Camera |
|---|---|---|
| `camera_mode_0` | `F1` | Forward Cockpit |
| `camera_mode_1` | `F2` | Full Screen Cockpit |
| `camera_mode_2` | `F3` | Left Cockpit |
| `camera_mode_3` | `F4` | Right Cockpit |
| `camera_mode_4` | `F5` | Fly-by CAM |
| `camera_mode_5` | `F6` | External Chase |
| `camera_mode_6` | `F7` | Left MFD Close-up |
| `camera_mode_7` | `F8` | Right MFD Close-up |
| `camera_mode_8` | `F9` | Enemy View |
| `camera_mode_9` | `F10` | Your View of Enemy |
| `camera_mode_10` | `F11` | Team Mate View |
| `camera_mode_11` | `F12` | External Team Mate |
| `camera_mode_12` | `Alt+F1,Ctrl+F1` | Spin Cam |
| `camera_mode_13` | `Alt+F2,Ctrl+F2` | Letterbox |
| `camera_mode_14` | `Alt+F3,Ctrl+F3` | Full Screen Left |
| `camera_mode_15` | `Alt+F4,Ctrl+F4` | Full Screen Right |
| `camera_mode_16` | `Alt+F5,Ctrl+F5` | Drop CAM |
| `camera_mode_17` | `Alt+F6,Ctrl+F6` | External Front |
| `camera_mode_18` | `Alt+F7,Ctrl+F7` | Rear 3/4 |
| `camera_mode_19` | `Alt+F8,Ctrl+F8` | Front 3/4 |
| `camera_mode_20` | `Alt+F9,Ctrl+F9` | Enemy View |
| `camera_mode_21` | `Alt+F10,Ctrl+F10` | Missile View |
| `camera_mode_22` | `Alt+F11,Ctrl+F11` | Team Mate View |
| `camera_mode_23` | `Alt+F12,Ctrl+F12` | VR Headset Tracking |

`see_blades_from_inside = true` in `[camera]` keeps the ownship rotor visible in cockpit modes that permit it.

### View cycling

`view_cycle_next` and `view_cycle_previous` step through the `[camera] view_cycle` list instead of selecting one fixed mode. Both ship unbound on the keyboard. The list is comma-separated mode bytes in decimal or `0x` hex and defaults to `0,1,5,17,4` (Forward Cockpit, Full Screen Cockpit, External Chase, External Front, Fly-by CAM). Stepping forward from a mode outside the list enters at the head of the list; stepping backward enters at the tail. `none` disables the cycle.

When the Team Mate View or External Team Mate mode (bytes 10/11) is in the list, it expands into one stop per team-mate: stepping forward through it walks the wingman first and then each remote player in a multiplayer session before moving on to the next listed mode, and stepping backward walks the same roster in reverse.

## Freelook, zoom, HUD, and orders

| Action | Default | Meaning |
|---|---|---|
| `freelook_left` | `Home` | pan freelook left |
| `freelook_right` | `End` | pan freelook right |
| `freelook_pitch_down` | `Delete` | pitch freelook down |
| `freelook_pitch_up` | `PageDown` | pitch freelook up |
| `freelook_recenter` | `Insert,PageUp` | recenter freelook |
| `optical_zoom_in` | `Semicolon` | optical/TADS zoom in |
| `optical_zoom_out` | `Quote` | optical/TADS zoom out |
| `zoom_fine` | `RightShift` | fine zoom step |
| `mfd_zoom_in` | `Period` | MFD zoom in |
| `mfd_zoom_out` | `Comma` | MFD zoom out |
| `hud_detail` | `D` | cycle HUD detail |
| `hud_color` | `H` | cycle HUD color |
| `map_detail` | `I` | cycle map detail |
| `help_overlay` | `Slash` | help overlay |
| `team_mate_orders` | `M` | open/cancel wingman orders |

While the wingman-order modal is open, digits 1 through 8 select orders instead of collective detents: Follow and Engage, Engage Air, Engage Ground, Follow and Evade, Scout Ahead, Cover Me, Stay Here, and Patrol Base.

## Menu and mission flow

| Action | Default | Meaning |
|---|---|---|
| `menu_up` / `menu_down` / `menu_left` / `menu_right` | arrow keys | move in menus |
| `menu_accept` | `Enter` | accept |
| `menu_back` | `Escape` | back |
| `menu_decrement` / `menu_increment` | `-` / `=` and numpad equivalents | adjust menu values |
| `mission_exit` | `Escape` | open/leave the in-flight menu path |
| `sim_pause` | `Pause` | pause simulation |
| `chat_cheat` | `R` | chat/cheat line where supported |
| `mission_end` | `E` | contextual objective-end input |
| `debrief_restart` | `1` | restart from debrief |
| `debrief_exit` | `2` | exit from debrief |
| `debrief_playback` | `3` | playback from debrief |
| `mp_respawn` | `T` | request respawn where the multiplayer death policy permits it |

`menu_back` and `mission_exit` are separate actions even though both default to Escape.

## Gamepad

Gamepad, joystick, and HOTAS support uses the `[gamepad]` section. Keyboard input wins a flight axis whenever it is nonzero.

There are two mapping layers:

1. An SDL GameControllerDB-style mapping translates a device's physical axes and buttons into standard controller elements. Standard Xbox/PlayStation-style controllers already have built-in mappings and normally need no SDL line.
2. The `[gamepad]` keys assign those standard elements to Comanche actions. The axis names are `left_x`, `left_y`, `right_x`, `right_y`, `left_trigger`, `right_trigger`, and `none`; button names are `south`, `east`, `west`, `north`, `left_bumper`, `right_bumper`, `left_trigger`, `right_trigger`, `back`, `start`, and the four `dpad_*` directions.

An Xbox-style controller needs no SDL mapping; only the `[gamepad]` assignments are needed when its layout differs from the defaults.

Default axis assignments:

- left stick Y: cyclic pitch
- left stick X: cyclic roll
- right stick X: pedals/yaw
- no collective axis by default

Useful defaults:

- right trigger or south button: fire
- west: target cycle
- east: break target lock
- north: next weapon
- back: previous weapon and pause
- right bumper: next view in the `[camera] view_cycle` list; left bumper: previous view
- D-pad up/down: collective full/zero
- start: in-flight Escape/menu path

### Discovering joystick and HOTAS mappings

Run the device probe before writing a custom mapping:

```sh
cargo run -p comanche -- gamepad-probe 60
```

With no second argument it waits until `Ctrl+C`. The probe prints each connected device's numeric id, name, UUID, USB ids when available, and the `aN`/`bN` element indexes used by SDL mappings. Move one axis or press one button at a time; the event lines identify which `aN` or `bN` changed. The `sdl mapping start` and `sdl platform token` lines provide the prefix and suffix for a mapping entry.

When more than one device is connected, `[gamepad] device` selects the input device by numeric probe id, case-insensitive name substring, or 32-digit UUID without hyphens:

```ini
[gamepad]
device = My HOTAS
```

A custom SDL mapping has this shape. `device` and `sdl_mappings` are read when the game starts, so restart after changing them:

```text
<uuid>,<name>,<logical-output>:<physical-element>,...,platform:<platform>,
```

Logical outputs include `a`, `b`, `x`, `y`, `leftshoulder`, `rightshoulder`, `back`, `start`, `dpup`, `dpdown`, `dpleft`, `dpright`, `leftx`, `lefty`, `rightx`, `righty`, `lefttrigger`, `righttrigger`, `leftz`, and `rightz`. Physical elements are the probe's `aN` axes and `bN` buttons. Append `~` to an axis value to invert it; `+aN`/`-aN` selects the upper/lower half of a full-range axis, which is useful for triggers that rest away from zero. Map an analog trigger axis to `lefttrigger:aN` or `righttrigger:aN`; the same element then supplies both the button edge and the analog trigger value used by `left_trigger`/`right_trigger` axis assignments.

For example, after the probe reports that a HOTAS uses `a0`/`a1` for the left stick, `a2`/`a3` for the right stick, `a4`/`a5` for triggers, and `b0`..`b7` for face/shoulder/system buttons, a Linux mapping can look like:

```ini
[gamepad]
device = My HOTAS
sdl_mappings = 03000000abcdef0123456789abcdef,My HOTAS,a:b0,b:b1,x:b2,y:b3,leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,leftx:a0,lefty:a1,rightx:a2,righty:a3,lefttrigger:a4,righttrigger:a5,platform:Linux,
collective_axis = right_y
collective_rate = 12
button_fire = right_trigger,south
```

Multiple mappings for the same device family go in one `sdl_mappings` value separated by `||`; repeat the complete UUID/name/platform line for each platform variant. Mapping names cannot contain commas or `#` because commas separate SDL fields and `#` starts a config comment.

After the SDL layer is correct, use the `[gamepad]` axis and `button_*` keys exactly as for a standard controller. `engine/comanche.cfg.example` lists every axis inversion, sensitivity, endpoint, menu-navigation, and mission-flow binding. Use `none` to disable any gamepad input.

## Flight model and assists

`[flight] flight_model = easy|advanced` selects the retail Easy or Advanced input-processing mode. `--flight-model` overrides the file. Both modes use the same physics integrator; they differ in damping, stabilization policy, and overtorque handling.

The `[assist]` section contains five input-layer assists:

- `fantail_mix_cyclic`
- `limit_cyclic_range`
- `limit_collective_overtorque`
- `hover_hold`
- `vertical_stabilizer`

These reshape input before physics. They are not separate physics models.

## In-game configuration

The main menu's host configuration screen edits `comanche.cfg` directly. It exposes resolution, flight model, assists, axis inversion, and the keyboard table. In the binding table, Enter captures a replacement key, Backspace/Delete unbinds, and R restores the retail default. Changes are written immediately.

The in-mission video row writes `[video] resolution`; the new size takes effect on mission restart or the next launch.
