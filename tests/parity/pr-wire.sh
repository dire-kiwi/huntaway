#!/usr/bin/env bash
# R5.3's wire and folder checks on the fake GitHub (HE-141, docs/plan/rust/03-testing.md): a task's pull request read
# (tasks.fixChecks, tasks.unmerged) and the checks the board keeps on it, the TypeScript host against the Rust host.
#
#   tests/parity/pr-wire.sh [--keep]
#
# 1. The fixture: a TypeScript test server (--seed --no-agents --fake-gh, over tests/parity/pr-wire-gh.json) with tasks
#    in the seeded project whose pull requests are failing (#4), closed (#5), pending (#6), unreadable (#7) and not
#    there (#404). The TypeScript host reads #4 with Fix broken checks (which keeps its checks on the task, then can't
#    send the message: no agents), and is stopped by PID, its folder kept.
# 2. A TypeScript and a Rust server on copies of it, each over its own copy of the fake GitHub: wire-diff.mjs between
#    them. The Rust host reads the checks the TypeScript host kept (tasks.get) and reads the pull requests the same.
#
# Exits 1 when an answer differs. Servers are stopped by PID or test-server.sh stop; --keep leaves the work folder.
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
keep=""
[[ ${1:-} == --keep ]] && keep=1
work="$(mktemp -d -t pr-wire-XXXXXX)"
export TMPDIR=$work
export HUNTAWAY_FAKE_GH_SEED=$root/tests/parity/pr-wire-gh.json
ts=scripts/test-server.sh
status=0
cleanup() {
  for env in "$work"/*-env; do
    [[ -f $env ]] || continue
    (. "$env" && [[ -d $HUNTAWAY_TEST_DATA_DIR ]] && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null 2>&1) || true
  done
  if [[ -n $keep ]]; then echo "kept $work"; else rm -rf "$work"; fi
}
trap cleanup EXIT

field() { node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const v=JSON.parse(s);console.log(process.argv[1].split(".").reduce((o,k)=>o[k],v))})' "$1"; }

# ---- 1. The fixture ----
"$ts" --seed --no-agents --fake-gh > "$work/src-env"
. "$work/src-env"
src=$HUNTAWAY_TEST_DATA_DIR
R="apps/server/bin/huntaway rpc --env $HUNTAWAY_TEST_ENV"
declare -A ids
for n in 4 5 6 7 404; do
  id=$($R tasks.create "{\"task\":{\"project_id\":\"$HUNTAWAY_TEST_PROJECT\",\"title\":\"PR $n\"}}" | field id)
  $R tasks.update "{\"id\":\"$id\",\"patch\":{\"pr_url\":\"https://github.com/o/r/pull/$n\"}}" > /dev/null
  ids[$n]=$id
done
# Its checks kept on the task; the message refused (no agents).
$R tasks.fixChecks "{\"id\":\"${ids[4]}\"}" > /dev/null 2>&1 || true
[[ $($R tasks.get "{\"id\":\"${ids[4]}\"}" | field pr_checks.outcome) == failed ]] || { echo "the TypeScript host kept no checks" >&2; exit 1; }
# Stopped by PID, its folder kept.
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done

# ---- 2. Both hosts on copies ----
cat > "$work/cases.json" << EOF
{
  "ignore": ["boot", "boot_id", "started_at", "fiberId", "updated_at", "last_activity_at", "since"],
  "cases": [
    { "name": "tasks.get, the checks the TypeScript host kept", "method": "tasks.get", "payload": { "id": "${ids[4]}" } },
    { "name": "tasks.fixChecks, failing", "method": "tasks.fixChecks", "payload": { "id": "${ids[4]}" } },
    { "name": "tasks.fixChecks, closed", "method": "tasks.fixChecks", "payload": { "id": "${ids[5]}" } },
    { "name": "tasks.fixChecks, unreadable", "method": "tasks.fixChecks", "payload": { "id": "${ids[7]}" } },
    { "name": "tasks.fixChecks, not there", "method": "tasks.fixChecks", "payload": { "id": "${ids[404]}" } },
    { "name": "tasks.fixChecks, pending", "method": "tasks.fixChecks", "payload": { "id": "${ids[6]}" }, "transports": ["http"], "events": 1 },
    { "name": "tasks.get, the checks kept now", "method": "tasks.get", "payload": { "id": "${ids[6]}" }, "transports": ["http"] },
    { "name": "tasks.unmerged, no work", "method": "tasks.unmerged", "payload": { "id": "${ids[4]}" } }
  ]
}
EOF
"$ts" --no-agents --fake-gh --from="$src" > "$work/ts-env"
"$ts" --rust --no-agents --fake-gh --from="$src" > "$work/rs-env"
node scripts/wire-diff.mjs --ts "$work/ts-env" --rust "$work/rs-env" --cases "$work/cases.json" || status=1

# ---- 3. The folder the Rust host wrote (#6's checks), read by the TypeScript host ----
cat > "$work/reads.json" << EOF
{
  "ignore": ["boot", "boot_id", "started_at", "fiberId"],
  "cases": [
    { "name": "tasks.get, the checks the Rust host kept", "method": "tasks.get", "payload": { "id": "${ids[6]}" }, "transports": ["http"] },
    { "name": "tasks.get, the checks the TypeScript host kept", "method": "tasks.get", "payload": { "id": "${ids[4]}" }, "transports": ["http"] }
  ]
}
EOF
. "$work/rs-env"
node scripts/wire-diff.mjs --host "$work/rs-env" --cases "$work/reads.json" --save "$work/rs-reads.json" --quiet
rs=$HUNTAWAY_TEST_DATA_DIR
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done
"$ts" --no-agents --fake-gh --from="$rs" > "$work/back-env"
node scripts/wire-diff.mjs --host "$work/back-env" --cases "$work/reads.json" --expect "$work/rs-reads.json" || status=1
exit $status
