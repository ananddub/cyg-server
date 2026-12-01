#!/usr/bin/env sh
# Build trash_panda_predict.wasm (the Rust player step the browser predicts with) into public/.
set -eu
cd "$(dirname "$0")/../../../.."
cargo build -p trash-panda-predict --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/trash_panda_predict.wasm examples/trash-panda/client/public/trash_panda_predict.wasm
