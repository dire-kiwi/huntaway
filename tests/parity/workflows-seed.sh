#!/usr/bin/env bash
# Adds the workflows the `project.workflows*` and `task.workflow-run` screens of ui-cases.json show (HE-141, G5.3) to the
# Demo project of a demo board (scripts/test-server.sh --demo --no-agents): the "Work, pull request and review" preset
# (on), a workflow of values and checks with no agent step (off), and a review run by hand (off) that is run once on
# DEMO-1: with no agents, its reviewer fails at once, which its task's Review tab shows. The project doesn't use
# workflows, so nothing runs by itself.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/workflows-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: workflows-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

profile=$(rpc profiles.list | field 0.id)
project=$(rpc projects.list "{\"profile_id\":\"$profile\"}" | field 0.id)
demo1=$(rpc tasks.list "{\"filter\":{\"_tag\":\"ByProject\",\"project_id\":\"$project\"}}" |
  node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).find(t=>t.key==="DEMO-1").id)')
create() { rpc workflows.create "{\"workflow\":{\"project_id\":\"$project\",$1}}"; }

summary='Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it'"'"'s merged. Keep it short, with headings and lists where they help.'
create '"name":"Work, pull request and review","enabled":true,"graph":{"nodes":[
  {"id":"work","kind":"column","status":"in_progress","prompt":"","x":20,"y":120},
  {"id":"commits","kind":"condition","check":"has_commits","x":220,"y":120},
  {"id":"pr","kind":"open_pr","title":"","body":"","x":420,"y":40},
  {"id":"review","kind":"column","status":"in_review","prompt":"","x":650,"y":120},
  {"id":"reviewer","kind":"agent","name":"Reviewer","prompt":"","output":"verdict","tab":"Review","skills":[],"x":870,"y":120},
  {"id":"fix","kind":"send_to_task","message":"","max_rounds":2,"x":1090,"y":40},
  {"id":"summary","kind":"agent","name":"Summary","prompt":"'"$summary"'","output":"text","tab":"Summary","skills":[],"x":1090,"y":190},
  {"id":"attention","kind":"column","status":"needs_attention","prompt":"","x":650,"y":280}],
 "edges":[{"from":"work","port":"done","to":"commits"},{"from":"commits","port":"yes","to":"pr"},{"from":"commits","port":"no","to":"review"},
  {"from":"pr","port":"opened","to":"review"},{"from":"pr","port":"exists","to":"review"},{"from":"pr","port":"failed","to":"attention"},
  {"from":"review","port":"done","to":"reviewer"},{"from":"reviewer","port":"issues","to":"fix"},{"from":"reviewer","port":"pass","to":"summary"}]}' > /dev/null
create '"name":"Label the plan","enabled":false,"graph":{"nodes":[
  {"id":"start","kind":"trigger","on":"manual","x":20,"y":60},
  {"id":"plan","kind":"condition","check":"label","value":"plan","x":220,"y":60},
  {"id":"ab","kind":"split","weights":[70,30],"x":440,"y":20},
  {"id":"task","kind":"task","x":20,"y":220},
  {"id":"note","kind":"compose","template":"{{title}} needs a plan first.\n\n{{issues}}","label":"Note","x":220,"y":240},
  {"id":"send","kind":"send_to_task","message":"","max_rounds":1,"x":660,"y":120},
  {"id":"attention","kind":"column","status":"needs_attention","prompt":"","x":660,"y":20}],
 "edges":[{"from":"start","port":"out","to":"plan"},{"from":"plan","port":"no","to":"ab"},{"from":"ab","port":"a","to":"send"},
  {"from":"ab","port":"b","to":"attention"},{"from":"task","port":"title","to":"note","input":"title"},
  {"from":"note","port":"text","to":"send","input":"message"}]}' > /dev/null
review=$(create '"name":"Second opinion","enabled":false,"graph":{"nodes":[
  {"id":"start","kind":"trigger","on":"manual","x":20,"y":120},
  {"id":"reviewer","kind":"agent","name":"Reviewer","prompt":"","output":"verdict","tab":"Opinion","skills":[],"x":220,"y":120}],
 "edges":[{"from":"start","port":"out","to":"reviewer"}]}' | field id)
rpc workflows.run "{\"id\":\"$review\",\"task_id\":\"$demo1\"}" > /dev/null
echo "seeded three workflows, one run on DEMO-1"
