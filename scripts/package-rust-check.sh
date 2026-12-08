#!/usr/bin/env bash
# Checks a Rust release package that scripts/package-rust.sh made, as the release workflow does before it ships it
# (scripts/release-check.sh's checks of the TypeScript package, for the Rust one):
#
#   scripts/package-rust-check.sh <release dir> [<version>]
#
# - `huntaway --version` prints `huntaway <version>` (default: build.json's), which a host installing it checks, with
#   no HUNTAWAY_IMPL in the environment (the package's launcher runs huntaway-rs by itself);
# - the packaged server starts on 127.0.0.1, on a free port (--port 0), on a fresh data folder under $TMPDIR, with no
#   agents, answers /api/health with this version and build.json's commit, serves the UI (web/'s GPUI build at /, ui/'s
#   React app behind the `huntaway_ui=react` cookie, G6.3), the wasm compressed, and starts the
#   plugin host from plugin-host/ (its docs plugin says it started), where there is a Node for it;
# - the approval hook answers through the packaged huntaway (huntaway-rs approval-hook), and the hook program beside it.
# It stops the server it started, by its PID, whatever happens, and removes its data folder.
set -euo pipefail

rel=$(cd "${1:?usage: $0 <release dir> [<version>]}" && pwd)
field() { sed -n "s/.*\"$1\": *\"\\([^\"]*\\)\".*/\\1/p" "$rel/build.json"; }
version=${2:-$(field version)}
commit=$(field commit)
fail() { echo "package-rust-check: $*" >&2; exit 1; }
# What the package runs on, and nothing of this shell's own Huntaway (an agent's shell names the live board's release).
clean=(env -u HUNTAWAY_IMPL -u HUNTAWAY_RS_BIN -u HUNTAWAY_EXE -u HUNTAWAY_PLUGIN_HOST -u HUNTAWAY_DATA_DIR -u HUNTAWAY_PORT)

got=$("${clean[@]}" "$rel/huntaway" --version)
[[ $got == "huntaway $version" ]] || fail "huntaway --version says '$got', not 'huntaway $version'"
for f in huntaway-rs ia-shim approval-hook gh-hook gh-run huntaway-speech-worker; do
  [[ -x $rel/$f ]] || fail "no $f in the package"
done
[[ -f $rel/ui/index.html && -f $rel/plugin-host/src/main.js && -z $(find "$rel/plugin-host/src" -name '*.ts' -print -quit) ]] ||
  fail "expected ui/index.html and the plugin host compiled to .js in plugin-host/src"
[[ ! -d $rel/web || (-f $rel/web/index.html && -f $rel/web/huntaway_web_bg.wasm) ]] || fail "web/ has no GPUI build"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/package-rust-check.XXXXXX")
pid=
cleanup() {
  if [[ -n $pid ]]; then
    kill -TERM "$pid" 2> /dev/null || true
    wait "$pid" 2> /dev/null || true
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
"${clean[@]}" "$rel/huntaway" serve --host 127.0.0.1 --port 0 --data-dir "$tmp/data" --no-agents --no-discovery > "$tmp/out" 2> "$tmp/log" < /dev/null &
pid=$!
port=
for _ in $(seq 600); do
  port=$(sed -n 's/^HUNTAWAY_READY {"port":\([0-9]*\).*/\1/p' "$tmp/out")
  [[ -n $port ]] && break
  kill -0 "$pid" 2> /dev/null || break
  sleep 0.1
done
[[ -n $port ]] || { cat "$tmp/log" >&2; fail "the packaged server didn't say it was ready"; }
url=http://127.0.0.1:$port
health=$(curl -fsS "$url/api/health")
echo "health: $health"
grep -q "\"version\":\"$version\"" <<< "$health" || fail "/api/health doesn't report version $version"
grep -q "\"commit\":\"$commit\"" <<< "$health" || fail "/api/health doesn't report build.json's commit $commit"
curl -fsS "$url/" | grep -qi '<html' || { cat "$tmp/log" >&2; fail "$url/ doesn't serve the UI (ui/index.html)"; }
# G6.3: the GPUI build at / where the package has it, the React app behind the `huntaway_ui=react` cookie.
react=$(curl -fsS -H 'cookie: huntaway_ui=react' "$url/")
cmp -s <(printf '%s' "$react") <(printf '%s' "$(cat "$rel/ui/index.html")") || fail "$url/ with huntaway_ui=react isn't ui/index.html"
if [[ -d $rel/web ]]; then
  cmp -s <(printf '%s' "$(curl -fsS "$url/")") <(printf '%s' "$(cat "$rel/web/index.html")") || fail "$url/ isn't web/index.html (the GPUI build)"
  echo "ui: the GPUI build at /, the React app behind huntaway_ui=react"
fi
# The GPUI board's wasm goes to a browser compressed, and is the file itself.
if [[ -f $rel/web/huntaway_web_bg.wasm ]]; then
  for encoding in br gzip; do
    headers=$(curl -fsS -o "$tmp/wasm" -D - -H "accept-encoding: $encoding" "$url/huntaway_web_bg.wasm" | tr -d '\r' | tr '[:upper:]' '[:lower:]')
    grep -qx "content-encoding: $encoding" <<< "$headers" && grep -qx 'content-type: application/wasm' <<< "$headers" ||
      fail "$url/huntaway_web_bg.wasm isn't sent as $encoding: $headers"
    echo "wasm: $(wc -c < "$tmp/wasm" | tr -d ' ') bytes as $encoding"
  done
  gzip -dc < "$tmp/wasm" | cmp -s - "$rel/web/huntaway_web_bg.wasm" || fail "the wasm sent as gzip isn't web/huntaway_web_bg.wasm"
fi
node=$rel/node/bin/node
[[ -x $node ]] || node=$(command -v node || true)
if [[ -n $node ]] && "$node" -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 24 ? 0 : 1)'; then
  for _ in $(seq 300); do
    grep -q 'plugin docs .* started' "$tmp/log" && break
    sleep 0.1
  done
  grep -q 'plugin docs .* started' "$tmp/log" || { cat "$tmp/log" >&2; fail "the plugin host didn't start the docs plugin"; }
  echo "plugins: $(grep -o 'plugin [a-z]* [0-9.]* started' "$tmp/log" | paste -sd, -)"
else
  echo "plugins: not checked (no Node 24 in the package or on the PATH)"
fi
kill -TERM "$pid"
wait "$pid" || true
pid=

# The approval hook through the launcher, as an agent CLI starts it, and the hook program: with no rules it lets the
# call through.
input='{"tool_name":"Bash","tool_input":{"command":"ls"},"session_id":"s","cwd":"/"}'
printf '%s' "$input" | "${clean[@]}" "$rel/huntaway" approval-hook '[]' > /dev/null || fail "the approval hook failed through huntaway"
printf '%s' "$input" | "${clean[@]}" "$rel/approval-hook" '[]' > /dev/null || fail "the approval-hook program failed"
echo "package-rust-check: $rel is huntaway $version (Rust) and runs"
