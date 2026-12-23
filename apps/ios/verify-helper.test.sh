#!/bin/sh
# Tests for verify-helper.sh. A fresh helper whose version matches and that
# carries a real, non-empty, executable binary inside Contents/MacOS passes —
# and so does one whose bundle ROOT is reached through a symlink (an alias to
# the real .app is allowed; only the bundle's interior must be real).
# Everything else fails the bundle: a stale version, a missing bundle, a missing
# binary, a non-executable binary, an empty binary, a CFBundleExecutable that
# escapes the bundle, a binary that is a symlink out of the bundle, a binary
# that is a directory, a Contents/MacOS or Contents that is a symlink pointing
# outside the bundle (absolute or relative target), and an empty or corrupt
# Info.plist. Needs macOS (PlistBuddy, plutil).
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

# 10. Contents/MacOS is a symlink to a real dir OUTSIDE the bundle, via an
#     ABSOLUTE target. The binary exists and runs here but would not travel with
#     the copied app — must fail even though the final binary is not itself a link.
h=$(make_helper 0.6.0)
ext_abs="$tmp/ext_macos_abs.$$"; mkdir -p "$ext_abs"
mv "$h/Contents/MacOS/Reelden Library" "$ext_abs/Reelden Library"
rm -rf "$h/Contents/MacOS"
ln -s "$ext_abs" "$h/Contents/MacOS"            # absolute intermediate symlink
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "absolute Contents/MacOS symlink should fail"; fi

# 11. Contents/MacOS is a symlink to a real dir OUTSIDE the bundle, via a
#     RELATIVE target (../../ext resolves to a sibling of the .app) — must fail.
h=$(make_helper 0.6.0); d=$(dirname "$h")
mkdir -p "$d/ext_macos_rel"
mv "$h/Contents/MacOS/Reelden Library" "$d/ext_macos_rel/Reelden Library"
rm -rf "$h/Contents/MacOS"
( cd "$h/Contents" && ln -s "../../ext_macos_rel" "MacOS" )   # relative, points outside the .app
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "relative Contents/MacOS symlink should fail"; fi

# 12. Contents itself is a symlink to a real dir outside the bundle — must fail.
h=$(make_helper 0.6.0); d=$(dirname "$h")
mv "$h/Contents" "$d/ext_contents.$$"
ln -s "$d/ext_contents.$$" "$h/Contents"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "Contents symlink should fail"; fi

# 13. empty (0-byte) Info.plist — must fail with a clear corrupt/empty message,
#     not slip through to a confusing "no CFBundleExecutable" (P3).
h=$(make_helper 0.6.0); : > "$h/Contents/Info.plist"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "empty Info.plist should fail"; fi

# 14. corrupt (unparseable) Info.plist — must fail (P3).
h=$(make_helper 0.6.0); printf 'this is not a plist <<<' > "$h/Contents/Info.plist"
if sh "$script" "$h" 0.6.0 >/dev/null 2>&1; then fail "corrupt Info.plist should fail"; fi

# 15. POSITIVE: the bundle ROOT is reached through a symlink (an alias to the
#     real .app). This is allowed — only the bundle interior must be real — so a
#     well-formed helper behind a root alias must still PASS.
h=$(make_helper 0.6.0)
rootlink="$tmp/rootlink.app"; ln -s "$h" "$rootlink"
sh "$script" "$rootlink" 0.6.0 >/dev/null 2>&1 || fail "bundle root reached via symlink should pass"

# 16. cwd-independence (POSITIVE). The script is wired as a Tauri
#     `beforeBundleCommand`, and the directory that hook runs from is NOT stable:
#     a `--target …` build (e.g. universal-apple-darwin) runs it from a different
#     cwd than a plain build, which is exactly what silently skipped this guard
#     before. So the script must NOT depend on the caller's cwd: it locates the
#     workspace Cargo.toml from its own path ($0), not from `.`/`$(pwd)`. Invoked
#     from an unrelated directory with no explicit version, a well-formed helper
#     whose version matches the workspace version must still PASS.
wsver=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$dir/../../Cargo.toml")
[ -n "$wsver" ] || fail "could not read workspace version for the cwd-independence test"
h=$(make_helper "$wsver")
( cd / && sh "$script" "$h" >/dev/null 2>&1 ) || fail "self-locating the workspace version from an unrelated cwd should pass"

# 17. Mutation guard for #16. From the same unrelated cwd, a helper whose version
#     does NOT match the workspace version must FAIL. This proves #16 passed
#     because the script actually read and compared the workspace Cargo.toml
#     version (self-located via $0) — not because the version check was skipped
#     or tied to the caller's cwd.
h=$(make_helper "$wsver-MISMATCH")
if ( cd / && sh "$script" "$h" >/dev/null 2>&1 ); then fail "a mismatched version from an unrelated cwd should fail"; fi

echo "verify-helper.test: all cases passed"
