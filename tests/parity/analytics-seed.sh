#!/usr/bin/env bash
# Adds to a demo board (scripts/test-server.sh --demo) what the analytics screens and the analytics.* wire cases read
# (HE-141, R7.11, G5.4): prompts, starts and merges on threads, agent runs with their tokens, the board's own model
# calls (titles, a window restart), context sizes and compactions, review threads, reviewers' verdicts over two rounds
# and a follow-up task, over the twelve days before today (local time), so "Last 7 days" and "Last 30 days" show them.
#
# None of these rows has an RPC that makes it without running agents, so they are written into the test server's
# board.db with sqlite3, as the TypeScript areas write them. Only a test server's folder (test-server.sh's
# huntaway-test-*) is accepted. Run once, on a fresh demo server, before wire-diff (the Rust host then starts on a copy
# of the seeded folder, `--rust --from=<data dir>`) or ui-compare:
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/analytics-seed.sh $TMPDIR/demo-env
set -euo pipefail

arg=${1:?usage: analytics-seed.sh <test-server env file or data dir>}
if [ -d "$arg" ]; then dir=$arg; else dir=$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$arg"); fi
case "$(basename "$dir")" in huntaway-test-*) ;; *) echo "not a test server's data folder: $dir" >&2; exit 2 ;; esac
db="$dir/board.db"
[ -f "$db" ] || { echo "no board.db in $dir" >&2; exit 2; }

q() { sqlite3 -cmd ".timeout 5000" "$db" "$@"; }
# `at <days ago> <HH:MM>`: that local time, as the board stores times (UTC, milliseconds).
at() { date -u -d "@$(date -d "$(date -d "$1 days ago" +%F) $2" +%s)" +%Y-%m-%dT%H:%M:%S.000Z; }

profile=$(q "SELECT id FROM profiles ORDER BY created_at LIMIT 1")
project=$(q "SELECT id FROM projects WHERE profile_id = '$profile' ORDER BY created_at LIMIT 1")
config=$(q "SELECT id FROM agent_configs ORDER BY rowid LIMIT 1")
num() { q "SELECT id FROM tasks WHERE project_id = '$project' AND kind = 'task' AND number = $1"; }
t3=$(num 3) t5=$(num 5) t6=$(num 6) t7=$(num 7) t8=$(num 8) t10=$(num 10)
scratch=$(q "SELECT id FROM tasks WHERE profile_id = '$profile' AND task_type = 'scratch' LIMIT 1")
[ -n "$t3" ] && [ -n "$scratch" ] || { echo "not a demo board" >&2; exit 2; }
if [ "$(q "SELECT COUNT(*) FROM runs")" != 0 ]; then echo "already seeded (or not a fresh demo board)" >&2; exit 2; fi

# Review and summary threads: copies of their task's row, as Review makes them.
r5=a0000000-0000-4000-8000-000000000005 s5=a0000000-0000-4000-8000-000000000105 r6=a0000000-0000-4000-8000-000000000006
thread() { # id, parent, task_type (or NULL), title, created
  q "CREATE TEMP TABLE c AS SELECT * FROM tasks WHERE id = '$2';
     UPDATE c SET id = '$1', kind = 'review', parent_id = '$2', task_type = $3, title = '$4', number = 0, status = 'done',
       created_at = '$5', updated_at = '$5', last_activity_at = '$5';
     INSERT INTO tasks SELECT * FROM c;"
}
thread $r5 "$t5" NULL "Review" "$(at 6 11:00)"
thread $s5 "$t5" "'summary'" "Summary" "$(at 2 11:00)"
thread $r6 "$t6" NULL "Review" "$(at 8 12:00)"
# A follow-up DEMO-5's agent made after a review that noted minor issues.
q "UPDATE tasks SET created_by = '$t5', created_at = '$(at 2 10:30)' WHERE id = '$t7'"

