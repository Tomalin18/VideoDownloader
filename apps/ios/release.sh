#!/bin/sh
# Archives the iPhone app and uploads it to TestFlight.
# Needs an App Store Connect API key (ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_PATH to the .p8)
# for provisioning, and an Apple ID signed in to Xcode for distribution signing.
set -eu
cd "$(dirname "$0")"
: "${ASC_KEY_ID:?}" "${ASC_ISSUER_ID:?}" "${ASC_KEY_PATH:?}"
./generate.sh
AUTH="-allowProvisioningUpdates -authenticationKeyID $ASC_KEY_ID -authenticationKeyIssuerID $ASC_ISSUER_ID -authenticationKeyPath $ASC_KEY_PATH"
rm -rf build/Reelden.xcarchive build/export
xcodebuild -project Reelden.xcodeproj -scheme Reelden -configuration Release -destination generic/platform=iOS \
  -archivePath build/Reelden.xcarchive $AUTH archive -quiet
cat > build/export.plist <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>upload</string>
  <key>signingStyle</key><string>automatic</string>
</dict></plist>
PLIST
# Distribution signing and the upload use the Apple ID signed in to Xcode
# (cloud signing needs more than a developer-role API key).
xcodebuild -exportArchive -archivePath build/Reelden.xcarchive -exportPath build/export \
  -exportOptionsPlist build/export.plist -allowProvisioningUpdates -quiet
echo "Uploaded to App Store Connect; it appears in TestFlight after processing."
