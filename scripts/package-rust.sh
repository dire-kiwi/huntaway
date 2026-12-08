#!/usr/bin/env bash
# Puts together a release of the Rust server (HE-141, R9.2; docs/plan/rust/04-milestones.md, R9) from this checkout:
# a folder that runs on its own, in the layout scripts/package-server.sh gives the TypeScript server's, so that a host
# installs, smoke-tests, updates onto and rolls back from either the same way (huntaway-update's `releases`, R9.1), and
# the tarball.
#
#   scripts/package-rust.sh <out dir> [<node binary>]
#
#   <out dir>/huntaway          apps/server/bin/huntaway, the launcher, which runs huntaway-rs beside it: the package's
#                               copy sets HUNTAWAY_IMPL=rust whatever the environment says (no server/ is beside it),
#                               and points the Rust server at the plugin host and Node below (see the lines it adds)
#   <out dir>/huntaway-rs       target/release/huntaway-rs (cargo build --release --locked: LLVM, the release profile)
#   <out dir>/ia-shim           target/release/ia-shim
#   <out dir>/approval-hook, gh-hook, gh-run
#                               rust/hooks' hook programs (huntaway-rs runs the same hooks as its own subcommands, which
#                               is what the launcher's `huntaway approval-hook …` execs; these start without the server)
#   <out dir>/huntaway-speech-worker
#                               the speech engine, which huntaway-rs looks for beside itself. It loads transcribe.cpp's
#                               library, which isn't in the package: TRANSCRIBE_LIBRARY names it (the
#                               @transcribe-cpp/<os>-<arch> package's libtranscribe), else voice input says it has none
#   <out dir>/build.json        {"version": …, "commit": …, "server": "rust"}: what the server reports itself as
#   <out dir>/ui/               apps/web/dist (pnpm build, which this runs): the React UI, which the server serves to a
#                               page whose `huntaway_ui` cookie says `react` (G6.3: kept one release as the way back)
#   <out dir>/web/              rust/web/dist (rust/web/build.sh, which this runs; wasm-opt -Oz on its wasm when
#                               wasm-opt is on the PATH): the GPUI board, which the server serves at / (G6.3).
#                               HUNTAWAY_PACKAGE_WEB=0 leaves it out, and the React app is served at / instead
#   <out dir>/skills/           skills/: the board's built-in skills
#   <out dir>/plugin-host/      apps/plugin-host compiled to .js (src/main.js), with its production node_modules (the
#                               docs plugin, effect, @huntaway/plugin compiled to .js): the Node program huntaway-rs
#                               starts for the TypeScript plugins (huntaway_mcp::plugins)
#   <out dir>/node/bin/node     only with <node binary>: the Node the plugin host runs on (HUNTAWAY_NODE). Without
#                               it, the plugin host runs on the node on the PATH (HUNTAWAY_NODE), and a host with no
#                               Node 24 runs no plugins, which its log says
#   <out dir>/huntaway-desktop  only with HUNTAWAY_PACKAGE_DESKTOP=1: the GPUI desktop app (rust/desktop), which starts
#                               the `huntaway` beside it
#
# and beside <out dir>, <name>-<version>-<os>-<arch>.tar.gz (one top folder of that name) and its .sha256, <name> being
# $HUNTAWAY_PACKAGE_NAME (default huntaway-server: the asset hosts update from; the release workflow attaches it as
# huntaway-rs-server until the host switch, R9.5). <os> is linux or mac, <arch> x64 or arm64.
#
# VERSION sets the version (default: apps/server/package.json's, as for the TypeScript package), HUNTAWAY_BUILD_COMMIT the commit (default: HEAD).
# Needs cargo, the workspace's dependencies (`pnpm install`), and for web/ the wasm32 target and wasm-bindgen's CLI
# (rust/web/build.sh says which). Nothing in the package is a symbolic or hard link, which installing a release refuses.
# scripts/package-rust-check.sh checks the package.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# The launcher, as the TypeScript package has it, with what a Rust package needs set before its first line that reads
# them: it runs huntaway-rs (HUNTAWAY_IMPL=rust, which it keeps in the environment, so the hooks and restarts it runs
# are Rust too), and huntaway-rs finds the plugin host and its Node here. They're set whatever the environment says,
# as HUNTAWAY_IMPL is: a release execs the next one (Update, Roll back, the startup's choice) with its environment, and
# the next one runs its own plugin host and Node, not the first release's (which a later update prunes). The launcher
# doesn't pass on a variable that names its own release's files (apps/server/bin/huntaway, before it execs), and
# install-service leaves both out of the unit (huntaway-update's service::ONCE). scripts/package-rust-test.sh tests it.
preamble='# scripts/package-rust.sh: a Rust release. huntaway-rs beside this script is the server, whatever HUNTAWAY_RS_BIN
# or HUNTAWAY_IMPL say (as a TypeScript release runs its own); the plugin host is in plugin-host/, on node/bin/node when
# there is one, whatever HUNTAWAY_PLUGIN_HOST and HUNTAWAY_NODE say.
HUNTAWAY_IMPL=rust
export HUNTAWAY_IMPL
unset HUNTAWAY_RS_BIN
if [ -f "$here/plugin-host/src/main.js" ]; then
  HUNTAWAY_PLUGIN_HOST=$here/plugin-host/src/main.js
  export HUNTAWAY_PLUGIN_HOST
