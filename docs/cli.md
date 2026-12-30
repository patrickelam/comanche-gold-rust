# Comanche CLI

`comanche` is the game executable. One binary covers the menu, direct mission launch, multiplayer, replay validation, and diagnostics.

The examples use `cargo run` from `engine/`. A release build is written to `../build/target/release/comanche` (`comanche.exe` on Windows):

```sh
cargo build --release --locked -p comanche
```

`cargo run -p comanche -- ...` rebuilds changed code before launching. A release binary changes only when built again.

## Running the game

Open the main menu:

```sh
cargo run -p comanche
# same as:
cargo run -p comanche -- menu
```

Launch a mission directly:

```sh
cargo run -p comanche -- mission C1M1
cargo run -p comanche -- mission C0M1
cargo run -p comanche -- mission MP01
```

`fort-rucker` is a shortcut for `mission C1M1`:

```sh
cargo run -p comanche -- fort-rucker
```

Mission stems are listed in [`mission-manifest.md`](mission-manifest.md). `[assets] dir` in `comanche.cfg` selects the asset directory. Without it, the executable looks for `Cgold.pff` beside the executable, then in the working directory. It mounts `Cgold.pff`, `Resource.pff`, `Kdv.pff`, and loose files from the selected directory. The older positional archive form still works when needed:

```sh
cargo run -p comanche -- mission /path/to/Cgold.pff C1M1
```

Join a multiplayer server:

```sh
cargo run -p comanche -- --connect example.net:7777 --lobby 1 --name PLAYER
```

`--password <password>` supplies the lobby password when one is required.

## Resolution

The mission framebuffer defaults to 1280×800. It is the internal indexed render target. The window scales that framebuffer to fit while preserving aspect ratio.

Selection order:

1. `--resolution WIDTHxHEIGHT`
2. the legacy positional scale multiplier, where `1` is 320×200 and `2` is 640×400
3. `[video] resolution` in `comanche.cfg`
4. the 1280×800 default

Examples:

```sh
cargo run -p comanche -- mission C1M1 --resolution 1920x1200
cargo run -p comanche -- fort-rucker 2
```

Resizing the window changes presentation scale only. It does not change simulation behavior or the internal mission resolution.

## Interactive renderer

`[enhancements] renderer` selects the interactive world renderer:

- `gpu` (default): hardware presentation, recommended for smooth interactive flight.
- `cpu`: byte-decoded oracle software renderer, including its integer banking quantization. This remains the canonical reference path for replay/headless validation.
- `cpu-enhanced`: software indexed renderer with a rounded width-tangent quantum and high-precision overscan roll compositing. It reduces high-resolution banking artifacts but is not byte-exact oracle output.

The Video options page and in-mission VIDEO menu cycle the same setting. Existing legacy `gpu_renderer` booleans are still read when `renderer` is absent.

## Replay validation

Basic form:

```sh
cargo run -p comanche -- replay <recording.rec|artifact.json> --pff /path/to/Cgold.pff
```

Useful replay options:

- `--trace <path|->`: write the state-digest trace.
- `--event-trace <path|->`: write structured replay events.
- `--semantic-trace <path|->`: write semantic input/state trace data.
- `--digest-interval <N>`: frames between digest rows; default 60.
- `--max-frames <N>`: stop after N frames.
- `--input-transitions`: include input transition detail.
- `--per-tick-input`: validation-only one-frame-per-tick input cadence.
- `--frame-dump <dir>`: write selected frames.
- `--frame-dump-frames <N,N,...>`: select frames for the dump.
- `--frame-dump-ticks <FRAME=TICK,...>`: select frames by mission tick.
- `--frame-dump-size <WIDTHxHEIGHT>`: dump resolution; default 640×480.
- `--rng-ledger`: include shared-RNG consumption rows.
- `--wind-rng-seed <value>`, `--wind-jitter-seed <value>`, `--rng-bump-after <N,N,...>`: validation controls for wind/RNG investigations.

Replay normally runs stock behavior even when local enhancements are configured. Opt in explicitly with `--enhanced-rockets`, `--advanced-cannon`, `--enhanced-render[=0-8]`, `--terrain-render[=0-8]`, `--object-render[=0-8]`, or `--gameplay-tuning <spec>`.

The tuning spec uses semicolon-separated `side.field=value` assignments. Sides are `player`, `allies`, and `enemies`; fields are `health`, `range`, `ammo`, and `weapons`. Example:

```sh
cargo run -p comanche -- replay recording.rec \
  --gameplay-tuning 'player.health=200;enemies.weapons=cannon,stingers'
```

## Diagnostics

Write headless mission frames as PPM files:

```sh
cargo run -p comanche -- render C1M1 ../work/c1m1-frames
```

