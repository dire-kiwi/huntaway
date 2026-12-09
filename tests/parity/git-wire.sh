#!/usr/bin/env bash
# R5.2's wire and folder checks on a real repository (HE-141, docs/plan/rust/03-testing.md): the Changes tab, the Code
# tab, checkpoints and the git area's projects.* methods, the TypeScript host against the Rust host.
#
#   tests/parity/git-wire.sh [--keep]
#
# 1. The fixture: a TypeScript test server (--seed --demo --fake-claude) with a task (TES-1) in the seeded project (no
#    reviews or summaries), its worktree set up, two turns of the fake agent that change files while they run (so each
#    turn has its checkpoint and its changes), then a stash and staged, unstaged, untracked and ignored files. The
#    server is stopped by PID once its runs have ended, and its folder kept (the project's repository and the worktree
#    are in it); a copy of it is kept to restore it from.
# 2. Reads (tests/parity/wire-cases-git.json): a TypeScript and a Rust server on copies of the fixture, wire-diff.mjs
#    between them. Both read the fixture's one worktree, so these cases leave it as it was.
# 3. Writes (tests/parity/wire-cases-git-writes.json): the TypeScript host on a fresh fixture saves its answers, the
#    fixture is restored, the Rust host on it must give the same.
# 4. The folder: the Rust host rewinds the task (a checkpoint row and ref of its own), then a TypeScript host on a copy
#    of the folder it ran on reads the same turns and diffs.
#
# Exits 1 when an answer differs. Servers are stopped by PID or test-server.sh stop; --keep leaves the work folder.
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
keep=""
[[ ${1:-} == --keep ]] && keep=1
work="$(mktemp -d -t git-wire-XXXXXX)"
export TMPDIR=$work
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
mkdir -p "$work/claude"
HUNTAWAY_TEST_CLAUDE_CONFIG=$work/claude HUNTAWAY_FAKE_CLAUDE_SLEEP=2 "$ts" --seed --demo --fake-claude > "$work/src-env"
. "$work/src-env"
src=$HUNTAWAY_TEST_DATA_DIR
R="apps/server/bin/huntaway rpc --env $HUNTAWAY_TEST_ENV"
# No review or summary runs after the turns: the fixture is taken once the board is quiet.
$R projects.update "{\"id\":\"$HUNTAWAY_TEST_PROJECT\",\"patch\":{\"auto_review\":false,\"auto_summary\":false}}" > /dev/null
id=$($R tasks.create "{\"task\":{\"project_id\":\"$HUNTAWAY_TEST_PROJECT\",\"title\":\"Change things\",\"description\":\"Edit the files\"}}" | field id)
wt=$($R git.setupWorktree "{\"id\":\"$id\"}" | field worktree_path)
G() { git -C "$wt" -c user.name=t -c user.email=t@t "$@"; }
turns() { $R checkpoints.turns "{\"task_id\":\"$id\"}" | field turns.length; }
running() { $R tasks.get "{\"id\":\"$id\"}" | field running; }
# A turn of the fake agent, `work` done while it runs (it waits HUNTAWAY_FAKE_CLAUDE_SLEEP before it replies).
turn() {
  local want=$1 msg=$2
  shift 2
  $R tasks.send "{\"id\":\"$id\",\"text\":\"$msg\"}" > /dev/null
  until [[ $(running) == true ]]; do :; done
  "$@"
  until [[ $(turns) == "$want" ]]; do :; done
  until [[ $(running) == false ]]; do :; done
}
one() {
  printf '# Test repo\n\nOne more line.\n' > "$wt/README.md"
  mkdir -p "$wt/src"
  printf 'export function helper(x: string) {\n  return x.trim()\n}\n' > "$wt/src/util.ts"
  printf 'import { helper } from "./util"\n\nhelper(" a ")\n' > "$wt/src/main.ts"
  G add -A
  G commit -qm "Add the sources"
}
two() {
  printf 'export function helper(x: string) {\n  return x.trim().toLowerCase()\n}\n' > "$wt/src/util.ts"
  printf 'café\n' > "$wt/notes.txt"
}
turn 1 "Turn one" one
turn 2 "Turn two" two
printf 'stashed\n' > "$wt/stash.txt"
G add stash.txt
G stash push -q -m "wip"
printf 'staged\n' > "$wt/staged.txt"
G add staged.txt
printf 'import { helper } from "./util"\n\nhelper(" b ")\n' > "$wt/src/main.ts"
printf 'untracked\n' > "$wt/untracked.txt"
mkdir -p "$wt/dist"
printf 'dist/\n' > "$wt/.gitignore"
printf 'built\n' > "$wt/dist/out.js"
# The board's own runs after the turns (the task's review, its title) end; the fake exits once its input ends.
reviewing() {
  $R tasks.list "{\"filter\":{\"_tag\":\"ByProject\",\"project_id\":\"$HUNTAWAY_TEST_PROJECT\",\"kind\":\"review\"}}" |
    node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).some((t)=>t.running)))'
}
until [[ $(reviewing) == false && $(running) == false ]]; do :; done
for run in "$src"/runs/*/; do
  for f in shim.pid pid; do
    pid="$(cat "$run/$f" 2> /dev/null || true)"
    [[ -n $pid ]] && tail --pid="$pid" -f /dev/null
  done
done
# Stopped by PID, its folder kept.
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done
rm "$work/src-env"
cp -a "$src" "$work/fixture"
restore() {
  rm -rf "$src"
  cp -a "$work/fixture" "$src"
}

# ---- 2. Reads ----
"$ts" --no-agents --from="$src" > "$work/ts-env"
"$ts" --rust --no-agents --from="$src" > "$work/rs-env"
node scripts/wire-diff.mjs --ts "$work/ts-env" --rust "$work/rs-env" --cases tests/parity/wire-cases-git.json --quiet || status=1
for e in ts rs; do (. "$work/$e-env" && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null) && rm "$work/$e-env"; done

# ---- 3. Writes ----
restore
"$ts" --no-agents --from="$src" > "$work/ts-env"
node scripts/wire-diff.mjs --host "$work/ts-env" --cases tests/parity/wire-cases-git-writes.json --save "$work/ts-writes.json"
(. "$work/ts-env" && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null) && rm "$work/ts-env"
restore
"$ts" --rust --no-agents --from="$src" > "$work/rs-env"
node scripts/wire-diff.mjs --host "$work/rs-env" --cases tests/parity/wire-cases-git-writes.json --expect "$work/ts-writes.json" --quiet || status=1
(. "$work/rs-env" && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null) && rm "$work/rs-env"

# ---- 4. The folder: the Rust host writes checkpoints, the TypeScript host reads them ----
restore
"$ts" --rust --no-agents --from="$src" > "$work/rs-env"
. "$work/rs-env"
R="apps/server/bin/huntaway rpc --env $HUNTAWAY_TEST_ENV"
message=$($R checkpoints.turns "{\"task_id\":\"$id\"}" | field turns.1.message_id)
$R checkpoints.rewind "{\"task_id\":\"$id\",\"message_id\":$message}" > /dev/null
cat > "$work/folder-cases.json" << EOF
{
  "ignore": ["boot", "boot_id", "started_at", "fiberId"],
  "cases": [
    { "name": "checkpoints.turns", "method": "checkpoints.turns", "payload": { "task_id": "$id" }, "transports": ["http"] },
    { "name": "checkpoints.turnDiff, turn 1 to the rewind's", "method": "checkpoints.turnDiff", "payload": { "task_id": "$id", "from": 1, "to": 3 }, "transports": ["http"] },
    { "name": "checkpoints.turnDiff, turn 2 to the rewind's", "method": "checkpoints.turnDiff", "payload": { "task_id": "$id", "from": 2, "to": 3 }, "transports": ["http"] },
    { "name": "git.status", "method": "git.status", "payload": { "id": "$id" }, "transports": ["http"] },
    { "name": "checkpoints.rewind, stale", "method": "checkpoints.rewind", "payload": { "task_id": "$id", "message_id": $message }, "transports": ["http"] }
  ]
}
EOF
node scripts/wire-diff.mjs --host "$work/rs-env" --cases "$work/folder-cases.json" --save "$work/rs-folder.json"
rs_dir=$HUNTAWAY_TEST_DATA_DIR
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done
"$ts" --no-agents --from="$rs_dir" > "$work/ts-env"
node scripts/wire-diff.mjs --host "$work/ts-env" --cases "$work/folder-cases.json" --expect "$work/rs-folder.json" --quiet || status=1
"$ts" stop "$rs_dir" > /dev/null
exit $status
