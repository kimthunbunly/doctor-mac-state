#!/usr/bin/env bash
# Build MacState and assemble an ad-hoc signed .app bundle at target/MacState.app
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="MacState"
BIN_NAME="macstate"
PROFILE="${PROFILE:-release}"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"

if [[ "$PROFILE" == "release" ]]; then
  cargo build --release
else
  cargo build
fi

APP="target/${APP_NAME}.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/${PROFILE/dev/debug}/${BIN_NAME}" "$APP/Contents/MacOS/${BIN_NAME}"
sed "s/__VERSION__/${VERSION}/g" bundle/Info.plist > "$APP/Contents/Info.plist"
[[ -f bundle/AppIcon.icns ]] && cp bundle/AppIcon.icns "$APP/Contents/Resources/"

# Ad-hoc signature: enough for local notifications / login items.
codesign --force --sign - --timestamp=none "$APP"
plutil -lint "$APP/Contents/Info.plist" >/dev/null
# Tell Launch Services about the (possibly new) icon.
touch "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true

echo "Built $APP (v${VERSION})"
