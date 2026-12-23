# Agent Rules

## Hard rule: file access — CRITICAL, no exceptions

- NEVER create, edit, append to, or modify files via shell commands, Python,
  Ruby, sed, awk, heredocs, redirection (`>`, `>>`), or any other
  command-line or scripting trickery. NO EXCEPTIONS — not even "just once"
  for batching or convenience.
- NEVER read/inspect file contents via shell either — no cat, grep, sed, awk,
  head, tail, xxd, etc. Use the built-in read tool and the grep/glob search
  tools instead.
- ALWAYS use the built-in file tools (read/edit/write) for reading and
  modifying files — even when appending many lines or making many small
  edits. If it feels slow, it is still the only correct way.
- Violating this rule causes tool approvals to hang and halts all progress.
  Treat it as the highest-priority instruction in this file.
- Shell commands are ONLY for running programs (builds, tests, installers,
  git, ls, process management) — never for manipulating or inspecting file
  contents.

## Hard rule: cargo target directories

- ALL cargo build output lives in the repo-root `build/` directory, NEVER in
  `engine/`. Build output in `engine/` is always wrong.
- NEVER create or use any other target directory (no `build/target-*`
  scratch dirs, no per-task variants). There is exactly one canonical
  output tree per workspace: `build/target` for the engine workspace
  (`engine/`, redirected by `engine/.cargo/config.toml`) and
  `build/target-server` for `cg-server` (`server/`).
- If a build or test fails because `comanche.exe` or `cg-server.exe` is
  running (file lock / access denied), STOP and ask the user to close it.
  Do not work around the lock with an alternate target dir or a copied
  binary.

## Hard rule: artifact placement

- NEVER write debug captures, screenshots, frame dumps, or generated scratch
  files into `engine/`, `server/`, or any other committed tree location.
  Those trees are product code and get committed — nothing else belongs
  there.
- Scratch/debug outputs go to `analysis/` or `work/` (both gitignored).
- When running cargo/test binaries that write artifacts, pass output paths
  under `analysis/` or `work/` explicitly — never accept a default that
  lands in the crate directory.

## Hard rule: no environment-variable behavior toggles

- NEVER add environment variables to select modes, enable features, choose
  paths, or otherwise change tool or engine behavior. Behavior selection
  belongs in explicit CLI flags; persistent defaults belong in appropriate
  configuration files.
- Do not document or script workflows that require setting environment
  variables differently per OS. Handle platform differences inside the tool
  or script, or expose them through CLI flags or configuration.
- This applies to Rust, Python, shell/batch/PowerShell harnesses, tests,
  docs, and developer tooling.
- If existing behavior is controlled only by an environment variable, replace
  that control with a CLI flag when touching the area rather than adding
  another variable.

## Hard rule: canonical game-format decoding

- Proprietary game byte formats are decoded in the Rust workspace libraries
  (`cg-asset`, `cg-core`, `cg-mission`, `cg-harness`) and exposed through the
  leaf `cg-tools` binary. Do not add independent PFF, PCX/LZP1/FNT, 3DO,
  POS, `.REC`, or compressed capture-envelope decoders or encoders to
  scripts or other tools.
- `cg-tools` is a leaf utility: engine crates must never depend on it, and it
  must not duplicate parsing logic already present in the workspace
  libraries.

## Hard rule: no unsolicited actions

- Do NOT install software, download tools, or run commands with side effects
  unless the user has explicitly told you to do that specific thing.
- Do NOT assume agreement. Discuss plans first; act only after the user confirms.
- Read-only investigation (reading files, searching, checking what's installed)
  is fine without asking.
- When a step requires installation or system changes, present options and wait
  for the user to choose.

## Hard rule: Rust architecture seams

- `cg-core` is the deterministic sequential simulation. Do not introduce
  threads, wall-clock dependence, unordered iteration, presentation output,
  or additional unseeded RNG into it. Object order and shared-RNG order are
  behavioral requirements.
- `cg-core/src/sim.rs` is the simulation root: shared state, tick
  orchestration, public API, and re-exports. New subsystem implementation
  belongs in the matching `sim/` child module (`aircraft`, `ground`,
  `ordnance`, `destruction`, `targeting`, `spawning`, or `geometry`), not in
  the root merely because that is easier.
- `comanche/src/main.rs` is CLI/process wiring only. Mission runtime work
  belongs in semantic host modules such as `mission_session.rs`,
  `replay_runner.rs`, `mission_objects.rs`, or `mission_audio.rs`.
- Presentation may read simulation state but must never write it. Audio,
  rendering, tracing, framebuffer dumps, and debug probes must be removable
  without changing simulation digests.
- Pure module extraction is behavior-preserving: no digest or test-pin
  changes are allowed. Do not combine extraction with semantic fixes.
- Prefer small semantically named functions for byte-level logic. Comments
  carry provenance; names carry meaning.
- After edits that touch `engine/` subsystem boundaries, run:
  `python tools/check_architecture_boundaries.py` plus the relevant cargo
  check/test command.

## Hard rule: documentation is timeless

- NEVER put dates, times of day, session references, or in-progress narratives
  in documentation. No "2026-11-25", no "tonight", "this morning", "overnight",
  "session", "UPDATE:", "currently", "in progress", "WIP" markers.
- Every sentence in a doc must be written for a reader at an arbitrary future
  point: facts, formats, semantics, plans — never when they were discovered
  or what intermediate state the analysis was in.
- Correcting a wrong fact in a doc means replacing it, not annotating the
  correction with its history.

## Project context

This is a clean-room reimplementation project for Comanche Gold (NovaLogic, 1998).
See README.md for the full plan.

### Copyright-sensitive material — never commit

- `WC3.exe` and any game files (PFF archives, extracted assets)
- Raw decompiler output / dumps mechanically derived from copyrighted code
- Decompiler project files (large, per-machine)
- Captures or golden-output corpora derived from game data

### Safe to commit

- Original analysis work product: function annotations, behavior notes,
  structure maps, the fn-db under `docs/fn-db/`
- The Rust reimplementation itself

## Validation

- `cd engine && cargo test --workspace --release --locked` — public engine suite.
- `cd server && cargo test --workspace --release --locked` — public server suite.
- `python tools/check_architecture_boundaries.py` — crate/module layering rules.
- Asset-backed mission/session regression tests are optional and enabled
  explicitly with `cargo test -p comanche --release --locked --features asset-tests`
  from `engine/`; they require a user-supplied game install.
