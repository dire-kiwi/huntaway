#!/usr/bin/env bash
# A board made and changed by the TypeScript host, then opened by the Rust host, then by the TypeScript host again after
# the Rust host ran on it: every read gives the same answers on each (HE-141, docs/plan/rust/03-testing.md, Folder).
#
#   scripts/folder-swap.sh [--cases <file>] [--keep]
#
# 1. A TypeScript test server on a fresh folder (--seed --demo --no-agents) makes rows through its RPCs: tasks (one
#    depending on another, in a pen, labelled, starred, moved), a project's and a profile's changes, a config, the
#    host's settings; a link's title is a string cut in an emoji, which JSON.stringify writes as a lone surrogate. It
#    stops, and its first task's thread gets items as the TypeScript host writes them (JSON.stringify): a message cut
#    in an emoji and a tool call whose input nests 300 deep, deeper than serde_json reads by default, and two generated
#    images (HE-148). Then it starts
#    again, so its reads are a first boot's as the others' are, and wire-diff.mjs saves its answers to the cases
#    (default tests/parity/folder-cases.json; wire-diff reads a lone surrogate as U+FFFD, as the Rust host does).
# 2. It stops (its folder kept), and a Rust server starts on a copy of that folder: its answers must be the same. Before
#    it starts, the folder gets documents in board.db's own tables and loses the docs plugin's data, so the Rust host's
#    plugin host copies them into the plugin's database (R7.13), which step 4 reads (folder-cases-rust.json).
# 3. The Rust server makes rows through its RPCs (R2.2 to R2.4): a project from a new folder, renamed (a former key),
#    tasks in it (one depending on another, in a pen, labelled, one merging into another and then deleted), a scratch
#    task, a pen, a change to a task the TypeScript host made, one of its images taken off the task and one removed. It restarts, and wire-diff.mjs saves its answers to both
#    cases files (the second, tests/parity/folder-cases-rust.json, reads what it made).
# 4. It stops, and a TypeScript server starts on a copy of the folder the Rust one wrote: its answers must be the Rust
#    host's, to both files.
# 5. The assistant's morning brief, on a folder of its own with the fake claude (steps 1 to 4 run no agents): a turn on
#    the TypeScript host keeps the first day's (brief.html and its items, brief.json), the Rust host reads it the same
#    and its turn keeps the next day's, and the TypeScript host reads both the same (folder-cases-brief.json); its own
#    turn, the same day, changes the Rust host's version rather than adding one.
#
# A run across the switch is tests/parity/runs-swap.sh.
#
# Exits 1 when an answer differs (wire-diff.mjs prints where). --keep leaves the three folders (their servers stopped;
# `test-server.sh restart <dir>` starts one again) and the saved answers for a look. Servers are stopped by PID; the
# folders are removed with test-server.sh stop.
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
test_server=$root/scripts/test-server.sh
cases=$root/tests/parity/folder-cases.json
rust_cases=$root/tests/parity/folder-cases-rust.json
keep=""
while [[ $# -gt 0 ]]; do
  case $1 in
    --cases) cases=$2; shift 2 ;;
    --keep) keep=1; shift ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument $1 (see --help)" >&2; exit 2 ;;
  esac
done

