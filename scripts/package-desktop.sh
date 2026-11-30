#!/usr/bin/env bash
# Puts together the GPUI desktop app's release package (HE-141, G6.2; docs/plan/rust/02-ui.md, The desktop app), the
# one the app updates itself from (rust/desktop/src/update): scripts/package-rust.sh's Rust server package with
# huntaway-desktop in it (HUNTAWAY_PACKAGE_DESKTOP=1), which starts the `huntaway` beside it.
#
#   scripts/package-desktop.sh <out dir> [<node binary>]
#
#   <out dir>    the package's files, as package-rust.sh makes them, huntaway-desktop and build.json among them
#
# and beside <out dir>, huntaway-desktop-<version>-<os>-<arch>.tar.gz (<os> linux or mac, <arch> x64 or arm64) and its
# .sha256, with one top folder:
#
#   Linux   huntaway-desktop-<version>-<os>-<arch>/   the files: unpack it anywhere you can write, and run
#                                                    huntaway-desktop in it
#   macOS   Huntaway.app/                             the files in Contents/MacOS, with an Info.plist, ad-hoc signed
#                                                    (there's no Developer ID): put it in /Applications or ~/Applications
#
# The app replaces that top folder (its own folder, or its .app) when it updates. VERSION and HUNTAWAY_BUILD_COMMIT
# are package-rust.sh's. It checks that the package's huntaway-desktop answers --version with the version, and the
# tarball's entries (one top folder, only files and folders, the app where the update looks for it).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out=${1:?usage: $0 <out dir> [<node binary>]}
version=${VERSION:-$(node -p 'require(process.argv[1]).version' "$root/apps/server/package.json")}
case $(uname -s) in Linux) platform=linux ;; Darwin) platform=mac ;; *) platform=$(uname -s | tr '[:upper:]' '[:lower:]') ;; esac
case $(uname -m) in x86_64 | amd64) arch=x64 ;; aarch64 | arm64) arch=arm64 ;; *) arch=$(uname -m) ;; esac
name="huntaway-desktop-$version-$platform-$arch"

VERSION=$version HUNTAWAY_PACKAGE_NAME=huntaway-desktop HUNTAWAY_PACKAGE_DESKTOP=1 "$root/scripts/package-rust.sh" "$@"
out=$(cd "$out" && pwd)
[[ -x $out/huntaway-desktop ]] || { echo "package-rust.sh left out huntaway-desktop" >&2; exit 1; }
got=$(env -u HUNTAWAY_DESKTOP_UPDATE_READY "$out/huntaway-desktop" --version)
[[ $got == "huntaway-desktop $version" ]] || { echo "huntaway-desktop --version says '$got', not 'huntaway-desktop $version'" >&2; exit 1; }

scratch=$(mktemp -d "${TMPDIR:-/tmp}/package-desktop.XXXXXX")
trap 'rm -rf "$scratch"' EXIT
if [[ $platform == mac ]]; then
  top=Huntaway.app
  exe=$top/Contents/MacOS/huntaway-desktop
  mkdir -p "$scratch/$top/Contents/MacOS"
  cp -R "$out/." "$scratch/$top/Contents/MacOS/"
  cat > "$scratch/$top/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>huntaway-desktop</string>
  <key>CFBundleIdentifier</key><string>nz.net.ivan.huntaway-desktop</string>
  <key>CFBundleName</key><string>Huntaway</string>
  <key>CFBundleDisplayName</key><string>Huntaway</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
  codesign --force --deep --sign - "$scratch/$top"
  tar -C "$scratch" -czf "$(dirname "$out")/$name.tar.gz" "$top"
else
  top=$name
  exe=$top/huntaway-desktop
  # tar -h follows the link to <out dir>; the package has no other.
  ln -s "$out" "$scratch/$top"
  tar -C "$scratch" -chzf "$(dirname "$out")/$name.tar.gz" "$top"
fi
tarball="$(dirname "$out")/$name.tar.gz"

# What the app's update checks (rust/desktop/src/update: check_entries, check_types, the app where Install has it).
entries=$(tar -tzf "$tarball")
awk -v top="$top" '$0 !~ "^" top "(/|$)" || $0 ~ /(^|\/)\.\.(\/|$)/ { print "an entry outside " top "/: " $0; bad = 1 }
  END { exit bad }' <<< "$entries" >&2 || exit 1
tar -tvzf "$tarball" | awk '$1 !~ /^[-d]/ { print "not a file or folder: " $0; bad = 1 } END { exit bad }' >&2 || exit 1
grep -qxF "$exe" <<< "$entries" || { echo "$tarball has no $exe" >&2; exit 1; }
if command -v sha256sum > /dev/null; then sum=$(sha256sum "$tarball"); else sum=$(shasum -a 256 "$tarball"); fi
printf '%s  %s\n' "${sum%% *}" "$name.tar.gz" > "$tarball.sha256"
echo "$tarball: the desktop app $version ($top), sha256 ${sum%% *}"
