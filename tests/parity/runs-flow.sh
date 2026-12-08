#!/usr/bin/env bash
# rust/runs/scripts/runs-flow.mjs on both hosts (HE-141, R3.4, R6.1, R6.2; docs/plan/rust/03-testing.md, Wire): a fresh
# `test-server.sh --seed --fake-claude --fake-gh` TypeScript server and a Rust one, each with the fake codex as its `--codex-bin`,
# the same steps on each with the agent asked for, and the two reports compared.
#
#   tests/parity/runs-flow.sh [claude|codex|acp] [--keep]
#
# Exits 1 when they differ (runs-flow.mjs --compare prints where). --keep leaves the folders and the reports. With
# HUNTAWAY_FAKES=rust the fake codex and ACP agent are rust/testing's (tests/parity/fakes.sh).
set -euo pipefail
shopt -s inherit_errexit

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/parity/fakes.sh
. "$root/tests/parity/fakes.sh"
test_server=$root/scripts/test-server.sh
agent=${1:-claude}
keep=""
[[ ${2:-} == --keep ]] && keep=1
work="$(mktemp -d -t runs-flow-XXXXXX)"
dirs=()
cleanup() {
  if [[ -n $keep ]]; then
    echo "kept: ${dirs[*]} (stop each with $test_server stop <dir>); reports in $work"
    return
  fi
  for d in "${dirs[@]}"; do "$test_server" stop "$d" > /dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
# The seed's config folder: an empty one of this script's, the same for both hosts (the report says which folder each
# agent run started in), never a real login's.
export HUNTAWAY_TEST_CLAUDE_CONFIG=$work/claude-config
mkdir -p "$HUNTAWAY_TEST_CLAUDE_CONFIG"

# host <ts|rust>: the flow on a fresh server of that host, its report in $work/<host>.json.
host() {
  local name=$1 env=$work/$1-env
  local args=(--seed --fake-claude --fake-gh --fake-agy --codex-bin "$fake_codex")
  [[ $name == rust ]] && args+=(--rust)
  "$test_server" "${args[@]}" > "$env"
  dirs+=("$(sed -n 's/^export HUNTAWAY_TEST_DATA_DIR=//p' "$env")")
  node "$root/rust/runs/scripts/runs-flow.mjs" --env "$env" --agent "$agent" --out "$work/$name.json"
}

host ts
host rust
node "$root/rust/runs/scripts/runs-flow.mjs" --compare "$work/ts.json" "$work/rust.json"
