# Tools

Rust is the public build and validation path. The default engine and server
workspace tests do not use Python, the retail executable, game assets, or
machine-local fixtures.

`check_architecture_boundaries.py` statically checks the Rust crate/module
layering rules and deterministic-simulation constraints. CI runs it for pushes
to `main` and pull requests targeting `main`.

Reverse-engineering harnesses are private maintainer tools. They require a
retail installation, oracle corpus, x32dbg/Ghidra, or machine-local analysis
data and are not part of this repository.
