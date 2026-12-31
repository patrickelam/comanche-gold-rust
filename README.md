# Comanche Gold Reimplementation

This project replaces the Comanche Gold engine with original Rust code. It runs on modern Windows, macOS, and Linux while reading missions, terrain, art, and audio from a legally owned copy of the game.

No game assets are included. You need `Cgold.pff` and `Resource.pff`. The clean-room reverse-engineering method—and what is and is not derived from the retail game—is described in [`docs/clean-room-method.md`](docs/clean-room-method.md).

## Downloads

Mainline builds are published as [GitHub Releases](https://github.com/patrickelam/comanche-gold-rust/releases). Releases use `YYYY.M.N` versions, where `N` increments within each month. Each release carries Windows 10+ x64, experimental Windows 7 x64, Linux x64, and Apple Silicon macOS client packages containing the executable, example configuration, user documentation, license notices, and checksums.

The experimental Windows 7 package targets Windows 7 SP1 x64 with two limitations:

- Gamepads and joysticks are read through XInput and DirectInput 8 rather than the `Windows.Gaming.Input` backend used on newer Windows versions, which does not exist on Windows 7. Xbox-compatible controllers work as elsewhere; HID joysticks and HOTAS devices bind as raw physical elements only (see `docs/joystick-setup.md`), with no standard gamepad face mapping.
- DirectX 12 does not exist on Windows 7, so graphics presentation relies on the remaining backends. GPU vendor drivers with OpenGL or Vulkan support are required; the drivers that ship with Windows 7 itself are not sufficient.

The dedicated server is published as a Linux x86-64 Docker image at `ghcr.io/patrickelam/comanche-gold-rust/cg-server`. Each release is tagged by version, and `latest` follows the newest mainline release.

The retail executable is used only as a behavior reference during development. It is not required at runtime, and no retail code is copied. Multiplayer is new protocol work: this client talks to `cg-server`, not to retail DirectPlay, NovaWorld, or the original lobby services. Compatibility with the retail game is still incomplete, especially outside the tested campaign missions.

<p>
  <img src="docs/screenshots/first_person.png" alt="First-person cockpit view" width="49%">
  <img src="docs/screenshots/third_person.png" alt="Third-person external view" width="49%">
</p>

## Features

- Loads retail missions, terrain, objects, triggers, audio, HUD, cockpit art, and MFDs.
- Deterministic 60 Hz simulation with replay-based validation.
- Software voxel/polygon renderer used as the oracle validation reference.
- GPU renderer enabled by default for interactive presentation, with byte-faithful CPU Original and higher-precision CPU Enhanced software modes.
- Higher internal resolutions, window scaling, configurable keyboard controls, and gamepad support.
- Optional tuning for health, ammo, detection range, weapon availability, and enemy density.
- Optional gameplay enhancements for the cannon, rockets, Hellfires, and combined aircraft/ground-vehicle roster.
- Server-authoritative multiplayer with browser-managed co-op lobbies.
- Browser-based mission editor with validation, map previews, retail-mission cloning, packaging, and Model Context Protocol (MCP) automation.
- Headless rendering, replay, diagnostics, and game-format inspection tools.

### Gameplay enhancements

The Options → Enhancements menu exposes gameplay modifiers. Weapon enhancements default off.

- **Enhanced Cannon:** leads moving targets and raises the ballistic aim just enough to clear terrain.
- **Enhanced Rockets:** adds rail-aware launch corrections, an I-beam solution cue, weak target tracking, and every-tick collision checks.
- **Enhanced Hellfires:** gives normal Hellfires GPS/Sidewinder fire-and-forget guidance.
- **Aircraft Selection:** toggles the extra flyable helicopters and experimental driveable ground vehicles. On by default in single player; off restores the stock all-Comanche campaign. Multiplayer uses the lobby permission.

### Flyable helicopter roster

You can fly more than the RAH-66 Comanche. The preflight loadout flow offers ten additional helicopters: AH-64D Apache Longbow, MH-60L Black Hawk, SA-342 Gazelle, Mi-28 Havoc, Mi-24 Hind, Mi-8MTV Hip, Denel Rooivalk, AH-1W Super Cobra, Eurocopter Tiger, and Ka-50 Werewolf. Each airframe has its own handling, sensors, gun traverse, weapons capacity, hardpoint layout, and cockpit. Multiplayer hosts choose whether players can use the expanded roster.

### Experimental ground vehicles

The same roster includes fifteen player-driven ground vehicles: BRDM-2, BMP-2, T-80, T-90, M1A2 Abrams, M3 Bradley, WZ551, HMMWV, ZSU-23-4, 2S6M Tunguska, SA-8 Gecko, SA-9 Gaskin, SA-13 Gopher, M109 Howitzer, and M35 Truck. Driving is manual, with distinct wheeled and tracked behavior, true reverse, articulated turrets, per-vehicle weapons and gunsights, collision, death/respawn, and mixed-platform multiplayer support. This is an experimental fun feature rather than a balanced combined-arms simulation; missions remain designed around helicopter speed and altitude.

<p>
  <img src="docs/screenshots/helicopter-stats.svg" alt="Helicopter balance dashboard comparing flyable aircraft profiles" width="100%">
</p>

<p>
  <img src="docs/screenshots/apache.png" alt="AH-64D Apache Longbow external view" width="49%">
  <img src="docs/screenshots/werewolf.png" alt="Ka-50 Werewolf external view" width="49%">
</p>


## Server and mission editor

`cg-server` runs the dedicated multiplayer server, lobby administration, mission editor, and agent/MCP interface. Its web interface is served by the server process.

<p>
  <img src="docs/screenshots/lobby_hosting.png" alt="Browser lobby administration" width="49%">
  <img src="docs/screenshots/mission_editor.png" alt="Browser mission editor" width="49%">
</p>

## Getting started on Windows

1. Install Comanche Gold normally, or find an existing installation.
2. Place the new `comanche.exe` (from a release or the build steps below) in the game folder. `Cgold.pff` and `Resource.pff` normally already sit there; if yours are somewhere else, copy them beside `comanche.exe`.
3. Copy `comanche.cfg.example` to `comanche.cfg` beside the executable and edit it as needed. In a source checkout, the example is `engine/comanche.cfg.example`. Every setting is optional.
4. Run `comanche.exe`.

That is all single player needs. No server or Node.js installation is required. If the game is installed under `Program Files`, copy the folder somewhere user-writable so settings and pilot saves can be written.

### Music

The MIDI songs come from the game archives, but the instrument bank is copyrighted and cannot be bundled. SF2 is the preferred format because the mature synthesizer backend reads SF2 directly. The DLS backend is newer and incomplete.

On Windows, convert your own copy of `C:\Windows\System32\drivers\gm.dls` with the online [spessasus DLS-to-SF2 converter](https://spessasus.github.io/dls-to-sf2/) and save the result as `soundfont.sf2` beside `comanche.exe`.

Without an SF2, the engine looks for the Windows `gm.dls` bank and uses the newer DLS reader. Music should play, but instruments and articulation can differ from the Microsoft/Roland synthesizer. If neither format is found, the game still runs and MIDI music is silent.

### macOS and Linux

Use the same layout: executable, optional `comanche.cfg`, `Cgold.pff`, `Resource.pff`, and optional `soundfont.sf2` in one folder. macOS system DLS and common Linux FluidR3 SoundFont locations are also probed. The DLS accuracy caveat is the same as on Windows.

## Hosting a server

`cg-server` needs the same two retail PFF archives plus persistent storage for sessions, lobbies, tokens, and edited missions. Players connect over **TCP and UDP port 7777**; forward or open both protocols.

The admin/editor interface does not provide TLS. Do not publish port 8080 directly to the internet. Keep it on a trusted network / VPN, or put it behind an HTTPS reverse proxy. [`docs/server-hosting.md`](docs/server-hosting.md) covers the non-obvious deployment caveats.

`CG_SERVER_ADMIN_PASSWORD` (at least eight characters) optionally enables admin authentication. The server hashes it into process memory for that process's lifetime and never writes the password or hash to disk; there is no interactive password-claim flow. When the variable is unset or empty, admin authentication is disabled and the admin API is unauthenticated, so keep the admin port on localhost or a trusted network.

A working local-development compose file exists at [`server/docker-compose.yml`](server/docker-compose.yml). The minimal service shape and deployment notes are in [`docs/server-hosting.md`](docs/server-hosting.md).

To build and run the checked-in version locally:

```sh
CG_SERVER_ADMIN_PASSWORD='choose-a-strong-password' docker compose -f server/docker-compose.yml up --build
```

To use a published image with the checked-in compose file, remove its `build` section and set `image` to `ghcr.io/patrickelam/comanche-gold-rust/cg-server:latest` or a specific release version.

For a native installation, run `cg-server serve`; set `CG_SERVER_ADMIN_PASSWORD` when admin authentication is wanted. The admin interface defaults to `127.0.0.1:8080`. After any required login, the setup screen can upload the required PFF archives when they are not mounted. See [`docs/specs/server-and-editor-spec.md`](docs/specs/server-and-editor-spec.md) for the full interface.

## Building from source

Install stable Rust through [rustup](https://rustup.rs/). The repository pins the toolchain in `rust-toolchain.toml`. Node.js 22 is needed only when rebuilding the web editor yourself; the Docker image builds it automatically.

On Debian/Ubuntu, install the native audio/device development packages first:

```sh
sudo apt-get install -y pkg-config libasound2-dev libudev-dev
```

Build the client and server:

```sh
cd engine
cargo build --release --locked -p comanche

cd ../server
cargo build --release --locked -p cg-server
```

The client binary is `build/target/release/comanche` (`comanche.exe` on Windows). The server binary is `build/target-server/release/cg-server` (`cg-server.exe` on Windows). Both cargo workspaces write to the repository-root `build/` tree.

Development checks:

```sh
cd engine     && cargo test --workspace --release --locked
cd server     && cargo test --workspace --release --locked
python tools/check_architecture_boundaries.py
```

[`docs/cli.md`](docs/cli.md) covers mission launch forms, validation commands, configuration, and diagnostic flags.

## Architecture and documentation

The code separates the deterministic simulation from rendering, audio, networking, hosting, and editing. [`docs/architecture.md`](docs/architecture.md) gives the short version. Byte formats, subsystem behavior, multiplayer, rendering, audio, and server design live under [`docs/specs/`](docs/specs/README.md). Reverse-engineering evidence is indexed in [`docs/fn-db/`](docs/fn-db/orientation.md). The player-facing mechanics guide is [`docs/under-the-hood-mechanics.md`](docs/under-the-hood-mechanics.md).

Repository layout:

- `engine/`: Rust client, engine libraries, and the `cg-tools` format utility.
- `server/`: Rust dedicated server and web mission editor.
- `docs/`: architecture, CLI, format, protocol, and behavior documentation.
- `tools/`: public support utilities.

Retail game files, extracted assets, oracle captures, golden-output corpora, and other copyrighted material are not committed.

## References

### Community and mods

- [Flyboy's Comanche Gold downloads](http://flyboy.epizy.com/cg/downloads.html): Windows fixes and graphics/sound mods for the retail game.
- [SimHQ: Comanche Gold on modern computers](https://simhq.net/forum/ubbthreads.php/topics/4517379/re-comanche-gold-on-modern-computers): patch-pack discussion.
- [SimHQ: Comanche Gold tribute](https://simhq.net/forum/ubbthreads.php/ubb/printthread/Board/2/main/323970/type/thread): mod compendium.
- [Steam modern-installation guide](https://steamcommunity.com/sharedfiles/filedetails/?id=2073366248): patch pack and dgVoodoo setup for the retail game.
- [CGResPatcher](https://github.com/BibleClinger/CGResPatcher): retail executable resolution patcher.
- [ComancheGoldEditor](https://github.com/cstoribal/ComancheGoldEditor): independent Qt mission-editor project.

### Format research and tools

- [comanche3-decomp](https://github.com/pedryvo/comanche3-decomp): independent inspiration/reference only; no upstream code is vendored or copied here.
- [NHQTools](https://github.com/Novahq-net/NHQTools): .NET readers for several NovaLogic formats.
- [NovaPff](https://github.com/Novahq-net/NovaPff): GUI PFF editor.
- [NovaResearch](https://github.com/Novahq-net/NovaResearch): NovaLogic format research.
- [NovaLogic PFF specification](https://rewiki.miraheze.org/wiki/NovaLogic_PFF).
- [NovaLogic file-extension list](https://novahq.net/forum/showthread.php?t=43637).
- [Comanche map reverse engineering](https://pikuma.com/blog/comanche-maps-reverse-engineering) and [DTA decoder](https://github.com/gustavopezzi/comanche-dta-decoder).
- [Voxel Space renderer reference](https://github.com/s-macke/VoxelSpace).
- [sioux](https://github.com/hanatos/sioux): separate Comanche 3 replacement-engine reference.
- [C3 archive format notes](https://canadianavenger.io/2025/01/29/what-about-kyle/).
- [KDV FMV format](https://wiki.multimedia.cx/index.php/KDV) and [NovaLogic FMV notes](https://codecs.multimedia.cx/2024/08/looking-at-nova-logic-fmv-formats/).
- [Comanche Gold binary reverse-engineering notes](https://wine-assembly.berrry.app/docs/re-notes/comanche-gold-demo.html).

## License

Project-authored source and documentation are licensed under the MIT License; see [`LICENSE`](LICENSE). The license does not grant rights to Comanche Gold assets, the Comanche name or trademarks, or NovaLogic/THQ Nordic intellectual property.

This project does not distribute retail assets or executable code. Users must supply legally obtained game data. Interoperability reverse-engineering law varies by jurisdiction; this documentation is not legal advice.
