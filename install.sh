#!/bin/sh
# Install the cyg and cyg-server binaries from the latest GitHub release.
#   curl -fsSL https://raw.githubusercontent.com/ananddub/cyg-server/main/install.sh | sh
# Env: CYG_INSTALL_DIR (default $HOME/.local/bin). The SDK sources `cyg new` needs go to <dir>/../share/cyg/sdk.
set -eu

REPO="ananddub/cyg-server"
BASE="https://github.com/${REPO}/releases/latest/download"
DEST="${CYG_INSTALL_DIR:-$HOME/.local/bin}"

err() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

case "$(uname -s)" in
  Linux)  os=unknown-linux-gnu ;;
  Darwin) os=apple-darwin ;;
  *) err "unsupported OS $(uname -s); on Windows download the .zip from https://github.com/${REPO}/releases/latest" ;;
esac
case "$(uname -m)" in
  x86_64|amd64)  arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  *) err "unsupported architecture $(uname -m)" ;;
esac
target="${arch}-${os}"
archive="cyg-${target}.tar.gz"

if have curl; then fetch() { curl -fsSL -o "$2" "$1"; }
elif have wget; then fetch() { wget -qO "$2" "$1"; }
else err "need curl or wget"; fi

if have sha256sum; then sha() { sha256sum "$1" | cut -d ' ' -f 1; }
elif have shasum; then sha() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else err "need sha256sum or shasum to verify the download"; fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

printf 'Downloading %s\n' "$archive"
fetch "${BASE}/${archive}" "$tmp/$archive" || err "download failed: ${BASE}/${archive}"
fetch "${BASE}/SHA256SUMS" "$tmp/SHA256SUMS" || err "download failed: ${BASE}/SHA256SUMS"

want="$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")"
[ -n "$want" ] || err "no checksum for $archive in SHA256SUMS"
got="$(sha "$tmp/$archive")"
[ "$want" = "$got" ] || err "checksum mismatch for $archive (expected $want, got $got)"
printf 'Checksum OK\n'

tar -xzf "$tmp/$archive" -C "$tmp"
src="$tmp/cyg-${target}"
[ -f "$src/cyg" ] && [ -f "$src/cyg-server" ] || err "archive is missing cyg or cyg-server"
[ -f "$src/sdk/crates/engine-sdk/Cargo.toml" ] || err "archive is missing sdk/"

mkdir -p "$DEST"
for b in cyg cyg-server; do
  cp "$src/$b" "$DEST/$b.new"
  chmod 755 "$DEST/$b.new"
  mv -f "$DEST/$b.new" "$DEST/$b"
done

# SDK sources for `cyg new`; cyg looks in <bin dir>/../share/cyg/sdk
SDK_DEST="$DEST/../share/cyg/sdk"
mkdir -p "$DEST/../share/cyg"
rm -rf "$SDK_DEST.new"
cp -R "$src/sdk" "$SDK_DEST.new"
rm -rf "$SDK_DEST"
mv "$SDK_DEST.new" "$SDK_DEST"
printf 'Installed cyg and cyg-server to %s (SDK sources in %s)\n' "$DEST" "$SDK_DEST"

case ":${PATH}:" in
  *":${DEST}:"*) ;;
  *) printf '\n%s is not on your PATH. Add it with:\n  export PATH="%s:$PATH"\n' "$DEST" "$DEST" ;;
esac
