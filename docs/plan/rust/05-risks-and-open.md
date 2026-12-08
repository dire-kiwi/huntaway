# 5. What to check early, risks, open questions

## To check early

Each is checked, as a test or a measurement, by the task named, before anything is built on it.

| What | Why it matters | Checked in |
| --- | --- | --- |
| Cranelift compiles the whole graph (`wgpu`, `naga`, `rusqlite`, TLS, `tokio`) and the tests pass under it | An `std::arch` intrinsic Cranelift does not implement fails at run time, not at build time | R0.1 |
| `[profile.dev.package.<crate>] codegen-backend = "llvm"` works for one crate | It is how a crate Cranelift cannot compile is handled | R0.1 |
| The pinned `gpui_web` is what this plan read | The plan read Zed `62682eb` (the Cargo checkout on this machine), not `9fa23a0c` | R0.4 |
| Effect RPC's messages as the TypeScript server sends them: `Request` (with headers), `Chunk`, `Exit` with its `Cause`, `Ack`, `Ping`/`Pong`, `Interrupt`, and the schemas' encodings (`DateTime`, `Option`, branded ids, tagged errors) | The wire must be byte-compatible enough for the TypeScript client to decode every Rust answer | R0.3, from recorded messages |
| `rusqlite`'s bundled SQLite is no older than Node's (3.54.0 under Node 26.12 here) | A file written by the newer one may not open in the older | R0.2 |
| WebGPU on SwiftShader runs in headless Chromium in CI; else WebGL2 | The screenshot tier needs a renderer that does not depend on the runner's GPU | R0.5 |
| The pixel threshold separates layout mistakes from glyph edges | If text alone exceeds 2 %, the thresholds are wrong, not the port | R0.5, on two static screens |
| `gpui_web` without threads is fast enough for the board of 3,600 tasks (the snapshot, a thread of a thousand items, a large diff) | Threads need cross-origin isolation, which frames may not survive | R0.4, G2.2, G4.1 |
| The accessibility mirror: Playwright finds by role and text, its actionability checks pass, a click lands on the canvas, typing reaches a focused field | It is the accessibility of the page and the way the 125 `tests/ui` files drive it | G0.3 |
| A frame (`<iframe>`) under a GPUI popover is clipped out | Otherwise menus and modals hide behind plugin pages and HTML pages | G0.3 |
| IME composition (a CJK input method) and dead keys in `TextArea` on `gpui_web` | The composer is where users type most | G1.2 |
| transcribe.cpp builds from `cargo` (cmake) on every release platform | Speech needs it; `transcribe-cpp` on npm ships prebuilt binaries | R7.10 |

## Risks