fi
if [ -x "$here/node/bin/node" ]; then
  HUNTAWAY_NODE=$here/node/bin/node
  export HUNTAWAY_NODE
fi'
# write_launcher <file>: apps/server/bin/huntaway with the preamble after its `here=` line.
write_launcher() {
  # Through the environment: macOS's awk refuses a -v value of more than one line.
  preamble="$preamble" awk '{ print } /^here=\$\(dirname "\$self"\)$/ && !done { print ENVIRON["preamble"]; done = 1 } END { if (!done) exit 1 }' \
    "$root/apps/server/bin/huntaway" > "$1" ||
    { echo "apps/server/bin/huntaway has no 'here=\$(dirname \"\$self\")' line to add the Rust package's settings after" >&2; exit 1; }
  chmod 755 "$1"
}
# `--launcher <file>` writes the package's launcher only (scripts/package-rust-test.sh, the releases e2e test).
if [[ ${1:-} == --launcher ]]; then
  write_launcher "${2:?usage: $0 --launcher <file>}"
  exit 0
fi

out=${1:?usage: $0 <out dir> [<node binary>]}
node_bin=${2:-}
if [[ -n $node_bin ]]; then
  [[ -x $node_bin ]] || { echo "no node at $node_bin" >&2; exit 1; }
  # The Node binary itself, not a version manager's shim for it (as package-server.sh, HA-270).
  node_bin=$("$node_bin" -p process.execPath)
fi
tsc="$root/node_modules/typescript/bin/tsc"
[[ -x $tsc ]] || { echo "install the dependencies first: pnpm install" >&2; exit 1; }
version=${VERSION:-$(node -p 'require(process.argv[1]).version' "$root/apps/server/package.json")}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "VERSION isn't semver: $version" >&2; exit 1; }
commit=${HUNTAWAY_BUILD_COMMIT:-$(git -C "$root" rev-parse HEAD)}
case $(uname -s) in Linux) platform=linux ;; Darwin) platform=mac ;; *) platform=$(uname -s | tr '[:upper:]' '[:lower:]') ;; esac
case $(uname -m) in x86_64 | amd64) arch=x64 ;; aarch64 | arm64) arch=arm64 ;; *) arch=$(uname -m) ;; esac
name="${HUNTAWAY_PACKAGE_NAME:-huntaway-server}-$version-$platform-$arch"
started=$(date +%s)

