#!/usr/bin/env bash
# Scratch huntaway server for testing a worktree build, kept apart from the live boards (the old server on 7878, the
# new one on 7879): a fresh data dir, 127.0.0.1 only, a free port, no hub. Carried over from dire-kiwi/huntaway-legacy
# (scripts/test-server.sh at f2298f0c) for the new server (docs/plan/10-testing.md, Tools for agents).
#
#   scripts/test-server.sh [start] [options] [serve args...]   # e.g. start --seed --demo
#   scripts/test-server.sh restart [<data-dir>]                # same port and data
#   scripts/test-server.sh stop [<data-dir>]
#
# Options (anything else goes to `huntaway serve`, e.g. --demo):
#   --seed         add an agent config "test" on $HUNTAWAY_TEST_CLAUDE_CONFIG (default ~/.claude-personal), a "test"
#                  profile on it with default model $HUNTAWAY_TEST_MODEL (default haiku), and a project "Test" (key
#                  TES) on a fresh git repo in <data-dir>/repo, through `huntaway rpc` (with --rust, `huntaway-rs seed`
#                  makes the same rows before the server first starts)
#   --fake-claude  run agents with packages/testing/bin/fake-claude (prints a reply and a result, no model; its
#                  HUNTAWAY_FAKE_CLAUDE_* knobs are kept for `restart`, and it logs to <data-dir>/fake-claude.log)
#   --no-agents    no agent runs at all (`serve --no-agents`)
#                  With --no-agents or --fake-claude the server has none of this machine's agent CLIs (HE-141): a title,
#                  a config's models or skills would run the real claude or codex, on the login this shell has. Give
#                  --claude-bin or --codex-bin a fake to have one.
#   --fake-gh      run gh as packages/testing/bin/fake-gh over a fake GitHub kept in <data-dir>/github.json (its state,
#                  which a test reads and changes: accounts, repositories, pull requests; see fake-gh.ts), starting from
#                  $HUNTAWAY_FAKE_GH_SEED's file if set, else from no accounts and no repositories
#   --fake-desktop run the Cua Driver as packages/testing/bin/fake-cua-driver (canned windows and images, never this
#                  machine's desktop), logging its calls to <data-dir>/fake-cua.log, with the screen said to be unlocked
#   --fake-docker  run Docker as packages/testing/bin/fake-docker over <data-dir>/fake-docker (its images and containers,
#                  its call log; nothing runs), every Space's spacesd on $HUNTAWAY_FAKE_SPACESD_PORT if set (else port 1:
#                  none). Without it a test server has no Docker at all (HE-141): Spaces never reach this machine's
#                  Docker
#   --fake-tailcat share tasks' dev servers (Forward port) with a tailcat that only prints an address, tcFake-share_0001:
#                  nothing is shared. Without it a test server has no tailcat at all (HE-141): this machine's would share
#                  its ports with anyone given the address
#   --fake-ssh     run ssh as scripts/fake-ssh.mjs (SSH links to another test server on this machine: no sshd, no
#                  key installed anywhere), reading its far end from <data-dir>/fake-ssh/env (FAKE_SSH_HOST, _PORT,
#                  _DATA_DIR lines, written by the test) and logging its calls to <data-dir>/fake-ssh/log. Without it a
#                  test server's SSH links run the machine's ssh
#   --fake-agy     make images (HE-148) with packages/testing/bin/fake-agy as the host's Antigravity CLI
#                  (<data-dir>/fake-agy/agy), and a home of the server's own, <data-dir>/home, where the fake keeps them
#                  (.gemini). Without it a test server
#                  has no Antigravity CLI at all: never this machine's, whose images come from the user's account
#   --from=<dir>   start from a copy of another data folder (a stopped test server's, say) rather than an empty one:
#                  its database, ids and tokens and files, but not its log, pid or env (HE-141: one board's data
#                  served by the TS server and by the Rust one)
#   --rust         run the Rust server (target/debug/huntaway-rs, which `start` builds with cargo) rather than the TS
#                  one; --demo and --seed make the same boards on it as on the TS server. HUNTAWAY_IMPL=rust in the
#                  environment runs it through the launcher instead (bin/huntaway, which execs huntaway-rs in node's
#                  place), as a service manager would, with restarts and Updates; --seed then seeds it over its RPC
#   --ui react|gpui  which UI a browser without the `huntaway_ui` cookie gets at / (G6.3: HUNTAWAY_UI for the server).
#                  By default the GPUI build (rust/web/dist, rust/web/build.sh) where it is built, else the React app
#                  (apps/web/dist); a page whose cookie names the other gets that one (scripts/ui-check.mjs sets
#                  huntaway_ui=react unless given --ui gpui)
#
# `start` prints shell assignments (HUNTAWAY_TEST_URL, HUNTAWAY_TEST_TOKEN, HUNTAWAY_TEST_PID, HUNTAWAY_TEST_DATA_DIR,
# HUNTAWAY_TEST_ENV, and with --seed HUNTAWAY_TEST_PROFILE, HUNTAWAY_TEST_PROJECT, HUNTAWAY_TEST_REPO), so
# `eval "$(scripts/test-server.sh)"` works. They're also in <data-dir>/env (HUNTAWAY_TEST_ENV), for `. "$HUNTAWAY_TEST_ENV"`
# in a later shell, and .huntaway-test-env in the worktree links to the latest server's, which `huntaway rpc` reads by
# default. The server's log is <data-dir>/server.log.
# `restart` restarts the server with the same binary path (so a change is picked up), args and environment.
# `stop` stops the server by its PID, then removes the data dir.
# Without a data dir, `restart` and `stop` use $HUNTAWAY_TEST_DATA_DIR, then .huntaway-test-env's.
# Runs the server, apps/server/bin/huntaway (needs `pnpm install` at the top of the checkout), with an ia-shim:
# $HUNTAWAY_SHIM_BIN (given as --shim-bin), else the checkout's, which `start` builds (`cargo build -p ia-shim`) when
# there's none or rust/shim changed since, unless no agent runs (--no-agents).
# HUNTAWAY_TEST_BIN runs another build instead, such as a release package's huntaway.
# The board hands its token to any browser that asks (--open-token) unless HUNTAWAY_TEST_OPEN_TOKEN=0.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
marker=.huntaway-test-server
latest="$root/.huntaway-test-env"