work="$(mktemp -d -t folder-swap-XXXXXX)"
dirs=()
cleanup() {
  if [[ -n $keep ]]; then
    echo "kept: ${dirs[*]} (stop each with $test_server stop <dir>); answers in $work"
    return
  fi
  for d in "${dirs[@]}"; do "$test_server" stop "$d" > /dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT

# start <name> <test-server.sh args...>: a test server, its env in $work/<name>-env.
start() {
  local name=$1
  shift
  "$test_server" "$@" > "$work/$name-env"
  dirs+=("$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$work/$name-env")")
}

var() { sed -n "s/^export $2=//p" "$work/$1-env"; }

# halt <name>: stops its server by its PID (TERM, and waits for it to exit), keeping its folder.
halt() {
  local pid dir
  pid="$(var "$1" HUNTAWAY_TEST_PID)"
  dir="$(var "$1" HUNTAWAY_TEST_DATA_DIR)"
  # The PID's command line names the folder (as test-server.sh checks), so a reused PID isn't signalled.
  tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -qF -- "$dir" || return 0
  kill -TERM "$pid"
  timeout 30 tail --pid="$pid" -f /dev/null || { echo "the server $pid didn't stop in 30s" >&2; return 1; }
}

# rpc <name> <method> [json]: the call's result, as JSON.
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$work/$1-env" "$2" "${3:-null}"; }

# field <json> <key>: the value of a key of a JSON object, as text.
field() {
  node -e 'const v = JSON.parse(process.argv[1])[process.argv[2]]
    if (v === undefined) process.exit(1)
    console.log(typeof v === "string" ? v : JSON.stringify(v))' "$1" "$2"
}

# created <name> <json>: tasks.create's task's id.
created() {
  local out
  out="$(rpc "$1" tasks.create "$2")"
  field "$out" id
}

compare() { node "$root/scripts/wire-diff.mjs" --quiet --cases "$cases" --host "$work/$1-env" "${@:2}"; }

echo "1. the TypeScript host makes the board"
start ts --seed --demo --no-agents
profile="$(var ts HUNTAWAY_TEST_PROFILE)"
project="$(var ts HUNTAWAY_TEST_PROJECT)"
first="$(created ts "{\"task\":{\"project_id\":\"$project\",\"title\":\"Made by the TypeScript host\",\"description\":\"Read back by the Rust one.\",\"labels\":[\"plan\",\"diagram\"]}}")"
second="$(created ts "{\"task\":{\"project_id\":\"$project\",\"title\":\"Waits for the first\",\"depends_on\":[\"$first\"],\"pen\":\"Swap\",\"status\":\"backlog\"}}")"
rpc ts tasks.update "{\"id\":\"$first\",\"patch\":{\"status\":\"in_review\",\"starred\":true,\"external_links\":[{\"provider\":\"asana\",\"id\":\"1200\",\"title\":\"Plan \\ud83d\",\"url\":\"https://app.asana.com/0/1/1200\"}]}}" > /dev/null
rpc ts tasks.update "{\"id\":\"$second\",\"patch\":{\"title\":\"Waits for the first, renamed\",\"position\":0.5}}" > /dev/null
demo="$(rpc ts tasks.get '{"id":"DEMO-1"}')"
rpc ts tasks.update "{\"id\":\"$(field "$demo" id)\",\"patch\":{\"status\":\"done\",\"resolution\":\"wont_fix\"}}" > /dev/null
rpc ts projects.update "{\"id\":\"$project\",\"patch\":{\"key\":\"TS\",\"base_branch\":\"main\",\"setup_script\":\"echo set up\"}}" > /dev/null
rpc ts profiles.update "{\"id\":\"$profile\",\"patch\":{\"default_model\":\"sonnet\",\"merge_approval\":true}}" > /dev/null
rpc ts configs.create '{"config":{"name":"second","config_dir":"~/.claude-second"}}' > /dev/null
rpc ts host.updateSettings '{"patch":{"default_model":"opus","terminal_tools":[{"name":"htop","command":"htop"}]}}' > /dev/null
halt ts
# A thread as the TypeScript host writes its items (ThreadStore, JSON.stringify): a message cut between an emoji's
# halves (a lone surrogate escape, as a title cut in UTF-16 units is) and a tool call whose input nests 300 deep.
node -e '
  const { DatabaseSync } = require("node:sqlite")
  const [db, task] = [new DatabaseSync(process.argv[1]), process.argv[2]]
  const at = "2026-11-20T10:00:00.000Z"
  let deep = "leaf"
  for (let i = 0; i < 300; i++) deep = [deep]
  const items = [
    { id: "swap-u1", type: "user_message", text: `Cut ${"😀".slice(0, 1)}`, created_at: at },
    { id: "swap-tc1", type: "tool_call", name: "Bash", kind: "shell", input: { deep }, status: "completed", created_at: at },
  ]
  items.forEach((item, pos) =>
    db.prepare("INSERT INTO thread_items (task_id, id, pos, type, data, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
      .run(task, item.id, pos, item.type, JSON.stringify(item), at, at))
  // HE-148: images its agent generated (no RPC makes one).
  for (const [id, title, aspect] of [["a", "Barn", "16:9"], ["b", "Gate", null]])
    db.prepare(`INSERT INTO project_images (id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at)
      SELECT ?, project_id, id, 1, ?, ?, ?, ?, 70, ? FROM tasks WHERE id = ?`)
      .run(id.repeat(32), title, `Draw a ${title}`, aspect, `${title}.png`, at, task)
' "$(var ts HUNTAWAY_TEST_DATA_DIR)/board.db" "$first"
# A first boot's reads, as the others' will be.
"$test_server" restart "$(var ts HUNTAWAY_TEST_DATA_DIR)" > "$work/ts-env"
compare ts --save "$work/ts.json"
halt ts

# R7.13: a board from before the docs plugin (HE-42): documents in board.db's own tables, an image among them, and the
# plugin's data set aside (as `import-legacy --replace` leaves it), so the Rust host's plugin host copies them into the
# plugin's database (`IMPORTABLE`, through the Rust host), which the TypeScript host reads in step 4.
legacy_docs() {
  local dir=$1
  rm -rf "$dir/plugins/docs"
  node -e '
    const { DatabaseSync } = require("node:sqlite")
    const [db, profile] = [new DatabaseSync(process.argv[1]), process.argv[2]]
    const at = "2026-11-20T10:00:00.000Z"
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64")
    const sha = require("node:crypto").createHash("sha256").update(png).digest("hex")
    const run = (sql, ...args) => db.prepare(sql).run(...args)
    run("INSERT INTO docs (id, profile_id, slug, title, folder, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
      "doc-swap", profile, "swap-notes", "Notes from before the plugin", "Test/reports", at, at)
    run("INSERT INTO doc_versions (id, doc_id, number, message, task_id, run_id, created_at) VALUES (?, ?, 1, ?, NULL, NULL, ?)",
      "ver-swap-1", "doc-swap", "First", at)
    run("INSERT INTO doc_pages (version_id, path, title, format, source, position) VALUES (?, ?, ?, ?, ?, ?)",
      "ver-swap-1", "index", "Notes", "md", "# Notes\n\nKept by the board before the docs plugin.\n\n![Dot](images/dot.png)\n", 0)
    run("INSERT INTO doc_pages (version_id, path, title, format, source, position) VALUES (?, ?, ?, ?, ?, ?)",
      "ver-swap-1", "more", "More", "md", "## More\n\nA second page.\n", 1)
    run("INSERT INTO doc_labels (doc_id, label) VALUES (?, ?)", "doc-swap", "research/swap")
    run("INSERT INTO doc_images (profile_id, sha256, data, width, height, created_at) VALUES (?, ?, ?, 1, 1, ?)", profile, sha, png, at)
    run("INSERT INTO doc_version_images (version_id, name, sha256) VALUES (?, ?, ?)", "ver-swap-1", "images/dot.png", sha)
  ' "$dir/board.db" "$profile"
}
legacy_docs "$(var ts HUNTAWAY_TEST_DATA_DIR)" "$profile"

echo "2. the Rust host opens it"
start rust --rust --no-agents --from="$(var ts HUNTAWAY_TEST_DATA_DIR)"
compare rust --expect "$work/ts.json"

echo "3. the Rust host writes"
shop="$(rpc rust projects.create "{\"project\":{\"profile_id\":\"$profile\",\"name\":\"Rust shop\",\"key\":\"RS\",\"repo_path\":\"$(var rust HUNTAWAY_TEST_DATA_DIR)/rs-shop\"}}")"
shop="$(field "$shop" id)"
made="$(created rust "{\"task\":{\"project_id\":\"$shop\",\"title\":\"Made by the Rust host\",\"description\":\"Read back by the TypeScript one.\",\"labels\":[\"diagram\"]}}")"
after="$(created rust "{\"task\":{\"project_id\":\"$shop\",\"title\":\"After the Rust host's first\",\"depends_on\":[\"$made\"],\"pen\":\"Rust pen\",\"status\":\"backlog\"}}")"
into="$(created rust "{\"task\":{\"project_id\":\"$shop\",\"title\":\"Merges into the first\",\"merges_into\":\"$made\"}}")"
created rust "{\"task\":{\"profile_id\":\"$profile\",\"title\":\"The Rust host's scratch task\",\"status\":\"done\"}}" > /dev/null
rpc rust tasks.update "{\"id\":\"$made\",\"patch\":{\"status\":\"in_review\",\"starred\":true,\"title\":\"Made by the Rust host, renamed\"}}" > /dev/null
rpc rust tasks.update "{\"id\":\"$after\",\"patch\":{\"position\":0.25,\"reminder\":\"Look again\",\"remind_at\":\"2030-01-01T09:00:00.000Z\"}}" > /dev/null
rpc rust tasks.update "{\"id\":\"$first\",\"patch\":{\"status\":\"todo\",\"title\":\"Made by the TypeScript host, renamed by the Rust one\",\"pen\":\"Rust pen\"}}" > /dev/null
rpc rust tasks.delete "{\"id\":\"$into\"}" > /dev/null
rpc rust pens.create "{\"pen\":{\"profile_id\":\"$profile\",\"name\":\"Rust tab\",\"color\":\"teal\",\"active\":false}}" > /dev/null
rpc rust images.attach "{\"id\":\"$(printf 'a%.0s' {1..32})\",\"attached\":false}" > /dev/null
rpc rust images.remove "{\"id\":\"$(printf 'b%.0s' {1..32})\"}" > /dev/null
rpc rust projects.update "{\"id\":\"$shop\",\"patch\":{\"name\":\"Rust shop, renamed\",\"key\":\"RSX\"}}" > /dev/null
"$test_server" restart "$(var rust HUNTAWAY_TEST_DATA_DIR)" > "$work/rust-env"
compare rust --save "$work/rust.json"
compare rust --cases "$rust_cases" --save "$work/rust-writes.json"
halt rust

echo "4. the TypeScript host opens it after the Rust host wrote"
start ts2 --no-agents --from="$(var rust HUNTAWAY_TEST_DATA_DIR)"
compare ts2 --expect "$work/rust.json"
compare ts2 --cases "$rust_cases" --expect "$work/rust-writes.json"
halt ts2

echo "5. a brief kept by each host in turn"
brief_cases=$root/tests/parity/folder-cases-brief.json
# The agents' config folder: an empty one of this script's, never a real login's.
export HUNTAWAY_TEST_CLAUDE_CONFIG=$work/claude-config
mkdir -p "$HUNTAWAY_TEST_CLAUDE_CONFIG"
# brief_version <name>: the latest brief's content and how many versions there are, once the assistant's turn is over and
# the version closed ("" until then).
brief_version() {
  local task doc
  task="$(rpc "$1" tasks.get "{\"id\":\"$assistant\"}")"
  doc="$(rpc "$1" tasks.document "{\"id\":\"$assistant\",\"label\":\"brief\"}")"
  node -e 'const [task, doc] = process.argv.slice(1).map((a) => JSON.parse(a))
    const latest = doc.versions.at(-1)
    if (!task.running && latest !== undefined && !latest.open) console.log(`${doc.versions.length} ${doc.content} ${doc.items.map((i) => i.title)}`)' "$task" "$doc"
}
# brief <name> <day> <versions>: the assistant's workspace gets the day's brief and items, as its agent writes them, and
# a turn of its keeps them, as version <versions>.
brief() {
  local name=$1 day=$2 want="$3 <p>$2</p> $2 in the garden" got=""
  local dir
  dir="$(var "$name" HUNTAWAY_TEST_DATA_DIR)/assistants/$assistant"
  echo "<p>$day</p>" | tr -d '\n' > "$dir/brief.html"
  echo "[{\"kind\":\"mail\",\"topic\":\"Newsletters\",\"title\":\"$day in the garden\"}]" > "$dir/brief.json"
  rpc "$name" assistant.send "{\"profile_id\":\"$brief_profile\",\"text\":\"Write the brief\"}" > /dev/null
  for _ in $(seq 100); do
    got="$(brief_version "$name")"
    [[ $got == "$want" ]] && return
    sleep 0.2
  done
  echo "$name: the brief is \"$got\", not \"$want\"" >&2
  return 1
}
start brief-ts --seed --fake-claude
brief_profile="$(var brief-ts HUNTAWAY_TEST_PROFILE)"
assistant="$(rpc brief-ts assistant.get "{\"profile_id\":\"$brief_profile\"}")"
assistant="$(field "$assistant" id)"
brief brief-ts Monday 1
halt brief-ts
# The next day: what was kept was an earlier day's.
node -e '
  const { DatabaseSync } = require("node:sqlite")
  new DatabaseSync(process.argv[1]).exec("UPDATE documents SET created_at = '"'2026-01-05T12:00:00.000Z'"', updated_at = '"'2026-01-05T12:00:00.000Z'"'")
' "$(var brief-ts HUNTAWAY_TEST_DATA_DIR)/board.db"
"$test_server" restart "$(var brief-ts HUNTAWAY_TEST_DATA_DIR)" > "$work/brief-ts-env"
compare brief-ts --cases "$brief_cases" --save "$work/brief-ts.json"
halt brief-ts
start brief-rust --rust --fake-claude --from="$(var brief-ts HUNTAWAY_TEST_DATA_DIR)"
compare brief-rust --cases "$brief_cases" --expect "$work/brief-ts.json"
brief brief-rust Tuesday 2
"$test_server" restart "$(var brief-rust HUNTAWAY_TEST_DATA_DIR)" > "$work/brief-rust-env"
compare brief-rust --cases "$brief_cases" --save "$work/brief-rust.json"
halt brief-rust
start brief-ts2 --fake-claude --from="$(var brief-rust HUNTAWAY_TEST_DATA_DIR)"
compare brief-ts2 --cases "$brief_cases" --expect "$work/brief-rust.json"
brief brief-ts2 "Tuesday, again" 2
halt brief-ts2

echo "the same answers from all three"
