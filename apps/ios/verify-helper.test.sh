#!/bin/sh
# Tests for verify-helper.sh. A fresh helper whose version matches and that
# carries a runnable binary passes; a stale (mismatched) version, a missing
# bundle, a missing binary or a non-executable binary all fail the bundle.
# Needs macOS (PlistBuddy).
set -eu

dir=$(cd "$(dirname "$0")" && pwd)
script="$dir/verify-helper.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

make_helper() {   # $1 = version -> prints a .app path with an executable binary
  d=$(mktemp -d "$tmp/helper.XXXXXX")
  app="$d/Reelden Library.app"
  mkdir -p "$app/Contents/MacOS"
  /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $1" "$app/Contents/Info.plist" >/dev/null
  /usr/libexec/PlistBuddy -c "Add :CFBundleExecutable string Reelden Library" "$app/Contents/Info.plist" >/dev/null
  printf '#!/bin/sh\n' > "$app/Contents/MacOS/Reelden Library"
  chmod +x "$app/Contents/MacOS/Reelden Library"
  printf '%s' "$app"
}

fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. matching version with a runnable binary passes
h=$(make_helper 0.6.0)
sh "$script" "$h" 0.6.0 >/dev/null 2>&1 || fail "matching version should pass"

# 2. stale (mismatched) version fails
h=$(make_helper 0.5.0)
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "stale version should fail"; fi

# 3. missing bundle fails
if sh "$script" "$tmp/nope/Reelden Library.app" 0.6.0 >/dev/null 2>&1; then fail "missing bundle should fail"; fi

# 4. version matches but the binary is missing — must still fail
h=$(make_helper 0.6.0); rm "$h/Contents/MacOS/Reelden Library"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "missing binary should fail"; fi

# 5. version matches but the binary is not executable — must still fail
h=$(make_helper 0.6.0); chmod -x "$h/Contents/MacOS/Reelden Library"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "non-executable binary should fail"; fi

echo "verify-helper.test: all cases passed"
