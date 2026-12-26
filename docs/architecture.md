# Architecture

The engine is organized around one rule: game state changes only inside the deterministic simulation. Rendering, audio, networking, diagnostics, and editing read that state or prepare input for it; they do not own gameplay state.

## Rules

1. Decode and document retail behavior before implementing it. `docs/specs/` is the behavioral reference.
2. `cg-core` is sequential, fixed-point, and locked to 60 Hz. Object order, trigger order, input order, and shared-RNG order are part of compatibility.
3. Presentation code must be removable without changing replay digests.
4. The CPU renderer is the pixel reference. The GPU renderer is optional presentation code, not a second simulation.
5. World rendering and 2D overlay rendering are separate. Terrain, objects, sky, weather, and cameras are world state. Cockpit panels, HUD, MFDs, menus, and text are overlay state.
6. Proprietary formats have one Rust implementation, exposed to scripts through `cg-tools`. Scripts should call that tooling instead of adding another decoder.
7. Retail assets, extracted content, retail executables, and oracle captures do not belong in the repository.

## Repository shape

```text
engine/   client and engine Rust workspace
server/   dedicated server, mission-editing libraries, and browser UI
docs/     architecture, behavior, protocol, format, and evidence documentation
tools/    public validation/support utilities
build/    local cargo output, not committed source
```

`analysis/`, `game/`, `work/`, and machine-local validation corpora are local inputs and outputs, not public source-tree content.

## Engine crates

```mermaid
flowchart TB
    comanche["comanche: game process and host glue"]
    cgtools["cg-tools: inspection and validation CLI"]
    harness["cg-harness: replay artifacts and comparisons"]
    shell["cg-shell: window, input, presentation"]
    render["cg-render: CPU renderer"]
    core["cg-core: deterministic simulation"]
    aircraft["cg-aircraft: baked flyable-aircraft roster"]
    netproto["cg-netproto: multiplayer wire types"]
    missionbuild["cg-mission-build: mission construction"]
    mission["cg-mission: mission formats and triggers"]
    asset["cg-asset: asset readers"]

    comanche --> asset
    comanche --> mission
    comanche --> core
    comanche --> aircraft
    comanche --> render
    comanche --> shell
    comanche --> harness
    comanche --> missionbuild
    comanche --> netproto
    cgtools --> asset
    cgtools --> mission
    cgtools --> core
    cgtools --> harness
    harness --> asset
    harness --> core
    harness --> render
    core --> mission
    aircraft --> core
    aircraft --> mission
    render --> asset
    render --> mission
    missionbuild --> asset
    missionbuild --> core
    missionbuild --> mission
    missionbuild --> render
    netproto --> core
```

The crate manifests are the source of truth for dependencies. Responsibilities in brief:

- `cg-asset` reads containers and media formats.
- `cg-mission` parses mission data, compiles and runs triggers, and provides shared fixed-point support.
- `cg-core` owns objects, flight, weapons, destruction, targeting, replay input semantics, and tick orchestration.
- `cg-aircraft` is the baked flyable-aircraft roster: one module per helicopter carrying its sim profile as typed deviations over the Comanche baseline, its presentation metadata, and its cockpit layout data. Pure compile-time content — no I/O, no behavior — so the client and the dedicated server resolve byte-identical airframes by construction.
- `cg-mission-build` turns mission documents into simulation-ready state without depending on a host process.
- `cg-netproto` owns multiplayer wire types and codecs.
- `cg-render` consumes scene inputs and produces indexed frame/depth output.
- `cg-shell` handles windows, input devices, frame presentation, and compositing.
- `cg-harness` owns validation artifact codecs and comparison code.
- `cg-tools` is a leaf command-line utility over the libraries.
- `comanche` wires the libraries into the playable game, menus, audio, mission runtime, multiplayer client, diagnostics, and optional GPU presentation.

The simulation cannot depend on presentation or host wiring. Core engine crates cannot depend on validation harnesses. No engine crate can depend on `cg-tools`.

## Runtime model

Each frame has two parts:

- the simulation, which advances in fixed 60 Hz steps;
- presentation, which renders, mixes audio, samples devices, and presents at the rate the host can sustain.

`Sim::step` runs one simulation tick. It decodes control input, updates environment and targeting state, evaluates due triggers, runs object behavior and integration in object order, resolves collisions and ordnance, processes destruction, consumes one-shot input latches, and advances periodic shared-RNG consumers. That ordering is compatibility behavior.

`cg-core/src/sim.rs` owns shared state, public API, and orchestration. Subsystem code belongs in the child modules under `cg-core/src/sim/`, including `aircraft`, `ground`, `ordnance`, `destruction`, `targeting`, `spawning`, and `geometry`.

In the `comanche` host, `main.rs` is command-line and process wiring only. Mission setup, runtime glue, object presentation, audio, replay execution, networking, and diagnostics belong in their own host modules.

## Rendering paths

The CPU path software-renders the world and overlay into the canonical indexed framebuffer. It is the default path and the validation reference.

The GPU path is optional interactive presentation. It reads scene state, renders terrain and decoded objects with WGSL/wgpu passes, and composites the software-generated cockpit/HUD/menu overlay over the hardware world. GPU creation or render failure falls back to the CPU path. Renderer selection must not change simulation state, replay input, AI, collision, RNG, networking, or validation digests.

## Server and editor

`cg-server` is a separate workspace that reuses the engine libraries. It provides:

- server-authoritative multiplayer;
- browser lobby administration and mission editing;
- MCP automation for agents and tools.

The server owns the authoritative `cg-core::Sim`. Clients send control input, receive baselines and world deltas through `cg-netproto`, predict only their own aircraft, interpolate remote objects, and reconcile against server state. Retail DirectPlay/NovaWorld interoperability is outside the design.

`cg-mission-edit` owns mission-document editing, validation, packaging, previews, and serializers. It does not duplicate format decoding; reads stay in the engine libraries.

## Validation

Validation uses increasingly strong checks:

1. byte/data parity for parsers and decoders;
2. deterministic state and replay comparisons;
3. headless framebuffer comparison;
4. frozen regression tests added after the behavior is established.

The public engine and server suites run without retail assets or machine-local oracle captures:

```sh
cd engine && cargo test --workspace --release --locked
cd server && cargo test --workspace --release --locked
python tools/check_architecture_boundaries.py
```

Asset-backed mission/session checks are optional development validation behind the engine's `asset-tests` feature and require user-supplied game data.

## Detailed references

- Command-line behavior: [`docs/cli.md`](cli.md)
- Format and subsystem specifications: [`docs/specs/`](specs/README.md)
- Reverse-engineering evidence index: [`docs/fn-db/`](fn-db/orientation.md)
- Multiplayer design: [`docs/specs/modern-multiplayer.md`](specs/modern-multiplayer.md)
- Server/editor design: [`docs/specs/server-and-editor-spec.md`](specs/server-and-editor-spec.md)
