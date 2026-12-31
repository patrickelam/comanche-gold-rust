# Clean-room reverse-engineering method

This project is an original Rust reimplementation of the Comanche Gold engine. The retail game is used as a behavioral reference for interoperability: it helps establish what the data formats contain, how the simulation orders work, how rendering and audio behave, and which edge cases matter. The retail executable, game assets, extracted content, and machine-local analysis captures are development inputs only; they are not project source code and are not distributed here.

## What this project is

- A compatibility engine that reads missions, terrain, models, audio, and other data from a legally owned copy of Comanche Gold.
- A behavior reconstruction: observed formats and runtime behavior are written down as specifications, then implemented as original Rust code.
- A modern cross-platform client, server, mission editor, and validation toolchain with deterministic simulation and replay-based regression checks.
- An evidence-oriented project. [`docs/specs/`](specs/README.md) records reverse-engineered formats and subsystem behavior, while [`docs/fn-db/`](fn-db/orientation.md) indexes lower-level function and subsystem evidence.

## What this project is not

- It is not the retail executable, a wrapper around the retail executable, or a mechanical translation of decompiled code.
- It does not contain or distribute Comanche Gold assets, executable code, or raw decompiler output.
- It is not compatible with retail DirectPlay, NovaWorld, or the original lobby services; multiplayer here uses a new server-authoritative protocol.
- It is not a complete or bit-perfect reproduction of every retail behavior. Compatibility is strongest where behavior has been documented and pinned by tests.

## How the behavior was recovered

Most low-level analysis was performed in a Windows environment because the original game is a 32-bit Windows/x86 program whose behavior depends on the Windows and DirectX runtime. The analysis machine does not need to be reproduced for normal development: its durable output is documentation, annotations, tests, and original Rust implementations rather than a machine-specific tool installation.

Three complementary techniques were used:

1. **Static analysis in Ghidra.** The retail executable was mapped by sections, imports, strings, cross-references, and control flow. Functions, data structures, subsystem boundaries, and error-string prefixes were annotated so behavior could be discussed semantically instead of as raw addresses. Decompiler output served as evidence about behavior, not as source text to copy.
2. **Debugger-driven dynamic analysis.** A Windows debugger was used to step through selected paths, inspect registers, stack frames, memory, object state, and calls across subsystem boundaries. This checked whether static interpretations matched runtime behavior and helped resolve calling conventions, structure layouts, ordering, and state transitions.
3. **Targeted runtime instrumentation with Frida.** Where manual stepping was too slow or too invasive, hooks observed selected calls, arguments, buffers, return values, and ordering in a running analysis process. Instrumentation was used to capture evidence about local behavior, especially around loaders, decoders, mission logic, audio, rendering, and other repetitive paths.

Runtime observation was paired with controlled game runs: chosen missions, inputs, configurations, and comparison scenarios were used to connect low-level behavior to player-visible outcomes. The resulting knowledge was written into prose specifications and function notes before or alongside implementation.

## Evidence-to-implementation pipeline

The intended pipeline is:

1. Establish a narrow behavioral question, such as a file-format field, trigger operation, collision rule, weapon effect, or renderer ordering constraint.
2. Gather evidence statically and dynamically.
3. Record the resulting semantics in documentation or the function database.
4. Implement the semantics independently in the Rust workspace.
5. Validate the implementation with parser checks, deterministic replay/state comparisons, headless rendering comparisons, and frozen regression tests where practical.

When later evidence contradicts an implementation or document, the behavior description is corrected and the implementation is updated. Raw executable dumps, extracted assets, oracle captures, and mechanically derived decompiler output remain outside the repository.

## Meaning of “clean room” here

“Clean room” describes the source boundary: implementation decisions are based on documented observed behavior, and the Rust code is original rather than copied retail code or decompiler output. It is a description of the engineering method, not a legal certification. The repository policy exists to keep that boundary auditable: commit original analysis notes, specifications, tests, and implementation code; keep copyrighted game material and raw mechanical derivations out of the tree.
