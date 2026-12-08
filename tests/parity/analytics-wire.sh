#!/usr/bin/env bash
# The analytics.* and host.usage wire check on a board with history (HE-141, R7.11, G5.4): a TypeScript test server on
# the demo board with tests/parity/analytics-seed.sh's rows and agent configs that show their usage, a Rust one on a copy
# of its folder, and wire-diff.mjs between them over tests/parity/wire-cases-analytics.json (the plain demo board's
# cases are in wire-cases.json).
#
# The configs' folders are made here, in a work folder of the run's: none has a login that could be used (one has
# none, one no subscription, one no token, one an expired login), and the proxy config has no management key, so no
# host asks the network for anything. An Antigravity config's limits are asked of its command (HE-150), so each names a
# stand-in `agy` written here, never the default, which is the user's real one. The demo's own config (~/.claude) is left as it is, not showing its usage.
#
#   tests/parity/analytics-wire.sh [wire-diff options, e.g. --record <file>]
#
# Exits 1 when an answer differs. Both servers are stopped (test-server.sh stop) at the end.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
work="$(mktemp -d -t analytics-wire-XXXXXX)"
ts_dir="" rs_dir=""
cleanup() {
  [ -n "$rs_dir" ] && scripts/test-server.sh stop "$rs_dir" > /dev/null || true
  [ -n "$ts_dir" ] && scripts/test-server.sh stop "$ts_dir" > /dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

dir_of() { sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$1"; }
scripts/test-server.sh --demo --no-agents > "$work/ts-env"
ts_dir=$(dir_of "$work/ts-env")
tests/parity/analytics-seed.sh "$work/ts-env"
logins="$work/logins"
mkdir -p "$logins/nosub" "$logins/notoken" "$logins/expired"
echo '{"other":1}' > "$logins/nosub/.credentials.json"
echo '{"claudeAiOauth":{"refreshToken":"r"}}' > "$logins/notoken/.credentials.json"
echo '{"claudeAiOauth":{"accessToken":"t","expiresAt":1000,"subscriptionType":"max"}}' > "$logins/expired/.credentials.json"
config() { # id, name, folder, agent, api_url, command
  sqlite3 -cmd ".timeout 5000" "$ts_dir/board.db" "INSERT INTO agent_configs (id, name, config_dir, created_at, agent, show_usage, api_url, command)
    VALUES ('$1', '$2', '$3', '2026-01-0$((${#2} % 9 + 1))T00:00:00.000Z', '$4', 1, $5, ${6:-NULL})"
}
config usage-missing "No login" "$logins/missing" claude NULL
config usage-nosub "No subscription" "$logins/nosub" claude NULL
config usage-notoken "No token" "$logins/notoken" claude NULL
config usage-expired "Expired" "$logins/expired" claude NULL
config usage-proxy "Proxy" "$logins/missing" claude "'http://127.0.0.1:9'"
config usage-acp "ACP" "$logins/missing" acp NULL "'my-agent --acp'"
# agy <name> <exit code>: a config `usage-agy-<name>` whose stand-in `agy` answers `usage --json` with what this reads on
# its stdin (on stderr when it fails).
agy() {
  mkdir -p "$work/agy-$1"
  cat > "$work/agy-$1/said"
  cat > "$work/agy-$1/agy" << EOF
#!/bin/sh
[ "\$*" = "usage --json" ] || { echo "a stand-in agy: \$*" >&2; exit 9; }
[ $2 = 0 ] || exec >&2
cat "$work/agy-$1/said"
exit $2
EOF
  chmod +x "$work/agy-$1/agy"
  config "usage-agy-$1" "Antigravity $1" "$logins/missing" acp NULL "'$work/agy-$1/agy acp'"
}
agy limits 0 << 'EOF'
{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
  {"name":"Gemini Models","buckets":[
    {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9860857725143433,"reset_time":"2126-12-14T03:03:12Z"},
    {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.1443432688713074,"reset_time":"2126-12-07T08:03:12Z"}]},
  {"name":"Claude and GPT models","buckets":[
    {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
    {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0,"reset_time":"2126-12-07T08:03:12Z"}]}]}}}
EOF
echo 'Error: Please sign in to view account usage.' | agy signed-out 1
echo 'Error: unexpected argument "usage".' | agy old 2
echo '{}' | agy unread 0
# The Rust host boots on the seeded rows, and counts the tokens of the runs that ended uncounted: the TypeScript one
# boots on them too.
scripts/test-server.sh restart "$ts_dir" > /dev/null
scripts/test-server.sh --rust --no-agents --from="$ts_dir" > "$work/rs-env"
rs_dir=$(dir_of "$work/rs-env")
node scripts/wire-diff.mjs --ts "$ts_dir/env" --rust "$rs_dir/env" --cases tests/parity/wire-cases-analytics.json --quiet "$@"
