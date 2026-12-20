#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TARGET=${CARGO_TARGET_DIR:-target}
OUT=${1:-dist}
APP="$OUT/GetNotic.app"
ARCH=${MACOS_ARCH:-$(uname -m)}
case "$ARCH" in
  arm64|aarch64) ARCH=arm64 ;;
  x86_64|amd64) ARCH=x86_64 ;;
  *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
esac
rm -rf "$APP"
mkdir -p "$OUT"
cargo build --release --locked -p getnotic-app
BIN="${CARGO_TARGET_DIR:-target}/release/getnotic"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/getnotic"
cp packaging/icons/getnotic.icns "$APP/Contents/Resources/getnotic.icns"
cp ../LICENSES/transcribe-cpp.txt "$APP/Contents/Resources/"
sed "s/\$(VERSION)/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
chmod +x "$APP/Contents/MacOS/getnotic"
if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
  codesign --force --options runtime --timestamp --entitlements packaging/macos/entitlements.plist --sign "$CODESIGN_IDENTITY" "$APP"
else
  echo "CODESIGN_IDENTITY is unset; leaving $APP unsigned" >&2
fi
hdiutil create -volname GetNotic -srcfolder "$APP" -ov -format UDZO \
  "$OUT/GetNotic-$VERSION-macos-$ARCH.dmg" >/dev/null
shasum -a 256 "$OUT/GetNotic-$VERSION-macos-$ARCH.dmg" \
  > "$OUT/GetNotic-$VERSION-macos-$ARCH.dmg.sha256"
echo "$OUT/GetNotic-$VERSION-macos-$ARCH.dmg"
