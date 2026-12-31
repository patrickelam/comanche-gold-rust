# Joystick and HOTAS setup

How to bind a joystick or HOTAS — walkthrough using a Logitech Extreme 3D Pro as the example. Read [controls.md](controls.md#gamepad) first for the binding model; this document is the practical recipe.

Platform note: on the experimental Windows 7 build, joysticks and HOTAS devices are read through DirectInput 8 and this walkthrough applies as written, with one difference — a POV hat has no axis or button index of its own, so each hat appears as four extra buttons (`up`/`down`/`left`/`right`) numbered after the device's physical buttons, with diagonals pressing both adjacent directions at once. XInput (Xbox-compatible) controllers behave the same as on newer Windows.

## The short version

1. Plug in the joystick.
2. Run `comanche gamepad-probe` and move one control at a time to learn its `aN`/`bN` indexes.
3. Write bindings in `comanche.cfg` using `sdl:aN` / `sdl:bN` tokens straight from the probe — axes in `[controls]`, buttons on the ordinary action lines.
4. Restart the game.

No SDL mapping string is needed — `sdl:` tokens bind physical elements directly.

## Step 1 — probe the device

The probe is part of the game binary:

```sh
comanche gamepad-probe
```

On Windows PowerShell, prefix the executable: `.\comanche.exe gamepad-probe`. With no argument the probe runs until `Ctrl+C`; a number argument (`gamepad-probe 60`) exits after that many seconds.

The probe first prints a block per connected device — numeric id, name, UUID, axis/button counts — then a live line for every input event:

```text
device 0 axis a2 = -0.34
device 0 button b3 pressed
device 0 button b3 released
```

Move one control at a time and note the index. For the Extreme 3D Pro the layout is typically:

| Control | Probe element |
| --- | --- |
| Stick X (cyclic roll) | `a0` |
| Stick Y (cyclic pitch) | `a1` |
| Stick twist (fantail) | `a2` |
| Throttle (collective) | `a3` |
| Trigger | `b0` |
| Thumb/top/pinky/base buttons | `b1`..`b11` |

Your unit may differ — the probe is the authority. Windows users can cross-check with `joy.cpl` (Win+R), which shows live axis positions and button states.

## Step 2 — write the bindings

Axes can also be assigned in the menu instead of by hand: the five axis rows (`cyclic_pitch_axis` through `menu_axis`) sit at the end of Options → Edit Key Bindings, and capturing one records whichever axis you deflect. Hand-editing remains the way to write comma-separated alternatives or exact `sdl:` indexes the probe reported. Axes live in `[controls]`; buttons go on the ordinary action lines next to the keyboard bindings, one line per game function:

```ini
[controls]
device = Extreme 3D
cyclic_pitch_axis = gamepad:left_y,sdl:a1
cyclic_roll_axis = gamepad:left_x,sdl:a0
pedals_axis = sdl:a2
collective_axis = sdl:a3

[weapons]
fire = Space,Numpad5,gamepad:right_trigger,sdl:b0

[targeting]
target_cycle = Enter,CapsLock,sdl:b2

[camera]
view_cycle_next = sdl:b5
```

Notes:

- `device` is a case-insensitive substring of the probe's reported name — use whatever `device 0: ...` printed. Options → Controls → Input Device selects a connected device and applies it immediately; restart the game after changing the key by hand while it is running.
- Comma-separated tokens are alternatives. On axis lines the first source deflected past the deadzone wins, so the same config works on a gamepad (`gamepad:` names) and the joystick (`sdl:` indexes); on action lines every token is simply an additional input for that function. A pure-joystick setup can drop the `gamepad:` alternatives.
- Stick axes are normalized −1..1 around centre. A non-centering throttle reads −1 at one end of travel and +1 at the other, and the position-style collective lever maps that onto its full range — rest at either end is a valid lever position.
- The remaining buttons bind exactly the same way on their action lines: `menu_accept = Enter,sdl:b1`, `mission_exit = Escape,sdl:b7`, and so on. Anything you don't bind does nothing — there are no compiled defaults.

## Step 3 — tune

Every tuning key below is also editable in the menu on the Options → Controls page.

- Throttle direction backwards: `invert_collective = true` (the Reverse Collective row).
- Throttle reaches the extremes early or not at all: `collective_endpoint_margin_percent = 5` saturates the outer lever travel (the Endpoint Margin row).
- Axis direction wrong on the cyclic or pedals: flip the Reverse rows on the Options → Controls page (the shared `[controls] invert_*` keys) when every input device should reverse. Use the Pad Reverse rows instead when only the joystick or gamepad disagrees; they write the `[controls] pad_invert_pitch` / `pad_invert_roll` / `pad_invert_yaw` tri-state keys as Follow Shared, Normal, or Reversed.
- Axes too twitchy or too dull near centre: `deadzone_percent` and the sensitivity rows.

## How collective ownership works

A configured `collective_axis` is authoritative: every tick its position sets the persistent collective lever, so keyboard detents (`0`–`9`) are overridden while the axis is bound. The momentary endpoint inputs still win: whatever is bound to `collective_momentary_up` / `collective_momentary_down` (the `=`/`-` keys by default). To fly collective without a proportional axis, delete the `collective_axis` key (or set it to `none`) and bind `collective_up` / `collective_down` for rate-style control — they slew the lever at `[controls] collective_rate` per tick while held.

## Troubleshooting

- **Nothing on the device works**: check the probe sees it at all (a `device N:` block with nonzero counts). If the probe prints "No gamepad is connected yet; waiting for one...", Windows/gilrs isn't seeing the stick — check `joy.cpl` and Device Manager.
- **Probe sees it but the game doesn't**: the `device` string doesn't match, or a hand edit made while the game was running has not been reloaded. Choosing the device through Options → Controls applies immediately.
- **Events print in the probe but not in game, for one control**: the binding token doesn't match the probed index — `sdl:a3` is axis 3 exactly as probed, no renumbering.
- **The probe exits before you finish**: run it with no number so it waits for `Ctrl+C`.
- **Collective pinned at one end with the throttle centered**: a throttle bound through a gamepad-style stick element (`gamepad:right_y`) reads −1..1 and rests at centre = half lever; that's correct for a stick but wrong-feeling for a throttle. Bind the physical axis (`sdl:aN`) or use `invert_collective` / the endpoint margin to taste.
