#!/bin/sh
# Tests for verify-helper.sh. A fresh helper whose version matches and that
# carries a real, non-empty, executable binary inside Contents/MacOS passes.
# Everything else fails the bundle: a stale version, a missing bundle, a missing
# binary, a non-executable binary, an empty binary, a CFBundleExecutable that
# escapes the bundle, a binary that is a symlink out of the bundle, and a binary
# that is a directory. Needs macOS (PlistBuddy).
set -eu

dir=$(cd "$(dirname "$0")" && pwd)
script="$dir/verify-helper.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# A bundle with the given version and CFBundleExecutable, but no binary yet.
make_bundle() {   # $1 = version  $2 = CFBundleExecutable -> prints the .app path
  d=$(mktemp -d "$tmp/helper.XXXXXX")
  app="$d/Reelden Library.app"
  mkdir -p "$app/Contents/MacOS"
  /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $1" "$app/Contents/Info.plist" >/dev/null
  /usr/libexec/PlistBuddy -c "Add :CFBundleExecutable string $2" "$app/Contents/Info.plist" >/dev/null
  printf '%s' "$app"
}

# A well-formed helper: version + a real, non-empty, executable binary.
make_helper() {   # $1 = version -> prints the .app path
  app=$(make_bundle "$1" "Reelden Library")
  printf '#!/bin/sh\ntrue\n' > "$app/Contents/MacOS/Reelden Library"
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

# 6. version matches but the binary is an empty 0-byte file (chmod 755) — must fail
h=$(make_helper 0.6.0); : > "$h/Contents/MacOS/Reelden Library"; chmod 755 "$h/Contents/MacOS/Reelden Library"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "empty binary should fail"; fi

# 7. path traversal: CFBundleExecutable escapes the bundle to a planted executable
#    at the bundle root; version matches — must fail.
h=$(make_bundle 0.6.0 "../../evil")
printf '#!/bin/sh\ntrue\n' > "$h/evil"; chmod +x "$h/evil"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "CFBundleExecutable traversal should fail"; fi

# 8. the binary is a symlink to an executable outside the bundle; version
#    matches and the target exists here — must still fail (it would vanish when
#    the app is moved to another machine).
outside="$tmp/outside_exe"; printf '#!/bin/sh\ntrue\n' > "$outside"; chmod +x "$outside"
h=$(make_bundle 0.6.0 "Reelden Library"); ln -s "$outside" "$h/Contents/MacOS/Reelden Library"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "external symlink binary should fail"; fi

# 9. the binary path is a directory, not a file; version matches — must fail.
h=$(make_bundle 0.6.0 "Reelden Library"); mkdir "$h/Contents/MacOS/Reelden Library"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "directory binary should fail"; fi

echo "verify-helper.test: all cases passed"
