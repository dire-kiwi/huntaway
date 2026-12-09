#!/usr/bin/env bash
# Adds to a demo board (scripts/test-server.sh --demo) what the stacks, pens and graph screens of ui-cases.json show
# (HE-141, G2.3): a stack of three levels in pen "Stack", tasks waiting for others, two tasks made from one prompt, and
# the pens "Release" (active) and "Parked" (inactive). Run once, before scripts/ui-compare.mjs, on a fresh demo server:
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/ui-seed.sh $TMPDIR/demo-env
#
# It changes the demo board's All tab too (a stack card, pen labels on cards), so the screens that compare the plain
# demo board run on a server of their own.
set -euo pipefail

env=${1:?usage: ui-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
# A field of the JSON on stdin: `field id`, `field 0.id`.
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

profile=$(rpc profiles.list | field 0.id)
project=$(rpc projects.list "{\"profile_id\":\"$profile\"}" | field 0.id)
task() { rpc tasks.list "{\"filter\":{\"_tag\":\"ByProject\",\"project_id\":\"$project\"}}" |
  node -e 'const k=process.argv[1];console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).find(t=>t.key===k).id)' "$1"; }
create() { rpc tasks.create "{\"task\":{\"project_id\":\"$project\",$1}}" | field id; }
update() { rpc tasks.update "{\"id\":\"$1\",\"patch\":$2}" > /dev/null; }

# The stack: three levels, each landing after the one below; the bottom two in review, the top one to do.
base=$(create '"title":"Stack the API types","description":"The types the client needs.","use_worktree":true,"pen":"Stack"')
client=$(create "\"title\":\"Use the new types in the client\",\"description\":\"On top of the types.\",\"use_worktree\":true,\"start_from\":\"task:$base\",\"pen\":\"Stack\"")
create "\"title\":\"Show the new fields on the card\",\"description\":\"Last of the stack.\",\"use_worktree\":true,\"start_from\":\"task:$client\",\"pen\":\"Stack\"" > /dev/null
# Its title and description set by hand (which pins them) before the five seconds a model would write them after.
rpc tasks.updateStack "{\"id\":\"$base\",\"title\":\"New API fields on the card\",\"description\":\"The API's types, then the client, then the card.\"}" > /dev/null
update "$base" '{"status":"in_review"}'
update "$client" '{"status":"in_review"}'

# Waits for: a task that depends on the stack's bottom and on DEMO-3.
demo3=$(task DEMO-3)
create "\"title\":\"Announce the new API\",\"description\":\"Once the types land.\",\"depends_on\":[\"$base\",\"$demo3\"]" > /dev/null

# Two tasks from one prompt.
create '"title":"Try a faster build (one)","description":"Same prompt.","use_worktree":true,"fanout_id":"seedfanout"' > /dev/null
create '"title":"Try a faster build (two)","description":"Same prompt.","use_worktree":true,"fanout_id":"seedfanout"' > /dev/null

# The pens: Release with three demo tasks, Parked (inactive) with one.
for key in DEMO-1 DEMO-2 DEMO-5; do update "$(task $key)" '{"pen":"Release"}'; done
update "$(task DEMO-7)" '{"pen":"Parked"}'
parked=$(rpc pens.list "{\"profile_id\":\"$profile\"}" | node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).find(p=>p.name==="Parked").id)')
rpc pens.update "{\"id\":\"$parked\",\"patch\":{\"active\":false}}" > /dev/null
echo "seeded the stacks, pens and links"
