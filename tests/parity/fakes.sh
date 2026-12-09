# Sourced by the parity scripts (runs-flow.sh, runs-swap.sh, models-setup.sh) after they set `root`: which fakes of the
# agents' CLIs they give the servers (HE-141, R9.5). packages/testing's Node ones, or with HUNTAWAY_FAKES=rust (or no
# node) rust/testing's ports, built here (`cargo build -p huntaway-testing`). Sets
#   fake_codex   the fake `codex app-server`, for `--codex-bin`
#   fake_acp     the fake ACP agent (exported as HUNTAWAY_FAKE_ACP, the command runs-flow.mjs gives an ACP config)
#   fakes_dir    a folder with `fake-acp` in it, to put first on a server's PATH (an ACP config's command `fake-acp`)
# shellcheck shell=bash
if [[ ${HUNTAWAY_FAKES:-} == rust ]] || ! command -v "${HUNTAWAY_NODE:-node}" > /dev/null 2>&1; then
  (cd "$root/rust" && cargo build -q -p huntaway-testing)
  fake_codex=$root/target/debug/fake-codex
  fake_acp=$root/target/debug/fake-acp
  # target/debug has every binary of the workspace: only fake-acp goes on the PATH.
  fakes_dir=$root/target/debug/fakes
  mkdir -p "$fakes_dir"
  ln -sf "$fake_acp" "$fakes_dir/fake-acp"
else
  fake_codex=$root/packages/testing/bin/fake-codex
  fake_acp=$root/packages/testing/bin/fake-acp
  fakes_dir=$root/packages/testing/bin
fi
export HUNTAWAY_FAKE_ACP=$fake_acp