# The pid's command line mentions $2 (guards against killing a reused pid).
owns() {
  [[ -r /proc/$1/cmdline ]] && tr '\0' ' ' < "/proc/$1/cmdline" | grep -qF -- "$2"
}

# Stops $1 (signalling $2, its process group say, if given): TERM, then KILL after 5 s.
stop_pid() {
  local pid=$1 target=${2:-$1}
  kill -TERM -- "$target" 2>/dev/null || return 0
  for _ in $(seq 250); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.02
  done
  kill -KILL -- "$target" 2>/dev/null || true
}

# The data dir to restart or stop: the argument, $HUNTAWAY_TEST_DATA_DIR, or the latest server's.
data_dir() {
  local dir=${1:-${HUNTAWAY_TEST_DATA_DIR:-}}
  if [[ -z $dir && -L $latest ]]; then
    dir="$(dirname "$(readlink "$latest")")"
  fi
  [[ -n $dir ]] || { echo "usage: $0 stop|restart <data-dir>" >&2; exit 2; }
  dir="${dir%/}"
  [[ -f $dir/$marker ]] || { echo "$dir wasn't made by $0; not touching it" >&2; exit 1; }
  echo "$dir"
}

# Start the server saved in <dir>/launch on port $2 (0 for a free one) and wait until it's ready. Sets $pid, $port
# and $token.
launch() {
  local dir=$1
  local bin serve desktop_env=() docker_env=() ssh_env=() ui_env=() agy_env=() tailcat_env=()
  # shellcheck disable=SC1091
  . "$dir/launch"
  # Spaces' Docker is the fake one --fake-docker gives, else none: never this machine's.
  [[ ${#docker_env[@]} -gt 0 ]] || docker_env=(HUNTAWAY_DOCKER="$dir/no-docker-on-test-servers")
  # Nor its tailcat (Forward port): --fake-tailcat's, else none.
  [[ ${#tailcat_env[@]} -gt 0 ]] || tailcat_env=(HUNTAWAY_TAILCAT="$dir/no-tailcat-on-test-servers")
  # Nor its Antigravity CLI, which makes images with a real account: --fake-agy's, else the fake a test gives
  # ($HUNTAWAY_ANTIGRAVITY_BIN), else none.
  [[ ${#agy_env[@]} -gt 0 ]] || agy_env=(HUNTAWAY_ANTIGRAVITY_BIN="${HUNTAWAY_ANTIGRAVITY_BIN:-$dir/no-antigravity-on-test-servers}")
  # Nothing from an agent's or a live server's environment (hubs, tokens, profiles, its restart file) carries over:
  # every HUNTAWAY_* variable but Node's. Its temp folder goes with the data dir.
  local unset=() v
  for v in $(compgen -e HUNTAWAY_ || true); do
    [[ $v == HUNTAWAY_NODE || $v == HUNTAWAY_IMPL || $v == HUNTAWAY_RS_BIN || $v == HUNTAWAY_FAKE_CLAUDE_* ]] || unset+=(-u "$v")
  done
  mkdir -p "$dir/tmp"
  # 6.11: Asana is the fake a test gives ($HUNTAWAY_ASANA_URL), else none at all: a test server never reaches Asana.
  local asana=${HUNTAWAY_ASANA_URL:-http://127.0.0.1:9/no-asana-on-test-servers}
  # Releases are the fake a test gives ($HUNTAWAY_RELEASE_API), else none: a test server's release check (--release-updates)
  # never reaches GitHub.
  local release_api=${HUNTAWAY_RELEASE_API:-http://127.0.0.1:9/no-github-on-test-servers}
  # HE-62: the tasks' browser is this machine's Chromium ($CHROMIUM, else /usr/bin/chromium, as ui-check's), without
  # Chrome's sandbox as Playwright runs it; never a download of chrome-headless-shell.
  local chrome=${CHROMIUM:-/usr/bin/chromium} chrome_env=()
  if [[ -x $chrome ]]; then chrome_env=(HUNTAWAY_CHROME="$chrome" HUNTAWAY_CHROME_SANDBOX=0)
  else chrome_env=(HUNTAWAY_CHROME_RELEASE='{"version":"none","url":"http://127.0.0.1:9/no-chrome-downloads-on-test-servers","bytes":1,"sha256":"0","program":"none"}'); fi
  TMPDIR="$dir/tmp" env "${unset[@]}" HUNTAWAY_ASANA_URL="$asana" HUNTAWAY_RELEASE_API="$release_api" "${desktop_env[@]}" "${docker_env[@]}" "${chrome_env[@]}" "${ssh_env[@]}" "${ui_env[@]}" "${agy_env[@]}" "${tailcat_env[@]}" \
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
  # The ready line's token is null when one was given (--token): the data folder's is the one it uses then.
  token="$(sed -n 's/.*"token":"\([^"]*\)".*/\1/p' <<< "$ready")"
  [[ -n $token ]] || token="$(cat "$dir/auth_token" 2>/dev/null || true)"
}

# Write <dir>/env (and point .huntaway-test-env at it), then print it.
write_env() {
  local dir=$1
  {
    echo "export HUNTAWAY_TEST_URL=http://127.0.0.1:$port"
    echo "export HUNTAWAY_TEST_TOKEN=$token"
    echo "export HUNTAWAY_TEST_PID=$pid"
    echo "export HUNTAWAY_TEST_DATA_DIR=$dir"
    echo "export HUNTAWAY_TEST_ENV=$dir/env"
    [[ -f $dir/seed.env ]] && cat "$dir/seed.env"
    echo "# open: http://127.0.0.1:$port/?token=$token"
    echo "# stop: $0 stop $dir"
  } > "$dir/env"
  # A link of its own renamed over it: `ln -sfn` removes the old link and then makes the new one, and two servers
  # starting at once (the UI checks' files) both removed it and the second's failed with "Already exists".
  ln -sfn "$dir/env" "$latest.$$" && mv -f "$latest.$$" "$latest"
  cat "$dir/env"
}

# `huntaway rpc` against this server; prints the result's field $3.
rpc_field() {
  local dir=$1 method=$2 field=$3 payload=$4 out
  out="$("$bin" rpc --env "$dir/env" "$method" "$payload")" || return 1
  node -e 'const v = JSON.parse(process.argv[1])[process.argv[2]]
    if (typeof v !== "string") process.exit(1)
    console.log(v)' "$out" "$field"
}

# A JSON string.
json() {
  node -e 'console.log(JSON.stringify(process.argv[1]))' "$1"
}

# The seeded project's repository: a README and its first commit.
seed_repo() {
  local repo=$1
  git init -q -b main "$repo" &&
    echo "# Test repo" > "$repo/README.md" &&
    git -C "$repo" add README.md &&
    git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -qm "Initial commit"
}

# An agent config, a "test" profile on it and a project on a new git repo, written to <dir>/seed.env.
seed() {
  local dir=$1 repo="$1/repo" config profile project
  local config_dir=${HUNTAWAY_TEST_CLAUDE_CONFIG:-~/.claude-personal} model=${HUNTAWAY_TEST_MODEL:-haiku}
  # Called from a condition, where set -e doesn't apply: hence the &&s.
  seed_repo "$repo" &&
    config="$(rpc_field "$dir" configs.create id "{\"config\":{\"name\":\"test\",\"config_dir\":$(json "$config_dir")}}")" &&
    profile="$(rpc_field "$dir" profiles.create id "{\"profile\":{\"name\":\"test\",\"claude_config_ids\":[\"$config\"],\"default_model\":$(json "$model")}}")" &&
    project="$(rpc_field "$dir" projects.create id "{\"project\":{\"profile_id\":\"$profile\",\"name\":\"Test\",\"key\":\"TES\",\"repo_path\":$(json "$repo")}}")" ||
    return 1
  {
    echo "export HUNTAWAY_TEST_PROFILE=$profile"
    echo "export HUNTAWAY_TEST_PROJECT=$project"
    echo "export HUNTAWAY_TEST_REPO=$repo"
  } > "$dir/seed.env"
}

# The same board made by the Rust server's `seed` (it has no configs.create and the rest yet), in the folder before the
# server first starts on it: the same rows (rust/server/tests/seed.rs), the same <dir>/seed.env.
seed_rust() {
  local dir=$1 repo="$1/repo"
  local config_dir=${HUNTAWAY_TEST_CLAUDE_CONFIG:-~/.claude-personal} model=${HUNTAWAY_TEST_MODEL:-haiku}
  seed_repo "$repo" &&
    "$bin" seed --data-dir "$dir" --repo "$repo" --config-dir "$config_dir" --model "$model" > "$dir/seed.env"
}

# Builds ia-shim (debug) where the checkout has none, or its sources (rust/shim, Cargo.lock) changed since the one the
# server would run: the newer of target/release's and target/debug's (apps/server/src/runs/Shim.ts). Unchanged, nothing
# runs (not even cargo); without cargo, it's left to the check after it.
build_shim() {
  command -v cargo > /dev/null || return 0
  local release=$root/target/release/ia-shim debug=$root/target/debug/ia-shim built=""
  [[ -x $release ]] && built=$release
  [[ -x $debug && (-z $built || $debug -nt $built) ]] && built=$debug
  [[ -n $built && -z $(find "$root/rust/shim" "$root/Cargo.toml" "$root/Cargo.lock" -newer "$built" -print -quit 2>/dev/null) ]] && return 0
  echo "building ia-shim (cargo build -p ia-shim)" >&2
  # Several starting at once (the browser checks) wait for each other's build: cargo locks the target dir.
  (cd "$root" && cargo build -q -p ia-shim >&2) || { echo "cargo build -p ia-shim failed in $root" >&2; exit 1; }
  # Up to date now, even where cargo found nothing to build and left the binary older than those files (HA-392).
  touch "$debug"
}

start() {
  local bin=${HUNTAWAY_TEST_BIN:-} do_seed="" agents=1 fake="" fake_gh="" serve=() desktop_env=() docker_env=() fake_docker="" fake_tailcat="" tailcat_env=() from="" rust=""
  local fake_ssh="" ssh_env=() ui="" ui_env=() next="" fake_agy="" agy_env=()
  for a in "$@"; do
    if [[ $next == ui ]]; then a=--ui=$a; next=""; fi
    case $a in
      --from=*) from=${a#--from=} ;;
      --ui) next=ui ;;
      --ui=*) ui=${a#--ui=} ;;
      --rust)
        bin="${CARGO_TARGET_DIR:-$root/target}/debug/huntaway-rs" rust=1
        (cd "$root/rust" && cargo build -q -p huntaway-server -p huntaway-speech-worker >&2) || { echo "cargo build -p huntaway-server failed in $root/rust" >&2; exit 1; }
        ;;
      --seed) do_seed=1 ;;
      --fake-claude) fake=1 ;;
      --fake-gh) fake_gh=1 ;;
      --fake-desktop) desktop_env=(HUNTAWAY_CUA_DRIVER="$root/packages/testing/bin/fake-cua-driver" HUNTAWAY_DESKTOP_LOCKED=0) ;;
      --fake-docker) fake_docker=1 ;;
      --fake-tailcat) fake_tailcat=1 ;;
      --fake-ssh) fake_ssh=1 ;;
      --fake-agy) fake_agy=1 ;;
      --no-agents) agents="" ;;
      *) serve+=("$a") ;;
    esac
  done
  case $ui in
    "") ;;
    react | gpui) ui_env=(HUNTAWAY_UI="$ui") ;;
    *) echo "--ui is react or gpui, not $ui" >&2; exit 2 ;;
  esac
  [[ $ui == gpui && ! -f $root/rust/web/dist/index.html ]] &&
    echo "no GPUI build in $root/rust/web/dist (rust/web/build.sh): the server gives the React app instead" >&2
  if [[ -z $agents ]]; then
    serve+=(--no-agents)
  elif [[ -n $fake ]]; then
    serve+=(--claude-bin "$root/packages/testing/bin/fake-claude")
  fi
  # Without agents the server still asks claude and codex for titles, models and skills: never this machine's.
  if [[ -z $agents || -n $fake ]]; then
    [[ " ${serve[*]} " == *" --claude-bin"[\ =]* ]] || serve+=(--claude-bin /nonexistent/no-claude-on-test-servers)
    [[ " ${serve[*]} " == *" --codex-bin"[\ =]* ]] || serve+=(--codex-bin /nonexistent/no-codex-on-test-servers)
  fi
  # --open-token: a board that hands out its token never shows system notifications, so a test server opened in the
  # user's browser doesn't pop up on their desktop. HUNTAWAY_TEST_OPEN_TOKEN=0 starts a normal board instead.
  if [[ ${HUNTAWAY_TEST_OPEN_TOKEN:-1} != 0 && " ${serve[*]} " != *" --open-token "* ]]; then serve+=(--open-token); fi
  # HE-141: HUNTAWAY_IMPL=rust runs the Rust server through the launcher (bin/huntaway execs huntaway-rs in node's
  # place, `restart` and an Update's exec included), so it is built here as --rust builds it.
  if [[ -z $bin && -z $rust && ${HUNTAWAY_IMPL:-} == rust && -z ${HUNTAWAY_RS_BIN:-} ]]; then
    (cd "$root/rust" && cargo build -q -p huntaway-server -p huntaway-speech-worker >&2) || { echo "cargo build -p huntaway-server failed in $root/rust" >&2; exit 1; }
  fi
  if [[ -z $bin ]]; then
    bin="$root/apps/server/bin/huntaway"
    [[ -d $root/apps/server/node_modules/effect ]] ||
      { echo "apps/server has no node_modules; run pnpm install in $root first" >&2; exit 1; }
  fi
  # Where the server looks for ia-shim (apps/server/src/runs/Shim.ts, rust/runs/src/shim.rs), save beside a release's
  # huntaway: the Rust server's runs need it as the TS server's do.
  if [[ ( $bin == "$root/apps/server/bin/huntaway" || -n $rust ) ]]; then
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
  if [[ -n $from ]]; then
    [[ -f $from/board.db ]] || { echo "--from=$from has no board.db" >&2; rm -rf "$dir"; exit 1; }
    # All but its temp folder, which a running server (its Node compile cache) changes under the copy.
    for entry in "$from"/* "$from"/.[!.]*; do
      [[ -e $entry && $(basename "$entry") != tmp ]] && cp -a "$entry" "$dir/"
    done
    rm -rf "$dir/server.pid" "$dir/server.log" "$dir/server.prev.log" "$dir/env" "$dir/launch" "$dir/tmp"
  fi
  touch "$dir/$marker"
  [[ -n $fake ]] && export HUNTAWAY_FAKE_CLAUDE_LOG="$dir/fake-claude.log"
  if [[ -n $fake_gh ]]; then
    if [[ -n ${HUNTAWAY_FAKE_GH_SEED:-} ]]; then cp "$HUNTAWAY_FAKE_GH_SEED" "$dir/github.json"; else echo '{}' > "$dir/github.json"; fi
    printf '#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE=%q exec %q "$@"\n' "$dir/github.json" "$root/packages/testing/bin/fake-gh" > "$dir/gh"
    chmod +x "$dir/gh"
    serve+=(--gh-bin "$dir/gh")
    # The fake claude's merge (HUNTAWAY_FAKE_CLAUDE_MERGE=pr) merges with this gh, never the machine's.
    export HUNTAWAY_FAKE_CLAUDE_GH="$dir/gh"
  fi
  [[ ${#desktop_env[@]} -gt 0 ]] && desktop_env+=(HUNTAWAY_FAKE_CUA_LOG="$dir/fake-cua.log")
  if [[ -n $fake_docker ]]; then
    # A copied folder's fake Docker (--from) keeps its containers; its script is this folder's.
    mkdir -p "$dir/fake-docker"
    printf '#!/bin/sh\nHUNTAWAY_FAKE_DOCKER_DIR=%q exec %q "$@"\n' "$dir/fake-docker" "$root/packages/testing/bin/fake-docker" > "$dir/fake-docker/docker"
    chmod +x "$dir/fake-docker/docker"
    [[ -n ${HUNTAWAY_FAKE_SPACESD_PORT:-} ]] && echo "$HUNTAWAY_FAKE_SPACESD_PORT" > "$dir/fake-docker/spacesd-port"
    docker_env=(HUNTAWAY_DOCKER="$dir/fake-docker/docker")
  fi
  if [[ -n $fake_ssh ]]; then
    mkdir -p "$dir/fake-ssh"
    touch "$dir/fake-ssh/env"
    printf '#!/bin/sh\nFAKE_SSH_ENV=%q FAKE_SSH_LOG=%q exec %q %q "$@"\n' "$dir/fake-ssh/env" "$dir/fake-ssh/log" \
      "${HUNTAWAY_NODE:-$(command -v node)}" "$root/scripts/fake-ssh.mjs" > "$dir/fake-ssh/ssh"
    chmod +x "$dir/fake-ssh/ssh"
    ssh_env=(HUNTAWAY_SSH_BIN="$dir/fake-ssh/ssh")
  fi
  if [[ -n $fake_agy ]]; then
    # By the name an agent config's command is known as Antigravity's by.
    mkdir -p "$dir/home" "$dir/fake-agy"
    ln -sfn "$root/packages/testing/bin/fake-agy" "$dir/fake-agy/agy"
    agy_env=(HUNTAWAY_ANTIGRAVITY_BIN="$dir/fake-agy/agy" HOME="$dir/home")
  fi
  if [[ -n $fake_tailcat ]]; then
    cat > "$dir/tailcat" <<'SH'
#!/bin/sh
echo '{"listenAddr":"tcFake-share_0001"}'
exec sleep 3600
SH
    chmod +x "$dir/tailcat"
    tailcat_env=(HUNTAWAY_TAILCAT="$dir/tailcat")
  fi
  # What `restart` needs to start the same server again, the fake claude's knobs too.
  {
    declare -p bin serve desktop_env docker_env ssh_env ui_env agy_env tailcat_env
    for v in $(compgen -e HUNTAWAY_FAKE_CLAUDE_ || true); do
      printf 'export %s=%q\n' "$v" "${!v}"
    done
  } > "$dir/launch"

  local pid port token
  if [[ -n $do_seed && -n $rust ]] && ! seed_rust "$dir" >&2; then
    echo "seeding failed" >&2
    rm -rf "$dir"
    exit 1
  fi
  if ! launch "$dir" 0; then
    rm -rf "$dir"
    exit 1
  fi
  if [[ -n $do_seed && -z $rust ]]; then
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
  if [[ -n $pid ]] && owns "$pid" "$dir"; then
    stop_pid "$pid"
  fi
  cat "$dir/server.log" >> "$dir/server.prev.log"
  launch "$dir" "$port" || { echo "restart failed; the old log is $dir/server.prev.log" >&2; exit 1; }
  write_env "$dir"
}

stop() {
  local dir
  dir="$(data_dir "${1:-}")"
  local pid
  pid="$(cat "$dir/server.pid" 2>/dev/null || true)"
  if [[ -n $pid ]] && owns "$pid" "$dir"; then
    stop_pid "$pid"
  fi
  # Agent runs outlive the server (each under its own ia-shim, which writes runs/<id>/shim.pid and the agent's pid):
  # stop those too, or a fake agent waiting for more input runs on.
  for run in "$dir"/runs/*/; do
    [[ -d $run ]] || continue
    local shim agent
    shim="$(cat "$run/shim.pid" 2>/dev/null || true)"
    agent="$(cat "$run/pid" 2>/dev/null || true)"
    [[ -n $shim ]] && owns "$shim" "$dir" || continue
    # The agent leads its own process group.
    [[ -n $agent ]] && stop_pid "$agent" "-$agent"
    stop_pid "$shim"
  done
  # 6.1: terminals outlive the server too, on the data folder's own tmux server (its socket in the data folder, never
  # the default server or another board's): end it, with its sessions.
  [[ -S $dir/tmux.sock ]] && command -v tmux >/dev/null && tmux -S "$dir/tmux.sock" kill-server 2>/dev/null || true
  # A process the server started (a git command) may still be writing in it for a moment: "Directory not empty".
  rm -rf "$dir" 2>/dev/null || { sleep 0.5; rm -rf "$dir"; }
  # The snapshot copy-live-board.sh imported from, beside the data dir.
  [[ -f $dir-legacy-source/.huntaway-legacy-source ]] && rm -rf "$dir-legacy-source"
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
