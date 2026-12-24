# Huntaway on your phone, drawn natively

`apps/android` is Huntaway's phone app for Android as one Rust program on [Rune](https://github.com/anomalyco/rune),
which draws every pixel itself on the phone's GPU. It has the screens, words and behaviour of
[apps/mobile](../mobile/README.md) (the five tabs, a task's thread, prompts, questions and plans, New task, pairing a
phone): that README says what each shows. Both can be installed at once: this one's application id is
`nz.huntaway.rune`.

```
crates/a2ui        interactive replies: packages/a2ui in Rust, held to it by fixtures that its tests write; no UI
crates/client      the board over its RPC, and the pure rules of apps/mobile/src/logic; no UI
crates/desktop     the desktop app, on the same client (its README.md)
crates/platform    what Rune has no part for, through one JNI bridge: web views and speech recognition
src/               the app: state.rs (the one State), shell.rs, ui.rs, theme.rs, screens/ (a file each), scenes.rs
android/           the Kotlin of that bridge, the icon and the theme; rune.toml says what is packed
```

A plugin's page (a document) is untrusted HTML, so it runs in a web view of its own that can reach no file, cookie,
storage or window, under the policy the web app gives it, and asks the app for everything through `huntaway.*`. The web
view lies over the place the screen keeps for it, above everything Rune draws, so `src/screens/page.rs` hides it when a
sheet or another screen is up.

## Connecting

As in apps/mobile: Connect lists the boards on the phone's Wi-Fi, and Settings → Network access → Pair a phone on the
board gives the PIN; or type an address, or a link with its token. The link is kept encrypted with a key of Android's
keystore and is in no backup. `127.0.0.1` is the phone itself: an emulator reaches the computer at `10.0.2.2`.

`huntaway://t/<task id>` and `huntaway://docs/<path>` open a task or a page in the app.

## Running it

Rust comes from `rust-toolchain.toml` by itself (rustup). From `apps/android`:

```sh
cargo run                                          # a phone-sized window on the desktop
scripts/android.sh run --abi x86_64                # build, install and open it on an emulator
scripts/android.sh run                             # the same on a phone over USB (arm64)
scripts/android.sh build --release --compact       # the smallest APK, in target/android
```

`scripts/android.sh` needs a JDK (17 or newer) and an Android SDK with a platform, build-tools and an NDK, and finds
them in their usual places (`JAVA_HOME` and `ANDROID_HOME` say otherwise). It fetches the rest once into `target/tools`:
Rune's CLI at the revision `Cargo.toml` pins, and the Kotlin compiler. There is no Gradle. `--serial <device>` picks one
of several devices, and flags it doesn't know go to `rune android`.

An APK is signed with a debug key kept in `target/android/debug.keystore` (a `cargo clean` loses it), unless `RUNE_ANDROID_KEYSTORE`, `RUNE_ANDROID_STORE_PASS` and
`RUNE_ANDROID_KEY_ALIAS` give another. A phone takes an update only with the key it was installed with; uninstall the app first after a change of key.

## Checking it

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
- `--list-scenes` names the app's states with a made-up board (`src/scenes.rs`), and `--snap` draws one without a window
  or a server. Both need Rune's `tooling` feature: without it the flags are ignored and the app's window opens.

  ```sh
  cargo run --features rune/tooling -- --list-scenes
  cargo run --features rune/tooling -- --scene tasks --snap $TMPDIR/tasks.png --size 412x880
  ```

- Against a real board, start a test server from the top of the checkout (`scripts/test-server.sh --seed --demo
  --fake-claude > $TMPDIR/server-env`) and connect to its address.
- Web views and dictation are only there on Android: the desktop window offers a page in the browser instead and hides
  the microphone. In a debug APK the pages can be inspected from Chrome (`chrome://inspect`); `adb logcat -s Rune` has
  the app's own output.

## Cranelift

Every profile generates code with [Cranelift](https://github.com/rust-lang/rustc_codegen_cranelift) rather than LLVM,
which is why the toolchain is a pinned nightly. What that means here:

- **A panic ends the app.** Cranelift's code doesn't unwind: `catch_unwind` catches nothing, a thread that panics takes
  the process with it, and nothing is dropped on the way. Don't rely on either, in tests too.
- **x86 instructions it doesn't know** end the app when they are reached. `rune-cpu-boot` uses some, so `Cargo.toml` has
  LLVM build that one crate; `serde_json` does from 1.0.147 on (its floats), so `crates/client` holds it below that.
  Look for more after an update; this should print nothing:

  ```sh
  strings -a target/*-linux-android/*/libhuntaway.so | grep "is not yet supported"
  ```

  An arm64 build has none.

- **It is bigger.** Cranelift inlines little and has no LTO. The stripped release library was 113 MB for x86_64
  against 50 MB from LLVM at the same `opt-level` (33 MB and 23 MB compressed), and it is 91 MB for arm64: an APK of
  98 MB, or 30 MB with `--compact`. One codegen unit a crate and folding identical functions (`.cargo/config.toml`)
  took a fifth off. `CARGO_PROFILE_RELEASE_CODEGEN_BACKEND=llvm` builds with LLVM instead.
- Dependencies are built without debug assertions in the dev profile, for one of Rune's that fails when it shouldn't
  (`Cargo.toml` says which).
- Dependencies are optimised in the dev profile too: that halves the time to draw a frame for about a minute more on the
  first build.

## What differs from apps/mobile

- Android only (and a desktop window for work on it).
- A plugin's section in a task's Details isn't shown: a native web view can't scroll inside a sheet that Rune draws.
- Off Android there are no plugin pages and no dictation.
