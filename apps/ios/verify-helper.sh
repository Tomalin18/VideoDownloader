#!/bin/sh
# Build-time guard against shipping a stale native Mac library helper.
#
# tauri.mac-helper.conf.json bundles whatever sits at `apps/ios/build/Reelden
# Library.app` into Reelden.app/Contents/Helpers WITHOUT rebuilding it. If that
# helper is left over from an earlier version — e.g. `cargo tauri build
# --config tauri.mac-helper.conf.json` run without `apps/ios/mac-build.sh` first —
# the outer app silently ships a stale, mismatched helper. That is the shape of
# the library crash reported against a "0.6.0" app that was in fact running the
# 0.5.0 helper (which still had the pre-PR-#31 context-menu @Environment crash).
#
# The outer host app and the helper both take their version from the workspace
# Cargo.toml ([workspace.package] version), so comparing the built helper's
# CFBundleShortVersionString against that version is the same as comparing it
# against the main app. Wired as `beforeBundleCommand`, this aborts the bundle
# unless the helper exists and its version matches.
#
# Usage: verify-helper.sh [HELPER_APP] [EXPECTED_VERSION]
#   HELPER_APP        default: <repo>/apps/ios/build/Reelden Library.app
#   EXPECTED_VERSION  default: [workspace.package] version in <repo>/Cargo.toml
set -eu

script_dir=$(cd "$(dirname "$0")" && pwd)          # <repo>/apps/ios
repo_root=$(cd "$script_dir/../.." && pwd)

