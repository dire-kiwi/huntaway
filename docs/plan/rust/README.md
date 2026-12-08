# Huntaway in Rust: the plan

HE-141, 29 November 2026. Ported from this repository at `6679c77d` (`main`). Zed's GPUI pinned at
`9fa23a0cf0d173f29afc19998b029855ba298326`. Toolchain `nightly-2026-11-08`.

**The plan is to write Huntaway a second time, in Rust: the server as one tokio program, the web UI as GPUI views
drawn by WebGPU in the browser. The wire protocol, the database and the data folder stay exactly as they are, so a
Rust host opens a TypeScript host's folder, and during the port either UI runs against either server.** The
TypeScript code is the specification of behaviour, as the old repository was for the Effect port
([../README.md](../README.md)). This plan says where everything goes; the Effect plan's pages still say what
everything does.

The user asked for: "port huntaway effect to pure rust for both backend and frontend. i want you to use gpui (and
webgpu https://github.com/zed-industries/zed/tree/main/crates/gpui_wgpu) for the webui. I want you to use cranelift for
the compiler. The host should support the exact same database/file formats as the current one does, the UI should be
exactly like the web UI, please do screenshot comparisons when testing".

## In one page

- **Server**: `huntaway-rs`, one process per machine, as now. tokio, axum, rusqlite. The same CLI, flags and
  `HUNTAWAY_*` variables, the same ready line, the same exit-75 restart under `bin/huntaway`. Agents still run under
  `ia-shim`, unchanged, and still outlive the server. The areas of `apps/server/src` become about fifteen crates, in
  the dependency order of [06-server.md](../06-server.md#dependency-order), which Cargo now enforces.
- **Protocol**: unchanged. Effect RPC's NDJSON messages over `GET /api/rpc` (websocket) and `POST /api/rpc`, the same
  248 methods, the same `BoardEvent`s, the same MCP endpoints, webhooks and sockets. `huntaway-protocol` holds the
  contract's types in serde, checked against messages recorded from the TypeScript server.
- **Data**: unchanged. The same `board.db` with the same tables, the same named migrations recorded in the same
  `migrations` table, the same run folders and files. No importer. The Rust host and the TypeScript host can each be
  stopped and the other started on the same folder, until the TypeScript server is retired.
- **UI**: the React app's screens drawn again with GPUI. One crate of views (`huntaway-ui`) built twice: for the
  browser as WebAssembly on `gpui_web` and `gpui_wgpu` (the web UI, served by the host at `/`), and natively (the desktop
  app, later). Zed's own UI crates (`ui`, `editor`, `markdown`, `terminal`) are GPL-3.0 and are not used: the widgets
  are ours ([02-ui.md](02-ui.md)).
- **Parity** is checked four ways ([03-testing.md](03-testing.md)): the wire (the same requests to both servers, the
  answers compared), the folder (one writes, the other reads), the old tests' cases (ported), and the screens (the
  React page and the GPUI page at the same viewport on the same server, a diff image and a mismatch percentage, under a
  threshold per screen).
- **Compiler**: Cranelift for native debug builds and tests; LLVM for release builds and for every wasm32 build.
- **Work**: about 80 tasks in two tracks that run side by side: the host (R0 to R9) and the UI (G0 to G6)
  ([04-milestones.md](04-milestones.md)). After R1 the Rust host serves a real board read-only; after R5 a task goes
  from To do to Done on it; after G3 the board and a task's thread are drawn by GPUI.

## Decisions

