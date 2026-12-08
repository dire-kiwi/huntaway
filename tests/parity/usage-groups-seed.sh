#!/usr/bin/env bash
# An Antigravity config with its plan limits on a demo board (scripts/test-server.sh --demo), for the
# `sidebar.usageGroups` and `settings.configsAntigravity` screens of ui-cases.json (HE-150). Its command is a stand-in
# `agy` in the server's folder, which answers `usage --json` with two groups of models: never the default command, which
# is the user's real Antigravity. The demo's own config isn't touched.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/usage-groups-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: usage-groups-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
if [ -d "$env" ]; then dir=$env; else dir=$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$env"); fi
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

mkdir -p "$dir/stand-in-agy/home"
cat > "$dir/stand-in-agy/agy" << 'EOF'
#!/bin/sh
[ "$*" = "usage --json" ] || { echo "a stand-in agy: $*" >&2; exit 9; }
cat << 'JSON'
{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
  {"name":"Gemini Models","buckets":[
    {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.986,"reset_time":"2126-12-14T03:03:12Z"},
    {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.144,"reset_time":"1970-01-01T00:00:00Z"}]},
  {"name":"Claude and GPT models","buckets":[
    {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
    {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.05,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}
JSON
EOF
chmod +x "$dir/stand-in-agy/agy"
claude=$(rpc configs.list | field 0.id)
agy=$(rpc configs.create "{\"config\":{\"name\":\"Antigravity\",\"agent\":\"acp\",\"command\":\"$dir/stand-in-agy/agy acp\",\"config_dir\":\"$dir/stand-in-agy/home\"}}" | field id)
# Another ACP agent, which has no Show usage.
rpc configs.create "{\"config\":{\"name\":\"Other ACP\",\"agent\":\"acp\",\"command\":\"my-agent --acp\",\"config_dir\":\"\"}}" > /dev/null
profile=$(rpc profiles.list | field 0.id)
rpc profiles.update "{\"id\":\"$profile\",\"patch\":{\"claude_config_ids\":[\"$claude\",\"$agy\"]}}" > /dev/null
rpc configs.update "{\"id\":\"$agy\",\"patch\":{\"show_usage\":true}}" > /dev/null
rpc host.usage '{"refresh":true}' | field 0.limits.length
