#!/usr/bin/env bash
# Scaffold every `cyg new` template into a temp dir and run `cyg build` on it; exit non-zero when any step breaks.
#
#   scripts/check-templates.sh                 # builds cyg + cyg-server from this checkout, full `cyg build` (client too)
#   NO_CLIENT=1 scripts/check-templates.sh     # skip the client bundle (no Node / network needed)
#   CYG=/path/to/cyg scripts/check-templates.sh  # use this cyg instead of building one (also used to test this script)
set -u
repo=$(cd "$(dirname "$0")/.." && pwd)
templates=${TEMPLATES:-"basic predict"}
cyg=${CYG:-}
if [ -z "$cyg" ]; then
  (cd "$repo" && cargo build -p cyg -p cyg-server) || { echo "check-templates: building cyg failed" >&2; exit 2; }
  cyg=$(cd "$repo" && cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/cyg
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# one cargo target dir for all templates: the engine crates are compiled once
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$work/target}
build_args=(build)
[ "${NO_CLIENT:-0}" = 1 ] && build_args+=(--no-client)

failed=()
for t in $templates; do
  name="tpl_${t}"
  echo "== $t: cyg new --template $t"
  if ! "$cyg" new "$name" --template "$t" --dir "$work" >"$work/$t.log" 2>&1; then
    echo "FAIL $t: cyg new failed"; tail -20 "$work/$t.log"; failed+=("$t"); continue
  fi
  echo "== $t: cyg ${build_args[*]}"
  if ! (cd "$work/$name" && "$cyg" "${build_args[@]}") >"$work/$t.log" 2>&1; then
    echo "FAIL $t: cyg ${build_args[*]} failed"; tail -30 "$work/$t.log"; failed+=("$t"); continue
  fi
  p="$work/$name"
  missing=()
  for f in dist/game.wasm dist/cyg.toml client/src/cyg.gen.ts; do [ -s "$p/$f" ] || missing+=("$f"); done
  [ "$t" = predict ] && { [ -s "$p/dist/game.predict.wasm" ] || missing+=(dist/game.predict.wasm); }
  [ "${NO_CLIENT:-0}" = 1 ] || { [ -s "$p/dist/client/index.html" ] || missing+=(dist/client/index.html); }
  if [ ${#missing[@]} -gt 0 ]; then
    echo "FAIL $t: cyg build succeeded but did not produce: ${missing[*]}"; failed+=("$t"); continue
  fi
  echo "ok   $t"
done

if [ ${#failed[@]} -gt 0 ]; then
  echo "templates broken: ${failed[*]}"; exit 1
fi
echo "all templates build: $templates"
