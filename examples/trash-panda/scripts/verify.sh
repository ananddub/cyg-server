#!/usr/bin/env sh
# One-shot verification for examples/trash-panda: build everything, then typecheck, bundle, E2E + load.
set -eu
cd "$(dirname "$0")/../../.."
echo "== build wasm guests + server =="
cargo build -p trash-panda-room -p trash-panda-predict --target wasm32-unknown-unknown --release
cargo build -p cyg-server
echo "== sim / room tests =="
cargo test -p trash-panda-sim -p trash-panda-room
cd examples/trash-panda/client
[ -d node_modules ] || npm ci
sh scripts/build-predict.sh
echo "== client: tsc + vite build =="
npm run build
echo "== client: E2E (real server) =="
npm test
echo "== client: 16-bot load =="
node --import ./test/ts-register.mjs --test --test-force-exit test/load.test.mjs
echo "trash-panda verify: OK"