helper=${1:-"$script_dir/build/Reelden Library.app"}
if [ $# -ge 2 ]; then
  expected=$2
else
  expected=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$repo_root/Cargo.toml")
fi

if [ -z "$expected" ]; then
  echo "verify-helper: could not read the workspace version from Cargo.toml." >&2
  exit 1
fi

# Bundle-root aliasing policy (deliberate):
#   * The bundle ROOT ("$helper") and any of its ANCESTOR directories MAY be
#     reached through symbolic links. We canonicalize the root with `pwd -P`
#     below, so an alias to the real .app is fine — on macOS even /tmp and /var
#     are symlinks, and legitimate build paths routinely pass through links.
#   * Nothing INSIDE the bundle may be a symlink. Contents, Contents/MacOS and
#     the executable itself must be real, and the executable's physical path must
#     stay inside the canonicalized bundle root. Otherwise the thing we validate
#     physically lives outside the bundle, is NOT copied into the shipped app,
#     and vanishes the moment Reelden.app is moved to another machine.
if [ ! -d "$helper" ]; then
  echo "verify-helper: no helper at '$helper' — run apps/ios/mac-build.sh before bundling." >&2
  exit 1
fi

plist="$helper/Contents/Info.plist"
if [ ! -f "$plist" ]; then
  echo "verify-helper: no helper Info.plist at '$plist' — run apps/ios/mac-build.sh before bundling." >&2
  exit 1
fi

# The Info.plist must actually parse. An empty or corrupt plist would otherwise
# slip past the PlistBuddy reads below (PlistBuddy prints nothing and exits
# non-zero, which `|| true` used to swallow), producing a confusing "no
# CFBundleExecutable" message. Lint it first for a clear, correct diagnosis.
if ! plutil -lint "$plist" >/dev/null 2>&1; then
  echo "verify-helper: helper Info.plist '$plist' is empty or corrupt — run apps/ios/mac-build.sh." >&2
  exit 1
fi

# A matching Info.plist version is not enough: the bundle must actually carry a
# runnable binary. A helper whose Mach-O is missing or not executable is as
# broken as a stale one (and is the same class of silent packaging failure this
# guard exists to catch), so validate CFBundleExecutable -> Contents/MacOS/<exe>.
# Check PlistBuddy's exit status explicitly (no `|| true`) so a read failure is
# never mistaken for a present-but-empty value.
if ! exe=$(/usr/libexec/PlistBuddy -c "Print CFBundleExecutable" "$plist" 2>/dev/null); then
  echo "verify-helper: helper Info.plist has no CFBundleExecutable — malformed helper." >&2
  exit 1
fi
if [ -z "$exe" ]; then
  echo "verify-helper: helper Info.plist has an empty CFBundleExecutable — malformed helper." >&2
  exit 1
fi
# CFBundleExecutable must be a bare file name inside Contents/MacOS, not a path:
# a value with a slash or a `..` component (e.g. ../../evil) would point the
# "binary" outside the bundle, so a planted executable at the bundle root could
# satisfy the check. Normal names (including spaces) are fine.
case "$exe" in
  */* | *..*)
    echo "verify-helper: CFBundleExecutable '$exe' must be a bare file name, not a path — malformed helper." >&2
    exit 1 ;;
esac

# Nothing inside the bundle may be a symlink (see the policy note above). Reject a
# symlinked Contents or Contents/MacOS with a precise message: a symlink here lets
# the real binary live outside the bundle (via an absolute OR relative target) yet
# still resolve at build time, so the stale/missing-binary and version checks below
# would pass on a file that never ships.
for sub in Contents Contents/MacOS; do
  if [ -L "$helper/$sub" ]; then
    echo "verify-helper: '$helper/$sub' is a symlink — broken or tampered helper (run apps/ios/mac-build.sh)." >&2
    exit 1
  fi
  if [ ! -d "$helper/$sub" ]; then
    echo "verify-helper: '$helper/$sub' is missing — run apps/ios/mac-build.sh." >&2
    exit 1
  fi
done

# Authoritative containment check: the physical Contents/MacOS directory must sit
# directly inside the physical bundle root. Canonicalizing both sides with `pwd -P`
# allows the root to be reached through symlinks (policy above) while catching any
# interior symlink trickery the per-component checks might miss. Both sides are
# resolved the same way, so a genuine bundle under /tmp or /var (symlinked on
# macOS) still matches.
real_root=$(cd "$helper" && pwd -P)
real_macos=$(cd "$helper/Contents/MacOS" && pwd -P)
if [ "$real_macos" != "$real_root/Contents/MacOS" ]; then
  echo "verify-helper: Contents/MacOS resolves to '$real_macos', outside the bundle '$real_root' — broken or tampered helper." >&2
  exit 1
fi

binary="$helper/Contents/MacOS/$exe"
# Reject a symlink before the -e/-f tests (which follow it): a symlink here could
# point at a target outside the bundle that exists on the build machine but not
# after the app is moved. The real helper binary is a regular file, never a link.
if [ -L "$binary" ]; then
  echo "verify-helper: helper binary '$binary' is a symlink — broken or tampered helper." >&2
  exit 1
fi
if [ ! -e "$binary" ]; then
  echo "verify-helper: helper binary '$binary' is missing — run apps/ios/mac-build.sh." >&2
  exit 1
fi
if [ ! -f "$binary" ]; then
  echo "verify-helper: helper binary '$binary' is not a regular file — broken helper." >&2
  exit 1
fi
# A 0-byte file can be chmod +x and would otherwise pass; require a non-empty
# binary. (This is a sanity check, not a Mach-O/architecture/signature check.)
if [ ! -s "$binary" ]; then
  echo "verify-helper: helper binary '$binary' is empty — run apps/ios/mac-build.sh." >&2
  exit 1
fi
if [ ! -x "$binary" ]; then
  echo "verify-helper: helper binary '$binary' is not executable — broken helper." >&2
  exit 1
fi

# Read the version, again checking PlistBuddy's exit status explicitly.
if ! got=$(/usr/libexec/PlistBuddy -c "Print CFBundleShortVersionString" "$plist" 2>/dev/null); then
  echo "verify-helper: helper Info.plist has no CFBundleShortVersionString — malformed helper." >&2
  exit 1
fi
if [ "$got" != "$expected" ]; then
  echo "verify-helper: helper version '$got' != workspace version '$expected' — stale helper; run apps/ios/mac-build.sh." >&2
  exit 1
fi

echo "verify-helper: helper $exe version '$got' matches the workspace and is executable."
