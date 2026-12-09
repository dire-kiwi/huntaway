#!/usr/bin/env bash
# Makes the fixtures huntaway-store's tests compare against, from the TypeScript server (apps/server), so `cargo test`
# checks the Rust migrations without node:
#
#   tests/fixtures/ts-schema.sql  the schema of a board.db the TypeScript server migrated (`test-server.sh --seed
#                                 --no-agents`), normalized by tests/fixtures/normalize.sql
#   tests/fixtures/ts-demo.db     the board.db of a TypeScript server's demo board (`test-server.sh --demo --no-agents`),
#                                 checkpointed into one file
#
# Run it from anywhere in the checkout after `pnpm install`; it needs the sqlite3 shell. Each server runs on a free port
# with a fresh data folder under $TMPDIR (scripts/test-server.sh) and is stopped by its PID before its database is read,
# so the database is closed. Run it again, and commit the fixtures, when apps/server/migrations changes.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
fixtures="$here/tests/fixtures"
work="$(mktemp -d -t huntaway-store-dump-XXXXXX)"
trap 'rm -rf "$work"' EXIT

# Starts a test server with the given options, stops its process, copies its board.db to $1 and removes its data folder.
snapshot() {
  local out=$1
  shift
  "$root/scripts/test-server.sh" "$@" > "$work/env"
  # shellcheck disable=SC1091
  . "$work/env"
  kill -TERM "$HUNTAWAY_TEST_PID"
  for _ in $(seq 500); do
    kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null || break
    sleep 0.02
  done
  if kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; then
    echo "the test server ($HUNTAWAY_TEST_PID) didn't stop" >&2
    "$root/scripts/test-server.sh" stop "$HUNTAWAY_TEST_DATA_DIR" >&2
    exit 1
  fi
  cp "$HUNTAWAY_TEST_DATA_DIR/board.db" "$out"
  for suffix in -wal -shm; do
    [[ -f $HUNTAWAY_TEST_DATA_DIR/board.db$suffix ]] && cp "$HUNTAWAY_TEST_DATA_DIR/board.db$suffix" "$out$suffix"
  done
  "$root/scripts/test-server.sh" stop "$HUNTAWAY_TEST_DATA_DIR" >&2
  # A WAL the server left (it didn't close the database) goes into the file, so the fixture is one file.
  sqlite3 "$out" 'PRAGMA wal_checkpoint(TRUNCATE);' > /dev/null
  rm -f "$out-wal" "$out-shm"
}

snapshot "$work/seed.db" --seed --no-agents
sqlite3 -readonly "$work/seed.db" < "$fixtures/normalize.sql" > "$fixtures/ts-schema.sql"
echo "wrote $fixtures/ts-schema.sql" >&2

snapshot "$work/demo.db" --demo --no-agents
cp "$work/demo.db" "$fixtures/ts-demo.db"
echo "wrote $fixtures/ts-demo.db ($(stat -c %s "$fixtures/ts-demo.db") bytes)" >&2
