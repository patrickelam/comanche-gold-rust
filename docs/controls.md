# Controls

This is the player-facing input reference. It describes the configurable actions in `comanche.cfg` and the retail-compatible defaults in [`engine/comanche.cfg.example`](../engine/comanche.cfg.example).

Keys are not hard-reserved. Arrows, letters, function keys, numpad keys, Escape, and weapon keys can all be rebound or unbound.

Byte-level input decoding and the original joystick behavior are documented in [`specs/flight-controls-spec.md`](specs/flight-controls-spec.md); this file does not repeat that material.

## Configuration file

Bindings use sections and comma-separated alternatives — one line per game function, mixing every input type:

```ini
[section]
action_name = Key,Alternate Key,Modifier+Chord,gamepad:button,mouse:left,sdl:bN
```

Bare tokens and `keyboard:`-prefixed tokens are keyboard keys or chords. Examples of accepted key names:

- `A` or `KeyA`
- `5` or `Digit5`
- `Down` or `ArrowDown`
- `Esc` or `Escape`
- `Alt+E`, `Ctrl+Tab`, `Ctrl+F1`

Generic `Alt`, `Ctrl`, and `Shift` accept either side. `LeftAlt`, `RightAlt`, `LeftCtrl`, `RightCtrl`, `LeftShift`, and `RightShift` select a specific side. Use `none` or `unbound` to remove a binding.

The other input types always need their namespace:

- `mouse:left` — mouse buttons `left`, `right`, `middle`, `back`, `forward`
- `gamepad:<element>` — standard gamepad buttons: `south`, `east`, `west`, `north` (Xbox A/B/X/Y positions), `left_bumper`, `right_bumper`, `back`, `start`, the four `dpad_*` directions, `left_trigger`, `right_trigger`
- `gamepad:<stick>+` / `gamepad:<stick>-` — stick directions as digital inputs: `gamepad:left_y+` activates while the left stick is pushed past half travel upward (stick up/right is positive). A bare stick name activates on either half.
- `sdl:bN` — physical device button `N` in the probe's element order, bypassing gamepad translation — the direct joystick/HOTAS button channel
- `sdl:aN+` / `sdl:aN-` — physical device axis `N` digitized the same way — the direct joystick/HOTAS axis-direction channel

