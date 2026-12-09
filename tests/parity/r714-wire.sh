#!/usr/bin/env bash
# R7.14's wire and folder checks (HE-141, docs/plan/rust/03-testing.md): Asana, config archives, fan-outs, cloning and
# creating on GitHub, and relocating a project's folder, the TypeScript host against the Rust host, both over the fake
# gh (--fake-gh, tests/parity/r714-gh.json made here) and the fake Asana (rust/board's fake-asana, $HUNTAWAY_ASANA_URL).
#
#   tests/parity/r714-wire.sh [--keep]
#
# 1. The fixture: a TypeScript test server (--seed --no-agents --fake-gh; its "test" config on an empty folder, never
#    the machine's) with three tasks of the seeded project made from one prompt (TES-1..3, each a worktree with a commit
#    of its own), two agent configs on folders of their own (one with a login and settings to export), and two projects
#    on repositories of their own: one to be moved by the board, one moved outside it before the hosts start. Stopped by
#    PID, its folder kept and copied to restore it from: everything the cases change is inside it.
# 2. Writes (tests/parity/wire-cases-r714.json, the ids filled in): the TypeScript host on the fixture saves its
#    answers, the fixture is restored, the Rust host on it must give the same.
# 3. The folder: what the Rust host did (the clone, the created repository's project, the moved and followed folders,
#    the pick) read by a TypeScript host on a copy of its folder, the same as the Rust host read it.
#
# Exits 1 when an answer differs. Servers are stopped by PID or test-server.sh stop; --keep leaves the work folder.
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
keep=""
[[ ${1:-} == --keep ]] && keep=1
work="$(mktemp -d -t r714-wire-XXXXXX)"
export TMPDIR=$work
ts=scripts/test-server.sh
status=0
asana_pid=""
cleanup() {
  for env in "$work"/*-env; do
    [[ -f $env ]] || continue
    (. "$env" && [[ -d $HUNTAWAY_TEST_DATA_DIR ]] && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null 2>&1) || true
  done
  [[ -n $asana_pid ]] && kill "$asana_pid" 2> /dev/null || true
  if [[ -n $keep ]]; then echo "kept $work"; else rm -rf "$work"; fi
}
trap cleanup EXIT

field() { node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const v=JSON.parse(s);console.log(process.argv[1].split(".").reduce((o,k)=>o[k],v))})' "$1"; }
G() {
  local dir=$1
  shift
  git -C "$dir" -c user.name=t -c user.email=t@t "$@"
}

# The fake Asana, on a free port, for both hosts.
(cd rust && cargo build -q -p huntaway-board --bin fake-asana)
target/debug/fake-asana > "$work/asana-url" &
asana_pid=$!
until [[ -s $work/asana-url ]]; do :; done
HUNTAWAY_ASANA_URL=$(head -1 "$work/asana-url")
export HUNTAWAY_ASANA_URL

# The fake GitHub: `me`, and o/r to clone, from a folder here.
mkdir -p "$work/gh-src/r"
printf 'r\n' > "$work/gh-src/r/README"
G "$work/gh-src/r" init -q -b main
G "$work/gh-src/r" add -A
G "$work/gh-src/r" commit -qm init
cat > "$work/gh.json" << EOF
{ "accounts": [{ "host": "github.com", "login": "me", "token": "tok-me", "active": true }],
  "repos": { "o/r": { "source": "$work/gh-src/r" } } }
EOF
export HUNTAWAY_FAKE_GH_SEED=$work/gh.json

# ---- 1. The fixture ----
mkdir -p "$work/claude"
HUNTAWAY_TEST_CLAUDE_CONFIG=$work/claude "$ts" --seed --no-agents --fake-gh > "$work/src-env"
. "$work/src-env"
src=$HUNTAWAY_TEST_DATA_DIR
R="apps/server/bin/huntaway rpc --env $HUNTAWAY_TEST_ENV"
profile=$HUNTAWAY_TEST_PROFILE
project=$HUNTAWAY_TEST_PROJECT
repo=$HUNTAWAY_TEST_REPO
ext=$src/ext
mkdir -p "$ext"

# Fan-out: three tasks from one prompt, titles given (no model asked), each with a commit of its own.
task() { $R tasks.create "{\"task\":{\"project_id\":\"$project\",\"title\":\"Greet in French\",\"model\":\"$1\",\"fanout_id\":\"r714\",\"use_worktree\":true}}" | field id; }
one=$(task opus)
two=$(task sonnet)
three=$(task haiku)
for t in "$one" "$two" "$three"; do
  wt=$($R git.setupWorktree "{\"id\":\"$t\"}" | field worktree_path)
  printf '%s\n' "$t" > "$wt/$t.txt"
  G "$wt" add -A
  G "$wt" commit -qm "$t"
done
printf 'draft\n' > "$wt/draft.txt"
alone=$($R tasks.create "{\"task\":{\"project_id\":\"$project\",\"title\":\"Alone\"}}" | field id)

# Configs: one with a login and settings (and history that stays behind), one on a folder not there yet.
mkdir -p "$ext/cfg-a/skills/s" "$ext/cfg-a/projects/p"
printf '{"claudeAiOauth":{"accessToken":"fake"}}' > "$ext/cfg-a/.credentials.json"
printf '{}' > "$ext/cfg-a/settings.json"
printf 'skill\n' > "$ext/cfg-a/skills/s/SKILL.md"
printf 'secret\n' > "$ext/cfg-a/history.jsonl"
cfg_a=$($R configs.create "{\"config\":{\"name\":\"Archive A\",\"config_dir\":\"$ext/cfg-a\"}}" | field id)
cfg_b=$($R configs.create "{\"config\":{\"name\":\"Archive B\",\"config_dir\":\"$ext/cfg-b\"}}" | field id)
mkdir -p "$ext/cfg-empty"
cfg_empty=$($R configs.create "{\"config\":{\"name\":\"Archive empty\",\"config_dir\":\"$ext/cfg-empty\"}}" | field id)

# Projects on repositories of their own: one the board moves, one moved outside the board.
for name in moveme follow; do
  mkdir -p "$ext/$name"
  G "$ext/$name" init -q -b master
  G "$ext/$name" commit -q --allow-empty -m "init $name"
done
moveme=$($R projects.create "{\"project\":{\"profile_id\":\"$profile\",\"name\":\"Move me\",\"repo_path\":\"$ext/moveme\",\"key\":\"MOV\",\"base_branch\":\"master\"}}" | field id)
follow=$($R projects.create "{\"project\":{\"profile_id\":\"$profile\",\"name\":\"Follow\",\"repo_path\":\"$ext/follow\",\"key\":\"FOL\",\"base_branch\":\"master\"}}" | field id)
mt=$($R tasks.create "{\"task\":{\"project_id\":\"$moveme\",\"title\":\"In the moved one\"}}" | field id)
$R git.setupWorktree "{\"id\":\"$mt\"}" > /dev/null
mv "$ext/follow" "$ext/follow-new"
mkdir -p "$ext/taken"

# Stopped by PID, its folder kept.
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done
rm "$work/src-env"
cp -a "$src" "$work/fixture"
restore() {
  rm -rf "$src"
  cp -a "$work/fixture" "$src"
}

# ---- 2. Writes ----
sed -e "s|\$PROFILE|$profile|g" -e "s|\$PROJECT|$project|g" -e "s|\$ONE|$one|g" -e "s|\$TWO|$two|g" \
  -e "s|\$ALONE|$alone|g" -e "s|\$CFG_A|$cfg_a|g" -e "s|\$CFG_B|$cfg_b|g" -e "s|\$CFG_EMPTY|$cfg_empty|g" \
  -e "s|\$MOVEME|$moveme|g" -e "s|\$FOLLOW|$follow|g" -e "s|\$EXT|$ext|g" \
  tests/parity/wire-cases-r714.json > "$work/cases.json"
"$ts" --no-agents --fake-gh --from="$src" > "$work/ts-env"
node scripts/wire-diff.mjs --host "$work/ts-env" --cases "$work/cases.json" --save "$work/ts-writes.json" --quiet
(. "$work/ts-env" && "$ts" stop "$HUNTAWAY_TEST_DATA_DIR" > /dev/null) && rm "$work/ts-env"
restore
"$ts" --rust --no-agents --fake-gh --from="$src" > "$work/rs-env"
node scripts/wire-diff.mjs --host "$work/rs-env" --cases "$work/cases.json" --expect "$work/ts-writes.json" --quiet || status=1

# ---- 3. The folder: what the Rust host did, read by the TypeScript host ----
cat > "$work/reads.json" << EOF
{
  "ignore": ["boot", "boot_id", "started_at", "fiberId", "last_activity_at"],
  "cases": [
    { "name": "projects.list, the clone, the created and the moved ones", "method": "projects.list", "payload": { "profile_id": "$profile" }, "ignore": ["<uuid>"], "transports": ["http"] },
    { "name": "projects.get, moved by the board", "method": "projects.get", "payload": { "id": "$moveme" }, "transports": ["http"] },
    { "name": "projects.get, followed", "method": "projects.get", "payload": { "id": "$follow" }, "transports": ["http"] },
    { "name": "tasks.get, the moved one's task", "method": "tasks.get", "payload": { "id": "$mt" }, "transports": ["http"] },
    { "name": "tasks.get, picked over", "method": "tasks.get", "payload": { "id": "$two" }, "transports": ["http"] },
    { "name": "tasks.fanout, after the pick", "method": "tasks.fanout", "payload": { "id": "$one" }, "transports": ["http"] },
    { "name": "profiles.list, connected to Asana", "method": "profiles.list", "transports": ["http"] }
  ]
}
EOF
. "$work/rs-env"
node scripts/wire-diff.mjs --host "$work/rs-env" --cases "$work/reads.json" --save "$work/rs-reads.json" --quiet
rs_dir=$HUNTAWAY_TEST_DATA_DIR
kill "$HUNTAWAY_TEST_PID"
while kill -0 "$HUNTAWAY_TEST_PID" 2> /dev/null; do :; done
"$ts" --no-agents --fake-gh --from="$rs_dir" > "$work/back-env"
node scripts/wire-diff.mjs --host "$work/back-env" --cases "$work/reads.json" --expect "$work/rs-reads.json" || status=1
exit $status
