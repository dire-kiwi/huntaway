#!/usr/bin/env bash
# Makes the Default profile's assistant on a demo board (scripts/test-server.sh --demo --no-agents) and gives it what
# the `assistant*` screens of ui-cases.json show (HE-141, G3.7): USER.md and MEMORY.md written, and two routines, none
# that starts an agent (the server runs none, and the one that's on next runs a day off). No brief: its routine can't
# run without an agent, so the Brief tab shows its template.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/assistant-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: assistant-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }
write() {
  rpc assistant.writeMemoryFile "$(node -e 'console.log(JSON.stringify({profile_id: process.argv[1], path: process.argv[2], content: process.argv[3], force: true}))' "$profile" "$1" "$2")" > /dev/null
}

profile=$(rpc profiles.list | field 0.id)
rpc assistant.get "{\"profile_id\":\"$profile\",\"here\":true}" > /dev/null
write USER.md "# About the user

- Name: Sam Rivera, a product engineer in Wellington.
- Prefers short answers, with the reasoning after the answer.
- Works mornings; keeps afternoons for reviews and meetings.
- Uses the board for every code change; plans in pens.

## People

- Alex: the designer on the pricing page.
- Jo: reviews the server changes.
"
write MEMORY.md "# Memory

- 2026-11-20: the pricing page ships before the footer fix.
- Releases go out on Thursdays.
"
create() { rpc automations.create "{\"profile_id\":\"$profile\",\"automation\":$1}" > /dev/null; }
create '{"name":"Inbox check","enabled":true,
  "trigger":{"kind":"interval","every_minutes":1440},
  "action":{"kind":"message_assistant","message":"Check my inbox for anything that needs a reply today.","mode":"fresh"},
  "budget_usd":0.5}'
create '{"name":"Weekly review","enabled":false,
  "trigger":{"kind":"daily","time":"17:00","weekdays":["fri"]},
  "action":{"kind":"message_assistant","message":"What did I get done this week?","mode":"thread"},
  "active_hours":{"start":"08:00","end":"20:00","weekdays":[]}}'
echo "seeded the assistant's memory and two routines"
