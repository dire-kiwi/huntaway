#!/usr/bin/env bash
# The setup of tests/parity/wire-cases-permissions.json (HE-141, R4.2): a TypeScript test server with --seed
# --fake-claude whose three tasks of project Test wait on a permission prompt, a question and a plan that fake-claude
# raised, and a Rust test server on a copy of its folder. Prints the two env files' paths (`ts=…`, `rust=…`); then
#
#   node scripts/wire-diff.mjs --ts <ts env> --rust <rust env> --cases tests/parity/wire-cases-permissions.json
#
# and stop both with `scripts/test-server.sh stop <data dir>` (each env file's HUNTAWAY_TEST_DATA_DIR).
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${TMPDIR:-/tmp}/permissions-setup.$$
mkdir -p "$out"
"$root/scripts/test-server.sh" --seed --fake-claude > "$out/ts-env"
# shellcheck disable=SC1091
. "$out/ts-env"
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$out/ts-env" "$@"; }
for t in "Ask a permission:fake-ask-permission" "Ask a question:fake-ask-question" "Show a plan:fake-ask-plan"; do
  title=${t%%:*} text=${t#*:}
  id=$(rpc tasks.create "{\"task\":{\"project_id\":\"$HUNTAWAY_TEST_PROJECT\",\"title\":\"$title\"}}" | node -pe 'JSON.parse(require("fs").readFileSync(0)).id')
  rpc tasks.send "{\"id\":\"$id\",\"text\":\"Go on: $text\"}" > /dev/null
done
# Until fake-claude has asked all three (each rpc call is a Node start: a few hundred tries is about a minute).
for _ in $(seq 300); do
  n=$(rpc permissions.pending '{}' | node -pe 'JSON.parse(require("fs").readFileSync(0)).length')
  [[ $n -ge 3 ]] && break
done
[[ $n -ge 3 ]] || { echo "fake-claude asked $n of 3" >&2; exit 1; }
"$root/scripts/test-server.sh" --rust --no-agents --from="$HUNTAWAY_TEST_DATA_DIR" > "$out/rust-env"
echo "ts=$out/ts-env"
echo "rust=$out/rust-env"
