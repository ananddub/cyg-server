#!/usr/bin/env sh
# `cyg build` the single game crate and publish its sliced prediction half (game.predict.wasm) into public/.
set -eu
cd "$(dirname "$0")/../../../.."
cargo run -q -p cyg -- build --dir examples/trash-panda --no-client --out target/trash-panda-dist
# Optional size/speed pass: only when binaryen's wasm-opt is on PATH.
if command -v wasm-opt >/dev/null 2>&1; then
    wasm-opt -O3 --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int --enable-simd --enable-mutable-globals \
        target/trash-panda-dist/game.predict.wasm -o target/trash-panda-dist/game.predict.wasm
else
    echo "wasm-opt not found; skipping -O3 pass" >&2
fi
cp target/trash-panda-dist/game.predict.wasm examples/trash-panda/client/public/game.predict.wasm
