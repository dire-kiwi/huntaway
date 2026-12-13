#!/usr/bin/env bash
# Scratch huntaway server for testing a worktree build (fresh data dir, 127.0.0.1, free port, no hub).
# Usage:
#   scripts/test-server.sh [start] [--seed] [--fake-claude] [--fake-gh] [--fake-desktop] [--no-agents] [serve args...]
#   scripts/test-server.sh restart [<data-dir>]
#   scripts/test-server.sh stop [<data-dir>]
# Prints shell assignments (HUNTAWAY_TEST_URL, TOKEN, PID, DATA_DIR, ENV, and with --seed PROFILE, PROJECT, REPO)
# and writes them to <data-dir>/env (linked from .huntaway-test-env). HUNTAWAY_TEST_BIN overrides the binary.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
marker=.huntaway-test-server
latest="$root/.huntaway-test-env"

owns() {
  [[ -r /proc/$1/cmdline ]] && tr '\0' ' ' < "/proc/$1/cmdline" | grep -qF -- "$2"
}

stop_pid() {
  local pid=$1 target=${2:-$1}
  kill -TERM -- "$target" 2>/dev/null || return 0
  for _ in $(seq 250); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.02
  done
  kill -KILL -- "$target" 2>/dev/null || true
}

data_dir() {
  local dir=${1:-${HUNTAWAY_TEST_DATA_DIR:-}}
  [[ -z $dir && -L $latest ]] && dir="$(dirname "$(readlink "$latest")")"
  [[ -n $dir ]] || { echo "usage: $0 stop|restart <data-dir>" >&2; exit 2; }
  dir="${dir%/}"
  [[ -f $dir/$marker ]] || { echo "$dir wasn't made by $0; not touching it" >&2; exit 1; }
  echo "$dir"
}

