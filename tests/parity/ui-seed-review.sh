#!/usr/bin/env bash
# Makes what the review, rewind and context screens of ui-cases.json show (HE-141, G3.5), on a fresh seeded server with
# the fake agent (scripts/test-server.sh --seed --fake-claude --fake-gh, agents on; rust/runs/scripts/runs-flow.mjs's
# TES-6 is the same review):
#
#   TES-1 "Reviewing": "fake-commit", reviews off; then its description says "fake-until-interrupted" and it's reviewed
#         by hand (`tasks.review`): the reviewer works until it's stopped, so the review is running.
#   TES-2 "Rewind me": "fake-commit", reviews off, then "make it blue" sent: two turns to rewind to before (left as it
#         is, for a rewind done on the page).
#   TES-3 "Rewound": the same, then rewound to before "make it blue" with its conversation (`checkpoints.rewind`): the
#         note over the composer.
#   TES-4 "Reviewed": "fake-commit fake-review-fixes-once", reviews and summaries on, two rounds: its run commits, the
#         reviewer finds an issue, which goes back to its agent (a round of fixes); reviewed again, it passes and its
#         changes are summarised. Left in In review: the review tab with a round of fixes, the summary over the thread,
#         the turns `/rewind` lists, its context.
#   TES-5 "Needs fixes": "fake-commit fake-review-fixes", one round of fixes: the review finds an issue again after it,
#         so it's left in Needs attention with its rounds used up (more rounds of fixes, `tasks.extendReview`).
#
#   tests/parity/ui-seed-review.sh $TMPDIR/review-env
#
# Titles are given and pinned, so no model writes one.
set -euo pipefail

env=${1:?usage: ui-seed-review.sh <test-server env file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
# `get <json> <js expression of v>`: the expression, of the JSON on stdin.
get() { node -e 'const v=JSON.parse(require("fs").readFileSync(0,"utf8"));console.log(eval(process.argv[1]))' "$1"; }
. "$env"
project=${HUNTAWAY_TEST_PROJECT:?the server was not started with --seed}

task() { rpc tasks.create "{\"task\":{\"project_id\":\"$project\",\"title\":\"$1\",\"description\":\"$2\",\"start\":true}}" | get v.id; }
pin() { rpc tasks.update "{\"id\":\"$1\",\"patch\":{\"title_pinned\":true}}" > /dev/null; }
# `until <task> <what> <js test of the task v>`: polls tasks.get until the test holds.
until_() {
  for _ in $(seq 600); do
    [[ $(rpc tasks.get "{\"id\":\"$1\"}" | get "$3") == true ]] && return
    sleep 0.2
  done
  echo "ui-seed-review.sh: $1 never $2" >&2
  exit 1
}
turns() { rpc checkpoints.turns "{\"task_id\":\"$1\"}"; }

rpc projects.update "{\"id\":\"$project\",\"patch\":{\"auto_review\":false,\"auto_summary\":false}}" > /dev/null

# TES-1: reviewed by hand while its reviewer works on.
two=$(task Reviewing fake-commit)
pin "$two"
until_ "$two" idle '!v.running && v.status === "in_review"'
rpc tasks.update "{\"id\":\"$two\",\"patch\":{\"description\":\"fake-until-interrupted\"}}" > /dev/null
rpc tasks.review "{\"id\":\"$two\"}" > /dev/null

# TES-2 and TES-3: two turns each; TES-3 rewound to before the second, its conversation too.
for title in "Rewind me" Rewound; do
  id=$(task "$title" fake-commit)
  pin "$id"
  until_ "$id" idle '!v.running && v.status === "in_review"'
  rpc tasks.send "{\"id\":\"$id\",\"text\":\"make it blue\"}" > /dev/null
  until_ "$id" "ran again" '!v.running && v.status === "in_review"'
  for _ in $(seq 600); do
    [[ $(turns "$id" | get 'v.turns.length') -ge 2 ]] && break
    sleep 0.2
  done
  last=$id
done
message=$(turns "$last" | get 'v.turns.find((t) => t.text === "make it blue").message_id')
rpc checkpoints.rewind "{\"task_id\":\"$last\",\"message_id\":$message,\"conversation\":true}" > /dev/null

# TES-4: the review with a round of fixes, and its summary.
rpc projects.update "{\"id\":\"$project\",\"patch\":{\"auto_review\":true,\"auto_summary\":true,\"review_rounds\":2}}" > /dev/null
one=$(task Reviewed "fake-commit fake-review-fixes-once")
pin "$one"
until_ "$one" reviewed '!v.running && v.review?.state === "passed" && v.summaries.length > 0 && v.summaries.every((s) => s.state !== "running") && v.status === "in_review"'

# TES-5: one round of fixes, and the review still finds an issue: left in Needs attention, its rounds used up.
rpc projects.update "{\"id\":\"$project\",\"patch\":{\"review_rounds\":1}}" > /dev/null
five=$(task "Needs fixes" "fake-commit fake-review-fixes")
pin "$five"
until_ "$five" "out of rounds" '!v.running && v.review?.state === "issues" && v.review.fixes >= 1 && v.status === "needs_attention"'
until_ "$two" "reviewing" 'v.review?.state === "running"'
echo "seeded: $one (reviewed), $two (reviewing), $five (issues), the rewinds"