Taken before this plan was written. Each is stated so a different answer is one message away; the ones to confirm
are also in [05-risks-and-open.md](05-risks-and-open.md#open-questions).

| Decision | Instead of | Because |
| --- | --- | --- |
| **"Cranelift for the compiler" is read as the codegen backend for native debug builds and tests** (`codegen-backend = "cranelift"` in `.cargo/config.toml`, the `rustc-codegen-cranelift-preview` component); release builds and the wasm32 build use LLVM | Cranelift everywhere; or Cranelift as a JIT inside the product | Cranelift has no wasm32 backend, and its code is slower than LLVM's optimised code. Its gain is compile time, which is what agents iterating on debug builds pay. **To confirm with the user** |
| A pinned nightly, `nightly-2026-11-08`, in `rust-toolchain.toml` | Stable | The Cranelift backend and `-Zcodegen-backend` are nightly only; `gpui_web`'s threads need `build-std` |
| Crates in one Cargo workspace at the root: `rust/shim` (`ia-shim`, unchanged), `rust/store` (`huntaway-store`), `rust/protocol` (`huntaway-protocol`), `rust/server` (`huntaway-server`, binary `huntaway-rs`), `rust/ui` (`huntaway-ui`), `rust/web` (`huntaway-web`), and the crates [01-crates.md](01-crates.md) adds | One crate for the server | Cargo refuses a cycle between crates, which holds the dependency order the structural test holds now; and a change recompiles one area |
| GPUI from Zed at `9fa23a0cf0d173f29afc19998b029855ba298326`: `gpui`, `gpui_web`, `gpui_wgpu`, `gpui_platform` (all Apache-2.0) | A published `gpui` from crates.io; a fork | `gpui_web` is not published; a pinned revision moves only in a task of its own |
| The wire protocol does not change during the port | A protocol designed for Rust | Either UI against either server: each area is switched on its own and checked against the other side |
| The database and the data folder do not change format; no importer | A cleaned-up schema with an importer, as the Effect port had | Asked for. A Rust host is the same host, its folder the same folder, and the way back is starting the TypeScript server |
| UI parity by screenshot comparison, `scripts/ui-compare.mjs`: the React page and the GPUI page at the same viewport, a diff image and a mismatch percentage, a threshold per screen | Judging by eye | Asked for. "Exactly like" cannot be pixel-exact across two text rasterisers; the threshold and a layout check say how close ([03-testing.md](03-testing.md#screens)) |
| The git CLI, as now, not `git2` or `gix` | A git library | The TypeScript server's behaviour is the CLI's (worktrees, hooks, credentials, the read-only server's list of subcommands), and its output parsing is what is ported |
| Our own widgets on GPUI; Zed's GPL-3.0 crates not used | Relicensing Huntaway (MIT) as GPL-3.0 to use Zed's `ui`, `editor`, `markdown`, `terminal_view` | They are built for Zed's workspace and not for wasm; see [02-ui.md](02-ui.md#licences) |

## The pages

| Page | What it settles |
| --- | --- |
| [01-crates.md](01-crates.md) | The workspace, the toolchain and Cranelift, every server area and package mapped to its crate with its size, the Rust libraries each needs, what is not ported |
| [02-ui.md](02-ui.md) | The views: every component folder and what it needs from GPUI; what GPUI and `gpui_web` lack and how each gap is closed; the desktop shell and the phone app |
| [03-testing.md](03-testing.md) | The parity tiers (wire, folder, ported cases, screens), the screen list and thresholds, the test tools, how CI runs them |
| [04-milestones.md](04-milestones.md) | The tasks, each one agent and one pull request: what it needs, reads, and what "done" means; the UI screen by screen with its threshold |
| [05-risks-and-open.md](05-risks-and-open.md) | What to check early, the risks, the open questions for the user, what was not verified |
| [06-switch.md](06-switch.md) | How a machine switches from the TypeScript host to the Rust host and back, the UI's switch, what to check after, what is still different |

An implementer reads this page, then [01-crates.md](01-crates.md) for the crate their task is in, then the Effect
plan's page for the area ([06-server.md](../06-server.md), [07-agents.md](../07-agents.md),
[09-frontend.md](../09-frontend.md)…), then the TypeScript sources it replaces.

## What was checked, and how

- **Sizes**, counted with `find … -name '*.ts' ! -name '*.test.ts' | xargs cat | wc -l` over this repository at
  `6679c77d`: `apps/server/src` is 106,489 lines without tests (64,925 of tests); `apps/web/src` is 61,180, of which
  `components/` is 58,478. Every size in this plan is counted the same way.
- **GPUI's crates**, read in the Cargo checkout on this machine (Zed `62682eb`, not the pinned revision; recheck at the
  pin): their licences, what `gpui_web` implements (a hidden `<textarea>` for IME, clipboard, file drops, cursors, a
  text system on cosmic-text with a canvas fallback) and what it does not (no accessibility tree, no history or
  location, no file pickers, no WebSocket).
- The plan was written before any of it was built; HE-141 then built it (below).

## Where it stands (HE-141, 30 November 2026)

Every milestone of [04-milestones.md](04-milestones.md) is built, R0 to R9 and G0 to G6, each with its "as built"
notes and what it leaves. The checks, each run against the TypeScript host or the React app as the reference
([03-testing.md](03-testing.md#the-switch-r95-and-g63)):

- **The host.** `node scripts/wire-diff.mjs --fail-missing`: about 1,070 RPC cases the same on both hosts, none
  different or missing, 6 known differences with their reasons. `mcp-diff` (276 same), `folder-swap.sh` (each host
  reads what the other wrote, both ways), `cli-diff` (89 same; `import-legacy`, `--wizard` and `--completions` not
  ported), `runs-flow` and `runs-swap` (a Claude, Codex and ACP run each, and a run that goes on across a switch of
  hosts), `hosts-pairs` (linked hosts in every pairing). `pnpm test:e2e` with `HUNTAWAY_IMPL=rust`: 48 of 50, the two
  left being the launcher's `HUNTAWAY_NODE` cases, which stand a fake program in for node.
- **The UI.** `apps/web/tests/ui`, 123 files, passes whole in all four pairings (React or GPUI on the TypeScript or the
  Rust host, `tests/parity/pairings.json`; `images.test.mjs` on the TypeScript host's two until the Rust host has
  `images.*`), on the GPUI page through the accessibility mirror. `ui-compare`: 192
  screens, each under its threshold ([03-testing.md](03-testing.md#screens)), on this machine and on GitHub's runners.
- **Not Rust**: the docs plugin and the other TypeScript plugins run in a Node plugin host (`apps/plugin-host`) that
  the Rust host starts; the phone app stays React Native ([02-ui.md](02-ui.md)).
- **The default UI is the GPUI build** ([06-switch.md](06-switch.md)): the React app is served behind the
  `huntaway_ui=react` cookie (Settings → Experiments → *Use the new UI* off) or `HUNTAWAY_UI=react`, for one release.
- **The open questions** of [05-risks-and-open.md](05-risks-and-open.md#open-questions) were taken as the plan proposed
  them (Cranelift for debug builds and tests, our own widgets, per-screen thresholds, the Node plugin host, a native
  GPUI desktop app): each is still one message away from a different answer.