Print flight-state data once per simulated second without opening a window:

```sh
cargo run -p comanche -- debug-flight C1M1
```

Write one CPU-rendered frame after a selected number of ticks:

```sh
cargo run -p comanche -- debug-frame C1M1 60 ../work/c1m1-frame.ppm
```

The scaled form is `debug-frame <mission> <scale> <output> <ticks>`:

```sh
cargo run -p comanche -- debug-frame C1M1 2 ../work/c1m1-frame.ppm 60
```

With `debug-frame`, `--debrief` captures the debrief panel after a latched player-down state. `--debrief-pilot <name>` supplies the pilot name used in that panel.

Other diagnostic entry points:

- `debug-assets <mission>`: report atmosphere files, archive contents, decoders, placements, and models.
- `debug-gpu-frame <mission> <ticks> <out.png>`: capture the GPU world presentation path without the CPU cockpit overlay. Optional key/value flags are `--camera-mode <0..23>`, `--yaw <angle>`, `--pitch <angle>`, and `--weather <1|2>`; angles may be decimal or `0x`-prefixed oracle 32-bit angle units, weather mode 1 is snow, and mode 2 is rain. Example: `debug-gpu-frame C1M1 1 ../analysis/gpu-rain.png --camera-mode 1 --weather 2`.
- `debug-menu <pff> <record> <out.png|out.ppm>`: capture a menu record.
- `gamepad-probe [seconds]`: list connected gamepad/joystick/HOTAS devices — numeric id, name, UUID, axis/button counts — then print a live line for every axis motion and button press, identifying the physical `aN`/`bN` element indexes used by `sdl:` bindings. With no argument it runs until `Ctrl+C`; a number exits after that many seconds. The probe is part of the game binary (on Windows PowerShell run it as `.\comanche.exe gamepad-probe`). See [Gamepad controls](controls.md#gamepad) and [joystick setup](joystick-setup.md).
- `dump-frontend <pff> <outdir>`: dump frontend/menu data for analysis.
- `dump-tick0 <pff> <mission> <out.json>`: dump initial mission state.
- `dump-audio-probe <out.json>`: dump audio-decoder probe data.

Pass output paths under `work/` or `analysis/` when running from a checkout. Do not write generated captures into the engine or server source trees.

## General flags

Flags can appear after any subcommand.

- `--config <path>`: select a configuration file explicitly.
- `--flight-model easy|advanced`: override the configured flight model.
- `--collisions-off`, `--no-collisions`: disable player collision damage/response for testing. The terrain ground clamp and normal landing geometry remain active.
- `--fps`, `--show-fps`: draw the presented-frame-rate readout. This measures presentation rate, not the fixed 60 Hz simulation rate. Once the first one-second measurement window completes, three averaged CPU frame-time lines appear beneath the readout in milliseconds: `ADV` (fixed-step simulation advance), `REN` (host indexed-frame render), `GPU` (hardware world encode hook — CPU-side encode only, a subset of `PRE`), `UPL` (indexed-frame conversion/texture upload), `PRE` (whole present closure including overlay encode, submit, and the swapchain present call), `TOT` (whole presented frame).
- `--headless`: use the scripted windowless multiplayer client.
- `--script idle|hover|sortie`: select the headless multiplayer input script.
- `--max-frames <N>`: bound a headless multiplayer run.
- `--report <path>`: write the headless multiplayer JSON report.
- `--render-headless`: run the real render pass during a headless multiplayer session.
- `--render-extra-delay-ms <N>`: add deliberate presentation cost to a headless render validation run.
- `--net-delay-ms <N>`, `--net-jitter-ms <N>`, `--net-loss-pct <N>`: impair outbound client UDP for network recovery testing.
- `--frame-diag <path>`: write interactive frame-timing/network diagnostics. Use a different path for each simultaneous client.
- `--netplay-log <path>`: write multiplayer transport/replication diagnostics. Network play creates no log unless this flag is present.

## Configuration

`--config PATH` wins. Otherwise the executable loads the first `comanche.cfg` beside the executable, then in the working directory. When no file exists, it is written beside the executable if that directory contains `Cgold.pff` or `Resource.pff`; otherwise it is written in the working directory.

The important asset setting is:

```ini
[assets]
# Relative paths resolve against the directory containing this file.
dir = .
```

The full commented template is [`engine/comanche.cfg.example`](../engine/comanche.cfg.example). Missing keys use the compiled defaults. Player bindings and input behavior are documented in [`controls.md`](controls.md).

## Mission names

`C1M1` is the Fort Rucker training flight. `C0M1` is Southern Star, “Gator Bait”. The full stem list is in [`mission-manifest.md`](mission-manifest.md).
