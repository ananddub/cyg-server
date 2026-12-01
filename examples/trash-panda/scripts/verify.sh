#!/usr/bin/env sh
# One-shot verification for examples/trash-panda: build everything, then typecheck, bundle, E2E + load.
set -eu
cd "$(dirname "$0")/../../.."
echo "== cyg build (game.wasm + game.predict.wasm) + server =="
cargo build -p cyg -p cyg-server
echo "== crate tests =="
cargo test -p trash-panda
cd examples/trash-panda/client
[ -d node_modules ] || npm ci
sh scripts/build-wasm.sh
echo "== client: tsc + vite build =="
npm run build
echo "== client: E2E (real server) =="
npm test
echo "== client: 16-bot load =="
node --import ./test/ts-register.mjs --test --test-force-exit test/load.test.mjs
echo "trash-panda verify: OK"
