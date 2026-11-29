#!/usr/bin/env bash
# Turns on the sidebar's usage panel on a demo board (scripts/test-server.sh --demo) for the `sidebar.usage` screen of
# ui-cases.json (HE-141, G5.4): the demo's "Default" config is pointed at an empty folder first, then set to show its
# usage, so the host's fetch answers "No Claude login in <folder>" without asking Anthropic.
#
# The order matters: the demo's config is `~/.claude`, which the test server expands to the real home, where a real
# login may be. Showing its usage there would make the host call Anthropic's usage endpoint with it. So the folder is
# moved, and checked, before show_usage is turned on.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/usage-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: usage-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
if [ -d "$env" ]; then dir=$env; else dir=$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$env"); fi
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

empty="$dir/no-login"
mkdir -p "$empty"
[ -z "$(ls -A "$empty")" ] || { echo "$empty isn't empty" >&2; exit 2; }
config=$(rpc configs.list | field 0.id)
rpc configs.update "{\"id\":\"$config\",\"patch\":{\"config_dir\":\"$empty\"}}" > /dev/null
[ "$(rpc configs.list | field 0.config_dir)" = "$empty" ] || { echo "the config's folder didn't move" >&2; exit 1; }
rpc configs.update "{\"id\":\"$config\",\"patch\":{\"show_usage\":true}}" > /dev/null
rpc host.usage '{"refresh":true}' | field 0.error
