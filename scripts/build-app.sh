#!/bin/bash
# Builds Explorer.app (ad-hoc signed) and a DMG into dist/.
#
# Usage: scripts/build-app.sh [--skip-build]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"
: "${CARGO_HOME:=$ROOT/.cargo-home}"
export CARGO_HOME

if [[ "${1:-}" != "--skip-build" ]]; then
  cargo build --release -p rust-finder-app
fi

APP="dist/Rust Finder.app"
rm -rf dist
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/RustFinder "$APP/Contents/MacOS/RustFinder"
cp packaging/Info.plist "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# App icon: generate the iconset once, then convert to icns.
if [[ ! -f packaging/rust-finder.icns ]]; then
  rm -rf packaging/rust-finder.iconset
  cargo run -q -p rust-finder-platform --example make_icon -- packaging/rust-finder.iconset
  iconutil -c icns packaging/rust-finder.iconset -o packaging/rust-finder.icns
fi
cp packaging/rust-finder.icns "$APP/Contents/Resources/rust-finder.icns"

# Ad-hoc signature: fine for local use; use a Developer ID for distribution.
codesign --force --deep --sign - "$APP"
echo "Built $APP"

# DMG: the app plus an /Applications shortcut, compressed.
STAGING="$(mktemp -d)"
cp -R "$APP" "$STAGING/"
ln -s /Applications "$STAGING/Applications"
rm -f dist/RustFinder.dmg
hdiutil create -quiet -volname "Rust Finder" -srcfolder "$STAGING" -ov -format UDZO dist/RustFinder.dmg
rm -rf "$STAGING"
echo "Built dist/RustFinder.dmg"