Example: `fire = Space,Numpad5,gamepad:right_trigger,mouse:left` fires from any of the four inputs. Nothing binds gamepad or mouse input by default — every non-keyboard token in the file is one you wrote.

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
[controls]
invert_pitch = false
invert_roll = false
invert_yaw = false
pad_invert_pitch = follow
pad_invert_roll = follow
pad_invert_yaw = follow
```

The first three rows are shared by every input device. The `pad_invert_*` rows are gamepad-specific tri-state overrides: `follow` tracks the shared row dynamically, `false` forces normal pad travel, and `true` forces reversed pad travel. Options → Controls exposes both sets of rows.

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
| `collective_up` / `collective_down` | unbound | slew the lever at `[controls] collective_rate` per tick while held — for gamepad buttons or user chords; retail has no rate keys |

The momentary-down input wins if both momentary endpoints are held.

## Ground vehicles

Player-driven ground vehicles use arcade driving actions rather than helicopter cyclic and collective semantics. The arrow-key defaults intentionally overlap the cyclic defaults because the two control schemes apply to different platform types.

| Action | Default | Meaning |
|---|---|---|
| `vehicle_forward` | `Up,Numpad8` | forward throttle while held |
| `vehicle_reverse` | `Down,Numpad2` | reverse throttle while held |
| `vehicle_steer_left` | `Left,Numpad4` | steer left |
| `vehicle_steer_right` | `Right,Numpad6` | steer right |
| `vehicle_brake` | `LeftShift` | brake while held |

`[vehicle] invert_reverse_steering` defaults to `true`, flipping the steering demand while backing up so reverse driving keeps car-like controls. Set it to `false` for raw transmission-style steering that always turns the same way. The Options → Controls page edits it as Invert Reverse Steer.

## Ground turrets

Armed ground vehicles slew their turrets with manual input. Without a target lock the inputs steer the turret absolutely. With a lock they write persistent trim over the fire-control baseline; changing target, breaking lock, or using recenter clears the trim, and losing lock leaves the turret at its current aim rather than snapping back.

| Action | Default | Meaning |
|---|---|---|
| `turret_left` | `J` | slew/trim turret left |
| `turret_right` | `L` | slew/trim turret right |
| `turret_up` | `I` | elevate/trim turret |
| `turret_down` | `K` | depress/trim turret |
| `turret_recenter` | `T` | clear trim or walk an unlocked turret toward center |

These defaults overlap helicopter flight-system keys that have no meaning on a ground platform. `turret_recenter` also shares the multiplayer respawn key, which is meaningful only while dead.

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

The ALT tape shows the external altitude target as a red caret. It is dark red with an open center row while altitude lock is inactive, and bright red with the center row filled while the K/L altitude-lock bit is active. The caret does not indicate the Vertical Stabilizer menu option.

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
| `rocket_burst_cycle` | unbound | step the rocket burst mode (non-oracle convenience) |

Direct selection works only for weapons in the mission inventory. Sidewinders are reached through the weapon-cycle actions.

### Rocket burst mode

`[enhancements] rocket_burst_mode` — or the Enhancements options page — selects how the trigger maps to rocket fire: `1x` (stock: one rocket per press event, keyboard typematic included), `2x`/`4x`/`8x` (a burst of that many rockets per trigger pull, ripple-fired one per tick alternating rails), or `auto` (continuous fire at the maximum one-per-tick rate while the trigger is held). The `rocket_burst_cycle` action steps the mode in flight and shows the new preset on the message line. It ships unbound; avoid chord overlap with the plain weapon keys — plain bindings are modifier-tolerant, so `Ctrl+X` would also re-select rockets on every step.

Burst modes fire once per physical pull: keyboard typematic repetition does not re-trigger them. With the Comanche's internal bay closed, the first round opens the doors exactly like stock fire and the rest of the burst follows as soon as the rails finish presenting. The mapping is input shaping only — recordings, multiplayer, and replays see ordinary fire events, so it works identically in every session type and needs no lobby permission.

Whenever the preset diverges from `1x`, the HUD shows a `ROCKETS: 2X`-style readout in the lower-right status cluster with the BAY and GEAR advisories; the stock preset hides it, keeping the retail HUD clean.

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

`view_cycle_next` and `view_cycle_previous` step through the `[camera] view_cycle` list instead of selecting one fixed mode. Both ship unbound on the keyboard. The list is comma-separated mode bytes in decimal or `0x` hex and defaults to `0,1,5,17,4` (Forward Cockpit, Full Screen Cockpit, External Chase, External Front, Fly-by CAM). Stepping forward from a mode outside the list enters at the head of the list; stepping backward enters at the tail. `none` disables the cycle. Options → Video → View Cycle edits the same list: Enter includes or excludes a mode, and Left/Right moves an included mode earlier or later in the cycle.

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
| `zoom_preset_step` | unbound | step through `[zoom] zoom_presets` |
| `mfd_zoom_in` | `Period` | MFD zoom in |
| `mfd_zoom_out` | `Comma` | MFD zoom out |
| `hud_detail` | `D` | cycle HUD detail |
| `hud_color` | `H` | cycle HUD color |
| `map_detail` | `I` | cycle map detail |
| `help_overlay` | `Slash` | help overlay |
| `team_mate_orders` | `M` | open/cancel wingman orders |

`[zoom] zoom_presets` is a comma-separated list of magnification percentages of the selected platform's gunsight cap: `0` is unzoomed and `100` is that platform's maximum. Entries sort ascending, so `0,100` toggles directly between the endpoints and `0,50,100` adds a halfway stop. Options → Video → Zoom Presets edits the list as text and applies the same sorting and clamping.

While the wingman-order modal is open, digits 1 through 8 select orders instead of collective detents: Follow and Engage, Engage Air, Engage Ground, Follow and Evade, Scout Ahead, Cover Me, Stay Here, and Patrol Base.

## Menu and mission flow

| Action | Default | Meaning |
|---|---|---|
| `menu_up` / `menu_down` / `menu_left` / `menu_right` | arrow keys | move in menus |
| `menu_accept` | `Enter` | accept |
| `menu_back` | `Escape` | back |
| `menu_decrement` / `menu_increment` | `-` / `=` and numpad equivalents | adjust menu values |
| `menu_tab_left` / `menu_tab_right` | unbound | step BAR0 categories (non-oracle convenience pair) |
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

Gamepad buttons are ordinary tokens on the action lines — see [Configuration file](#configuration-file). The `[controls]` section carries what is genuinely device-specific: axis inversion, response tuning, axis assignments, and device selection. Keyboard input wins a flight axis whenever it is nonzero. For joysticks and HOTAS controllers see [joystick-setup.md](joystick-setup.md).

**Nothing is bound by default.** No gamepad token exists anywhere unless you write it, so no button or axis ever acts through a compiled-in default. A standard-gamepad layout looks like this — copy what you want onto the action lines:

```ini
fire = Space,Numpad5,gamepad:right_trigger,gamepad:south
target_cycle = Enter,CapsLock,gamepad:west
menu_up = Up,gamepad:dpad_up
menu_accept = Enter,gamepad:south
menu_back = Escape,gamepad:east
mission_exit = Escape,gamepad:start
view_cycle_next = gamepad:right_bumper
view_cycle_previous = gamepad:left_bumper
menu_tab_left = gamepad:left_bumper
menu_tab_right = gamepad:right_bumper
```

Axis assignments use the same namespaces, and comma-separated tokens are alternatives — whichever device answers first wins:

- `gamepad:<element>` — a standard controller axis element after SDL's translation: `left_x`, `left_y`, `right_x`, `right_y`, `left_trigger`, `right_trigger`. The `gamepad:` prefix is optional here — a bare element name means the same thing.
- `sdl:aN` — physical device axis `N` in the probe's element order, bypassing SDL translation entirely. This is the direct joystick/HOTAS channel.

An Xbox-style controller binds entirely through `gamepad:` elements. A joystick or HOTAS binds its physical elements directly through `sdl:` tokens — no SDL mapping line is needed:

```ini
[controls]
device = Extreme 3D
cyclic_pitch_axis = gamepad:left_y,sdl:a1
cyclic_roll_axis = gamepad:left_x,sdl:a0
pedals_axis = sdl:a2
collective_axis = sdl:a3