pos=1000
msg() { # task, days ago, HH:MM, text, meta (JSON)
  pos=$((pos + 1))
  local when id text
  when=$(at "$2" "$3")
  text=${4//\'/\'\'}
  id="legacy:$pos"
  q "INSERT INTO thread_items (task_id, id, pos, type, parent_id, write_no, data, meta, created_at, updated_at)
     VALUES ('$1', '$id', $pos, 'user_message', NULL, $pos, json_object('type', 'user_message', 'id', '$id', 'text', '$text'),
       $([ -n "${5:-}" ] && echo "'$5'" || echo NULL), '$when', '$when')"
}
start='{"auto":true,"start":true}'
merge='The user moved this task to "Ready for merge". Commit, then merge.'
msg "$t8" 9 09:05 "Start working on this task." "$start"
msg "$t8" 9 09:20 "Use the existing helper rather than a new one."
msg "$t8" 9 09:45 "Add a test for the empty case too."
msg "$t8" 9 10:30 "Looks good. Tidy the names and push."
msg "$t6" 8 10:00 "Start working on this task." "$start"
msg "$t6" 8 10:15 "Read the migration first, then change the column."
msg "$t6" 8 11:00 "Why does the old test still pass? It should fail now."
msg "$t6" 8 11:20 "Right, fix the test."
msg "$scratch" 8 14:00 "What does the board keep in a run folder?"
msg "$scratch" 8 14:10 "And how long is it kept?"
msg "$t5" 6 09:30 "Start working on this task." "$start"
msg "$t5" 6 09:50 "Keep the old endpoint working until the client moves."
msg "$t5" 6 10:40 "Good. Write the changelog entry as well."
msg "$t6" 6 16:00 "$merge" '{"auto":true}'
msg "$t3" 3 13:00 "Start working on this task." "$start"
msg "$t3" 3 13:25 "The card should show the count, not the list."
msg "$t3" 3 13:40 "Try it at the phone width too."
msg "$t3" 3 14:30 "Ship it behind the experiment flag."
msg "$t10" 3 15:00 "Plan the toggle first; no code yet."
msg "$t10" 3 15:05 "A message the board sent on its own." '{"auto":true}'
msg "$t5" 2 09:10 "Fix the two issues the review found."
msg "$t5" 2 09:30 "Now the summary, please."
msg "$t3" 2 10:00 "One more pass over the copy."
msg "$t3" 2 10:20 "An agent asked this, not the user." '{"from_agent":true}'
msg "$t3" 1 09:00 "Back to the card: the colours are off in the dark theme."
msg "$t3" 1 09:20 "Use the theme's muted colour."
msg "$t3" 1 09:50 "Now the hover state."
msg "$t3" 1 11:30 "After lunch: check the list view as well."
msg "$t10" 1 14:00 "Read the plan's open questions and answer them."
msg "$t10" 1 14:15 "Three choices on the toggle."
msg "$t10" 1 14:40 "Home and docs pages first."
msg "$t6" 1 16:30 "$merge" '{"auto":true}'

run() { # task, kind, days ago, from HH:MM, to HH:MM, counted (1/0); prints the run's id
  local id created ended usage
  # Called in a subshell: the count of runs so far numbers it.
  id=$(printf 'b0000000-0000-4000-8000-%012d' "$(($(q "SELECT COUNT(*) FROM runs") + 1))")
  created=$(at "$3" "$4")
  ended=$(at "$3" "$5")
  usage=$([ "$6" = 1 ] && echo "'$ended'" || echo NULL)
  q "INSERT INTO runs (id, task_id, kind, status, finished, saw_result, created_at, ended_at, usage_at, cost_usd)
     VALUES ('$id', '$1', '$2', 'exited', 1, 1, '$created', '$ended', $usage, 0)"
  echo "$id"
}
use() { # run, model, runtime, input, output, cache read, cache write, 1h (or NULL), 5m (or NULL), reasoning, cost (or NULL), estimated
  q "INSERT INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
       cache_write_1h_tokens, cache_write_5m_tokens, reasoning_tokens, cost_usd, estimated)
     VALUES ('$1', '$2', '$3', $4, $5, $6, $7, $8, $9, ${10}, ${11}, ${12})"
}
opus=claude-opus-4-5 sonnet=claude-sonnet-4-5 codex=gpt-5-codex

