#!/bin/sh
# Generates Reelden.xcodeproj. The version comes from the workspace Cargo.toml,
# the same number the Mac host app uses; the build number is a timestamp so each
# TestFlight upload is unique.
set -eu
cd "$(dirname "$0")"
REELDEN_VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' ../../Cargo.toml)
REELDEN_BUILD=${REELDEN_BUILD:-$(date -u +%Y%m%d%H%M)}
export REELDEN_VERSION REELDEN_BUILD
xcodegen generate -q
echo "Reelden $REELDEN_VERSION ($REELDEN_BUILD)"
