#!/usr/bin/env bash
# Tests the Rust package's launcher (scripts/package-rust.sh --launcher: apps/server/bin/huntaway with the package's
# preamble) across releases, with stand-ins for huntaway-rs in temp folders: a release that restarts onto another (exit
# 75 and the restart file, as Update, Roll back and the startup's choice do) leaves the next one running its own plugin
# host and Node, not the first's; one without node/ gets no Node of another release's; a checkout's launcher gets
# neither; and what the environment says is overridden by the release's own.
# Run: bash scripts/package-rust-test.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT
failed=0

# check <what> <got> <want>
check() {
  if [[ $2 == "$3" ]]; then
    echo "ok   $1"
  else
    echo "FAIL $1: got '$2', want '$3'"
    failed=1
  fi
}

# The huntaway-rs stand-in: `serve` with $TEST_NEXT set (and its launcher not that) asks its launcher to exec that, as a
# server's restart does; else it writes the plugin host and Node it was given to $TEST_OUT.
cat > "$tmp/fake-rs" << 'EOF'
#!/bin/sh
me=$(cd "$(dirname "$0")" && pwd)
if [ -n "${TEST_NEXT:-}" ] && [ "$TEST_NEXT" != "$HUNTAWAY_EXE" ]; then
  printf 'next=%s\n' "$TEST_NEXT" > "$HUNTAWAY_RESTART_FILE"
  exit 75
fi
printf '%s|%s|%s\n' "$me" "${HUNTAWAY_PLUGIN_HOST-unset}" "${HUNTAWAY_NODE-unset}" > "$TEST_OUT"
EOF
chmod 755 "$tmp/fake-rs"

# release <version> [no-node]: a Rust release in app-rs/<version>, as an installed one is.
release() {
  local dir=$tmp/app-rs/$1
  mkdir -p "$dir/plugin-host/src"
  bash "$root/scripts/package-rust.sh" --launcher "$dir/huntaway"
  cp "$tmp/fake-rs" "$dir/huntaway-rs"
  echo "// the plugin host" > "$dir/plugin-host/src/main.js"
  if [[ ${2:-} != no-node ]]; then
    mkdir -p "$dir/node/bin"
    cp "$tmp/fake-rs" "$dir/node/bin/node"
  fi
}
release 1.0.0
release 2.0.0
release 3.0.0 no-node
# A checkout's launcher, which runs its target/debug/huntaway-rs (a release unsets HUNTAWAY_RS_BIN).
mkdir -p "$tmp/checkout/apps/server/bin" "$tmp/checkout/target/debug"
cp "$root/apps/server/bin/huntaway" "$tmp/checkout/apps/server/bin/huntaway"
cp "$tmp/fake-rs" "$tmp/checkout/target/debug/huntaway-rs"

# serve <launcher> <next> [VAR=value…]: `<launcher> serve` from an environment without the server's variables.
serve() {
  local launcher=$1 next=$2
  shift 2
  rm -f "$tmp/out"
  env -u CARGO_TARGET_DIR -u HUNTAWAY_EXE -u HUNTAWAY_IMPL -u HUNTAWAY_RS_BIN -u HUNTAWAY_PLUGIN_HOST -u HUNTAWAY_NODE \
    -u HUNTAWAY_RESTART_FILE -u HUNTAWAY_SUPERVISOR_PID -u HUNTAWAY_SERVE_SIGNALS \
    TMPDIR="$tmp" TEST_OUT="$tmp/out" TEST_NEXT="$next" "$@" "$launcher" serve < /dev/null
  cat "$tmp/out"
}
v1=$tmp/app-rs/1.0.0 v2=$tmp/app-rs/2.0.0 v3=$tmp/app-rs/3.0.0

check "a release runs its own plugin host and Node" "$(serve "$v1/huntaway" "")" \
  "$v1|$v1/plugin-host/src/main.js|$v1/node/bin/node"
check "the release it restarts onto runs its own, not the first's" "$(serve "$v1/huntaway" "$v2/huntaway")" \
  "$v2|$v2/plugin-host/src/main.js|$v2/node/bin/node"
check "one without node/ gets no Node of another release's" "$(serve "$v1/huntaway" "$v3/huntaway")" \
  "$v3|$v3/plugin-host/src/main.js|unset"
check "nor does a checkout's launcher it rolls back to" \
  "$(serve "$v1/huntaway" "$tmp/checkout/apps/server/bin/huntaway")" "$tmp/checkout/target/debug|unset|unset"
check "a release's own win over the environment's" \
  "$(serve "$v2/huntaway" "" HUNTAWAY_PLUGIN_HOST=/elsewhere/main.js HUNTAWAY_NODE=/elsewhere/node)" \
  "$v2|$v2/plugin-host/src/main.js|$v2/node/bin/node"
check "without node/, the environment's Node" "$(serve "$v3/huntaway" "" HUNTAWAY_NODE=/elsewhere/node)" \
  "$v3|$v3/plugin-host/src/main.js|/elsewhere/node"

exit $failed