a=$(run "$t8" prompt 9 09:05 09:40 1); use "$a" $opus claude 1200 18000 820000 64000 64000 0 0 1.84 0
a=$(run "$t8" prompt 9 09:45 10:25 1); use "$a" $opus claude 800 12500 610000 22000 NULL NULL 0 1.12 0
a=$(run "$t8" prompt 9 10:30 10:50 1); use "$a" $opus claude 300 4200 240000 9000 9000 0 0 0.41 1
a=$(run "$t6" prompt 8 10:00 10:55 1); use "$a" $codex codex 260000 31000 900000 0 NULL NULL 12000 NULL 0
a=$(run "$t6" prompt 8 11:00 11:40 1); use "$a" $codex codex 90000 9000 300000 0 NULL NULL 4000 NULL 0
r6a=$(run $r6 review 8 12:00 12:20 1); use "$r6a" $sonnet claude 400 3800 180000 15000 0 15000 0 0.22 0
a=$(run "$scratch" prompt 8 14:00 14:12 1); use "$a" $sonnet claude 200 1500 40000 8000 0 8000 0 0.05 0
a=$(run "$t5" prompt 6 09:30 10:35 1); use "$a" $opus claude 1500 26000 1500000 420000 300000 120000 0 3.90 0
use "$a" $sonnet claude 300 2000 60000 4000 0 4000 0 0.04 0
r5a=$(run $r5 review 6 11:00 11:25 1); use "$r5a" $sonnet claude 500 5200 260000 18000 0 18000 0 0.31 0
r5b=$(run $r5 review 6 11:00 11:35 1); use "$r5b" $codex codex 120000 7000 200000 0 NULL NULL 3000 NULL 0
a=$(run "$t3" prompt 3 13:00 13:20 1); use "$a" $opus claude 900 9000 380000 30000 30000 0 0 0.86 0
a=$(run "$t3" prompt 3 13:25 14:20 1); use "$a" $opus claude 1100 21000 1100000 26000 26000 0 0 2.10 0
a=$(run "$t3" compact 3 14:22 14:24 1); use "$a" $opus claude 140000 3000 0 0 0 0 0 0.30 0
a=$(run "$t10" prompt 3 15:00 15:30 1); use "$a" $opus claude 700 14000 300000 40000 40000 0 0 1.02 0
a=$(run "$t5" prompt 2 09:10 09:28 1); use "$a" $opus claude 600 8000 420000 12000 12000 0 0 0.70 0
r5c=$(run $r5 review 2 09:30 09:50 1); use "$r5c" $sonnet claude 300 3100 150000 9000 0 9000 0 0.18 0
a=$(run $s5 prompt 2 11:00 11:05 1); use "$a" $sonnet claude 100 1800 30000 5000 0 5000 0 0.04 0
a=$(run "$t3" prompt 2 10:00 10:15 1); use "$a" $opus claude 400 5000 260000 7000 7000 0 0 0.48 0
a=$(run "$t3" prompt 1 09:00 09:45 1); use "$a" $opus claude 1300 16000 900000 30000 30000 0 0 1.70 0
a=$(run "$t3" prompt 1 09:50 10:40 1); use "$a" $opus claude 900 11000 700000 21000 21000 0 0 1.31 0
a=$(run "$t10" prompt 1 14:00 14:50 1); use "$a" $opus claude 1000 17000 640000 50000 50000 0 0 1.55 0
# Ended, its tokens not counted yet.
run "$t10" prompt 1 15:00 15:20 0 > /dev/null

call() { # days ago, HH:MM, purpose, task (or NULL), call id, model, input, output, cost
  q "INSERT INTO call_usage (at, purpose, task_id, config_id, model, runtime, input_tokens, output_tokens, cache_read_tokens,
       cache_write_tokens, reasoning_tokens, cost_usd, call_id, cache_write_1h_tokens, cache_write_5m_tokens)
     VALUES ('$(at "$1" "$2")', '$3', $4, '$config', '$6', 'claude', $7, $8, 0, 0, 0, $9, '$5', NULL, NULL)"
}
call 9 09:01 title "'$t8'" call-1 claude-haiku-4-5 1800 40 0.002
call 6 09:28 title "'$t5'" call-2 claude-haiku-4-5 2100 35 0.002
call 3 12:58 title "'$t3'" call-3 claude-haiku-4-5 1900 30 0.002
call 4 07:00 window NULL call-4 claude-haiku-4-5 12 4 0.0001

