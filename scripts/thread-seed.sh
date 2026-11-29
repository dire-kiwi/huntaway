#!/usr/bin/env bash
# A TS test server with the threads the thread's screens are compared on (HE-141, G3.2; tests/parity/ui-cases.json's
# thread.* screens): scripts/test-server.sh --seed with scripts/thread-claude.mjs as its `claude`, and a task in
# the project "Test" (TES) for each of its threads, each run until its turn has ended (the running one, until it's
# running). Prints the server's env as test-server.sh does, with the tasks' keys:
#
#   scripts/thread-seed.sh > $TMPDIR/thread-env
#   . $TMPDIR/thread-env   # HUNTAWAY_TEST_URL…, THREAD_TOOLS=TES-1, THREAD_SUBAGENT, THREAD_RUNNING, THREAD_LONG, THREAD_STREAMING
#   node scripts/ui-compare.mjs --env $TMPDIR/thread-env --cases tests/parity/ui-cases.json --only '^thread'
#
# The keys are TES-1 to TES-5, in that order, on a fresh server. Stop it with scripts/test-server.sh stop.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
env_file="$(mktemp)"
"$root/scripts/test-server.sh" --seed --claude-bin "$root/scripts/thread-claude.mjs" "$@" > "$env_file"
# shellcheck disable=SC1090
. "$env_file"
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$HUNTAWAY_TEST_ENV" "$@"; }

declare -A keys
for kind in tools subagent running long streaming; do
  task="$(rpc tasks.create "{\"task\":{\"profile_id\":\"$HUNTAWAY_TEST_PROFILE\",\"project_id\":\"$HUNTAWAY_TEST_PROJECT\",\"title\":\"The $kind thread\",\"description\":\"thread-$kind\",\"start\":true}}")"
  id="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).id)' "$task")"
  keys[$kind]="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).key)' "$task")"
  # Until its turn has ended (a turn_result in its thread; the tools thread's todo list is left unfinished, so the
  # board sends it a second turn, which ends too), or for the running ones, until their last step is in the thread.
  # One at a time, so the keys and the threads' order are the same each time.
  for _ in $(seq 300); do
    page="$(rpc threads.page "{\"task_id\":\"$id\",\"before\":1000000,\"limit\":20}" 2> /dev/null || true)"
    ends="$(grep -o '"turn_result"' <<< "$page" | wc -l || true)"
    case $kind in
      running) [[ $page == *'"pnpm test --watch=false"'* ]] && break ;;
      streaming) [[ $page == *'src/a.test.ts:1'* ]] && break ;;
      tools) ((ends >= 2)) && break ;;
      *) ((ends >= 1)) && break ;;
    esac
    sleep 0.2
  done
done
cat "$env_file"
echo "export THREAD_TOOLS=${keys[tools]} THREAD_SUBAGENT=${keys[subagent]} THREAD_RUNNING=${keys[running]} THREAD_LONG=${keys[long]} THREAD_STREAMING=${keys[streaming]}"
rm -f "$env_file"
