#!/bin/sh
# Build the browser game client into build/play/.
#
# Output layout: the wasm module, its wasm-bindgen JS glue, and the static
# page shell as one self-contained directory. The bundle is location-
# independent - it can be served from the cg-server /play route, a static
# host, or a local test server - because it never references absolute
# server paths. Game assets are never part of it.
#
# Requires: rust wasm32-unknown-unknown target, wasm-bindgen-cli matching
# the workspace wasm-bindgen version (see engine/Cargo.lock).
set -e

REPO_ROOT=$(cd "$(dirname "$0")/.." && pwd)
WASM_BINDGEN=${WASM_BINDGEN:-wasm-bindgen}
OUT="$REPO_ROOT/build/play"

cd "$REPO_ROOT/engine"
cargo build -p comanche-web --target wasm32-unknown-unknown --release --locked

mkdir -p "$OUT"
"$WASM_BINDGEN" --target web --out-dir "$OUT" --out-name comanche \
    "$REPO_ROOT/build/target/wasm32-unknown-unknown/release/comanche_web.wasm"
cp "$REPO_ROOT/engine/crates/comanche-web/www/index.html" \
   "$REPO_ROOT/engine/crates/comanche-web/www/play.js" \
   "$OUT/"
echo "play bundle: $OUT"