launch() {
  local dir=$1
  local bin serve desktop_env=()
  # shellcheck disable=SC1091
  . "$dir/launch"
  local unset=() v
  for v in $(compgen -e HUNTAWAY_ || true); do
    [[ $v == HUNTAWAY_NODE || $v == HUNTAWAY_FAKE_CLAUDE_* ]] || unset+=(-u "$v")
  done
  mkdir -p "$dir/tmp"
  local asana=${HUNTAWAY_ASANA_URL:-http://127.0.0.1:9/no-asana-on-test-servers}
  local chrome=${CHROMIUM:-/usr/bin/chromium} chrome_env=()
  if [[ -x $chrome ]]; then chrome_env=(HUNTAWAY_CHROME="$chrome" HUNTAWAY_CHROME_SANDBOX=0)
  else chrome_env=(HUNTAWAY_CHROME_RELEASE='{"version":"none","url":"http://127.0.0.1:9/no-chrome-downloads-on-test-servers","bytes":1,"sha256":"0","program":"none"}'); fi
  TMPDIR="$dir/tmp" env "${unset[@]}" HUNTAWAY_ASANA_URL="$asana" "${desktop_env[@]}" "${chrome_env[@]}" \
    setsid "$bin" serve --host 127.0.0.1 --port "$2" --data-dir "$dir" --name test --no-discovery "${serve[@]}" \
    > "$dir/server.log" 2>&1 < /dev/null &
  pid=$!
  echo "$pid" > "$dir/server.pid"

  local ready=""
  for _ in $(seq 1500); do
    ready="$(grep -m1 '^HUNTAWAY_READY ' "$dir/server.log" || true)"
    [[ -n $ready ]] && break
    if ! kill -0 "$pid" 2>/dev/null; then
      echo "server exited before it was ready; log:" >&2
      tail -20 "$dir/server.log" >&2
      return 1
    fi
    sleep 0.02
  done
  if [[ -z $ready ]]; then
    echo "server not ready after 30s; log: $dir/server.log" >&2
    stop_pid "$pid"
    return 1
  fi
  port="$(grep -o '"port":[0-9]*' <<< "$ready" | cut -d: -f2)"
  token="$(sed -n 's/.*"token":"\([^"]*\)".*/\1/p' <<< "$ready")"
  [[ -n $token ]] || token="$(cat "$dir/auth_token" 2>/dev/null || true)"
}

write_env() {
  local dir=$1
  {
    cat <<EOF
export HUNTAWAY_TEST_URL=http://127.0.0.1:$port
export HUNTAWAY_TEST_TOKEN=$token
export HUNTAWAY_TEST_PID=$pid
export HUNTAWAY_TEST_DATA_DIR=$dir
export HUNTAWAY_TEST_ENV=$dir/env
EOF
    [[ -f $dir/seed.env ]] && cat "$dir/seed.env"
    printf '# open: http://127.0.0.1:%s/?token=%s\n# stop: %s stop %s\n' "$port" "$token" "$0" "$dir"
  } > "$dir/env"
  # Atomic swap avoids races when parallel UI tests start servers concurrently.
  ln -sfn "$dir/env" "$latest.$$" && mv -f "$latest.$$" "$latest"
  cat "$dir/env"
}

rpc_field() {
  local dir=$1 method=$2 field=$3 payload=$4 out
  out="$("$bin" rpc --env "$dir/env" "$method" "$payload")" || return 1
  node -e 'const v = JSON.parse(process.argv[1])[process.argv[2]]
    if (typeof v !== "string") process.exit(1)
    console.log(v)' "$out" "$field"
}

json() {
  node -e 'console.log(JSON.stringify(process.argv[1]))' "$1"
}

seed() {
  local dir=$1 repo="$1/repo" config profile project
  local config_dir=${HUNTAWAY_TEST_CLAUDE_CONFIG:-~/.claude-personal} model=${HUNTAWAY_TEST_MODEL:-haiku}
  git init -q -b main "$repo" &&
    echo "# Test repo" > "$repo/README.md" &&
    git -C "$repo" add README.md &&
    git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -qm "Initial commit" &&
    config="$(rpc_field "$dir" configs.create id "{\"config\":{\"name\":\"test\",\"config_dir\":$(json "$config_dir")}}")" &&
    profile="$(rpc_field "$dir" profiles.create id "{\"profile\":{\"name\":\"test\",\"claude_config_ids\":[\"$config\"],\"default_model\":$(json "$model")}}")" &&
    project="$(rpc_field "$dir" projects.create id "{\"project\":{\"profile_id\":\"$profile\",\"name\":\"Test\",\"key\":\"TES\",\"repo_path\":$(json "$repo")}}")" ||
    return 1
  cat <<EOF > "$dir/seed.env"
export HUNTAWAY_TEST_PROFILE=$profile
export HUNTAWAY_TEST_PROJECT=$project
export HUNTAWAY_TEST_REPO=$repo
EOF
}

build_shim() {
  command -v cargo > /dev/null || return 0
  local release=$root/target/release/ia-shim debug=$root/target/debug/ia-shim built=""
  [[ -x $release ]] && built=$release
  [[ -x $debug && (-z $built || $debug -nt $built) ]] && built=$debug
  [[ -n $built && -z $(find "$root/rust/shim" "$root/Cargo.toml" "$root/Cargo.lock" -newer "$built" -print -quit 2>/dev/null) ]] && return 0
  echo "building ia-shim (cargo build -p ia-shim)" >&2
  (cd "$root" && cargo build -q -p ia-shim >&2) || { echo "cargo build -p ia-shim failed in $root" >&2; exit 1; }
  touch "$debug"
}

start() {
  local bin=${HUNTAWAY_TEST_BIN:-} do_seed="" agents=1 fake="" fake_gh="" serve=() desktop_env=()
  for a in "$@"; do
    case $a in
      --seed) do_seed=1 ;;
      --fake-claude) fake=1 ;;
      --fake-gh) fake_gh=1 ;;
      --fake-desktop) desktop_env=(HUNTAWAY_CUA_DRIVER="$root/packages/testing/bin/fake-cua-driver" HUNTAWAY_DESKTOP_LOCKED=0) ;;
      --no-agents) agents="" ;;
      *) serve+=("$a") ;;
    esac
  done
  if [[ -z $agents ]]; then
    serve+=(--no-agents)
  elif [[ -n $fake ]]; then
    serve+=(--claude-bin "$root/packages/testing/bin/fake-claude")
  fi
  if [[ ${HUNTAWAY_TEST_OPEN_TOKEN:-1} != 0 && " ${serve[*]} " != *" --open-token "* ]]; then serve+=(--open-token); fi
  if [[ -z $bin ]]; then
    bin="$root/apps/server/bin/huntaway"
    [[ -d $root/apps/server/node_modules/effect ]] ||
      { echo "apps/server has no node_modules; run pnpm install in $root first" >&2; exit 1; }
    if [[ -n $agents ]]; then
      if [[ -n ${HUNTAWAY_SHIM_BIN:-} ]]; then
        serve+=(--shim-bin "$HUNTAWAY_SHIM_BIN")
      else
        build_shim
        [[ -x $root/target/release/ia-shim || -x $root/target/debug/ia-shim ]] ||
          { echo "no ia-shim build in $root/target; run cargo build -p ia-shim in $root first (or start with --no-agents)" >&2; exit 1; }
      fi
    fi
  fi
  [[ -n $bin && -x $bin ]] || { echo "HUNTAWAY_TEST_BIN=$bin isn't an executable" >&2; exit 1; }

  local dir
  dir="$(mktemp -d -t huntaway-test-XXXXXX)"
  touch "$dir/$marker"
  [[ -n $fake ]] && export HUNTAWAY_FAKE_CLAUDE_LOG="$dir/fake-claude.log"
  if [[ -n $fake_gh ]]; then
    if [[ -n ${HUNTAWAY_FAKE_GH_SEED:-} ]]; then cp "$HUNTAWAY_FAKE_GH_SEED" "$dir/github.json"; else echo '{}' > "$dir/github.json"; fi
    printf '#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE=%q exec %q "$@"\n' "$dir/github.json" "$root/packages/testing/bin/fake-gh" > "$dir/gh"
    chmod +x "$dir/gh"
    serve+=(--gh-bin "$dir/gh")
    export HUNTAWAY_FAKE_CLAUDE_GH="$dir/gh"
  fi
  [[ ${#desktop_env[@]} -gt 0 ]] && desktop_env+=(HUNTAWAY_FAKE_CUA_LOG="$dir/fake-cua.log")
  {
    declare -p bin serve desktop_env
    for v in $(compgen -e HUNTAWAY_FAKE_CLAUDE_ || true); do
      printf 'export %s=%q\n' "$v" "${!v}"
    done
  } > "$dir/launch"

  local pid port token
  if ! launch "$dir" 0; then
    rm -rf "$dir"
    exit 1
  fi
  if [[ -n $do_seed ]]; then
    write_env "$dir" > /dev/null
    if ! seed "$dir" >&2; then
      echo "seeding failed; the server's log:" >&2
      tail -20 "$dir/server.log" >&2
      stop_pid "$pid"
      rm -rf "$dir"
      [[ $(readlink "$latest" 2>/dev/null) == "$dir/env" ]] && rm -f "$latest"
      exit 1
    fi
  fi
  write_env "$dir"
}

restart() {
  local dir
  dir="$(data_dir "${1:-}")"
  local pid port token
  port="$(sed -n 's/^export HUNTAWAY_TEST_URL=.*:\([0-9]*\)$/\1/p' "$dir/env")"
  pid="$(cat "$dir/server.pid" 2>/dev/null || true)"
  if [[ -n $pid ]] && owns "$pid" "$dir"; then stop_pid "$pid"; fi
  cat "$dir/server.log" >> "$dir/server.prev.log"
  launch "$dir" "$port" || { echo "restart failed; the old log is $dir/server.prev.log" >&2; exit 1; }
  write_env "$dir"
}

stop() {
  local dir
  dir="$(data_dir "${1:-}")"
  local pid
  pid="$(cat "$dir/server.pid" 2>/dev/null || true)"
  if [[ -n $pid ]] && owns "$pid" "$dir"; then stop_pid "$pid"; fi
  for run in "$dir"/runs/*/; do
    [[ -d $run ]] || continue
    local shim agent
    shim="$(cat "$run/shim.pid" 2>/dev/null || true)"
    agent="$(cat "$run/pid" 2>/dev/null || true)"
    [[ -n $shim ]] && owns "$shim" "$dir" || continue
    [[ -n $agent ]] && stop_pid "$agent" "-$agent"
    stop_pid "$shim"
  done
  [[ -S $dir/tmux.sock ]] && command -v tmux >/dev/null && tmux -S "$dir/tmux.sock" kill-server 2>/dev/null || true
  rm -rf "$dir" 2>/dev/null || { sleep 0.5; rm -rf "$dir"; }
  [[ $(readlink "$latest" 2>/dev/null) == "$dir/env" ]] && rm -f "$latest"
  echo "stopped; removed $dir"
}

case "${1:-start}" in
  start) shift || true; start "$@" ;;
  restart) shift; restart "$@" ;;
  stop) shift; stop "$@" ;;
  -*) start "$@" ;;
  *) echo "usage: $0 [start [options] [serve args...]] | restart [<data-dir>] | stop [<data-dir>]" >&2; exit 2 ;;
esac
