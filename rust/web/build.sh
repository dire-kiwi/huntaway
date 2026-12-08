#!/usr/bin/env bash
# Builds the GPUI board for the browser into rust/web/dist/: index.html, huntaway_web.js and huntaway_web_bg.wasm, to
# serve as static files (any server; no special headers: gpui_web runs single-threaded here).
#
#   rust/web/build.sh            # release (LLVM, optimized): about 19 MB of wasm, 6.5 MB gzipped
#   rust/web/build.sh --debug    # a debug build: faster to build, several times bigger and slower
#
# Needs the wasm32 target (rust/rust-toolchain.toml installs it) and wasm-bindgen's CLI at the version of the wasm-bindgen
# crate in rust/Cargo.lock: `cargo install wasm-bindgen-cli --version <it>`.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
profile=release
[[ ${1:-} == --debug ]] && profile=debug

want=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$root/rust/Cargo.lock")
have=$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }') || true
if [[ $have != "$want" ]]; then
    echo "build.sh: wasm-bindgen ${have:-is not installed}; the wasm-bindgen crate is $want." >&2
    echo "  cargo install wasm-bindgen-cli --version $want" >&2
    exit 1
fi

# In rust/: cargo takes the nightly and the wasm32 flags from the folder it runs in.
cd "$root/rust"
args=(-p huntaway-web --target wasm32-unknown-unknown)
[[ $profile == release ]] && args+=(--release)
cargo build "${args[@]}"

dist=$here/dist
rm -rf "$dist"
mkdir -p "$dist"
wasm-bindgen --target web --no-typescript --out-dir "$dist" "$root/target/wasm32-unknown-unknown/$profile/huntaway_web.wasm"
# The page names its build (index.html's huntaway-build), as the React page's hashed scripts do.
sha256() { if command -v sha256sum > /dev/null; then sha256sum; else shasum -a 256; fi; }
build=$(cat "$here/index.html" "$dist"/huntaway_web.js "$dist"/huntaway_web_bg.wasm | sha256 | cut -c1-16)
sed "s/name=\"huntaway-build\" content=\"\"/name=\"huntaway-build\" content=\"$build\"/" "$here/index.html" > "$dist/index.html"
grep -q "content=\"$build\"" "$dist/index.html" || { echo "build.sh: index.html has no huntaway-build to fill in" >&2; exit 1; }
cp "$root/rust/widgets/assets/logo.svg" "$dist/icon.svg"
# G4.3: the page's Mermaid (rust/web/src/mermaid.rs loads it when a guide's diagram asks), apps/web's own copy.
mermaid=$(ls -d "$root"/node_modules/.pnpm/mermaid@*/node_modules/mermaid/dist/mermaid.min.js 2> /dev/null | head -1 || true)
if [[ -n $mermaid ]]; then cp "$mermaid" "$dist/"; else echo "build.sh: no mermaid.min.js (pnpm install): diagrams show their source" >&2; fi
# The React app's service worker, unchanged (push notifications, R7.11), and the icons its notifications name.
cp "$root/apps/web/public/sw.js" "$root/apps/web/public/icon-192.png" "$root/apps/web/public/badge-96.png" "$dist/"
# What makes the board installable (HA-13): the React app's manifest and the icons it names, unchanged.
cp "$root/apps/web/public/manifest.webmanifest" "$root/apps/web/public/icon-512.png" "$root/apps/web/public/icon-maskable-512.png" \
  "$root/apps/web/public/apple-touch-icon.png" "$dist/"
echo "built $dist ($(du -sh "$dist" | cut -f1)); serve it as static files, e.g. python3 -m http.server -d $dist -b 127.0.0.1 0"
