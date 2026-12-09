#!/usr/bin/env bash
# Checks that the TypeScript server (apps/server) opens a data folder this crate made and reads its rows as they were
# written: starts a test server (scripts/test-server.sh, a fresh data folder under $TMPDIR, a free port, no agents),
# stops its process, replaces its board.db with one examples/make-board.rs makes (migrated and filled by huntaway-store
# alone), restarts it on that folder, and compares what its RPC returns (tasks.get, profiles.list, projects.get,
# pens.list, host.settings) with the rows (compare-ts-reads.mjs), and lists the columns the server changed as it started. Needs `pnpm install` and the sqlite3 shell.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
work="$(mktemp -d -t huntaway-store-check-XXXXXX)"
dir=""
cleanup() {
  [[ -n $dir ]] && "$root/scripts/test-server.sh" stop "$dir" > /dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

(cd "$root/rust" && cargo build -q -p huntaway-store --example make-board)
"$root/scripts/test-server.sh" --no-agents > "$work/env"
# shellcheck disable=SC1091
. "$work/env"
dir=$HUNTAWAY_TEST_DATA_DIR
kill -TERM "$HUNTAWAY_TEST_PID"
for _ in $(seq 500); do
  kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null || break
  sleep 0.02
done
rm -f "$dir/board.db" "$dir/board.db-wal" "$dir/board.db-shm"
"$root/target/debug/examples/make-board" "$dir" > /dev/null
rows() {
  for table in tasks:t1 profiles:p1 projects:j1; do
    sqlite3 -readonly -json "$dir/board.db" "SELECT * FROM ${table%%:*} WHERE id = '${table#*:}'" > "$work/${table#*:}.$1.json"
  done
}
rows written
"$root/scripts/test-server.sh" restart "$dir" > "$work/env"

rpc() { "$root/apps/server/bin/huntaway" rpc --env "$dir" "$@"; }
rpc tasks.get '{"id":"t1"}' > "$work/t1.json"
rpc profiles.list > "$work/profiles.json"
rpc projects.get '{"id":"j1"}' > "$work/j1.json"
rpc pens.list '{"profile_id":"p1"}' > "$work/pens.json"
rpc host.settings > "$work/settings.json"
# The rows as the server has them now: its start may have changed some (its sweeps of what a task's run left).
rows read
node "$here/scripts/compare-ts-reads.mjs" "$work"
if grep -n 'applied migration\|backed the database up' "$dir/server.log"; then
  echo "the TypeScript server migrated a database this crate made: it should have had nothing to do" >&2
  exit 1
fi
echo "the TypeScript server read the board huntaway-store made as it was written"