stat() { # task, kind, days ago, HH:MM, tokens, start, post, max, model, source, cost, duration
  q "INSERT INTO context_stats (task_id, run_id, kind, at, tokens, start_tokens, post_tokens, max_tokens, model, source, cost_usd, duration_ms)
     VALUES ('$1', NULL, '$2', '$(at "$3" "$4")', $5, $6, $7, $8, $9, ${10}, ${11}, ${12})"
}
stat "$t8" turn 9 09:40 64000 21000 NULL 200000 "'$opus'" NULL 1.84 NULL
stat "$t8" turn 9 10:25 88000 64000 NULL 200000 "'$opus'" NULL 1.12 NULL
stat "$t8" turn 9 10:50 97000 88000 NULL 200000 "'$opus'" NULL 0.41 NULL
stat "$t6" turn 8 10:55 120000 30000 NULL 272000 "'$codex'" NULL NULL NULL
stat "$t6" turn 8 11:40 151000 120000 NULL 272000 "'$codex'" NULL NULL NULL
stat "$t5" turn 6 10:35 162000 24000 NULL 200000 "'$opus'" NULL 3.94 NULL
stat "$t5" compact 6 10:36 162000 NULL 31000 NULL NULL "'auto'" NULL 48000
stat "$t3" turn 3 13:20 72000 20000 NULL 200000 "'$opus'" NULL 0.86 NULL
stat "$t3" turn 3 14:20 141000 72000 NULL 200000 "'$opus'" NULL 2.10 NULL
stat "$t3" compact 3 14:24 141000 NULL 26000 NULL NULL "'user'" NULL 95000
stat "$t10" turn 3 15:30 54000 19000 NULL 200000 "'$opus'" NULL 1.02 NULL
stat "$t5" turn 2 09:28 58000 31000 NULL 200000 "'$opus'" NULL 0.70 NULL
stat "$t3" turn 2 10:15 49000 26000 NULL 200000 "'$opus'" NULL 0.48 NULL
stat "$t3" compact 2 12:00 49000 NULL 18000 NULL NULL "'idle'" NULL 31000
stat "$t3" turn 1 09:45 83000 18000 NULL 200000 "'$opus'" NULL 1.70 NULL
stat "$t3" turn 1 10:40 118000 83000 NULL 200000 "'$opus'" NULL 1.31 NULL
stat "$t10" turn 1 14:50 104000 54000 NULL 200000 "'$opus'" NULL 1.55 NULL

review() { # task, thread, round (days ago, HH:MM), run, at (days ago, HH:MM), verdict, serious, minor, noted, label, effort
  q "INSERT INTO review_stats (task_id, thread_id, round, run_id, at, verdict, serious, minor, minor_noted, label, effort)
     VALUES ('$1', '$2', '$(at "$3" "$4")', '$5', '$(at "$6" "$7")', '$8', $9, ${10}, ${11}, ${12}, ${13})"
}
review "$t6" $r6 8 12:00 "$r6a" 8 12:20 pass 0 1 1 "'Claude'" "'high'"
review "$t5" $r5 6 11:00 "$r5a" 6 11:25 issues 2 3 1 "'Claude'" "'high'"
review "$t5" $r5 6 11:00 "$r5b" 6 11:35 pass 0 NULL 0 "'Codex'" "'high'"
review "$t5" $r5 2 09:30 "$r5c" 2 09:50 pass 0 0 0 "'Claude'" NULL

echo "seeded analytics: $(q "SELECT COUNT(*) FROM thread_items WHERE type = 'user_message'") messages, $(q "SELECT COUNT(*) FROM runs") runs"