| Risk | What limits it |
| --- | --- |
| Two code bases for the length of the port, the TypeScript still changing (it merges many pull requests a week) | The wire and folder tiers compare the two on every pull request; a TypeScript feature after its area is ported is a task of its own; a schema change is made in both at once; features freeze in TypeScript at R9.5 and G6.3 |
| The two servers drift on a format no tier exercises (a rarely written column, a file only an old run has) | The column cases per family, the folder tier's scenario writing every family, and `--record`ed fixtures from a copy of a real board (made by the user, scrubbed, as `copy-live-board.sh` does) |
| "Exactly like the web UI" is read as pixel-exact, which two text rasterisers cannot give | The thresholds and the layout check ([03-testing.md](03-testing.md#thresholds)), calibrated early and only lowered; the open question below |
| `gpui_web` is young (7,887 lines; `TODO-Wasm` notes in its dispatcher; one window; no accessibility, history, pickers or sockets) | Pinned; what it lacks is ours in `huntaway-web`, not patches to it; a move of the pin is a task of its own with the whole compare run |
| Upstream GPUI changes its API between pins | Pinned; `huntaway-widgets` is the only crate most views touch |
| The widgets the browser gave for free (text input, selection, Markdown, an editor, a terminal) are each a project | Sized as tasks of their own (G1.2, G1.3, G3.6, G4.3) and scoped to what the React app uses of them, not to an IDE's needs |
| The canvas page loses browser features: find in page, spell-check, extensions that read the DOM | Listed in [02-ui.md](02-ui.md#what-a-canvas-page-loses); the accessibility mirror gives back what it can |
| Cranelift's code is slow in debug, so tests that time things (hooks' start, the follower's throughput) fail under it | Measurements run on `--release`; tests assert behaviour, not time |
| A wasm build of the whole UI is large and slow to load | A size budget in CI from R0.4; `opt-level = "z"`, `lto`; fonts loaded on demand |
| The plugin host keeps Node on the host | The proposal below is built (R7.13, `apps/plugin-host`): a host without Node, or without `pnpm install`, runs no plugins and says so in its log |
| Agents write Rust that compiles but is not idiomatic, or `unsafe` without need | Clippy at `-D warnings`, `unsafe_code = "forbid"` in every crate but `huntaway-store` (none needed there either, to check) and the shim; the conventions in a `docs/rust.md` written by R0.1 |

## Open questions

For the user. Each has a proposal; the plan follows the proposal until told otherwise.

On 30 November 2026 the user asked for the whole port to be done in HE-141 without stopping, and answered none of
these, so each proposal below is what is built. A later answer changes the plan page and the code in the same change.

1. **"Cranelift for the compiler."** Read as: Cranelift is rustc's code generator for native debug builds and tests,
   LLVM for release builds and the wasm32 build (Cranelift has no wasm32 backend). If it meant something else
   (Cranelift for releases too, accepting slower code; or Cranelift inside the product, as a JIT for workflows or
   plugins), say which.
2. **Zed's GPL crates.** Zed's `editor`, `ui`, `markdown` and `terminal_view` are GPL-3.0-or-later; Huntaway is MIT.
   Proposed: write our own widgets and editor on the Apache-2.0 `gpui` (G1, G3.6, G4.3), and refuse GPL dependencies
   in CI. The other way is to license Huntaway GPL-3.0 and use them; they are still not built for wasm.
3. **What "exactly like the web UI" accepts.** Proposed: under a pixel threshold per kind of screen (1.5 % to 4 %
   of pixels, anti-aliased pixels not counted) and every named element within 2 to 3 px of its place, with the diff
   images in each pull request. Pixel-exact is not possible across Chromium's and GPUI's text rasterisers.
   G6.1 found text alone exceeds the kinds' thresholds where text is dense: the guide, laid out to the pixel (0.03 %
   outside text), measures 3.3 % to 5.3 % on a desktop and 6 % to 8 % on a phone, and settings tabs 2 % to 4 % on a
   phone ([03-testing.md](03-testing.md#the-phone)). Proposed: such screens be held by their outside-text measure,
   with the overall one only lowered.
4. **Fonts.** The React app asks for Inter and does not ship it, so it draws in whatever the machine falls back to.
   Proposed: ship Inter (OFL) in the React app as it ships JetBrains Mono, so both apps draw the same faces. On a
   machine without Inter this changes how the React app looks today.
5. **Plugins.** The docs plugin is TypeScript running on the server's Effect. Proposed: a Node plugin host that the
   Rust server starts, which keeps the docs plugin as it is, at the cost of Node on the host. Alternatives: port the
   docs plugin (and its renderer) to Rust in `dire-kiwi/docs`; or a new plugin API on WebAssembly (`wasmtime`),
   which every plugin would be rewritten for. Built as proposed in R7.13
   ([01-crates.md](01-crates.md#as-built-in-r713-the-plugin-host)).
6. **The phone app.** Proposed: keep `apps/mobile` (Expo, React Native) as it is: it speaks the same protocol and
   works with a Rust host. Later, and open: the wasm web build as the phone's app, or GPUI on iOS (no Android).
7. **The desktop app.** Proposed: a native GPUI app (`huntaway-desktop`) in place of Electron, after the web UI. It
   cannot have the `<webview>` browser pane (a task's browser is then the host's stream, as on every other client),
   and frames need `wry` (macOS, Windows) or a stream from the host's Chrome (Linux). Or keep Electron as a shell
   around the web build. **Decided: the proposal** (G6.2, built in HE-141: [02-ui.md](02-ui.md#as-built-the-desktop-app-g62)).
   No `wry`: on Linux it needs WebKitGTK and can't be a child of a Wayland window, so frames natively offer to open
   in the system browser, as the native board does everywhere.
8. **What "pure Rust" allows in the browser.** The generated `wasm-bindgen` glue, `index.html`, the service worker
   (`sw.js`, for web push), a few lines of audio worklet for dictation, and the content of frames (plugin pages,
   agents' HTML pages) are not Rust. Proposed: allowed, as everything written by hand is Rust. Mermaid's diagrams are
   rendered by the host's headless Chrome rather than by mermaid.js in the page; say if the page may run mermaid.js.
9. **`import-legacy`.** Proposed: not ported (4,402 lines); a machine still on the legacy board switches with the
   TypeScript server first. As built (R9.3): `huntaway-rs import-legacy` takes the flags and says it isn't ported,
   exit 1; a rehearsal folder the TypeScript importer made is served read-only by the Rust host (R9.4).

R9.1, R9.3, R9.4 left out, each saying so where a user meets it: effect/cli's `--wizard` (interactive prompts) and
`--completions`' shell scripts; the read-only server's narrowed spawner (`ReadOnlySpawner`: git's reading
subcommands only, under `GIT_OPTIONAL_LOCKS=0`) and refusing HTTP client, which the Rust host's areas, spawning and
fetching through their own crates, don't share: a rehearsal runs no loop and only the board's reads, and
`scripts/rehearsal-check.mjs` finds the repository and the old folder unchanged after every read and change of the
contract; a paired device's open streams on the host ended when it is unpaired (its next call is
refused); and the launcher tests that stand a fake program in for node (`HUNTAWAY_NODE`), which
`HUNTAWAY_IMPL=rust` doesn't run.
10. **Why the old server left Rust.** The old repository had a Rust server (`server/src/`), ported to TypeScript in
    HA-174 and removed in HA-179 (`apps/server/PORTING.md` there). This plan does not know why. If the reason was one
    this port would meet again (agents' speed in Rust, compile times, a library), it changes the plan.
11. **One track or two.** Proposed: the host and the UI in parallel, each checked against the TypeScript side. The
    other way is the host first, which gets a Rust board in daily use sooner and the GPUI UI later.
12. **Fonts for other scripts on the web page.** Chinese, Japanese, Korean, Thai and Arabic are drawn as boxes: the page
    draws its own text and the browser doesn't give it the system's fonts. Proposed: Noto's faces for them on the host
    (several MB for Chinese, Japanese and Korean), fetched the first time a page has a character of one. Not built.

Settings screens over their kind's 1.5 % (HE-141, G5.1 and G5.2, `tests/parity/ui-cases.json`): `settings.plugins`
(1.65 % since G5.5 drew the plugins' frames), `settings.host` and `agents.host` (2.38 % and 2.54 %, 0.12 % and 0.55 %
outside text: glyph edges in long paragraphs drawn at fractional baselines, and a paragraph wrapping a word sooner),
and `project.prompts` (2.59 %: huntaway-editor's text areas wrap a word sooner than Chromium's textareas). G5.5's
`spaces.teleport` (1.58 %, 0.06 % outside text): the React page blurs the host page behind the dialog
(`backdrop-blur`), which GPUI can't; the dialog's own share is 0.58 %.

## Not verified

Read or reasoned for this plan, not run:

- Anything built: no Rust in this plan was compiled. The foundations (R0.1 to R0.4) are being built beside it.
- `gpui_web` at the pinned revision; what this plan says of it was read at Zed `62682eb`.
- The cost of Cranelift's debug builds against LLVM's for this workspace, and how much faster they compile.
- That Playwright's actionability checks pass through forwarded pointer events (G0.3).
- That WebGPU runs on SwiftShader in headless Chromium on GitHub's runners.
- The thresholds: proposed, not measured.
- That `alacritty_terminal`, `comrak`, `syntect` with `fancy-regex`, `ropey` and `croner` build for wasm32 where the
  web build needs them (`alacritty_terminal` is used natively and in the browser).
- That the docs plugin runs unchanged in a Node plugin host: checked in R7.13 (its pages, calls, MCP server and
  migrations, through the wire, mcp-diff and folder-swap).
