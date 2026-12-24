#!/usr/bin/env bash
# Packs the desktop app for this computer's system into target/desktop: `scripts/desktop.sh [--server <dir>]`.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

usage() {
  cat <<'HELP'
scripts/desktop.sh [--server <dir>]   build the app optimised, and pack it as a tarball in target/desktop

  --server <dir>   carry the server that scripts/package-server.sh made there, for a computer without a checkout
HELP
}

die() {
  echo "desktop.sh: $*" >&2
  exit 1
}

server=
while [ $# -gt 0 ]; do
  case $1 in
    --server) [ $# -ge 2 ] || die "--server needs a folder"; server=$2; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done
if [ -n "$server" ]; then
  for file in huntaway ia-shim ui/index.html; do
    [ -f "$server/$file" ] || die "$server is not a packaged server (no $file): make one with scripts/package-server.sh $server"
  done
fi

id=nz.dire.huntaway.desktop
version=$(sed -n '/^version = /{s/.*"\(.*\)".*/\1/p;q;}' Cargo.toml)
name=huntaway-desktop-$version-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)
top=target/desktop/$name

cargo build --release --locked -p huntaway-desktop
rm -rf "$top"
mkdir -p "$top/bin" "$top/lib/huntaway-desktop" "$top/share/applications" "$top/share/icons/hicolor/scalable/apps"
cp target/release/huntaway-desktop "$top/lib/huntaway-desktop/"
strip "$top/lib/huntaway-desktop/huntaway-desktop"
ln -s ../lib/huntaway-desktop/huntaway-desktop "$top/bin/huntaway-desktop"
cp crates/desktop/assets/huntaway.svg "$top/share/icons/hicolor/scalable/apps/$id.svg"
[ -z "$server" ] || cp -a "$server" "$top/lib/huntaway-desktop/resources"
# Its name is what the app calls itself, so that its windows and notifications have its icon.
cat > "$top/share/applications/$id.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=Huntaway
Comment=Kanban board for Claude Code and Codex agents
Exec=huntaway-desktop
Icon=$id
Categories=Development;
StartupWMClass=$id
StartupNotify=true
Actions=window;

[Desktop Action window]
Name=New window
Exec=huntaway-desktop
ENTRY
tar -C target/desktop -czf "$top.tar.gz" "$name"
echo "$PWD/$top.tar.gz"
echo "Unpack it into ~/.local (tar -xzf … -C ~/.local --strip-components 1) for the command and the menu entry."
