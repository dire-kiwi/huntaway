#!/usr/bin/env bash
# The analytics.* wire check on a board with history (HE-141, R7.11): a TypeScript test server on the demo board with
# tests/parity/analytics-seed.sh's rows, a Rust one on a copy of its folder, and wire-diff.mjs between them over
# tests/parity/wire-cases-analytics.json (the plain demo board's cases are in wire-cases.json).
#
#   tests/parity/analytics-wire.sh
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
scripts/test-server.sh --rust --no-agents --from="$ts_dir" > "$work/rs-env"
rs_dir=$(dir_of "$work/rs-env")
node scripts/wire-diff.mjs --ts "$ts_dir/env" --rust "$rs_dir/env" --cases tests/parity/wire-cases-analytics.json --quiet
