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
  cargo build --release -p explorer-app
fi

APP="dist/Explorer.app"
rm -rf dist
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/explorer "$APP/Contents/MacOS/Explorer"
cp packaging/Info.plist "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# App icon: generate the iconset once, then convert to icns.
if [[ ! -f packaging/icon.icns ]]; then
  rm -rf packaging/Explorer.iconset
  cargo run -q -p explorer-platform --example make_icon -- packaging/Explorer.iconset
  iconutil -c icns packaging/Explorer.iconset -o packaging/icon.icns
fi
cp packaging/icon.icns "$APP/Contents/Resources/icon.icns"

# Ad-hoc signature: fine for local use; use a Developer ID for distribution.
codesign --force --deep --sign - "$APP"
echo "Built $APP"

# DMG: the app plus an /Applications shortcut, compressed.
STAGING="$(mktemp -d)"
cp -R "$APP" "$STAGING/"
ln -s /Applications "$STAGING/Applications"
rm -f dist/Explorer.dmg
hdiutil create -quiet -volname "Explorer" -srcfolder "$STAGING" -ov -format UDZO dist/Explorer.dmg
rm -rf "$STAGING"
echo "Built dist/Explorer.dmg"
