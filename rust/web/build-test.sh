#!/usr/bin/env bash
# Tests what build.sh leaves in dist/ besides the build itself: the .br and .gz files the servers send, which must be of
# the files beside them. It runs build.sh in a temp folder with stand-ins for cargo, wasm-bindgen and wasm-opt.
# Run: bash rust/web/build-test.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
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

# The files of the checkout that build.sh takes.
mkdir -p "$tmp/rust/web" "$tmp/rust/widgets/assets" "$tmp/apps/web/public" "$tmp/scripts" "$tmp/bin"
cp "$root/rust/Cargo.lock" "$tmp/rust/"
cp "$root/rust/web/build.sh" "$root/rust/web/index.html" "$tmp/rust/web/"
cp "$root/rust/widgets/assets/logo.svg" "$tmp/rust/widgets/assets/"
cp "$root"/apps/web/public/* "$tmp/apps/web/public/"
cp "$root/scripts/precompress.ts" "$tmp/scripts/"

want=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$root/rust/Cargo.lock")
printf '#!/bin/sh\n' > "$tmp/bin/cargo"
cat > "$tmp/bin/wasm-bindgen" << EOF
#!/bin/sh
[ "\$1" = --version ] && { echo "wasm-bindgen $want"; exit; }
while [ "\$1" != --out-dir ]; do shift; done
yes "\$TEST_BUILD wasm" | head -n 2000 > "\$2/huntaway_web_bg.wasm"
yes "\$TEST_BUILD script" | head -n 2000 > "\$2/huntaway_web.js"
EOF
cat > "$tmp/bin/wasm-opt" << 'EOF'
#!/bin/sh
while [ "$2" != -o ]; do shift; done
sed 's/wasm/optimized/' "$1" > "$3.new" && mv "$3.new" "$3"
EOF
chmod 755 "$tmp"/bin/*

dist=$tmp/rust/web/dist
# build <name> [<flag>]: build.sh's run as the build <name>.
build() { PATH="$tmp/bin:$PATH" TEST_BUILD=$1 "$tmp/rust/web/build.sh" ${2:+"$2"} > /dev/null 2>&1; }
# What the first line of a file of dist/ says, as a browser that gets its .br or .gz reads it.
br() { node -e 'process.stdout.write(require("node:zlib").brotliDecompressSync(require("node:fs").readFileSync(process.argv[1])))' "$dist/$1.br" | sed -n 1p; }
gz() { gzip -dc < "$dist/$1.gz" | sed -n 1p; }

build one
check "the wasm as brotli" "$(br huntaway_web_bg.wasm)" "one wasm"
check "the wasm as gzip" "$(gz huntaway_web_bg.wasm)" "one wasm"
check "the script as brotli" "$(br huntaway_web.js)" "one script"
check "the page as gzip, with its build's name" "$(gzip -dc < "$dist/index.html.gz" | cmp - "$dist/index.html" && echo same)" "same"

build two --package
check "a package's wasm is wasm-opt's" "$(sed -n 1p "$dist/huntaway_web_bg.wasm")" "two optimized"
check "and so is its brotli" "$(br huntaway_web_bg.wasm)" "two optimized"
check "and its gzip" "$(gz huntaway_web_bg.wasm)" "two optimized"

build three --debug
check "a debug build keeps no earlier build's" "$(find "$dist" -name '*.br' -o -name '*.gz')" ""

exit "$failed"
