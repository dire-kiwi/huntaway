#!/usr/bin/env bash
# Builds the app's APK, or runs it on a phone or an emulator: `scripts/android.sh build|run [flags of rune android's]`.
# What it needs beyond a JDK (17+), the Android SDK and its NDK is fetched into target/tools the first time.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

KOTLIN=2.2.21
KOTLIN_SHA256=a623871f1cd9c938946948b70ef9170879f0758043885bbd30c32f024e511714
RUNE=https://github.com/anomalyco/rune
# The first of its lines: the tests' dependencies name it again.
RUNE_REV=$(sed -n '/^rune = /{s/.*rev = "\([0-9a-f]*\)".*/\1/p;q;}' Cargo.toml)

usage() {
  cat <<'HELP'
scripts/android.sh build [flags]   build the APK into target/android
scripts/android.sh run [flags]     build it, install it on the one connected device and open it
scripts/android.sh tools           only fetch what a build needs

  --abi <abi>        arm64-v8a (a phone; the default) or x86_64 (most emulators); both as arm64-v8a,x86_64
  --release          optimised
  --compact          the smallest download, unpacked when installed
  --serial <device>  which device, when several are connected (`adb devices`)
  …and the rest of `rune android build|run --help`
HELP
}

die() {
  echo "android.sh: $*" >&2
  exit 1
}

java_major() { "$1/bin/java" -version 2>&1 | sed -n '1s/.*version "\([0-9]*\).*/\1/p'; }

find_java() {
  local home on_path
  on_path=$(command -v javac || true)
  [ -z "$on_path" ] || on_path=$(dirname "$(dirname "$(readlink -f "$on_path")")")
  for home in "${JAVA_HOME:-}" "$on_path" "$HOME"/.local/share/mise/installs/java/{17,21} /usr/lib/jvm/* \
    /opt/android-studio/jbr "/Applications/Android Studio.app/Contents/jbr/Contents/Home"; do
    if [ -x "$home/bin/javac" ] && [ "$(java_major "$home")" -ge 17 ] 2>/dev/null; then
      export JAVA_HOME=$home PATH="$home/bin:$PATH"
      return
    fi
  done
  die "no JDK 17 or newer: install one, or set JAVA_HOME"
}

find_sdk() {
  local sdk
  for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk"; do
    if [ -d "$sdk/platforms" ]; then
      export ANDROID_HOME=$sdk PATH="$sdk/platform-tools:$PATH"
      [ -n "${ANDROID_NDK_LATEST_HOME:-}" ] || [ -d "$sdk/ndk" ] || die "no NDK in $sdk: sdkmanager 'ndk;27.1.12297006'"
      return
    fi
  done
  die "no Android SDK: install one with a platform, build-tools and an NDK, or set ANDROID_HOME"
}

fetch_tools() {
  local tools=$PWD/target/tools zip
  mkdir -p "$tools"
  if ! grep -qs "#$RUNE_REV" "$tools/.crates.toml"; then
    echo "Building Rune's CLI at ${RUNE_REV:0:9} (once)" >&2
    CARGO_TARGET_DIR=$PWD/target/cli cargo install --quiet --locked --force --git "$RUNE" --rev "$RUNE_REV" --root "$tools" rune-cli
  fi
  if [ ! -x "$tools/kotlinc/bin/kotlinc" ]; then
    echo "Fetching the Kotlin $KOTLIN compiler (once)" >&2
    zip=$tools/kotlinc.zip
    curl -fsSL --retry 3 -o "$zip" "https://github.com/JetBrains/kotlin/releases/download/v$KOTLIN/kotlin-compiler-$KOTLIN.zip"
    echo "$KOTLIN_SHA256  $zip" | sha256sum --check --quiet - || die "the Kotlin compiler fetched is not the one expected"
    unzip -q -o "$zip" -d "$tools"
    chmod +x "$tools/kotlinc/bin/kotlinc"
    rm "$zip"
  fi
  export PATH="$tools/bin:$tools/kotlinc/bin:$PATH"
}

command=${1:-}
[ $# -eq 0 ] || shift
case $command in
  build | run)
    find_java
    find_sdk
    fetch_tools
    exec rune android "$command" --require-symbol Java_nz_huntaway_rune_Bridge_start "$@"
    ;;
  tools)
    find_java
    find_sdk
    fetch_tools
    ;;
  -h | --help | help) usage ;;
  *)
    usage >&2
    exit 2
    ;;
esac
