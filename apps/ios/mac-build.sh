#!/bin/sh
# Builds the native Mac library app (universal) that ships inside the menu bar app:
# apps/ios/build/Reelden Library.app, embedded by apps/host/tauri.mac-helper.conf.json.
# Signs with MAC_SIGNING_IDENTITY (Developer ID for releases; ad hoc otherwise), from
# MAC_KEYCHAIN when given. Needs xcodegen.
set -eu
cd "$(dirname "$0")"
./generate.sh
rm -rf build/mac "build/Reelden Library.app"
xcodebuild -project Reelden.xcodeproj -scheme ReeldenMac -configuration Release -destination generic/platform=macOS \
  -derivedDataPath build/mac ARCHS="arm64 x86_64" ONLY_ACTIVE_ARCH=NO CODE_SIGNING_ALLOWED=NO -quiet build
cp -R "build/mac/Build/Products/Release/Reelden Library.app" build/
IDENTITY=${MAC_SIGNING_IDENTITY:--}
set -- --force --options runtime --sign "$IDENTITY"
if [ "$IDENTITY" != "-" ]; then set -- "$@" --timestamp; fi
if [ -n "${MAC_KEYCHAIN:-}" ]; then set -- "$@" --keychain "$MAC_KEYCHAIN"; fi
codesign "$@" "build/Reelden Library.app"
echo "Built build/Reelden Library.app"
