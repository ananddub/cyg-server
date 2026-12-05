#!/usr/bin/env bash
# Assemble the SDK sources a release archive ships: scripts/bundle-sdk.sh <dest>  (creates <dest>/{Cargo.toml,Cargo.lock,crates/*}).
# The crate list lives only in scripts/sdk-crates.txt. Fails if a listed crate is missing or the bundle does not resolve.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
dest="${1:?usage: bundle-sdk.sh <dest>}"
list="$here/scripts/sdk-crates.txt"

crates=()
while IFS= read -r line; do
  line="${line%%#*}"; line="${line//[[:space:]]/}"
  [ -n "$line" ] && crates+=("$line")
done < "$list"
[ "${#crates[@]}" -gt 0 ] || { echo "bundle-sdk: $list lists no crates" >&2; exit 1; }

rm -rf "$dest"
mkdir -p "$dest/crates"
for c in "${crates[@]}"; do
  [ -f "$here/crates/$c/Cargo.toml" ] || { echo "bundle-sdk: listed crate '$c' not found in crates/" >&2; exit 1; }
  cp -R "$here/crates/$c" "$dest/crates/$c"
  rm -rf "$dest/crates/$c/target"
done

# virtual workspace manifest: the root's [workspace.*] tables (versions, lints, dependencies) + only these members
{
  echo "[workspace]"
  echo 'resolver = "2"'
  echo "members = ["
  for c in "${crates[@]}"; do echo "    \"crates/$c\","; done
  echo "]"
  echo
  awk '/^\[workspace\.package\]/{p=1} /^\[package\]/{p=0} p' "$here/Cargo.toml"
} > "$dest/Cargo.toml"
cp "$here/Cargo.lock" "$dest/Cargo.lock"

# prebuilt browser bindings that `cyg new` vendors into the project (laid out like the checkout)
pkg="sdk/client/web/pkg"
[ -f "$here/$pkg/cyg_web.js" ] || { echo "bundle-sdk: $pkg is missing; build the web bindings first" >&2; exit 1; }
mkdir -p "$dest/$pkg"
cp "$here/$pkg"/cyg_web.js "$here/$pkg"/cyg_web.d.ts "$here/$pkg"/cyg_web_bg.wasm "$here/$pkg"/cyg_web_bg.wasm.d.ts "$dest/$pkg/"

# every listed crate must be in sdk/, and the bundle must resolve on its own (cargo also prunes Cargo.lock to it)
for c in "${crates[@]}"; do
  [ -f "$dest/crates/$c/Cargo.toml" ] || { echo "bundle-sdk: '$c' missing from $dest/crates" >&2; exit 1; }
done
# Resolve online: a CI runner has an empty cargo cache, and `cargo metadata` downloads what it needs. Cargo's own
# error is shown, since a failed download and a missing path dependency look alike otherwise.
if ! out="$(cargo metadata --format-version 1 --manifest-path "$dest/Cargo.toml" 2>&1 >/dev/null)"; then
  echo "$out" >&2
  echo "bundle-sdk: the bundle does not resolve. If cargo names a missing path dependency, add that crate to scripts/sdk-crates.txt; otherwise it is a network/registry problem." >&2
  exit 1
fi
echo "bundle-sdk: ${#crates[@]} crates -> $dest"