[weapons]
fire = Space,Numpad5,gamepad:right_trigger,sdl:b0
```

With alternatives, the first source deflected past the deadzone wins each tick, so a resting stick never shadows a live throttle. Stick-type sources normalize −1..1 with centre rest; trigger-type sources are 0..1. Position-style consumers like the collective lever map both onto the full lever range.

A configured `collective_axis` is authoritative: its position sets the persistent collective lever every tick, overriding the keyboard detents. Only the momentary endpoint inputs (the `=`/`-` keys, or whatever is bound to `collective_momentary_up`/`collective_momentary_down`) override it. Leave it unbound to fly collective from the keyboard — or bind `collective_up`/`collective_down` for rate-style lever control from digital inputs.

When more than one device is connected, `[controls] device` selects the input device by numeric probe id, case-insensitive name substring, or 32-digit UUID without hyphens; `auto` selects the first connected device. Options → Controls → Input Device lists the connected devices by name, persists the stable UUID, and applies the selection immediately.

### Discovering joystick and HOTAS elements

Run the device probe before writing bindings:

```sh
cargo run -p comanche -- gamepad-probe
```

(or `.\comanche.exe gamepad-probe` on Windows PowerShell — the probe is part of the game binary, no separate install). With no argument it runs until `Ctrl+C`; a number argument exits after that many seconds. The probe prints each connected device's numeric id, name, UUID, USB ids when available, and its axis/button counts, then a live line for every axis motion and button press:

```text
device 0 axis a2 = -0.34
device 0 button b3 pressed
```

Move one control at a time; the event lines identify which `aN` or `bN` to bind. On Windows, `joy.cpl` (Win+R) is a system-level fallback that shows live axis positions and button states.

`engine/comanche.cfg.example` lists every axis inversion, sensitivity, endpoint, menu-navigation, and mission-flow binding. See [`joystick-setup.md`](joystick-setup.md) for a worked joystick example.

## Flight model and assists

`[flight-assists] flight_model = easy|advanced` selects the retail Easy or Advanced input-processing mode. `--flight-model` overrides the file. Both modes use the same physics integrator; they differ in damping, stabilization policy, and overtorque handling.

The `[flight-assists]` section contains five input-layer assists:

- `fantail_mix_cyclic`
- `limit_cyclic_range`
- `limit_collective_overtorque`
- `hover_hold`
- `vertical_stabilizer`

These reshape input before physics. They are not separate physics models.

## In-game configuration

The main menu's Options screen edits `comanche.cfg` directly, organized into categorized pages: Sound & Music, Video, Flight Assists, Controls, Enhancements, and Gameplay Tuning — all rendered in the retail menu fonts. The Edit Key Bindings hub row opens the binding table: one row per game function.

Sound & Music edits the save-game volume rows and `[sound-music] soundfont`. Left/Right cycles Auto and the SF2/DLS banks discovered beside the executable, in the working directory, in the asset install, and in the operating-system locations; Enter opens a small path editor for a config-relative or absolute path, with an empty value meaning Auto. Video edits resolution, presentation, renderer, and detail rows. Its Zoom Presets row edits `[zoom] zoom_presets` as a comma-separated list, and its View Cycle page edits the ordered `[camera] view_cycle` mode list.

The Controls page is the unified control-tuning surface: the shared axis inversion rows cover every input device; the Pad Reverse rows cycle each gamepad axis through Follow Shared, Normal, and Reversed; and the analog rows edit reverse collective, deadzone, global and per-axis sensitivity, collective endpoint margin, and collective rate. The page also edits the preflight Map Free Pan behavior, ground vehicles' Invert Reverse Steer preference, and the Input Device selection. There is no enable toggle: a written binding is the enablement, and an unbound device does nothing. Percent rows step on fixed grids — quarter percents for deadzone and endpoint margin, five percents for sensitivities, one unit per adjust for collective rate — clamped at the same ranges the config loader applies.

Gameplay Tuning edits `[gameplay-tuning] enemy_count` together with the per-side health, range, ammo, and weapon-category rows.

In the binding table, Enter arms capture: the next input of any type — keyboard key or chord, mouse button, gamepad button, joystick button, or a firm stick/throttle deflection — is appended to the row in unified token form. Axis capture digitizes at half travel, so the small sideways wobble a stick picks up never registers; among deflected axes the greatest wins, which keeps diagonal pushes on the intended axis. Backspace/Delete clears the row entirely, and R restores the retail default. Changes are written immediately.

The five analog axis assignments — `cyclic_pitch_axis`, `cyclic_roll_axis`, `pedals_axis`, `collective_axis`, `menu_axis` — are the last rows of the same table, labeled by their `[controls]` config keys. Capturing one of these rows records the bare axis token (`gamepad:right_y`, `sdl:a3`) instead of a digitized direction, since the row binds positional travel rather than an on/off input; keyboard keys, mouse buttons, and gamepad buttons are rejected with a notice because an analog row cannot use them. Delete unbinds the axis, and R restores the compiled default — unbound, since the oracle has no gamepad.

The in-mission video row writes `[video] resolution`; the new size takes effect on mission restart or the next launch.
