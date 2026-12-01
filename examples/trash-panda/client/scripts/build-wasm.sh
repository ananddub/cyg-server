#!/usr/bin/env sh
# `cyg build` the single game crate and publish its sliced prediction half (game.predict.wasm) into public/.
set -eu
cd "$(dirname "$0")/../../../.."
cargo run -q -p cyg -- build --dir examples/trash-panda --no-client --out target/trash-panda-dist
cp target/trash-panda-dist/game.predict.wasm examples/trash-panda/client/public/game.predict.wasm
