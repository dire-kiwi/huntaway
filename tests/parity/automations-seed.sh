#!/usr/bin/env bash
# Adds the automations the `project.automations*` screens of ui-cases.json show (HE-141, G5.3) to the Demo project of a
# demo board (scripts/test-server.sh --demo --no-agents): one of each kind of trigger, none that starts an agent. Only
# the interval one is on (its next run is a day off); the others are off or a webhook's, so no time on them moves.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/automations-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: automations-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

profile=$(rpc profiles.list | field 0.id)
project=$(rpc projects.list "{\"profile_id\":\"$profile\"}" | field 0.id)
demo3=$(rpc tasks.list "{\"filter\":{\"_tag\":\"ByProject\",\"project_id\":\"$project\"}}" |
  node -e 'console.log(JSON.parse(require("fs").readFileSync(0,"utf8")).find(t=>t.key==="DEMO-3").id)')
create() { rpc automations.create "{\"project_id\":\"$project\",\"automation\":$1}" > /dev/null; }

create '{"name":"Weekly dependency update","enabled":false,
  "trigger":{"kind":"daily","time":"09:00, 16:30","weekdays":["mon","tue","wed","thu","fri"]},
  "action":{"kind":"create_task","title":"Update dependencies ({{date}})","description":"Update the dependencies and open a pull request.","labels":["plan"],"status":"backlog","start":false},
  "active_hours":{"start":"08:00","end":"22:00","weekdays":["mon","tue","wed","thu","fri"]},
  "precheck":"./outdated.sh || exit 1","budget_usd":2.5}'
create '{"name":"Triage new issues","enabled":true,
  "trigger":{"kind":"webhook","filters":[{"path":"event","op":"in","value":["issues"]},{"path":"action","op":"in","value":["opened"]}],"coalesce_seconds":30,"coalesce_key":"{{body.issue.number}}"},
  "action":{"kind":"create_task","title":"Triage: {{body.issue.title}}","description":"Triage this issue: {{body.issue.html_url}}","status":"todo","start":false}}'
create '{"name":"Nightly build check","enabled":false,
  "trigger":{"kind":"cron","expr":"0 8 * * mon-fri"},
  "action":{"kind":"send_to_task","task_id":"'"$demo3"'","message":"Check on the nightly build and fix what broke."}}'
create '{"name":"Daily tidy","enabled":true,
  "trigger":{"kind":"interval","every_minutes":1440},
  "action":{"kind":"create_task","title":"Tidy the backlog","description":"","model":"sonnet","effort":"low","status":"backlog","start":false}}'
echo "seeded four automations"
