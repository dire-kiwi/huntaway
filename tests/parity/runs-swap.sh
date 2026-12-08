#!/usr/bin/env bash
# A run across a switch of hosts (HE-141, R3.5; docs/plan/rust/03-testing.md, Folder): a run one host started goes on
# under the other, on the same data folder, and is steered, stopped and ended there, with the fake claude.
#
#   tests/parity/runs-swap.sh [--agent claude|codex] [--keep] [--review | --workflow]
#
# With `--agent codex` (R6.1) the seed's config is a Codex one and the servers run the fake codex (`--codex-bin`): the
# run is `huntaway codex-run` (one host's adapter) under the shim, and the other host follows its Codex lines.
#
# Four rounds, each on a fresh `test-server.sh --seed --fake-claude` folder: the first host starts TES-1, whose turn
# goes on until it is stopped (rust/runs/scripts/runs-swap.mjs start); the server is restarted on the same folder and port as
# the second host (its launch file's binary swapped: `test-server.sh restart`), which re-attaches the run; then the
# second host steers it, stops it and ends it (runs-swap.mjs finish). TS→TS is the reference; TS→Rust, Rust→TS and
# Rust→Rust must give its task and thread (normalized). Then the same four with a dev server in the background
# (runs-swap.mjs --background, R3.7): the second host shows it, the stop ends it, the next prompt says so.
#
# With --review (R5.4), the run that crosses the switch is TES-1's reviewer's: the first host starts TES-1 ("fake-commit",
# automatic reviews on) and its review, and the second re-attaches the reviewer's run (the fake claude sleeps 3 s before
# each reply, so it's still going), sees it end and acts on the review (runs-swap.mjs review-start, review-finish).
#
# With --workflow (R7.4), it's TES-1's workflow agent step's: the first host starts TES-1 ("fake-commit") in a project
# that uses workflows, whose workflow's agent step ("Notes") starts as it enters In review, and the second re-attaches
# the step's run (the fake sleeps 3 s), sees it end and goes on with the workflow run (runs-swap.mjs workflow-start,
# workflow-finish).
#
# Exits 1 when a round differs (runs-flow.mjs --compare prints where). --keep leaves the folders and the answers. With
# HUNTAWAY_FAKES=rust the fake codex is rust/testing's (tests/parity/fakes.sh).
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/parity/fakes.sh
. "$root/tests/parity/fakes.sh"
test_server=$root/scripts/test-server.sh
keep="" agent=claude start=start finish=finish
while [[ $# -gt 0 ]]; do
  case $1 in
    --keep) keep=1 ;;
    --agent) agent=$2; shift ;;
    --review)
      start=review-start finish=review-finish
      export HUNTAWAY_FAKE_CLAUDE_SLEEP=3
      ;;
    --workflow)
      start=workflow-start finish=workflow-finish
      export HUNTAWAY_FAKE_CLAUDE_SLEEP=3
      ;;
    *) echo "usage: runs-swap.sh [--agent claude|codex] [--keep] [--review | --workflow]" >&2; exit 2 ;;
  esac
  shift
done
work="$(mktemp -d -t runs-swap-XXXXXX)"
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

ts_bin=$root/apps/server/bin/huntaway
rs_bin=$root/target/debug/huntaway-rs
(cd "$root/rust" && cargo build -q -p huntaway-server)
(cd "$root" && cargo build -q -p ia-shim)

# round <name> <first: ts|rust> <second: ts|rust> [--background]
round() {
  local name=$1 first=$2 second=$3 mode=${4:-} env=$work/$1-env
  local args=(--seed --fake-claude --codex-bin "$fake_codex")
  [[ $first == rust ]] && args+=(--rust)
  # A review's end looks for the task's pull request: gh is the fake GitHub's, never the machine's.
  [[ $start == review-start || $start == workflow-start ]] && args+=(--fake-gh)
  "$test_server" "${args[@]}" > "$env"
  local dir
  dir="$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$env")"
  dirs+=("$dir")
  node "$root/rust/runs/scripts/runs-swap.mjs" "$start" --env "$env" --agent "$agent" $mode
  local bin=$ts_bin
  [[ $second == rust ]] && bin=$rs_bin
  # The same folder, port and serve arguments, under the other host's binary.
  sed -i "s|^declare -- bin=.*|declare -- bin=\"$bin\"|" "$dir/launch"
  "$test_server" restart "$dir" > "$env"
  node "$root/rust/runs/scripts/runs-swap.mjs" "$finish" --env "$env" --agent "$agent" $mode > "$work/$name.json"
  echo "$name: $(grep -c '"type"' "$work/$name.json") thread entries"
}

round ts-ts ts ts
round ts-rust ts rust
round rust-ts rust ts
round rust-rust rust rust
# The background rounds are fake-claude's (its `fake-dev-server`), and the plain run's (not --review's).
bg=""
[[ $agent == claude && $start == start ]] && bg=1
if [[ -n $bg ]]; then
  round bg-ts-ts ts ts --background
  round bg-ts-rust ts rust --background
  round bg-rust-ts rust ts --background
  round bg-rust-rust rust rust --background
fi
failed=0
for r in ts-rust rust-ts rust-rust; do
  echo "== $r against ts-ts"
  node "$root/rust/runs/scripts/runs-flow.mjs" --compare "$work/ts-ts.json" "$work/$r.json" || failed=1
  if [[ -n $bg ]]; then
    echo "== bg-$r against bg-ts-ts"
    node "$root/rust/runs/scripts/runs-flow.mjs" --compare "$work/bg-ts-ts.json" "$work/bg-$r.json" || failed=1
  fi
done
exit $failed
