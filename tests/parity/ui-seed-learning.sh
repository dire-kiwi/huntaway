#!/usr/bin/env bash
# Makes what the Learn screens of ui-cases.json show (HE-141, G4.3), on a fresh seeded server with the fake claude and
# no real agent config:
#
#   mkdir -p $TMPDIR/empty-claude
#   HUNTAWAY_TEST_CLAUDE_CONFIG=$TMPDIR/empty-claude scripts/test-server.sh --seed --fake-claude > $TMPDIR/learn-env
#   tests/parity/ui-seed-learning.sh $TMPDIR/learn-env
#   node scripts/ui-compare.mjs --env $TMPDIR/learn-env --cases tests/parity/ui-cases.json --only '^learn\.'
#
# The seeded project's repository gets `src/add.c`; Learning is switched on; a subject "Adding numbers" is made whose
# scope has the fake quiz write and publish its guide (packages/testing/bin/fake-quiz.ts: two pages, an exercise's
# editor on `work:exercises/first.ts`, and on the second page an editor on `repo:src/add.c` at lines 4-6), set two
# objectives and ask its first question; two more projects, Shop and Notes, are there for a new subject to read
# (HE-138); a third page with a Mermaid diagram is put in. Its id is written to the env
# file as HUNTAWAY_TEST_SUBJECT, which the cases' paths name. The hover screen needs clangd on the machine.
set -euo pipefail

env=${1:?usage: ui-seed-learning.sh <test-server env file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }
. "$env"
project=${HUNTAWAY_TEST_PROJECT:?the server was not started with --seed}
repo=${HUNTAWAY_TEST_REPO:?the server was not started with --seed}

mkdir -p "$repo/src"
cat > "$repo/src/add.c" << 'EOF'
#include <stdio.h>

/* Adds two numbers. */
int add(int a, int b) {
    return a + b;
}

int main(void) {
    int total = add(1, 2);
    printf("%d\n", total);
    return 0;
}
EOF

rpc host.updateSettings '{"patch":{"experiments":["learning"]}}' > /dev/null
for p in Shop:SHP Notes:NTS; do
  rpc projects.create "{\"project\":{\"profile_id\":\"$HUNTAWAY_TEST_PROFILE\",\"name\":\"${p%:*}\",\"key\":\"${p#*:}\",\"repo_path\":\"$HUNTAWAY_TEST_DATA_DIR/${p%:*}\"}}" > /dev/null
done
subject=$(rpc learning.create "{\"subject\":{\"project_id\":\"$project\",\"name\":\"Adding numbers\",\"scope\":\"fake-quiz fake-guide repo:src/add.c repo-lines=4-6\"}}" | field id)

# The fake quiz publishes the guide and asks in its first turn.
for _ in $(seq 1 120); do
  pages=$(rpc learning.guide "{\"id\":\"$subject\"}" | node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).pages.length)')
  asked=$(rpc learning.subject "{\"id\":\"$subject\"}" | node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).questions.length)')
  [[ $pages -gt 0 && $asked -gt 0 ]] && break
  sleep 0.5
done
[[ $pages -gt 0 ]] || { echo "ui-seed-learning.sh: the fake quiz published no guide" >&2; exit 1; }

# A third page with a Mermaid diagram (the fake quiz writes none), put in this test server's own database: the
# learn.guide.diagram screen.
node -e '
const { DatabaseSync } = require("node:sqlite")
const db = new DatabaseSync(process.argv[1])
// The server writes to it too as it runs: wait for its lock rather than fail on it ("database is locked", seen on CI).
db.exec("PRAGMA busy_timeout = 10000")
db.prepare("INSERT OR REPLACE INTO learning_guide_pages (subject_id, path, title, position, content, updated_at) VALUES (?, ?, ?, ?, ?, ?)").run(
  process.argv[2], "diagram", "A diagram", 2,
  "# A diagram\n\nHow a chart moves:\n\n```mermaid\ngraph LR\n  Idle --> Running\n  Running --> Done\n```\n\nThat is all.\n",
  new Date().toISOString(),
)
' "$HUNTAWAY_TEST_DATA_DIR/board.db" "$subject"

echo "export HUNTAWAY_TEST_SUBJECT=$subject" >> "$env"
echo "subject $subject: $pages guide pages, $asked question(s)"