(cd "$root" && pnpm build > /dev/null)
crates=(-p huntaway-server -p huntaway-hooks -p huntaway-speech-worker)
[[ ${HUNTAWAY_PACKAGE_DESKTOP:-0} == 1 ]] && crates+=(-p huntaway-desktop)
# ia-shim is the root's workspace, the rest rust/'s; both build into target/.
(cd "$root/rust" && cargo build --release --locked "${crates[@]}" --quiet)
(cd "$root" && cargo build --release --locked -p ia-shim --quiet)
target=${CARGO_TARGET_DIR:-$root/target}/release
if [[ ${HUNTAWAY_PACKAGE_WEB:-1} != 0 ]]; then
  "$root/rust/web/build.sh" > /dev/null
  if command -v wasm-opt > /dev/null; then
    wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals \
      "$root/rust/web/dist/huntaway_web_bg.wasm" -o "$root/rust/web/dist/huntaway_web_bg.wasm"
  else
    echo "package-rust: no wasm-opt on the PATH: web/'s wasm is wasm-bindgen's, not optimized further" >&2
  fi
fi

rm -rf "$out"
mkdir -p "$out"
out=$(cd "$out" && pwd)
scratch=$(mktemp -d "${TMPDIR:-/tmp}/package-rust.XXXXXX")
trap 'rm -rf "$scratch"' EXIT

write_launcher "$out/huntaway"

for bin in huntaway-rs ia-shim approval-hook gh-hook gh-run huntaway-speech-worker; do
  cp "$target/$bin" "$out/$bin"
done
[[ ${HUNTAWAY_PACKAGE_DESKTOP:-0} == 1 ]] && cp "$target/huntaway-desktop" "$out/huntaway-desktop"
cp -R "$root/apps/web/dist" "$out/ui"
[[ ${HUNTAWAY_PACKAGE_WEB:-1} != 0 ]] && cp -R "$root/rust/web/dist" "$out/web"
cp -R "$root/skills" "$out/skills"
printf '{ "version": "%s", "commit": "%s", "server": "rust" }\n' "$version" "$commit" > "$out/build.json"

# The plugin host and the workspace package it runs (@huntaway/plugin), compiled to .js by TypeScript's compiler as
# package-server.sh compiles the server: Node strips no types under node_modules.
cat > "$scratch/tsconfig.json" << EOF
{
  "extends": "$root/tsconfig.base.json",
  "compilerOptions": {
    "noEmit": false,
    "rewriteRelativeImportExtensions": true,
    "removeComments": true,
    "types": ["node"],
    "typeRoots": ["$root/apps/plugin-host/node_modules/@types"],
    "plugins": [],
    "rootDir": "$root",
    "outDir": "$scratch/js"
  },
  "include": ["$root/apps/plugin-host/src", "$root/packages/plugin/src"],
  "exclude": ["$root/**/*.test.ts"]
}
EOF
"$tsc" -p "$scratch/tsconfig.json"
mkdir -p "$out/plugin-host"
mv "$scratch/js/apps/plugin-host/src" "$out/plugin-host/src"
[[ -f $out/plugin-host/src/main.js ]] || { echo "tsc didn't write plugin-host/src/main.js" >&2; exit 1; }
node -e 'const fs = require("node:fs"); const p = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
  p.version = process.argv[2]; delete p.devDependencies; delete p.scripts;
  fs.writeFileSync(process.argv[3], JSON.stringify(p, null, 2) + "\n")' "$root/apps/plugin-host/package.json" "$version" "$out/plugin-host/package.json"
