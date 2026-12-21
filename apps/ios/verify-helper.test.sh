#!/bin/sh
# Tests for verify-helper.sh: a fresh helper whose version matches passes; a
# stale (mismatched) or missing helper fails the bundle. Needs macOS (PlistBuddy).
set -eu

dir=$(cd "$(dirname "$0")" && pwd)
script="$dir/verify-helper.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

make_helper() {   # $1 = version -> prints the .app path
  app="$tmp/$1/Reelden Library.app"
  mkdir -p "$app/Contents"
  /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $1" "$app/Contents/Info.plist" >/dev/null
  printf '%s' "$app"
}

fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. matching version passes
h=$(make_helper 0.6.0)
sh "$script" "$h" 0.6.0 >/dev/null 2>&1 || fail "matching version should pass"

# 2. stale (mismatched) version fails
h=$(make_helper 0.5.0)
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "stale version should fail"; fi

# 3. missing helper fails
if sh "$script" "$tmp/nope/Reelden Library.app" 0.6.0 >/dev/null 2>&1; then fail "missing helper should fail"; fi

echo "verify-helper.test: all cases passed"
