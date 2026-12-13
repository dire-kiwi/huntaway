#!/bin/sh
# Install a host from a GitHub release's server tarball.
#   scripts/install-release-host.sh [--version <v>] [--dir <dir>] [--data-dir <dir>] [--port <port>] [--repo <OWNER/REPO>]
# Verifies sha256, unpacks into <dir>/<v>/ (default ~/.local/share/huntaway-effect-server), points <dir>/current at it,
# and prints service, manual start, and SSH authorized_keys commands.
set -eu

repo=dire-kiwi/huntaway
version=
dir=${XDG_DATA_HOME:-$HOME/.local/share}/huntaway-effect-server
data_dir=${XDG_DATA_HOME:-$HOME/.local/share}/huntaway-effect
port=7879
while [ $# -gt 0 ]; do
  case $1 in
    --version) version=${2#v}; shift 2 ;;
    --dir) dir=$2; shift 2 ;;
    --data-dir) data_dir=$2; shift 2 ;;
    --port) port=$2; shift 2 ;;
    --repo) repo=$2; shift 2 ;;
    -h|--help) sed -n '2,5p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
case $port in '' | *[!0-9]*) echo "--port needs a number: $port" >&2; exit 2 ;; esac
for tool in curl jq tar sha256sum; do
  command -v "$tool" >/dev/null || { echo "needs $tool" >&2; exit 1; }
done
case $(uname -s)-$(uname -m) in
  Linux-x86_64) platform=linux-x64 ;;
  Linux-aarch64) platform=linux-arm64 ;;
  *) echo "no server tarball for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

releases=$(curl -fsSL -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/$repo/releases?per_page=100")
asset=$(printf '%s' "$releases" | jq -c --arg v "$version" --arg p "$platform" '
  [.[] | select(.draft | not) | (.tag_name | ltrimstr("v")) as $tv
    | select(if $v == "" then (.prerelease | not) and ($tv | test("^[0-9]+\\.[0-9]+\\.[0-9]+$")) else $tv == $v end)
    | .assets[] | select(.name == "huntaway-server-\($tv)-\($p).tar.gz" and (.digest // "" | startswith("sha256:")))
    | {version: $tv, url: .browser_download_url, sha256: (.digest | ltrimstr("sha256:"))}]
  | sort_by(.version | split("-")[0] | split(".") | map(tonumber? // 0)) | last // empty')
[ -n "$asset" ] || { echo "no release${version:+ $version} of $repo has a server tarball for $platform with a sha256" >&2; exit 1; }
version=$(printf '%s' "$asset" | jq -r .version)
target=$dir/$version
if [ -x "$target/huntaway" ]; then
  echo "$target is already installed"
else
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  echo "Downloading $repo $version for $platform"
  curl -fSL --progress-bar -o "$tmp/server.tar.gz" "$(printf '%s' "$asset" | jq -r .url)"
  echo "$(printf '%s' "$asset" | jq -r .sha256)  $tmp/server.tar.gz" | sha256sum -c --quiet
  mkdir "$tmp/out"
  tar -xzf "$tmp/server.tar.gz" -C "$tmp/out" --no-same-owner
  unpacked=$tmp/out/huntaway-server-$version-$platform
  [ -x "$unpacked/huntaway" ] || { echo "the tarball has no huntaway-server-$version-$platform/huntaway" >&2; exit 1; }
  ran=$("$unpacked/huntaway" --version) || { echo "huntaway $version doesn't run here" >&2; exit 1; }
  [ "$ran" = "huntaway $version" ] || { echo "the tarball's huntaway --version says '$ran', not 'huntaway $version'" >&2; exit 1; }
  mkdir -p "$dir"
  mv "$unpacked" "$target"
fi

ln -sfn "$version" "$dir/current"
server=$dir/current/huntaway
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
serve="HUNTAWAY_RELEASE_UPDATES=$repo $(q "$server") serve --port $port --data-dir $(q "$data_dir")"
service="HUNTAWAY_RELEASE_UPDATES=$repo $(q "$server") install-service --host 127.0.0.1 --port $port --data-dir $(q "$data_dir")"
ssh_host="HUNTAWAY_RELEASE_UPDATES=$repo $(q "$server") ssh-host --port $port --data-dir $(q "$data_dir")"

cat <<EOF

Installed $version in $target, and pointed $dir/current at it.

Run it with release updates on as a user systemd service, started at boot and now (stop a host
that's running on that port first; its agents keep running):
  $service
(leave out --host 127.0.0.1 for a host reached by URL), or start it yourself:
  $serve …
For a hub that links it over SSH, change the command in the hub's line in ~/.ssh/authorized_keys to
  command="$(printf '%s' "$ssh_host" | sed 's/"/\\"/g')"
Its board then shows new releases under Settings → Server, and a hub's Settings → Hosts offers
Update to the release the hub runs.
EOF
