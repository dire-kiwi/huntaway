#!/bin/sh
# Install a host from a GitHub release's server tarball, to update from releases. Carried over from dire-kiwi/huntaway-legacy
# (scripts/install-release-host.sh at f2298f0c) under the new names (docs/plan/02-repository.md, Releases).
#
#   scripts/install-release-host.sh [--version <v>] [--dir <dir>] [--data-dir <dir>] [--port <port>] [--repo <OWNER/REPO>]
#                                   [--rust]
#
# Downloads huntaway-server-<v>-linux-<arch>.tar.gz (the latest release by default), checks it against the sha256
# GitHub lists for it, unpacks it into <dir>/<v>/ (default ~/.local/share/huntaway-effect-server), checks that it runs,
# and points <dir>/current at it. It changes nothing else: it prints how to start the host with release updates on (as
# a user systemd service on Linux, or by hand), and the forced command for a hub that links it over SSH.
#
# --rust installs the release's Rust server instead (HE-141, docs/plan/rust/06-switch.md): its
# huntaway-rs-server-<v>-linux-<arch>.tar.gz, into <dir>/rs-<v>/, on the same data folder. Until the releases name it
# huntaway-server, release updates would take the host back to the TypeScript server, so its commands have them off.
# Installing a release again (with or without --rust) points current back at it, which is the way back.
set -eu

repo=dire-kiwi/huntaway
version=
dir=${XDG_DATA_HOME:-$HOME/.local/share}/huntaway-effect-server
data_dir=${XDG_DATA_HOME:-$HOME/.local/share}/huntaway-effect
port=7879
package=huntaway-server
while [ $# -gt 0 ]; do
  case $1 in
    --rust) package=huntaway-rs-server; shift ;;
    --version) version=${2#v}; shift 2 ;;
    --dir) dir=$2; shift 2 ;;
    --data-dir) data_dir=$2; shift 2 ;;
    --port) port=$2; shift 2 ;;
    --repo) repo=$2; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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

# The release: the given version, or the highest that isn't a draft or prerelease and has a tarball for this machine.
releases=$(curl -fsSL -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/$repo/releases?per_page=100")
asset=$(printf '%s' "$releases" | jq -c --arg v "$version" --arg p "$platform" --arg pkg "$package" '
  [.[] | select(.draft | not) | (.tag_name | ltrimstr("v")) as $tv
    | select(if $v == "" then (.prerelease | not) and ($tv | test("^[0-9]+\\.[0-9]+\\.[0-9]+$")) else $tv == $v end)
    | .assets[] | select(.name == "\($pkg)-\($tv)-\($p).tar.gz" and (.digest // "" | startswith("sha256:")))
    | {version: $tv, url: .browser_download_url, sha256: (.digest | ltrimstr("sha256:"))}]
  | sort_by(.version | split("-")[0] | split(".") | map(tonumber? // 0)) | last // empty')
[ -n "$asset" ] || { echo "no release${version:+ $version} of $repo has a server tarball for $platform with a sha256" >&2; exit 1; }
version=$(printf '%s' "$asset" | jq -r .version)
installed=$version
[ "$package" = huntaway-rs-server ] && installed=rs-$version
target=$dir/$installed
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
  unpacked=$tmp/out/$package-$version-$platform
  [ -x "$unpacked/huntaway" ] || { echo "the tarball has no $package-$version-$platform/huntaway" >&2; exit 1; }
  # That it runs here, and is the release it says it is.
  ran=$("$unpacked/huntaway" --version) || { echo "huntaway $version doesn't run here" >&2; exit 1; }
  [ "$ran" = "huntaway $version" ] || { echo "the tarball's huntaway --version says '$ran', not 'huntaway $version'" >&2; exit 1; }
  mkdir -p "$dir"
  mv "$unpacked" "$target"
fi

# A path that stays the same when a newer tarball is installed. The server itself starts the release it last updated to
# (in <data dir>/app/), when that's newer than its own.
ln -sfn "$installed" "$dir/current"
server=$dir/current/huntaway
# Release updates, but on a Rust server, which they would take back to the TypeScript one (see --rust).
updates="HUNTAWAY_RELEASE_UPDATES=$repo "
with="with release updates on"
if [ "$package" = huntaway-rs-server ]; then updates="" with="(the Rust server, with release updates off)"; fi

# For the shell: single-quoted, with any ' in it as '\''.
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
# The same data dir for all: without --data-dir, ssh-host would look for the token in the default one instead. In
# authorized_keys' command="…", sshd only undoes \" (opt_dequote), and leaves other backslashes as they are.
serve="$updates$(q "$server") serve --port $port --data-dir $(q "$data_dir")"
service="$updates$(q "$server") install-service --host 127.0.0.1 --port $port --data-dir $(q "$data_dir")"
ssh_host="$updates$(q "$server") ssh-host --port $port --data-dir $(q "$data_dir")"

cat <<EOF

Installed $version in $target, and pointed $dir/current at it.

Run it $with as a user systemd service, started at boot and now (stop a host
that's running on that port first; its agents keep running):
  $service
(leave out --host 127.0.0.1 for a host reached by URL), or start it yourself:
  $serve …
For a hub that links it over SSH, change the command in the hub's line in ~/.ssh/authorized_keys to
  command="$(printf '%s' "$ssh_host" | sed 's/"/\\"/g')"
Its board then shows new releases under Settings → Server, and a hub's Settings → Hosts offers
Update to the release the hub runs.
EOF