# Its production dependencies as plain folders (copied, not moved: pnpm's files are hard links into its store).
(cd "$root" && pnpm --filter huntaway-plugin-host deploy --prod --config.inject-workspace-packages=true --config.node-linker=hoisted "$scratch/deploy" > /dev/null)
modules="$out/plugin-host/node_modules"
cp -R "$scratch/deploy/node_modules" "$modules"
rm -rf "$modules/.bin" "$modules/.pnpm" "$modules/.modules.yaml" "$modules"/.pnpm-workspace-state* "$modules/@types" "$modules/undici-types"
find "$modules" -type f \( -name '*.ts' -o -name '*.mts' -o -name '*.cts' -o -name '*.map' -o -name '*.tsbuildinfo' \) -delete
dir="$modules/@huntaway/plugin"
[[ -d $dir ]] || { echo "pnpm deploy left out @huntaway/plugin" >&2; exit 1; }
rm -rf "$dir"
mkdir -p "$dir"
mv "$scratch/js/packages/plugin/src" "$dir/src"
node -e 'const fs = require("node:fs"); const p = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
  const js = (v) => typeof v === "string" ? v.replace(/\.ts$/, ".js") : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, js(x)]));
  p.exports = js(p.exports); delete p.devDependencies; delete p.scripts;
  fs.writeFileSync(process.argv[2], JSON.stringify(p, null, 2) + "\n")' "$root/packages/plugin/package.json" "$dir/package.json"
find "$modules" -type d -empty -delete

if [[ -n $node_bin ]]; then
  mkdir -p "$out/node/bin"
  cp "$node_bin" "$out/node/bin/node"
  node_dir=$(dirname "$(dirname "$node_bin")")
  [[ -f $node_dir/LICENSE ]] && cp "$node_dir/LICENSE" "$out/node/LICENSE"
fi
chmod 755 "$out/huntaway" "$out/huntaway-rs" "$out/ia-shim" "$out/approval-hook" "$out/gh-hook" "$out/gh-run" "$out/huntaway-speech-worker"

links=$(find "$out" -type l -o -type f -links +1)
[[ -z $links ]] || { echo "the package has symbolic or hard links, which installing a release refuses:" >&2; echo "$links" >&2; exit 1; }
got=$(env -u HUNTAWAY_IMPL -u HUNTAWAY_RS_BIN "$out/huntaway" --version)
[[ $got == "huntaway $version" ]] || { echo "the package's huntaway --version says '$got', not 'huntaway $version'" >&2; exit 1; }

# The tarball: one top folder named for the release (tar -h follows the link to <out dir>; the package has no other).
parent=$(dirname "$out")
tarball="$parent/$name.tar.gz"
ln -s "$out" "$scratch/$name"
tar -C "$scratch" -chzf "$tarball" "$name"
# What installing a release checks (huntaway-update's releases::rules: one top folder, no absolute or .. entries,
# only files and folders, huntaway, ia-shim and ui/index.html in it), and the Rust server and the skills.
entries=$(tar -tzf "$tarball")
awk -v top="$name" '$0 !~ "^" top "(/|$)" || $0 ~ /(^|\/)\.\.(\/|$)/ { print "an entry outside " top "/: " $0; bad = 1 }
  END { exit bad }' <<< "$entries" >&2 || exit 1
tar -tvzf "$tarball" | awk '$1 !~ /^[-d]/ { print "not a file or folder: " $0; bad = 1 } END { exit bad }' >&2 || exit 1
for f in huntaway huntaway-rs ia-shim ui/index.html plugin-host/src/main.js skills/learning-guide/SKILL.md skills/learning-quiz/SKILL.md; do
  grep -qxF "$name/$f" <<< "$entries" || { echo "$tarball has no $name/$f" >&2; exit 1; }
done
if command -v sha256sum > /dev/null; then sum=$(sha256sum "$tarball"); else sum=$(shasum -a 256 "$tarball"); fi
printf '%s  %s\n' "${sum%% *}" "$name.tar.gz" > "$tarball.sha256"

size() { du -sk "$1" | awk '{ printf "%.0f MB", $1 / 1024 }'; }
echo "packaged huntaway $version ($commit, Rust) in $out: $(size "$out"), of which huntaway-rs $(size "$out/huntaway-rs"), plugin-host/ $(size "$out/plugin-host")$([[ -d $out/web ]] && echo ", web/ $(size "$out/web")")$([[ -d $out/node ]] && echo ", node/ $(size "$out/node")")"
echo "$tarball: $(size "$tarball"), sha256 ${sum%% *}; took $(($(date +%s) - started)) s"
