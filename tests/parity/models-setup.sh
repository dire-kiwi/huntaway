#!/usr/bin/env bash
# The setup of tests/parity/wire-cases-models.json (HE-141, R6.1, R6.2): `configs.models` on both hosts with the fakes
# for the agents' CLIs, never the machine's `codex` or `agy`. A TypeScript test server with --seed --no-agents and the
# fake codex as its `--codex-bin`, and a Rust test server on a copy of its folder, the same way; both with
# packages/testing/bin on their PATH, so an ACP config's command `fake-acp` is the fake ACP agent. Prints the two env
# files' paths (`ts=…`, `rust=…`); then
#
#   node scripts/wire-diff.mjs --ts <ts env> --rust <rust env> --cases tests/parity/wire-cases-models.json
#
# and stop both with `scripts/test-server.sh stop <data dir>` (each env file's HUNTAWAY_TEST_DATA_DIR).
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${TMPDIR:-/tmp}/models-setup.$$
mkdir -p "$out"
fakes=$root/packages/testing/bin
export PATH="$fakes:$PATH"
"$root/scripts/test-server.sh" --seed --no-agents --codex-bin "$fakes/fake-codex" > "$out/ts-env"
# shellcheck disable=SC1091
. "$out/ts-env"
"$root/scripts/test-server.sh" --rust --no-agents --codex-bin "$fakes/fake-codex" --from="$HUNTAWAY_TEST_DATA_DIR" > "$out/rust-env"
echo "ts=$out/ts-env"
echo "rust=$out/rust-env"
