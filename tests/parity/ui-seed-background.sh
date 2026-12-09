#!/usr/bin/env bash
# Gives DEMO-3 the background commands of ui-cases.json's task.background (HE-141, the banner over the composer): no agent runs, so
# they're put in the test server's database as a run leaves them (a command that has run for days, whose time doesn't
# change between two shots; one the agent waits on). Run on a fresh demo server:
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/background-env
#   tests/parity/ui-seed-background.sh $TMPDIR/background-env
set -euo pipefail

env=${1:?usage: ui-seed-background.sh <test-server env file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$env"
id=$("$root/apps/server/bin/huntaway" rpc --env "$env" tasks.get '{"id":"DEMO-3"}' | node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).id)')
node - "${HUNTAWAY_TEST_DATA_DIR:?}/board.db" "$id" <<'JS'
const { DatabaseSync } = require("node:sqlite")
const [, , file, id] = process.argv
const since = new Date(Date.now() - (3 * 24 + 5.5) * 3600_000).toISOString()
const tasks = [
  { id: "b1", kind: "shell", description: "The site's dev server", command: "npm run dev", since, waited: false },
  { id: "b2", kind: "shell", description: null, command: "npm test -- --watch", since: null, waited: true },
]
const db = new DatabaseSync(file)
db.exec("PRAGMA busy_timeout = 5000")
db.prepare("UPDATE tasks SET running = 1, background_work = ? WHERE id = ?").run(JSON.stringify({ run_id: "run-1", idle: true, tasks }), id)
db.close()
JS
