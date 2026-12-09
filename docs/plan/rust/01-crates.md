# 1. Crates: the workspace, the toolchain, where each area goes

Where every part of the TypeScript code goes in Rust, how big it is, and what it is built with. Sizes are non-test
lines of TypeScript at `6679c77d`, counted as in [the README](README.md#what-was-checked-and-how).

## The workspace

One Cargo workspace in `rust/`, beside the pnpm workspace, which stays until the TypeScript server and the React app
are retired (R9.5, G6.3). `ia-shim` isn't in it: it stays in the root's own workspace, as before the port, because hosts
that update from a checkout run `cargo build --release -p ia-shim` at its top with whatever Rust they have
(`scripts/install.sh` takes any from 1.89; Arch's and Homebrew's have no rustup), and a nightly's settings in that
manifest or in `.cargo/config.toml` stop a stable cargo from loading it at all. It would also have fetched GPUI's git
repositories there. Both workspaces build into the root's `target/`. Cargo takes the toolchain and `.cargo/config.toml`
from the folder it runs in, so the port's commands run **in `rust/`** (`cd rust && cargo test`), which is where every
`cargo … -p huntaway-…` in these pages runs.

```
Cargo.toml, Cargo.lock      ia-shim's workspace: stable Rust
.cargo/config.toml          sccache, debuginfo and the test runner, as before; for both
rust/
  Cargo.toml, Cargo.lock     the port's workspace; members rust/* but the shim
  rust-toolchain.toml        nightly-2026-11-08; rustc-codegen-cranelift-preview, rust-src, clippy, rustfmt; wasm32-unknown-unknown
  .cargo/config.toml         Cranelift for the dev profile, LLVM for wasm32, the root's target/
  shim/          ia-shim                 unchanged
  shared/        huntaway-shared         packages/shared: no tokio, builds for wasm32
  protocol/      huntaway-protocol       packages/contracts: the types, the errors, the RPC groups, the events, the thread protocol and its reducer, NDJSON framing; builds for wasm32
  a2ui/          huntaway-a2ui           packages/a2ui: splitting a reply, the catalogs, the macros and builder; builds for wasm32
  store/         huntaway-store          SQLite, the named migrations, backups, the data folder and the serde types of every file in it
  platform/      huntaway-platform       the rest of platform/: config, identity, events, changes, locks, processes, secrets, telemetry, lag
  prompts/       huntaway-prompts        prompts/: every prompt's text, byte for byte
  board/         huntaway-board          settings, profiles, projects, tasks, threads (threads are rust/threads, huntaway-threads, until it is made)
  git/           huntaway-git            git, github
  agents/        huntaway-agents         agents/: the Claude, Codex and ACP drivers and translators, agent tools, titles, tokens
  runs/          huntaway-runs           runs, permissions
  flow/          huntaway-flow           review, merge, workflows, automations
  assistant/     huntaway-assistant      docs (task documents), assistant, lsp, learning
  mcp/           huntaway-mcp            mcp (the dispatcher and the board tools), plugins, images
  hosts/         huntaway-hosts          push (R7.11), hosts
  machine/       huntaway-machine        terminal, desktop, spaces, browser, speech
  update/        huntaway-update         update, analytics
  server/        huntaway-server         bin huntaway-rs: board, lifecycle, rpc, http, the CLI, the composition root
  hooks/         huntaway-hooks          bins approval-hook, gh-hook, gh-run: huntaway-shared, huntaway-protocol's JSON reader and std only
  speech-worker/ huntaway-speech-worker  bin: transcribe.cpp in a process of its own, as speech-worker.ts is
  testing/       huntaway-testing        packages/testing's fakes: bins fake-codex, fake-acp, fake-app-server, fake-ssh (R9.5; fake-claude is huntaway-runs', fake-gh huntaway-git's)
  client/        huntaway-client         packages/client and apps/web/src/state: sessions, the board, threads, queries and mutations
  widgets/       huntaway-widgets        the UI's primitives: theme, fonts, icons, controls, menus, dialogs, lists
  markdown/      huntaway-markdown       Markdown as the thread draws it, highlighted code (irosashi), selection
  editor/        huntaway-editor         text input (TextInput, TextArea); the code editor that replaces Monaco grows here (02-ui.md)
  term/          huntaway-term           the terminal that replaces xterm.js: a VT emulator on vte, its GPUI view with `view` (02-ui.md)
  ui/            huntaway-ui             the views: one module per folder of apps/web/src/components
  web/           huntaway-web            the wasm entry on gpui_web: the browser's side (routes, storage, sockets, frames, the accessibility mirror)
  desktop/       huntaway-desktop        the native app on gpui_platform, replacing apps/desktop (G6.2, built: 02-ui.md)
```

The six named in the README (`shim`, `store`, `protocol`, `server`, `ui`, `web`) are being made now; the rest are
proposed here and each comes with the first task that needs it.

### Dependency order

Cargo refuses a cycle between crates, so the order of [06-server.md](../06-server.md#dependency-order) is the crate
graph: a crate depends only on crates above it in this list.

```
shared · protocol · a2ui          no tokio, no file system: also built for wasm32
store · platform · prompts
board            settings · profiles · projects · tasks · threads
git              git · github
agents
runs             runs · permissions
flow             review · merge · workflows · automations
assistant        docs · assistant · lsp · learning
mcp              mcp · plugins · images
hosts            push · hosts
machine          terminal · desktop · spaces · browser · speech
update           update · analytics
server           board (the snapshot) · lifecycle · rpc · http · cli
```

Inside a crate the TypeScript order still holds (in `huntaway-flow`, `review` is below `merge`): a structural test
(`rust/server/tests/structure.rs`, over `cargo metadata` and the `use` lines) fails on an import that goes up. How an
area reaches upward is unchanged: it puts a record on `Changes`, and `lifecycle::Reactor` in `huntaway-server` acts on
it ([06-server.md](../06-server.md#how-an-area-reaches-upward-changes-and-the-reactor)).

### The shape of an area

An Effect service becomes a struct behind an `Arc`, built once in the composition root (`huntaway-server`'s `main.rs`,
in the order `Main.ts` builds layers) and handed to the services that need it. What the Effect code got from the
environment is a trait object, so tests replace it as they replace a layer now:

| Effect                                               | Rust                                                                                       |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `Context.Service` and its `Layer`                    | A struct with `new(deps…)`; a trait where tests swap it (`Clock`, `Spawner`, `HttpClient`, `Fs`) |
| `Effect.fn`, tagged errors                           | `async fn` returning `Result<T, E>`, `E` a `thiserror` enum whose variants are the contract's tags |
| `Schema` structs                                     | `serde` structs in `huntaway-protocol`, field for field                                     |
| `FiberMap`, `forkScoped`, the server's `Scope`       | `tokio::task::JoinSet`s and `tokio_util::sync::CancellationToken`s owned by the service     |
| `KeyedLock`                                          | The same service over `tokio::sync::Mutex`es in a map, dropped when nobody holds or waits   |
| `Clock`, `TestClock`                                 | A `Clock` trait; tests run on `tokio::time::pause()` and advance it                          |
| `Db.tx`                                              | A closure over a `rusqlite::Transaction` on the database's thread; no `await` inside it      |

The five patterns of [01-architecture.md](../01-architecture.md#the-five-patterns) are unchanged: decide (pure),
commit (one transaction), publish, reconcile; one lock per entity; what must survive a restart is in the database or
the run folder; tasks belong to the service that started them; time, processes and the network are swappable.

#### As built in R1.1: the platform an area builds on

`huntaway-platform` (`rust/platform`) has what every area takes from `platform/`, `huntaway-store` the rows and files:

- **`ServerConfig`** (`config.rs`): every `serve` flag with its `HUNTAWAY_*` fallback (clap, the TS descriptions;
  `huntaway-rs serve --help` lists the TS server's 22 flags) and the rest of the environment, read once.
  `ServerConfig::test(dir)` is `layerTest`. `agent_env()` is what a child of the server must not inherit.
- **`Db`** (`db.rs`): one writer connection and read connections beside it. `db.tx(|tx| …)` is one `BEGIN IMMEDIATE`
  transaction on the calling thread: `tx` derefs to a `rusqlite::Connection`, so `huntaway_store::rows::*` take it;
  `tx.emit(kind, fields)` publishes after the commit, in commit order, never on a rollback; `tx.after_commit(f)` runs
  anything else then, outside the transaction (offering a `Change`, sending telemetry); `tx.savepoint(|tx| …)` is a nested transaction. `Db::tx` inside a
  transaction panics rather than waiting for itself. `db.read(|conn| …)` reads what was committed.
- **`Events`** (`events.rs`, the bus `board.watch` reads), **`Changes<Change>`** (`changes.rs`: `offer` after a
  commit, the reactor's `take`/`done`, the tests' `idle`), **`KeyedLock`** (`keyed_lock.rs`: `lock(LockKey::Task(id))
  .await` gives a guard held across awaits; a cancelled waiter lets go), **`Proc`** (`proc.rs`: a command in a process
  group of its own, killed with its children when its time is up or its future is dropped; output capped at 16 MiB a
  stream), **`Secrets`**, **`Identity`**, the **import guard**, **`logging`** (the `server.log` line, from `tracing`
  events: `tracing::info!(module = "tasks", "…")`), **`progress`** (`HUNTAWAY_PROGRESS`) and **`Lag`**.
- Not ported with it: telemetry (`Telemetry.ts`, `telemetry/`: R7.11, below), `socks.ts`, `ReadOnly.ts` (R9.4), `slug.ts`; each comes
  with the first task that needs it.

**A panic does not unwind in a debug build.** Cranelift (the dev profile's code generator) doesn't support unwinding:
a panic aborts the process, no `Drop` runs and `catch_unwind` catches nothing. A guard released on a panic (a lock, a
rolled-back transaction) is only exercised in a release build; tests can't rely on catching one (`#[should_panic]`
still works).

#### The shape of an RPC group

`huntaway-server`'s `rpc/mod.rs` has the dispatch (unknown tag, decode, `Auth`, handler), the envelopes and the
clients; each group is a file of its own, named for `apps/server/src/rpc/<group>.ts`, with one `register` function:

```rust
use huntaway_protocol::rpc::profiles as p;

pub fn register(r: &mut Registry) {
    r.method::<p::ProfilesList, _, _>(|call, ()| async move { answer(call.server.board.profiles_list()) });
    r.method::<p::ProfilesUpdate, _, _>(|call, payload| async move {
        answer(Profiles::of(&call.server).update(&payload.id, &payload.patch))
    });
}
```

Adding a group is its file, its `mod` line and its `register` line in `rpc::registry()`. `Registry::method::<M>` takes a
method of the generated contract: its tag, scope and payload type are `M`'s (`r.void` and `r.unary`, which name them by
hand, are what the first groups used). A handler gets a `Call` (the server, the headers, the session let in) and gives
a `Reply`: an exit (`answer` for a `Result<_, Fail>`, `success`, `fail`, `die`) or a stream (`Reply::Stream`, fed by a
task the handler spawns, ended by dropping its sender). A method of the catalog no group registers is answered
`Unavailable` (`rpc/catalog.rs`, [03-testing.md](03-testing.md#wire)).

#### As built in R1.4, R1.5 and R2.1

- **The areas' services live in `huntaway-server` for now**, one module per TS area (`settings/`, `profiles/`,
  `lifecycle/`), each a plain struct over the server's `Db` (`Profiles::of(&server)`), its writes in `db.tx` with the
  TS server's SQL (the rows' functions in `huntaway-store::rows`) and events (`tx.emit`, in the schema's field order).
  They move to `huntaway-board` with the board's crate, when the areas below them (git, agents) exist to be its
  dependencies. `profiles::checks` has the checks projects use too (`check_github_account`, `reviewers_value`,
  `default_clone_dir`, `path_starts_with`); `settings::folders` has `expand_tilde` and `parent_of`;
  `huntaway_platform::socks` the SOCKS proxy's check.
- **Board events**: a transaction's events are published as one batch (`Events::emit_all`), and `board.watch` takes
  everything its subscriber's queue holds, after `Events::sync`, so a commit's events arrive in one chunk as on the TS
  server; over a websocket the chunks ready when the last was acknowledged go as one.
- **What Node does for the TS server by itself** (HE-141): `serving::serve`, not `axum::serve`, takes the connections, so
  a request has 60 s for its headers and 300 s for its body (Node's `headersTimeout` and `requestTimeout`), and
  `huntaway_platform::open_files::raise` raises the soft limit on open files to the hard one at `serve`'s start. What
  the server runs inherits that limit, as Node's children do.
- **`lifecycle::Reactor`** takes `Server.changes` one at a time and `lifecycle::recover` runs before the server
  listens; both are skeletons whose steps are the TS calls, as comments, in the TS order, for the areas to fill in.
- **What answers `Unavailable` on purpose**, though its method is served (`profiles.delete` of a profile whose tasks
  have worktrees was one, until HE-141's `Worktrees::clear_profile`): `profiles.update` with an Asana token
  (until R7.14, which checks it with Asana), and `board.previewStatus` of an http(s) URL (until HE-141's
  `github::preview`). Not served (the catalog's `Unavailable`):
  `tasks.unmerged` (served since R5.3), `tasks.skills`, `configs.models`, `projects.systemPrompt`, `projects.branches`, and `host.usage`'s
  `refresh` fetches nothing.
- **Not ported with them**: `Profiles.ensure`'s service (the `seed` module still makes `--profile`'s), `Profiles.folders`
  (scratch folders of profiles settings sync made or removed), `Usage` (R3.6) and `ConfigArchives` (R7.14).

The board's reads (`board.rs`) decode the wire types from the store's rows serialized as JSON (a row's columns are the
wire type's fields), adding what the wire adds; they move to `huntaway-board` with the areas (above). The boards the
server makes itself (`seed/`: `--demo`, `--profile`, `huntaway-rs seed` for `test-server.sh --rust --seed`) write the TS server's
rows and publish its events, checked against folders the TS server made (`rust/server/tests/seed.rs`); they move to
the areas as those are ported. What a fresh Rust host doesn't write yet: settings sync's `setting_versions` and
`settings_sync_since` (the TS server writes them when it next starts on the folder). The docs plugin's database is the
plugin host's to make (R7.13).

#### As built in R7.10: speech

- **`huntaway-speech-worker`** (`rust/speech-worker`) is a library and a binary. The library is what the server shares
  with the worker and has no native code: `protocol` (the JSON lines of `workerProtocol.ts`, byte for byte, so either
  worker serves either server) and `audio` (`audio.ts`, and Effect's `Base64.decode` rules). The binary is
  `speech-worker.ts`: one request a line, answered in order, the model kept loaded, exit 0 when stdin closes.
- **transcribe.cpp is not built by Cargo.** The worker `dlopen`s (`libloading`) the same prebuilt `libtranscribe` the TS
  worker loads through koffi, from the same npm package (`@transcribe-cpp/<platform>`, put in the checkout by `pnpm
  install`): `TRANSCRIBE_LIBRARY`, else a `node_modules` above the worker's binary or the working folder (npm's layout
  or pnpm's store). As `transcribe-cpp`'s loader does, it refuses a package whose `contract.json` names another header
  hash or version, and a library whose version or struct layouts (`transcribe_abi_struct_size`) differ from the
  binding's. Only the calls the worker makes are bound (load, capabilities, `long_form`, one session and run a piece).
  This replaces the plan's `cmake` and `bindgen` build: no C++ toolchain in `cargo test`, the same engine on the same
  GGUF files, and the error texts the TS worker gives (`loading model …: file not found (status 3)`). A release must
  ship the package's folder and point `TRANSCRIBE_LIBRARY` at it (R9); the opt-in CUDA package isn't looked for.
- **`huntaway-machine::speech`** is `SpeechEngine` (the worker's process: one request at a time; a request whose future
  is dropped drops the process with it; stopped after ten idle minutes; five minutes a request), behind an `Engine`
  trait, and `Speech` over an `Http` trait (`ReqwestHttp`: reqwest with rustls). The wire types (`SpeechStatus` and the
  rest) are in `speech::types` for now; they move to `huntaway-protocol` when the composer's dictation (G3.4) needs them.
  `huntaway-speech-worker` dev-depends on `huntaway-machine`, so the engine's tests run the real binary
  (`CARGO_BIN_EXE_…`).
- **`rpc/speech.rs`** makes the area's service on the first call, one per data folder, until the composition root
  gives `Server` its services. The worker is `$HUNTAWAY_SPEECH_WORKER`, else `huntaway-speech-worker` beside
  `huntaway-rs` (`cargo build` builds both; `cargo build -p huntaway-server`, as `test-server.sh --rust` runs it, builds
  only the server, so a transcription there needs `cargo build -p huntaway-speech-worker` first).
- **Tests**: `audio.test.ts`'s and `Speech.test.ts`'s cases (`rust/machine/tests/speech.rs`, a fake HTTP client and
  engine), `SpeechEngine.test.ts`'s (`rust/speech-worker/tests/engine.rs`, the real worker; without the npm package,
  as in CI's `cargo test`, it checks only that the worker says the library is missing). Gated by variables, as no model
  is cached on a test machine: `HUNTAWAY_SPEECH_TEST_MODEL` (a GGUF file; with `HUNTAWAY_SPEECH_TEST_PCM` and
  `HUNTAWAY_SPEECH_TEST_TEXT`, a recording and what it must say) transcribes with a real model;
  `HUNTAWAY_SPEECH_TEST_NETWORK=1` reaches Hugging Face with the real client (a small file of a model's repository, no
  model). Wire: the `speech.*` cases of `tests/parity/wire-cases.json` (status, the refusals, every `transcribe`
  refusal with no model).

#### As built in R7.1: terminals

`huntaway-machine::terminal` (`rust/machine/src/terminal`) is `apps/server/src/terminal`, and `rpc/terminal.rs` with
`GET /api/terminal/<ticket>` (`http.rs`) is its RPC group and socket:

- **The same tmux server and names**: every tmux command is `tmux -S <data dir>/tmux.sock …` with tmux's environment
  the agents' (`ServerConfig::agent_env`, `TMUX` and `TMUX_PANE` removed, `TERM`/`COLORTERM`/`TERM_PROGRAM` set), and
  the sessions are `ia-<task>` and `ia-<task>~<tool>` with the TypeScript's options (`status off`, `mouse on`,
  `set-clipboard external`, `detach-on-destroy on`) and tool wrapper. So a session one host made is the other's after a
  switch: `scripts/terminal-swap.mjs` starts a TS test server, types into DEMO-3's terminal, stops it by PID, starts
  the Rust server on the same folder and port (the `launch` file's program changed, `test-server.sh restart`), finds
  the session running, attaches it (the TS shell's output repainted) and types into it, then does the same back.
- **`pty`** is the system's `openpty` (libc) in place of `Pty.ts`' Python helper: the command leads a new session with
  the pty its controlling terminal (`setsid`, `TIOCSCTTY` before `exec`), the first size set before it starts (HE-74),
  a resize is `TIOCSWINSZ` on the master, and dropping the `PtyProcess` closes the master and sends the command's
  group `SIGHUP`, as the helper's end does. `python3` is no longer needed.
- **`relay`** is `attach.ts` over two channels (`Incoming` frames in, `Outgoing` frames and a `Close` out), so the
  axum websocket and a test's socket in memory are the same to it: `ready`, binary output and input, the
  `TerminalClientFrame`s decoded as Effect's schema does (an `Int` checked, anything else left alone), the pty not read
  while 384 KiB is unacknowledged, `ping` every 15 s, a board that answered one and then went silent a minute closed
  1001.
- **`service::Terminals`**: `status`, `open` (24 random bytes in hex, a minute, once), `prepare` (the socket's checks
  before the upgrade: 403 a bad ticket, 404 a task that's gone, 503 no tmux, as `http/terminal.ts`) and `Attach::run`
  (the session made if it isn't there, attached, relayed; 1000 "Session ended", 1011 with the reason), `kill`,
  `kill_all`, `keepalive`, `reap` and `spawn_reaper` (now and every 30 s), `register_teardown` (`Terminals.registered`:
  `Worktrees::before_teardown`, so `huntaway-machine` depends on `huntaway-git`). What it runs is a `Commands` trait
  (`RealCommands`: `Proc` and `pty::spawn`; a test records them) and its time a `Clock` trait (leases and tickets on a
  clock moved by hand in tests: tokio's paused clock would fire `Proc`'s timeouts while tmux runs).
- **Where a terminal starts** is a `Places` trait: `StorePlaces` is `LaunchFacts.workEnv` (a task's `work_dir`, a pen's,
  scratch task's or learning subject's documents folder, a review's parent's worktree, the worktree, the repository
  while the worktree is missing, the profile's scratch folder; the config's folder by the conversation's first run, and
  its proxy) and `TaskTmp.ensure` (the same `<tmp>/ha-<fnv1a of the data folder>/<12 of the id>` folder, 0700, its root
  checked), over the store. The server keeps it beside the runs area's `LaunchFacts`, so a terminal opens with no
  agents too. An assistant's is in its workspace by its `work_dir` (R7.5).
- **Composition**: `rpc::Server` has `terminals` (built in `Server::new`); `main.rs` starts the reaper; the reactor ends a
  task's terminals when it is deleted or moves to Done (`lifecycle::reactor::terminals_end`). `Server::git()` calls
  `register_teardown` as it builds the git area, on every server however it was built, so a worktree that goes ends its
  task's shells and tool sessions before its teardown script (`rust/server/tests/deletion.rs` checks it on tmux).
- **Tests**: `tmux.test.ts`, `attach.test.ts` (tokio's paused clock) and `Pty.test.ts` beside the code;
  `Terminals.test.ts` in `rust/machine/tests/terminal.rs` on a real tmux over the git area's test board
  (`rust/git/tests/common`, by `#[path]`), its Done and deletion half as a reactor case; `rust/server/tests/terminal.rs`
  opens a terminal on the server's router over HTTP and a real websocket, types `echo h''i` and reads `hi` back. Wire:
  the `terminal.*` cases of `tests/parity/wire-cases.json` (status, open with its ticket ignored, kill, keepalive, and
  their refusals). The React UI's Terminal tab against the Rust host, typed into, is the TS host's screen but for the
  data folder's name in the prompt (`ui-check.mjs`, 0.04 % of the page's pixels differ).

#### As built in R7.7: the browser and HTML pages

`huntaway-machine::browser` (`rust/machine/src/browser`) is `apps/server/src/browser`, `rpc/browser.rs` with
`GET /api/browser/<ticket>` (`http.rs`) its RPC group and socket, and its tools go on the MCP servers from `main.rs`
(`browser::tools::register`, `browser::html::register`): machine is below mcp in the dependency order, so
`huntaway-machine` depends on `huntaway-mcp` and puts its handlers in the stubs' places with `McpServers::add`.

- **The same Chrome**: `chrome` starts the program `install` gives (`HUNTAWAY_CHROME`, else Chrome for Testing's
  pinned chrome-headless-shell under `<data>/browser/chrome/<version>`, downloaded with reqwest, its size and SHA-256
  checked, unpacked with `unzip`, a failed try not repeated for five minutes) with the TypeScript's flags, in the same
  order, and the same profile, `<data>/browser/profile`: a profile one host wrote, the other opens. CDP goes over
  `--remote-debugging-pipe` as in the TS (fds 3 and 4 dup'd in `pre_exec` from close-on-exec pipes numbered above 9,
  NUL-ended messages), not a websocket: no port is opened, and no CDP crate is needed (`cdp` is `cdp.ts` by hand, a
  `Cdp` over two channels, so the desktop pane's socket carries the same connection). Shutdown asks `Browser.close`
  (the profile written out), then SIGKILLs; `main.rs` does it when the server stops. A server killed outright leaves
  Chrome to see its pipe close, and exit.
- **`service::Browsers`** is `Browsers.ts`: a `Tab` per task (its headless page or desktop pane, `info` and `size` as
  `watch` channels where the TS has `SubscriptionRef`s, `Signal`s for its `Deferred`s), the same two locks in the same
  order, Chrome's start ids, popups closed and loaded in the opener's page, dialogs accepted and told once, `reap`
  (every minute, `spawn_reaper`), the SOCKS proxy followed on `settings_changed` (`spawn_proxy_follower`), `scratch`
  pages, tickets (24 random bytes, a minute, once) and `prepare`/`Serve::run` for the socket's two roles.
  `viewer::relay_viewer` is `viewer.ts` as one `select!` loop: the same frames (`BrowserServerFrame`,
  `BrowserClientFrame` from `huntaway-protocol`), one JPEG in flight and the newest waiting, Chrome's ack after the
  viewer's, a still after 300 ms, the title read every 2 s, `navigate`/`go` beside the input, 1012 when the page goes.
  The desktop role joins a pane's parts with `huntaway-shared`'s `PaneJoin`.
- **The tools**: the `browser` server's ten and the board's `html_render` and `html_preview`, with the TS's texts;
  `html_render` keeps the page with `huntaway_store::datadir::attachments::save`, `html_preview` loads the wrapper
  (`preview_document`) from `https://preview.huntaway.invalid/` answered through `Fetch`. The `browser` server is served
  to runs wherever a Chrome can run (`ChromeInstall::can_run`).
- **Not ported**: nothing of the area's behaviour. The proxy's own case (`fakeSocks`, `hostEcho`) isn't ported to Rust
  (its following is the same code path as the TS's; no SOCKS server is in the Rust tests yet). A payload of the wrong
  type (`browser.open`'s `width: 1.5`) is refused in serde's words, not Effect's (`rpc::word` knows missing keys only):
  a known case in `wire-cases.json`.
- **Tests**: `chrome.test.ts`, `page.test.ts`, `Browsers.test.ts` and `HtmlRender.test.ts` in
  `rust/machine/tests/browser.rs` on this machine's Chromium (`browser::system_chrome`, skipped without one): the tools
  through the dispatcher, viewers over sockets in memory, the desktop pane played by a second Chromium relayed as the
  app does, the reap racing a Chrome held at its start by FIFOs, a pane's 20 MiB answer in parts; the pure parts
  (`keys`, `snapshot`, `lastSaid`, the NUL split, the failed install) beside the code. Wire: the `browser.*` cases of
  `wire-cases.json`. MCP: `mcp-cases.json` serves a `site` on 127.0.0.1 (`<site>` in a call) and drives the `browser`
  server on both hosts through navigate, snapshot, evaluate, type, click, scroll, back and two screenshots: the same
  answers, the PNGs byte for byte. The React browser pane against the Rust host shows the stream (`ui-check.mjs`;
  the pane's pixels are the TS host's, 0 differ). A profile the TS host wrote is the Rust host's: a page's
  `localStorage` mark made through the TS host's pane is the one the Rust host's pane shows on a copy of its folder.
#### As built in R7.6: learning and language servers

`huntaway-assistant` (`rust/assistant`, made by R7.6 with `learning` and `lsp`; `documents` and `assistant` come with
R7.2 and R7.5) is `apps/server/src/learning` and `apps/server/src/lsp`; its rows are `huntaway-store::rows::learning`
(the six learning tables of [16-learning.md](../16-learning.md#data), `LearningRepo.ts` and `GuideRepo.ts`'s reads and
writes, their statuses, kinds and marks as stored text).

- **`learning::Learning`** is one struct for `Learning.ts`, `Quiz.ts`, `Guide.ts` and `GuideFiles.ts` (`service`,
  `quiz`, `guide`, `files`), over the board's `Areas` (a thread is a task row, made with `tasks::repo::insert` in the
  subject's transaction, renamed with `tasks_change`, deleted with `tasks_delete` after its run is aborted, as
  `tasks.delete` does), `Threads` (a quiz card is a question request with `metadata.quiz`) and the runs (`set_runs`: the
  start message and a guide's questions are sent with `Runs::send`; without the runs, or refused, they wait). `decide`
  is the rule, with every case of `decide.test.ts`; `guide_text` and `text` are `guideText.ts` and `text.ts`. Every
  method reads `experiment_learning` first. JavaScript's `trim`, `length` and `slice` are `js` (UTF-16 units).
  `localeCompare` for pages' names is ICU's root order roughly (punctuation, digits, letters, then case).
- **The hooks where the TypeScript has them**: `Questions::on_quiz_answer` (huntaway-runs; the learning area's
  `QuizAnswers`, registered by `runs_area.rs`) says what a quiz card's answer sends the agent and records it once sent;
  the launch (`LaunchFacts::builder_of`) and the prompt (`Prompts`' `builder`) read a learning thread's
  `build_model` (`rows::learning::build_model_of_thread`, `TaskRepo.learningBuildModel`), so HE-134's `--agents`
  builder and its paragraph are given, and the other projects it reads (`projects_of_thread`,
  `TaskRepo.learningProjects`, HE-138), so their repositories are folders it may read and its prompt names them.
- **The tools** are `huntaway-mcp::tools::learning` (`mcp/tools/learning.ts`), added in their stubs' places with
  `McpServers::add` in `main.rs`: their definitions stay huntaway-prompts' `tools.json`. `quiz_ask`, `quiz_hint` and
  `guide_answer`'s reopened card set the run's `attention`.
- **`lsp::LanguageServers`**: `open` (the candidates of `servers.ts`, looked for with `sh -c 'command -v'` in the
  agents' environment, the repository's `node_modules/.bin` first; a ticket of 24 random bytes, a minute, once),
  `redeem`, and `serve` over a stream of `FromClient` frames and a sink of `ToClient` ones (so the axum websocket of
  `GET /api/lsp/<ticket>` in `http.rs`, and a test, are the same to it): `framing` cuts the server's output into
  messages, `initialize::rooted` gives the client's `initialize` the host's folders and options, `ping` is never passed
  on, a client silent two minutes is closed 1001, a server that stops closes 1011 with the last line of its stderr.
- **Composition**: `rpc::Server::learning` (built in `Server::new` with the agents' environment for the language
  servers), `rpc/learning.rs` and `rpc/learning_guide.rs`.
- **Checked**: the cases of `decide.test.ts`, `guideText.test.ts` and `framing.test.ts` beside the code; those of
  `Learning.test.ts`, `Guide.test.ts` and `mcp/tools/learning.test.ts` on the area in `rust/assistant/tests/learning.rs`
  (without runs); `tests/parity/wire-cases-learning.json` (every `learning.*` method and its refusals, with their
  events, and HE-138's effort and other projects: 96 the same); `tests/parity/mcp-cases-learning.json` (`node scripts/mcp-diff.mjs --cases …`, whose new
  `setup` switches Learning on, makes the learning run's task a subject's thread and writes its guide's files: every
  tool and its refusals, 45 the same, the cards in the thread the same but for the threads crate's key order in
  `thread_events`); `scripts/lsp-relay.mjs` (a ticket, the socket, `initialize`, a hover, `shutdown`, how it
  closed, the ticket again: the fake server and clangd the same on both hosts; this machine's `rust-analyzer` is a
  rustup proxy without the component, so both close 1011 with the same reason); and `scripts/learning-e2e.mjs`
  (the TypeScript fake claude's `fake-quiz fake-guide` on each host from new to known, a hint, an "I don't know" and a
  question on the guide on the way: the records and guides the same).
- **Not ported**: `fake-quiz` in the Rust `fake-claude` (the e2e runs the TypeScript fake against both hosts); the
  read-only server's `Unavailable` learning handlers (the Rust host has no read-only mode yet, R9.4); the built-in
  `learning-guide` and `learning-quiz` skills given to every learning thread (`AgentTools`, R7.2); a run's report of
  them. A question's `expected`/`check` kept out of a thread's tool calls is the threads crate's (`keyless`, already
  there).

#### As built in R7.8: computer use

`huntaway-machine::desktop` (`rust/machine/src/desktop`) is `apps/server/src/desktop`, `rpc/desktop.rs` its RPC group
(`Server.desktop`, built in `Server::new` from `HUNTAWAY_CUA_DRIVER`, `HUNTAWAY_CUA_DRIVER_RELEASE`,
`HUNTAWAY_DESKTOP_LOCKED` and `PATH`), and its tools go on the MCP servers from `main.rs` (`desktop::tools::register`,
with the gate `serve_when("desktop", …)`: computer use on and a driver found), as the browser's do.

- **The same driver, the same files**: `driver::CuaDriver` finds `HUNTAWAY_CUA_DRIVER`, else the newest
  `<data>/cua-driver/<version>/cua-driver` (the TS host's installs are the Rust host's), else `cua-driver` on PATH, and
  runs `<path> mcp` (`process::DriverProcess`: NDJSON JSON-RPC over its stdio, a writer task, the last 4,000
  characters of stderr, the TS's exit words `exited (N)`, `stopped (SIGKILL)`, `couldn't start (spawn <path> ENOENT)`).
  One start at a time (a tokio mutex); the idle stop is a task restarted by each call (10 minutes; `DesktopParts.idle`
  in tests); a stop closes stdin and SIGKILLs after 5 s; `Desktop::shutdown` does that when the server stops. The
  session's variables (systemd's, a `wayland-N` socket) and the lock (logind, `pgrep` of the lockers, kept 2 s) are
  asked only where `HUNTAWAY_DESKTOP_LOCKED` isn't given, as the TS does.
- **The journal** is `desktop_ops`, through `huntaway_store::rows::desktop_op` (`start` finds an `op_id` the task has
  in the insert's transaction); `boot` is `Events.boot`, so a `running` row of another boot reads `interrupted`.
  `claims::DesktopClaims` takes a `Clock` (milliseconds; tests give one at 0, as Effect's `TestClock`).
- **`install::CuaInstall`**: reqwest, the size refused as it passes, SHA-256 over the whole archive, `tar -t` checked
  for absolute and `..` paths before `tar -x --no-same-owner` into `.install-<v>-<pid>-<ms>/files`, renamed into place,
  older versions removed, the driver stopped; `settled` waits on a `watch`.
- **The tools**: the 11 of the `desktop` server with the TS's texts and argument shaping (`pick`, the task's session
  `huntaway-<key>` where the driver's tool takes `session`, `read`'s `include_screenshot: false` first, `act`'s
  `observe: {}`, `clipboard`'s `include_text`), the TS's order of checks (off, plan mode and reviewers, a recorded
  `op_id`, the lock, the claim), results as `forAgent` makes them (`cua::for_agent`, the structured fields as a line of
  `JSON.stringify`). `cua` has the pure parts of `cua.ts`.
- **`fake-cua-driver`** is a binary of `huntaway-machine` (packages/testing/bin/fake-cua-driver.ts ported: the same
  tools, answers, PNGs and knobs), so `cargo test` needs no node. `scripts/test-server.sh --fake-desktop` still runs
  the TypeScript fake for both hosts, so a wire or MCP diff compares the hosts over one fake.
- **Not ported**: nothing of the area's behaviour. The idle stop's case runs on a 300 ms idle time and waits for the
  stop, where the TS case moves a test clock ten minutes (a paused tokio clock would fire the driver's start timeouts
  while it waits for its pipes); `LaunchFacts`' case (a run launched while computer use is on gets the server and the
  desktop note) is the runs area's, not here. A failed download's words are reqwest's, not `fetch`'s.
- **Tests**: `cua.test.ts`'s and the pinned releases beside the code; `desktop.test.ts`'s and `CuaInstall.test.ts`'s
  in `rust/machine/tests/desktop.rs` (the tools through the dispatcher on the fake driver; an archive made with `tar`
  and served on 127.0.0.1). Wire: `tests/parity/wire-cases-desktop.json` with `wire-diff.mjs --fake-desktop` (both
  hosts on the fake, and a driver release on an unreachable port: never GitHub's), status, on and off, check, frames,
  ops, stop, uninstall and install: 36 same, 0 differ. MCP: `tests/parity/mcp-cases-desktop.json` (`fake_desktop` and
  a `setup` of `desktop.setEnabled`, both new in `mcp-diff.mjs`): `tools/list`, every tool on the fake, `op_id` run
  once, plan mode and a reviewer refused, another task holding the desktop: 23 same, 0 differ. Screens: GPUI's desktop
  view (G3.6) against the Rust host with `--fake-desktop` (`desktop.setEnabled`, `desktop.check` first): ui-compare's
  `task.desktop` 1.08%, 0.23% outside (1.11% on the TS host). The case is timing-bound on either host: the fake driver
  alternates two colours, one a capture, so when the two pages' last frames fall on different captures the frame's
  pixels differ (21% on both hosts, in about one run of three).

#### As built in R7.9: Spaces

`huntaway-machine::spaces` (`rust/machine/src/spaces`) is `apps/server/src/spaces`; `rpc/spaces.rs` (`spaces.*`,
`signIns.*`) and `rpc/teleport.rs` its RPC groups, `spaces_relay.rs` the viewer's relay (`/api/spaces/v/<ticket>/…`,
`http.rs`), and `spaces::tools::register` (from `main.rs`) the `spaces` server's eleven tools in their stubs' places.

- **One module per TypeScript file**: `containers` (containers.ts: `docker run`'s arguments, the labels, `docker
  inspect` read back with serde, the image's Dockerfile and tag), `docker` (Docker.ts: the CLI through `Proc`,
  `HUNTAWAY_DOCKER`, the same commands, time limits and "the last lines it said"), `spacesd` (spacesd.ts: the
  `CreateViewerTicket` protobuf by hand, and the relay's header rules, `request_headers`/`response_headers`/
  `sandboxed_csp`), `driver_mcp` (driverMcp.ts), `agent_files` (agentFiles.ts, JSON as `JSON.stringify(v, null, 2)`
  writes it), `service::Spaces` (Spaces.ts), `sign_ins` (SignIns.ts over `huntaway_store::rows::sign_in`, the only
  reader of `password`), `fill` (signInFill.ts: origins, scrubbing and the form's encodings by the `url` crate, which is
  WHATWG's URL), `tools` (SpacesTools.ts and tools.ts). `Spaces` is the `SpaceAccess` teleport is built over.
- **The same state as the TS**: no table; a Space is its container. What is being made, started or failed before it had
  one is in `Spaces`' pending list (a `Vec`, so a Space keeps its place as a JS `Map` keeps it), its work a tokio task
  per Space (`FiberMap`: a new one, `stop` and `remove` abort the one going; `settled` waits on its `watch`). The health
  check is tried 121 times a second apart; the driver's MCP sessions are kept by `<space>/<key>` and opened again once
  on a 404 or 400; relay tickets last an hour (`open_relay`, which `view` uses and the relay's tests call).
- **HTTP to a Space** is reqwest with no proxy and redirects refused (a policy that errors, so a redirect reads as
  "spacesd isn't answering", as `redirect: "error"` does); the relay's own client takes none either and passes a
  redirect back with its `location` kept under the relay. The relay's media socket is dialed with tokio-tungstenite
  (the viewer's subprotocols asked for, the first answered to the viewer, as `ws` does) and piped frame for frame.
- **The tools** ask the user through the server's `PermissionHooks` (`ask_rule` with no rule) for `delete_space`,
  `space_sign_in` and `space_request_sign_ins`; `space_view`'s link names the board by `public_url`, else this server on
  127.0.0.1 (`main.rs`'s `board_url`). `serve_when("spaces", tools_available)`: off (the default) asks Docker nothing.
- **Fakes**: `fake-docker` is a binary of huntaway-machine (packages/testing/bin/fake-docker.ts ported, the same state
  file and knobs), so `cargo test` needs no node; `rust/machine/tests/support/{docker,spacesd}.rs` are fakeDocker and
  fakeSpacesd (health, the viewer ticket, `/mcp` with its tools and scripted login tab, the teleport service).
  `scripts/test-server.sh --fake-docker` runs the TS fake on either host over `<data>/fake-docker`, every Space's
  spacesd on `$HUNTAWAY_FAKE_SPACESD_PORT`; **without it a test server has no Docker at all** (`HUNTAWAY_DOCKER` names
  a program that isn't there), so no test server reaches this machine's Docker. `scripts/fake-spacesd.mjs` runs
  packages/testing's fakeSpacesd as a process for both hosts; `wire-diff.mjs --fake-docker` and mcp-diff's
  `fake_docker: true` start one. wire-diff cases may wait for background work (`until`), and mcp-diff's `mask`
  normalises a Space's ids, times and tickets.
- **Not ported**: nothing of the area's behaviour. A Docker that can't be run is worded by `Proc` (`docker version: …`),
  whose spawn failures are worded as Rust's, not Node's: the same only when Docker runs, or (as on test servers) the
  program isn't there at all.
- **Tests**: `rust/machine/tests/spaces.rs` has Spaces.test.ts's three cases and SpacesTools.test.ts's six over
  `fake-docker` and the fake spacesd (the user's answers from a scripted `McpHooks`: the prompts are `Permissions`'
  own), and RequestSignIns.test.ts's (a v10 Chrome profile in the board's home, CHIPS left out, a denial, a trimmed
  approval, the wipe); signInFill.test.ts and plain.test.ts's cases are beside the code; http/spaces.test.ts's relay
  cases, and its media socket, are `rust/server/tests/spaces_relay.rs`. Wire: `tests/parity/wire-cases-spaces.json`
  with `--fake-docker` (80 same: the refusals, two Spaces made and ready, sync, views, stop and start, the sign-ins'
  CRUD, a sign-in typed into the fake's form, deletes). MCP: `tests/parity/mcp-cases-spaces.json` (42 same, both hosts'
  fake Dockers asked the same commands the same number of times). Not run: a real Docker, Cua's image or spacesd.

Teleport (`huntaway-machine::spaces::teleport`, apps/server/src/spaces/Teleport.ts and teleport/):

- **One module per TypeScript file**: `browsers` (the catalog in the dialog's order, `roots_of`, `Local State` and
  `profiles.ini`), `crypto` (chromiumCrypto.ts on RustCrypto: PBKDF2-HMAC-SHA1 over `saltysalt`, one round, AES-128-CBC
  with 16 spaces as the IV and PKCS#7; `v20` skipped; the host_key's SHA-256 stripped, and required from Cookies
  version 24), `storage` (chromiumStorage.ts), `leveldb`, `snappy` (both by hand, as the TS), `sites`, `bundle` (the
  ustar and the manifest), `wire` (the protobuf and gRPC-Web framing of `cua.env.v1.TeleportService`, by hand) and
  `request` (what `space_request_sign_ins` checks and asks: `check_sites`, `pick_profile`, `ask_input` (a Serialize
  `AskInput` in the TS's key order), `approved_sites`, `REQUEST_TOOL`). `service::Teleport` is Teleport.ts: `sources`,
  `sites`, `bring`, `imports`, `remove`, over `Arc<dyn SpaceAccess>` (the Spaces' `find`, `endpoint`, `bash`), the Db
  (`huntaway_store::rows::space_teleport`, TeleportRepo.ts) and `config.home`/`config.config_home`. Its failures are
  `teleport::Fail` (the contract's errors, `Unavailable { what: "teleport" }`, or a database defect).
- **Sites by the `psl` crate** where the TS has `tldts` (ICANN and private sections): `site_of`, `is_public_suffix` and
  the identity providers' "name before the suffix" give the TS's answers on every case of its tests (`amazon.com.mx`,
  `someone.github.io`, `mybucket.s3.amazonaws.com`, `localhost`, IPs, `foo.local`, `google.co.nz`). The two lists are
  snapshots of different dates: a suffix added in between may still be read differently.
- **The same bytes to spacesd**: bundle entries are written with `huntaway_mcp::js::stringify`, so a Chromium expiry
  (microseconds since 1601, read as text) goes as the double JavaScript reads it and writes it
  (`13410000000000000`), and object keys keep the TS's order. Cookie databases are read through a private copy (with
  their `-wal`/`-shm`) with rusqlite; a row of the wrong shape leaves none, as the TS's decode of the rows does.
  `secret-tool` is behind a `Keyring` trait (`SecretTool` runs it; tests give theirs). gRPC-Web calls refuse
  redirects (reqwest's policy errors, so a redirect reads as "spacesd isn't answering", as `redirect: "error"` does).
- **Over the server's `Spaces`** (`rpc::Server::new` gives it them as its `SpaceAccess`).
- **Not ported**: nothing of the area's behaviour. Profile ids sort by a plain case-insensitive compare where the TS
  uses `localeCompare` (the same for profile folder names).
- **Tests**: teleport/plain.test.ts and crypto.test.ts beside the code (plus Chromium's known `v10` key);
  Teleport.test.ts in `rust/machine/tests/teleport.rs` (a schema-17 Firefox under the config folder: millisecond
  expiry, unset SameSite, `localhost`, `com` refused, no partitioned or container cookie, no nested bucket), with a
  Chromium profile (`v10`, `v11` through the fake keyring, `v20` counted, CHIPS left out, localStorage, wipe-after), a
  wrong `v11` key counted and not sent, the refusals (no browser, no profile, no Space, a browser that didn't close, a
  refused manifest) and removing (wiped, wiped already, refused). Over a fake `SpaceAccess` and `FakeSpacesd`
  (`rust/machine/tests/support/spacesd.rs`: health, a viewer ticket, the teleport service as fakeSpacesd.ts has it,
  `refuse(rpc, status, message)`). No test reads this machine's browsers or keyring. Wire:
  `tests/parity/wire-cases-teleport.json` (unknown browser, missing profiles, no token, imports, remove and bring of
  what isn't there): 20 same, 2 known (a bad `wipe_after` is worded by serde). `teleport.sources` and `sites` of a real
  profile aren't wire cases: on a test server they read the real home's browsers.

#### As built in R3.1: the run folder and the shim (`huntaway-runs`)

`rust/runs` has `runs/`'s bottom half, each service a struct the composition root builds once and shares by `Arc`:

- **`dir::RunDir`** (`RunDir.ts`): the `runs/` folder, this boot's id (read once), `list`, `remove`, `write_header`,
  `rebooted`, `prepare`. A folder's files are `huntaway_store::datadir::run::RunFolder`'s, byte for byte the
  TypeScript's (`read_output`, `append_input`, `exit`, `pids`, markers, the `background*` files…).
- **`repo::RunRepo`** (`RunRepo.ts`) over `Db`: each method a transaction or a read. The statements are
  `huntaway_store::rows::run` (`RunRow`, which is `Run`: every column but `usage_*`; `RunColumns` for the progress
  columns, `Some(None)` writing NULL), so a line handler calls them on its own `Tx` with the offset (`save_offset`).
- **`shim::Shim`** (`Shim.ts`): `binary` (`--shim-bin`, else the newer of the checkout's `target/{release,debug}`, else
  beside `HUNTAWAY_EXE`), `spawn` (the TypeScript's checks and texts; the agent's environment is the server's less
  `ServerConfig::agent_env()`'s, plus the spec's pairs; the shim's first process is waited for, never signalled; up to 5 s
  for `pid` or `exit`), `kill`, `kill_agent_only`, `vanished`, `stop_orphan`/`watch_orphan`, `reap`/`watch_reap`,
  `resume_marked`. The SIGKILLs and watches that outlive a call are tasks in the service's `JoinSet`, aborted when it
  goes; `settled()` waits for them (tests). Time is `tokio::time`, so the paused clock drives the graces.
- **`output::RunOutput`**: a trait (`handle(run, line, end)`, optional `handle_chunk`, `released`), the drivers' line
  handlers' (R3.2); `LogOutput` is `layerLog`.
- **`follower::RunFollower`** (`RunFollower.ts`): one tokio task per run, keyed by id; following again replaces (the
  old task's future dropped). The loop is the TypeScript's (200 ms polls, the shim checked every 10th idle pass, the
  vanished shim's `exit` written, `FOLDER_REMOVED`, `SHIM_VANISHED`). `released` runs from a drop guard, so a stop calls
  it too. **Decided**: the task leaves the map before it offers `RunExited`, so `is_following` is false once the exit
  can be taken (the TypeScript's `FiberMap` removes the fiber just after).
- **`recovery::Recovery`**: `Runs.reattach`'s run half: `resume_marked` for every folder, then each run that hadn't
  exited `adopt`ed (a newer format or never started: reaped, `RunExited` with the TypeScript's texts; else set `running`
  and followed from its offset). `adopt` doesn't follow, so `Runs::reattach` (R3.4) puts `AgentRequests::resume`
  before following, then the task's `steerable`, `RunInput::rearm`, and the tasks `idle_running` finds (Needs
  attention, "Interrupted by server restart").
- **`fake-claude`** (`src/bin/fake-claude.rs`): packages/testing's `fake-claude.ts` in Rust, every knob and marker but
  `fake-quiz` (learning's: R7.6's `scripts/learning-e2e.mjs` runs the TypeScript fake on the Rust host). `tests/fake_claude.rs` holds it to what the TypeScript fake prints for
  21 scenarios (`tests/fixtures/fake-claude`, recorded by `rust/runs/scripts/record-fake-claude.mjs`). A
  `fake-dev-server` shell is `fake-claude __fake_dev_server` (a listener), not Node.

Checked: the cases of `RunDir.test.ts`, `RunRepo.test.ts`, `RunFollower.test.ts` and `Shim.test.ts`; a run on the
workspace's `ia-shim` and `fake-claude` followed across a restart of the services; a TypeScript test server's finished run
folder and row (`tests/fixtures/ts-finished-run`) read, written back byte for byte, and followed. By hand with
`examples/run-swap.rs` on a stopped `--seed --fake-claude` test server: Rust re-attached a run the TypeScript server
left going, interrupted it through the shim the TypeScript started, and saw its exit, and the TypeScript server, started
again, resumed at the offset Rust saved and ended it; and the other way, a run Rust started (its folder, its row, the
Rust fake-claude) was adopted by the TypeScript server, which took its session id, stopped it, and ended it "Stopped by
user". The tests find `ia-shim` at `target/debug/ia-shim`, else build it into `target/runs-tests-shim` (the outer
cargo may hold `target/`'s lock).
#### As built in R5.1: `huntaway-git`, git and worktrees

`rust/git` has `Git`, `paths`, `GitHubAccess`, `branchNames`, `worktree/`, `TaskBase`, `Worktrees` and
`StatusScripts`, function for function (`worktree::upstream::start_point` is `startPoint`, and so on), the same git
commands, arguments, environment (`GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0` for polled reads, hooks on),
timeouts (60 s a command and a fetch, 30 min a setup or teardown script, 5 min a status script, 5 s `ssh -G`) and
texts. How it is built and what it reaches:

- **`Git::new(config.agent_env())`** runs git with tokio (not `Proc`: it needs stdout as bytes, a 64 MiB cap with
  `truncated`, and stdin); `ssh -G` goes through `Proc`. Git stopped before it ends (a request interrupted or its
  socket closed, a timeout) is sent SIGTERM, as the TypeScript's is, so it removes `.git/index.lock`; SIGKILL follows
  after `STOP_GRACE` (3 s), waited for in the background (`rust/git/tests/git_stop.rs`). Scripts (`worktree::scripts::run_script`) lead a process group
  of their own, killed with `SIGKILL` when over their time, when they fail, or when their caller stops waiting; left
  alone when they succeed.
- **Reads** are the store's rows (`board::Reads` over `Db`); `huntaway-store` gained `task::review_threads`,
  `held_by`, `worktrees_in_flux` and `running` for it. Rows are `TaskRow`/`ProjectRow`, not the wire `Task`.
- **Writes and other areas** are a `board::Board` the composition root implements: `change` (`Tasks.change` with
  `Actor.board`, its checks and its event) and `notice` (`Threads.notice`), and, doing nothing by default until their
  areas are ported, `record_fingerprint` and `hold_project` (6.11's `Projects`/`Relocation`), `stop_leftovers`
  (`Leftovers.stopTask`), `forget_checkpoints` (R5.2), `delete_project`/`delete_profile`. `Worktrees::before_teardown`
  takes `Terminals`' hook (R7.1). `Worktrees.deleteProject`/`deleteProfile` are split: `clear_project`/`clear_profile`
  (refused while an agent runs; the tasks' worktrees removed, forced, each under its worktree lock, branches kept)
  then the board's deletion, which the server calls itself (`Areas::projects_delete` is async); `delete_project`/
  `delete_profile` (clear, then `Board::delete_*`) stay for the crate's tests. `GitHubAccess` is a trait (`NoGitHub` is `layerNone`); its 4.8 stack methods come
  with R5.5.
- **Values on the wire** (`wire::DiffResult`, `MergeWork`, `Branch`, `MergedWorktreeResult`) are serde structs in the
  contract's field order, here until R1.3 puts them in `huntaway-protocol`. The RPCs are wired in R5.2 (below):
  `git.taskDiff`, `git.mergeWork` and `projects.branches` are `TaskBase::diff`, `merge_work` and `branches`;
  `git.setupWorktree`/`teardownWorktree` are `Worktrees::setup`/`teardown` with `idle`, `projects.removeMergedWorktrees`
  is `remove_merged`. `StatusScripts::changed` (`GitArea.status_scripts`) is called by the reactor, in commit order, with
  the task as the move left it (the change's wire `Task`); `rust/server/tests/status_scripts.rs` checks it.
- **Checked**: the cases of `Git.test.ts`, `Worktrees.test.ts`, `TaskBase.test.ts`, `StatusScripts.test.ts`,
  `branchNames.test.ts` (its `branchNamesOf` case) and `worktree/files.test.ts`, on real repositories
  (`rust/git/tests`); and `tests/golden.rs`, which runs the TypeScript `TaskBase` under node
  (`tests/golden/taskbase.ts`) over the same board and repositories and compares the answers (`diff`, `mergeWork` and
  `branches` as text), skipped where `pnpm install` hasn't been run. Left to their areas: `Worktrees.test.ts`' launch
  cases (runs), the tasks area's checks on `start_from`, and the case that needs `Restack` (R5.5). An I/O error's text
  in a worktree file's report is Rust's, not Node's.
#### As built in R2.2 to R2.4: the board's writes

`huntaway-board` (`rust/board`) holds what the board's areas write. What its services share is one struct,
`huntaway_board::Areas` (the database, `KeyedLock`, the reactor's `Changes`, the data folder, home, `Proc`,
`--no-agents`), built in `rpc::Server::new` and reached as `call.server.areas`; each area adds its methods in an
`impl Areas` block of its own module (`tasks::service`, `projects`, `pens`, `attachments`, `tasks::dependencies`), so
an area is a module, not a field. A method returns `Result<_, huntaway_board::Fail>` (the contract's `RpcError`, or a
defect), which an RPC file maps to the server's `board::Fail` (`rpc::pens::board_fail`). A change runs as the
TypeScript's does: `self.locks.lock(LockKey::Task(id)).await`, then `self.db.tx(|tx| …)` reading, deciding (the pure
rules), writing and `tx.emit`ting, then `self.changes.offer(…)` after the commit. `huntaway_board::wire` has the rows'
wire conversions the writes give back, the same as `board.rs`'s reads (which R1.4 moves here: they should then share
them). `huntaway_board::git` is the little of the system git the projects area and sets run, until `huntaway-git`.

#### As built in R5.2: the Changes and Code tabs, checkpoints, and the git area's RPCs

- **`huntaway-git`** gained `changes_tab::ChangesTab` (`ChangesTab.ts`, with `changes::parse` for `changes/parse.ts`),
  `files_tab::FilesTab` (`FilesTab.ts`) and `checkpoints::Checkpoints` (`Checkpoints.ts`, with `checkpoints::{model,
  tools, changed, conversation, restore}` for `checkpoints/*.ts`), function for function, the same git commands,
  arguments and texts. It now depends on `huntaway-protocol` (the wire types: `GitStatus`, `GitTree`, `Turns`,
  `TurnDiff`, `RewindResult`… straight from the generated `rpc::git` and `rpc::checkpoints`) and `huntaway-shared` (the
  symbol rules `git.symbol` uses). Errors are `changes::ChangesError` and `checkpoints::model::CheckpointError`, each
  with `to_rpc()`, the TypeScript handlers' mapping. What crosses the wire keeps JavaScript's string rules where they
  show: lengths and slices in UTF-16 units (a grep hit's column and text, a turn's label), `trim`'s whitespace, the
  default sort (`js_cmp`) and a decoder's dropped BOM.
- **Checkpoints are the TypeScript's**: commits under `refs/huntaway/checkpoints/<task>/<n>` made with a scratch index
  in the worktree's git folder (its mtime copied, HA-237), rows in `checkpoints` (`huntaway_store::rows::checkpoint`,
  which also has the plan rule's reads and, until the threads area has rows of its own, `ThreadReaders.userMessage` and
  `firstUserMessage`). Either host reads the other's. A task's jobs run one at a time in order: a worker task per task
  while it has jobs (`enqueue`, `queued`). Paths from git stay bytes (the TypeScript's "byte strings"); one that isn't
  UTF-8 is never touched on disk. `after_turn`, `before_run`, `plan_only`, `rewound` and `forget` are there for the
  runs and worktrees that call them (R3.4, R3.5; `Board::forget_checkpoints`).
- **`TaskColumns`** gained `session_id`, `rewind` and `context` (a rewind's conversation rollback, or a new
  conversation).
- **The server** (`rust/server/src/git_area.rs`) builds the area once per server, on first use (`Server::git()`), and
  implements `board::Board` as `ServerBoard`: `change` is `Areas::tasks_change` (under the task's lock, the columns
  and the `task` event in one transaction, then the change offered to the reactor with what it was before), as the actor
  the git area names; `notice` is `Threads.notice`; `stop_leftovers` is `huntaway-runs`' `Leftovers` over the task's temp folder and
  worktree; `delete_project`/`delete_profile` aren't reached (`projects.delete` and `profiles.delete` call
  `Worktrees::clear_project`/`clear_profile`, then `Areas::projects_delete`/`Profiles::delete`); GitHub is `NoGitHub`
  (TODO R5.3) and the worktree lock the area's own `KeyedLock`. The git area also holds `TaskTmp` (the tasks' temp
  folders' removal and sweep). Recovery runs `Worktrees::recover` first (worktrees left `setting_up` marked failed,
  `tearing_down` ready or gone by their folder).
- **`TaskDeletion`** (`rust/server/src/task_deletion.rs`, runs/TaskDeletion.ts): the user's `tasks.delete`, an agent's
  approved `delete_task` (`board_links`), a suggestion's Delete, a learning subject's removal, a routine thread's pruning
  and the reactor's stack threads all reach it, through `Areas::delete_task` (the board's hook, which the composition
  root registers with `task_deletion::register`; without one, only `Areas::tasks_delete`). In order: the task's and its
  reviewers' runs aborted, its stack's thread read (`StackThreads::before_delete`), `Worktrees::for_deletion` (forced
  teardown once a setup under way is done, its branch with `delete_branch`, the levels on a merged task unstacked, its
  start ref dropped), the thread rehomed (`rehome`; one with no home has its run aborted and goes with the row), then
  `Areas::tasks_delete`. Checked on the server's RPC on a real repository (`rust/server/tests/deletion.rs`) and by
  `wire-cases.json`'s "worktree deletes" (tasks, projects and profiles with worktrees, the same on both hosts). `rpc/git.rs` serves every `git.*` method and, so that
  `rpc/projects.rs` stays the projects area's, `projects.branches` and `projects.removeMergedWorktrees`;
  `rpc/checkpoints.rs` serves `checkpoints.*`, filling a rewind's `task` from the board's read.
- **Checked**: the cases of `ChangesTab.test.ts`, `FilesTab.test.ts` and `Checkpoints.test.ts` (`rust/git/tests`;
  `changes/parse`, `files_tab`, `checkpoints::changed` and `conversation` have their pure cases), but "checkpoints
  through a run" (`RunOutput`, `RunEnds`, `LaunchFacts`), which come with R3.4 and R3.5; `rewound` and `cancel_rewind`
  are checked on their own. On the wire, `tests/parity/git-wire.sh` ([03-testing.md](03-testing.md#wire)): 59 read
  cases on a real repository over both transports, 25 write cases (two rewinds among them) and the folder both ways,
  the same bytes; and the demo board's refusals in `wire-cases.json`. By hand, the React app's Changes and Code tabs on
  that fixture, on each host (`ui-check.mjs`): the same screens. Not yet: R5.2's "done when", the Changes tab's checks
  in the React+Rust pairing (`apps/web/tests/ui/changes.test.mjs`), which make their project and task with
  `projects.create` and `tasks.create` (R2.2, R2.3).
- **Not ported**: nothing of the three services. Not the same: a rewind's "stopped part way" text quotes Rust's I/O
  error, not Node's; a grep hit or label cut through a surrogate pair has U+FFFD where JavaScript keeps the lone half.

#### As built in R5.3: gh and pull requests (`huntaway-git::github`)

- **`huntaway_git::github`** is apps/server/src/github, function for function: `gh::Gh` (`run` for the gh tools with
  the merge gate, `pr_merge`'s resolve and the stacked merge-async; `gh` for the board's own calls; `token`,
  `shell_env`, `fetch_env`), `commands` (gh/commands.ts), `access::GitHubAccessLive` (the git area's `GitHubAccess`,
  now what `TaskBase` gets in place of `NoGitHub`), `pr_watch` (`PrWatch` with prWatch/'s `target`, `pr`, `seen`,
  `failed`, `merged`), `pull_requests::PullRequests` (`find`, `find_later`, `unmerged`, `approval`,
  `follow_previews`), `merged_watcher::MergedWatcher` (merge/MergedWatcher.ts: its loop, 30 s then every 180 s,
  started by `main.rs`), `repos::GithubRepos` (the accounts and repository lists of 6.11), `fix_checks` (Fix broken
  checks up to the message) and `merge_gate` (`MergeGate.blocked`, the gh tools' say, until R5.5 has the gate). The
  shared rules (accounts, targets, hardening) were `huntaway-shared`'s `gh`/`gh_targets` already. The same arguments,
  environment (the agents', `GH_FIXED_ENV`, `UNSANDBOXED_GIT`, the account's private config folder made 0700 with
  `hosts.yml` 0600 and removed after the call, the day-old sweep), timeouts (600 s a tool call, 60 s the board's own,
  30 s a token or a help read, 5 s and 30 s for `unmerged` and `find`) and texts. gh runs with tokio in a process group
  of its own, sent SIGTERM (SIGKILL 3 s later) when its time is up or its caller goes, its output kept to 16 MiB a
  stream. JSON gh prints is read leniently over `serde_json::Value`, as the TypeScript reads it through `Schema.is`;
  news is built in the TypeScript's key order (`github::js` has `JSON.stringify`).
- **`huntaway-git` depends on `huntaway-board`** (it sits above it in the order) for `Areas::tasks_change` (a task's
  `pr_url` and `preview_url` set with the derived columns, its event and the reactor's offer, as `Tasks.change`) and its
  wire reads (the `task` event a kept read of checks publishes), and on `huntaway-prompts` for the pull requests' texts.
  The rows are `huntaway_store::rows::pr_watch` (`pr_watches`, `pr_states`, the watchers' queries); a `pr_watches`
  state is written in the schema's field order, where the TypeScript writes its spreads' order: the same JSON value, and
  each host reads the other's.
- **The fake gh** is `rust/git/src/bin/fake-gh.rs` (`env!("CARGO_BIN_EXE_fake-gh")` in rust/git's tests; target/debug
  elsewhere), the port of packages/testing's fake-gh.ts and fake-gh-repos.ts: the same state file, lock, answers, exit
  codes and calls log, byte for byte on 291 cases against the TypeScript fake (its SIGTERM is the TypeScript's: the
  call finishes and writes its state). `test-server.sh --fake-gh` still runs the TypeScript one, on both hosts.
- **The server**: `GitArea` builds `Gh` (`GhConfig::of(config)`), gives `TaskBase` the live access and
  `ServerConfig.ssh_config`, and holds `GitHub { gh, prs, pull_requests, merged, repos }`; `main.rs` registers the gh
  server's 17 tools (`huntaway_mcp::gh::register`, in their stubs' places: each runs `Gh::run` as the run's
  `mcp-run.json` account, in its folder, arguments given as null left out) and spawns the merged watcher; the reactor
  (`lifecycle::reactor::handle`) hands `ProjectChanged` with a new preview template to `follow_previews`. RPCs:
  `tasks.unmerged`, `tasks.fixChecks` (rpc/tasks.rs), `profiles.githubAccounts`, `profiles.githubRepos`
  (rpc/github_repos.rs).
- **With the runs area** (after R3.4/R3.5): Fix broken checks sends its message through `Runs::send` from the board
  (a refusal answered as `tasks.send`'s, its failures counted as told only once sent); `RunEnds::find_pull_request`
  (`find_later`, which skips tasks with no branch or one already, and review threads) looks up the pull request of a run
  no later one superseded, and of the set's tasks a lead's end moves to In review (HE-118);
  `MergedWatcher` asks `Runs::is_running` (`set_is_running`, from `main.rs`); the git area's notices are the task's
  thread's. `gh-run` and `gh-hook` are `huntaway-hooks`' (R4.5).
- **Since**: the `wait` tool's pull requests and its command's gh (R4.4), the in-review watcher (R5.4), GitHub's stacks
  (R5.5), the merged watcher's telemetry (R7.11), `projects.clone` and `projects.createOnGithub` (R7.14, `github::clone`).
- **Previews** (`github::preview`, `PullRequests::preview_status`, `board.previewStatus`): one GET with reqwest, its
  body left unread, 5 s in all; through the host's SOCKS proxy (names resolved there) unless the page is on this
  machine. The TypeScript asks directly with `fetch` and through the proxy with undici, which differ in the redirects
  they follow (five statuses, or every 3xx), what they refuse (`fetch`: bad ports, a user in the URL) and what a 21st
  redirect is (an error, or the answer); the port does as each does, with their error texts.
- **Checked**: the cases of `Gh.test.ts` (accounts and the config folder, gh's help read once, the merge gate, failures
  and `Done.`, the stacked merge, a wait's shim, push URLs, hooks, local paths, a repository's own config, fetches),
  `GitHubAccessLive`'s, `PullRequests.test.ts` (find where it's pushed, unmerged, approval), `PrWatch`'s reads, polls and
  logs, `MergedWatcher.test.ts`'s merged and closed, previews, `commands.test.ts`, `repos/model.test.ts` and
  `approvedByReviews`, on the fake gh (`rust/git/tests/github.rs`); `tests/golden_github.rs` against the TypeScript;
  `mcp-diff.mjs`, `wire-diff.mjs` and `tests/parity/pr-wire.sh` on the wire and the folder (03-testing.md).

#### As built in R5.5: `Restack` and GitHub's stacks (`huntaway-git`)

- **`huntaway_git::restack::Restack`** is git/Restack.ts with `restack::git` for restack/git.ts, step for step (the
  same git commands, hooks off, the `huntaway-restack-` worktree under the temp folder, `--force-with-lease`, the
  texts): `reconcile_dependants(&Task)`, `schedule(id)` (a tokio task per restack, under the board's `KeyedLock`
  `LockKey::Restack(repo)` and then the level's worktree lock, `Worktrees::with_lock`), `after_run(id)`, `settled(id)`
  (what a launch waits for: `LaunchFacts::set_before_work`, wired in `runs_area.rs`) and `resume()`. Its writes are
  `Areas::tasks_change` as the board (derived columns, the `task` event, the reactor's offer), its notices the git
  board's; the first conflict offers `Change::RestackAsk` with huntaway-prompts' `restack` text. Whether an agent is in
  a level's worktree is `Worktrees::agent_in_worktree` or, once `main.rs` sets it (`set_is_running`), the runs area's
  `is_running` of the task and its review threads. `set_after_rebase` is the TypeScript's `AfterRebase`.
- **`huntaway_git::github::stacks::GhStacks`** is github/GhStacks.ts: `link(id)` (in the background, one at a time
  under a semaphore, a failure said once per pull-request pair), `link_all()`, `settled()`, `restacked`, `retarget`,
  `set_wait` (`GhStackWait`). **`GitHubAccess`** gained `restacked`, `retarget` and `link_stacks`, which default to
  `noGitHubStacks`'s answers; **`GitHubAccessStacked`** (`GitHubAccessLive` with `GhStacks`) has them, and is what
  `Restack` is given. `TaskBase` keeps the live access (it needs none of them). The fake gh had GitHub's stacks already.
- **The server**: `GitArea.restack` and `GitArea.github.stacks`. The reactor: `RunExited` → `restack.after_run`; a
  `TaskChanged` to merged → `restack.reconcile_dependants` (before the merge queue, so a waiting level waits for its
  restack); a `pr_url` set or changed → `stacks.link`. Recovery (`recovery::run`, which now takes the git area):
  `restack.resume()` and `stacks.link_all()` in the background, after the runs' re-attach. `huntaway-store`'s
  `task::restacks_due` and `unstacked_pr_projects` are TaskRepo's.
- **Checked** (`rust/git/tests/stacks.rs`, 18 cases): Stacks.test.ts' restack cases (a squash-merged level below, an
  upstream that's another branch, three levels, a conflict to the agent then the user then finished by a run's end,
  remote ahead and uncommitted, no remote, an agent running, a restack due at a restart; and a reviewer the runs area
  says runs) and GhStacks.test.ts' (linking and a second level not stacked, said once; the level below linked first;
  linking at a start; not on one whose base will change; GitHub's restack taken in; unstacking before a retarget,
  recorded or not; the wait given up and an unstacked level), on real git and the Rust fake gh. No reactor runs there:
  the tests call what it would, and read `RestackAsk` off the queue. **Left to the flow area**, with `MergeTargets` and
  `Merges`: `RestackAsk`'s send (`askToRestack`), and the cases "a waiting level merges once restacked", "a restacked
  level's agent is told…", "a waiting level can be talked to…", where held tasks go and the whole-stack merges; the
  retarget case sends its level onward with the columns `setTarget`'s `onward` writes.

#### As built in R5.4 and R5.5: reviews, merges and stacks (`huntaway-flow`)

`rust/flow` (`huntaway-flow`) was made in R5.4 with `review` and `merge`; `writes` is review/taskWrites.ts (a task's
write under its lock in one transaction that may read what decides it, `huntaway_runs::service::write` for the derived
columns and the `task` event, then the board's `TaskChanged`) and `FlowError` (`ReviewRefused`, a refused send, the
board's errors; `to_rpc` is the RPC's `reviewRefused`/`sendRefused`). The server builds the area in `flow_area.rs`
(`Server::flow()`, after the runs area): `FlowArea { reviews, summaries, in_review, merges, gate, targets,
stack_threads }`.

- **`review::{model, repo, work, stats, reviews, summaries}`** (model.ts, ReviewRepo.ts, work.ts, ReviewStats.ts,
  changesCode.ts, Reviews.ts, Summaries.ts), function for function, the same texts: who reviews (the project's, else
  the profile's, else one with the task's config, `LaunchFacts::config`), a thread per reviewer kept from one review
  to the next, the prompt (`huntaway_prompts::texts::review`), the part's `after_run`, the later-run check and the
  recording in one transaction under the task's lock, `LockKey::Review`/`Summary` for one start at a time; `submit`
  (stats in `review_stats` with the work's effort, in the same transaction), a part's end, `combine`, a round of fixes
  (`review_round`) or Needs attention out of rounds, `extend`, `supersede`, `stop_task`, `reconcile_all`
  (Recovery), `held` (`ReviewDue`). The rows are `huntaway_store::rows::review`. A JSON column's keys are in the
  struct's order (the contract's), where the TypeScript writes its spreads' order: the same values, the same wire.
- **`submit_review`** is registered by `flow_area::register_tools` in its stub's place (null arguments dropped, a lone
  string a list of one, then its parameters decoded, as `threadTool` does); `RunEnds.reviews` is on.
- **`merge::{decide, request, sets, targets}`** (decide.ts, request.ts, sets.ts, targets.ts) are pure over
  `huntaway_board::tasks::lanes`; **`gate::MergeGate`** (`required`, `request_summary`, `ask` with the card's
  metadata in the TypeScript's order, `settle`, `decide`; `GateDecider` is what `Questions::on_merge_approval` gets);
  **`merges::Merges`** (`reconcile_lane` under `LockKey::Merges`, `reconcile_all`, `task_changed` with the lane
  columns and the sets' notes); **`merge_targets::MergeTargets`** (`task_changed`, `set_target`, `merge_stack`,
  `ask_to_restack`); **`facts::MergeFacts`**, the `MergeFactsReader` the board's `tasks_update` asks before the task's
  lock (`Areas::register_merge_facts`: a seam added to `huntaway-board`, as MergeFacts.ts is the tasks area's).
- **The server**: the reactor's `RestackAsk`, `ReviewFinished`, `ReviewDue`, `PromptStarted`, and in `TaskChanged`
  the TypeScript's order (restack, merge targets, merge queue, the In review rule, stack titles and threads); Recovery's
  `Merges.reconcileAll` after `reattach` and `Reviews.reconcileAll` after `startUnblocked`; `tasks.review`,
  `extendReview`, `summarize`, `mergeTarget`, `mergeStack` served, and `tasks.stop` is `Reviews.stopTask`.
- **Checked**: `rust/runs/scripts/runs-flow.mjs` (a review with a round of fixes, a summary, a merge request, a target
  closed and its task sent onward) and `tests/parity/runs-swap.sh --review` the same on both hosts; the refusals in
  `wire-cases.json` (12 cases); model.test.ts (15 unit tests, `review/model_tests.rs`; its prompt texts are
  `rust/prompts`' goldens'), Reviews.test.ts (all 24, `tests/reviews.rs`), decide.test.ts, request.test.ts and
  sets.test.ts (29 unit tests, `merge/*_tests.rs`; decide.test.ts's lanes and stacks blocks are huntaway-board's
  `lanes` tests), Merges.test.ts (all 7), Stacks.test.ts's MergeTargets and Merges cases and SetsLanding.test.ts's
  landing cases (`tests/merges.rs`, 20). Not ported: SetsLanding's "leaving the set" (the tasks area's). **Decided** in the tests: a launch here fails at once
  (no ia-shim), so `tests/reviews.rs`' reactor holds the board's launches' ends until its `settle`, as though they took
  a while. A write's decision reads through its own transaction (`rows::run::has_active`, not `Runs::is_running`,
  whose read connection can't see the write and, on a database in memory, panics).
- **Since**: a reviewer's or summary writer's context meter is cleared as its new conversation starts
  (`ContextMeter::clear`); telemetry's `review`, and `merge` requested (`Merges`), are sent. **Elsewhere**: workflows' reviews, verdict steps and merge prompts (R7.4 since: a workflow thread's `ReviewFinished`
  and `submit_review` are the workflow engine's; its merge prompts are the `WorkflowFacts` seam's), `Fanout` (R7.14). The fake agent's merge
  says it's done with `update_task`, a board tool of R4.3's, so runs-flow's merge stops at the request (the fake is
  run without its merge knob) and the user moves the task to Done.

- **`review::in_review::InReview`** (InReview.ts's `sweep` and watcher; Fix broken checks stayed R5.3's
  `github::fix_checks`): the tasks in In review with a pull request in projects that watch them
  (`huntaway_store::rows::pr_watch::in_review`), each read every 120 s from when the board first sees it there (a sweep
  every 15 s, the first at once, four reads at a time; nothing with `--no-agents`), as its task's account, through
  `PrWatch`; failures back off as a wait's do and are said once at `GIVE_UP`; news the project wakes for goes to an idle
  agent through `Runs::send` (`Outgoing::board`, the `wakeMessage` text with the failed jobs' logs), checked again after
  the logs are read (`set_after_logs` is the TypeScript's `AfterLogs`). The pure rules (`decideWake`, `idle`, `woke`,
  `COMMENT_WAKES`) are `huntaway_git::github::pr_watch::in_review`; `pr_watch::read_row`/`write_row` are public for
  the wake's transaction. Its clock is the service's (`set_clock`, milliseconds), so tests sweep "as though n reads'
  time had gone by" without pausing tokio's clock, which would time gh's calls out at once. `FlowArea.in_review`;
  `main.rs` spawns the watcher. Checked: InReview.test.ts's eight watcher cases and its Fix broken checks case
  (`rust/flow/tests/in_review.rs`, on the Rust fake gh and the runs area with no ia-shim, a reactor of the test's own
  taking `RunExited`). Where it differs: a wake's run fails to launch at once here, so the first case checks the task
  left In review rather than that it is In progress.
- **`merge::stack_threads::StackThreads`** (tasks/StackThreads.ts, HE-105): the pure rules (`stack_thread_title`,
  `is_stack_thread`, `stack_thread_of`, `held_level`, `home_in`, `settle_threads`) and the service: `thread`
  (`tasks.stackThread`: found or made in the transaction that looks for it, in the stack's project under its bottom,
  pinned "Stack: …", its first config; `Invalid` `id` for a task in no stack), `find`, `move_under` and `settle` (the
  reactor's step: the threads moved where their stacks' homes are; the ones with no stack left are given back, and the
  reactor aborts their runs and deletes them with `Areas::delete_task`), and TaskDeletion's `before_delete` and
  `rehome` (the thread moved where its stack will have a home before a deleted task's row goes, read before the levels
  on a merged task are unstacked). The board's delete also gives a thread still under the deleted task to the first
  level on it (`lanes::stack_thread_heir`) and `settle` moves it on from there. The ported cases delete a merged task
  as TaskDeletion does (`before_delete`, the levels unstacked, `rehome`, the row). Checked: settleThreads.test.ts's 6 cases (unit tests) and StackThreads.test.ts's, with the one on the system prompts and
  one more on all a stack thread is told of its levels, on the board's services with the reactor's two stack steps
  (`rust/flow/tests/stack_threads.rs`). `is_stack_thread`, `stack_thread_of` and `held_level` are in
  `huntaway_board::tasks::lanes`, as the prompts and the launch read them too.
- **Stack titles** were ported twice at once: as `merge::stack_titles` here (with no title model) and, with the model,
  as huntaway-agents' `titles::stack` (R3.6). The server uses the latter (the runs area's `stack_titles`: the reactor's
  `changed`, `tasks.updateStack`, Recovery's `resume`); the flow crate's copy was removed on merging, its title cases
  with it (huntaway-agents has its own).
#### As built in R4.1: the MCP dispatcher (`huntaway-mcp`)

`rust/mcp` has `mcp/`'s frame (`jsonrpc`, `tool`, `McpServers`, `McpCallRepo`, `ToolCalls`, `McpHooks`, the three
transports) and `mcp-stdio.ts`; the tools themselves come with their areas (R4.3 the board's, R5.3 gh's, R7.x the
machine's). `huntaway_mcp::Mcp` is the area as `main.rs` builds it; `huntaway-rs` mounts its routes beside the RPC's
(`http::router_with(server, areas)`, inside the CORS and body-limit layers), takes up the board calls a stopped server left
executing after recovery (`mcp.start()`: `toolCalls.resume`, and the hourly prune), and has the hidden `mcp-stdio <url>`
subcommand (the ACP adapter's, R3.x/R9.3).

- **Tools are the TypeScript's definitions.** A built-in tool is `ToolDef::built_in(server, name)`: its listing and its
  annotations from huntaway-prompts' `tools.json`, its parameters from `src/fixtures/params.json`, which
  `rust/mcp/scripts/fixtures.mjs` writes by walking each tool's Effect `parametersSchema` AST (kinds, `getExpected`,
  the checks' representations). `params::decode` checks arguments as `Schema.decodeUnknownEffect(Schema.toCodecJson
  (…))` does, with Effect's message (`Expected string\n  at ["task_id"]`): a struct's keys in order then its index
  signature's, a union's members picked by the input's runtime type and a literal's value, a `Number`'s JSON names
  (`"Infinity"`… for a number with no `isFinite`/`isInt`), the first failing check. It checks, it doesn't transform:
  handlers read the arguments as given. `tests/decode.rs` holds it to Effect on 7,273 arguments the script made from
  every schema (one thing wrong at a time, at every depth). A filter Effect has no representation of must pass
  everything (the script fails otherwise), like `wait`'s `shownBounds`.
- **Registration**: `builtin::register` puts every tool of the five servers on `McpServers` in the TypeScript's order,
  each a stub answering `<tool> isn't available on the Rust host yet` once its arguments pass, but `a2ui_rules` and
  `a2ui_check` (earlier blocks from `thread_items`), which are cheap. `McpServers::add` replaces a tool **in place**
  (the TypeScript appends; it registers each tool once), so an area's handlers take their stubs' places and
  `tools/list` keeps the order. The desktop's, Spaces' and browser's servers are gated off for launches (`serves`).
- **`ToolCalls`**: a call is a task in the dispatcher's `JoinSet` with a `watch` its other deliveries wait on;
  `shutdown()` aborts them (a server stopping: the rows stay `executing`), and a new `ToolCalls` over the same `Parts`
  is a restart. The gates, texts and order are the TypeScript's. Across hosts came with R8.2
  ([below](#as-built-in-r82-dial-in-ssh-devices-the-mesh-tools-across-hosts)): `huntaway_mcp::across`, `remote`,
  `up_call`.
- **Hooks**: `McpHooks` (`call_made`, `ask_rule`, `cancelled`) is `NoHooks` until R4.2/R4.4 (an ask is refused, as
  `layerNone`); `Rules` (`decideBoardTool`, R4.5) is `UnportedRules`, which **refuses the board calls of a task the
  rules hold** (the assistant and the threads under it), closed rather than open, until the rules are read.
- **HTTP** (`transport::http`): `/api/mcp/{run}/{server}`, any method (the ones but POST, GET and DELETE answered as
  no route, as the TypeScript's router has none for them); no sessions (no `Mcp-Session-Id`, as the TypeScript); the
  priming event, then a keepalive at once (as `Stream.tick`'s first), then every 20 s; a 32 MiB body read by the route
  itself. The run's secret is `huntaway_store::datadir::identity::run_secret(board token, run)`.
- **Control and Codex** (`transport::control::McpControl`, `transport::codex::handle`): what R3.x's line handlers call
  for `mcp_message`, `control_cancel_request` and `item/tool/call`; `initialize_line` and `manifest` for the launch.
  `run_url(internal_url, run)` is the launch's `mcp.url`.
- **JSON as JavaScript writes it** (`js::stringify`, `js::pretty`): numbers as `JSON.stringify` writes them and integer
  keys first, for every answer, row and line (a tool's result is `JSON.stringify(v, null, 2)`).

Checked: the cases of `ToolCalls.test.ts` (the up-call's with R8.2, `rust/mcp/tests/across.rs`), `transport/http.test.ts` (but the plugin
server's), `transport/control.test.ts` (but the answer-before-done case, which needs a run folder that watches its
writes), `mcp-stdio.test.ts` (but the ACP agent's, which comes with the adapter), in `rust/mcp/tests`; `tools/list` for
every server and audience against the recorded listings, byte for byte; and `scripts/mcp-diff.mjs` (03-testing.md):
93 requests answered the same by both hosts, 3 known differences.

#### As built in R4.3 and R4.4: the board's tools, approvals and wait

`huntaway_mcp::board` (`rust/mcp/src/board`) is `mcp/tools/`, `resolve.ts`, `tasks/TaskRefs.ts`, `permissions/
Approvals.ts`, `mcp/Wait.ts` and `mcp/wait/`, file for file: `reach` (resolve and TaskRefs, rule for rule),
`task_json`, `projects`, `tasks`, `pens`, `questions`, `tracking` (with `assistant/trackedList.ts`), `suggestions`
(with `suggestionText.ts` and `Suggestions.post`, a card through `Threads::card`), `connections`, `review`, `wait`,
`approvals` and `waits`. `huntaway-mcp` now depends on `huntaway-board`, `huntaway-threads` and `huntaway-agents`.

- **`Board::new(BoardParts)`** is built by `main.rs` over `Server.areas` and `Server.threads` (so the MCP area is
  built after the RPC server now); `board::register` puts each tool in its stub's place; `Board::hooks(inner)` is the
  `McpHooks` the dispatcher gets (`Wait.hooks`: `call_made` ends the run's wait, `cancelled` the call's, `ask_rule`
  is `inner`'s, the permissions' with R4.2).
- **Results are the TypeScript's bytes**: a tool builds a `serde_json` map in the TypeScript's insertion order
  (`preserve_order`), wire values serialized from the protocol's types; the dispatcher writes it with `js::pretty`.
- **`RegisteredTool::with_prepare`**: what `boardTool` does to the arguments before they're decoded (nulls dropped
  unless `keepNulls`; `request_user_input`'s plain-string options, `update_project`'s nullable reviewers,
  `submit_review`'s one-string lists).
- **`Links`** (`board/links.rs`) is what the tools need of the areas above `huntaway-mcp`: `Runs.send`/`isRunning`
  (`SendFail::Refused` is `SendRefused`), `TaskDeletion.delete`, `Permissions.approve`/`asked`, `Questions.card`/
  `ask`, `CommandApproval.ask`, `ApprovalRules.decide` for Bash, `Reviews.submit`, `PrWatch.request`,
  `WorkflowEngine.latestRuns`, `BackgroundWork.sync`, `RunInput.queuedForTurnEnd`, `TaskTmp.ensure`, `Gh.shellEnv`.
  `NoLinks` answers as a host started with `--no-agents` and no one to ask: `send` is `decideSend` with no agents
  (an archived project refused, a conversation with nothing to say a no-op, else `no_agents`), an approval is refused
  as `refuseAsk`, a question or a review "isn't available on the Rust host yet", a wait's command that needs asking
  is refused as `CommandApproval.layerNone`, a wait's `pull_request` refused, no workflows; the tests use it.
  **`huntaway_server::board_links::ServerLinks`** is the host's, over `Server`: `Runs::send` with the agent's hops,
  `is_running`, a deletion stopping the task's runs and its review threads' first (as `tasks.delete`),
  `Permissions::approve`/`asked`/`ask` (a wait's command a `Bash` prompt), `Questions::card`/`ask`, the approval
  rules' `decide` for Bash, `PrWatch::request`/`poll`/`watch`/`delivered`/`last`, `Gh::shell_env` for the task's
  account, `RunInput::queued_for_turn_end` and `LaunchFacts::task_tmp` (`RunsArea.facts`). The runs are reached as
  `server.runs()`, set after the MCP area is built. `submit_review` and
  `background_wait` are registered over the board's by the flow and runs areas (R5.4, R3.7). `RunWaits` is
  `huntaway_runs::waits`, below: the run's output and end write the stored wait, and `Wait::over` ends a wait on
  another board call meanwhile.
- **`Wait`** (`board/waits.rs`): a wait per run (a new one of the run supersedes the last, which returns `resumed`),
  subscribed to the board's events before it reads, checking on every event of its tasks and every 5 s; its clock is
  tokio's (paused in tests) over the wall time at start. Its command runs under `bash -c LAUNCH` in a process group of
  its own with the stdin watchdog, killed with its group when it exits or the wait ends; the last 4000 bytes kept.
  What a run's output does to the stored wait is `huntaway_runs::waits` (`RunWaits.ts`): a Claude line in its
  transaction (its own thread's other tool calls and a turn's end clear it; a subagent's terminal status records
  `subagent_finished`, the first only, when the call it's about is an `Agent` or `Task` call, read through the
  transaction); a Codex line's `Working` and turn end in its transaction, its `SubagentEnded` after the commit; a run's
  end (`RunEnds`, after the lock). Each publishes the task, which wakes the wait. The approvals' `projectsDeleted` (expiring a deleted
  project's approvals, their agents told) is `Permissions::spawn_projects_deleted`.
- **Not ported**: (a new `repo_path` for a project is `Relocation.check`ed before asking and `Relocation.update`d
  once approved since R7.14; tasks and tracked items on other hosts are looked for there since R8.2);
  `request_connection` checks its caller and reason, then says it isn't available (Google's OAuth, the assistant
  area); `PrWatch.delivered` and a pull request's news note (R5.3). `status_scripts`' keys are sorted by a
  case-insensitive compare, not ICU's `localeCompare`.
- **Checked**: `rust/mcp/tests/board_tools.rs` (28 cases of resolve, approvals, tasks, starting, hops, pens,
  tracking, questions, wait and Wait tests, with a `Links` whose user answers when the test says); the rules' own cases
  in each module; and mcp-diff's 63 tool cases ([03-testing.md](03-testing.md#mcp)).

#### As built in R3.2: threads and the Claude driver

**`huntaway-threads`** (`rust/threads`) is `threads/`: `huntaway-board` isn't made yet, so the threads are a crate of
their own in its place in the order (above store and platform, below agents and runs), to become
`huntaway-board::threads` when the board's crate comes (a move, no change).

- **`model`**: `WriteNo`, `legacy_id`/`legacy_block_id`/`write_no_of`, `ItemMeta` (fields in the TypeScript's order,
  which is the order a meta is written in), `Entry`, `StoredRequest`, `AgentWrite`. **`NewEvent`** (lib.rs) is a
  `SavedEvent` without its number and thread, reading and writing the TypeScript's JSON.
- **`store`** (`ThreadStore.ts`): functions over a caller's connection or `Tx` (`append`, `window`, `page`,
  `events_after`, `prune`, the readers' scans); the statements are `huntaway_store::rows::thread`'s. An item's `data`
  is written in the struct's order, not the TypeScript's insertion order: the rows are equal as JSON values, and the
  wire (Effect's schema order) is the same bytes. Rows are read as `JSON.parse` reads what the TS host wrote
  (`huntaway_store::json_text`, every JSON row and column of huntaway-store's too: a lone surrogate escape as U+FFFD,
  nesting up to 1024 levels on a grown stack). **Decided**: one row that still doesn't read never fails its thread: an
  item is a warning notice in its place (`store::UNREADABLE`, code `unreadable`, its id and time, its row untouched), a
  request is left out, a saved event that doesn't read sends the client to a fresh window. A task's, project's or
  profile's JSON column that doesn't read is its fallback, and a whole-row write keeps its text while the value is still
  that fallback (`columns::Unread`), where the TS host would write the fallback.
- **`threads::Threads`** (`Threads.ts`): the board's writes (`user_message`, `notice`, `report`, `card`, `update_item`,
  `open_request`, `resolve_request`) and the agents' (`append_from_agent`, `write_from_agent`, `write_from_run` in a
  line's own `Tx`), each publishing after its commit; previews; `watch` (a `Watch`: `first`, then `next().await`) and
  `page`; `stored`/`stored_in`; `prune` and `spawn_pruner` (hourly; `main.rs` starts it). A write that changes a task's
  todo list calls the `TaskChanged` hook given to `Threads::new`, by which the server publishes the task (`rpc/threads.rs`
  does it once the write commits, as the board's reads are on connections of their own: the TypeScript emits it in the
  write's transaction). The clock is the service's (`with_clock`, a test's). **Decided**: a write's hooks run once the
  writer is let go, so two writes' publications can cross; a `Watch` holds a saved event that comes before one numbered
  lower until the gap fills, so a watcher still gets the thread's events in order, each once.
- **`readers::ThreadReaders`** (`ThreadReaders.ts`): the pure scans (`said`, `*_of`) and the service, which reads 64
  entries, then four times as many while a scan reads past the last.
- Tests: the cases of `ThreadStore.test.ts`, `Threads.test.ts` and `ThreadReaders.test.ts` (not prompt analytics'
  index check or attachments' references, which belong to areas not ported).

**`huntaway-agents`** (`rust/agents`) has `agents/claude/` and the Claude half of `agents/rules.ts`, all pure:
`claude::lines` (`decode_line`), `tools`, `subagents`, `state` (`TranslatorState`; `translate` takes it by reference
and gives a new one), `requests` (`request_for_prompt`), `translate` (`translate`, `observe`, `state_from_items`,
`LineEffect`, `result_error`, `turn_cost`, `is_foreign_result`), `access`, `launch` (`claude_launch` →
`LaunchSpec`, whose `launch()` is what `RunDir::prepare` takes), `rules`, and `json` (JavaScript's numbers and trim,
Effect's optional keys). Patches, metadata and a subagent's state are `serde_json` values built in the TypeScript's
insertion order (an object spread keeps a key where it was), since they are published as given. Checked against what
the TypeScript makes, as JSON text: the 22 recorded sessions step by step (events, metas, effects, warnings, and a state
rebuilt from the store before any step), translate.test.ts's 36 histories, every recorded line (923), and 38 launches;
`rust/agents/scripts/record.mjs` records the fixtures from the TypeScript modules (`node rust/agents/scripts/record.mjs`).
Where it differs: the translator's requests are kept in insertion order where Effect's `HashMap` iterates by hash (it
shows only when several open requests name one call with no parent), and a `Malformed` line's `issue` is serde's text.

**`huntaway_runs::claude::ClaudeOutput`** (`runs/claude/output.ts`) is the `RunOutput` of a Claude run: each line
decoded, translated (with the next write number when it makes items) and written with what it tells the run (its
session and Code Mode, the turn's start, the turn's end with its cost and the task's session, `agent_at`, the model
fallback) in one transaction with the offset after it; then the translator state kept, the `awaited` file, previews,
and `ClaudeHooks::after_line`. A run followed afresh rebuilds the state from the thread as stored, and takes in what
others wrote meanwhile from the log. What follows the commit is `ClaudeHooks` (R3.4 to R3.7: closing the input at a
turn's end, steers taken in, control requests, checkpoints, documents' hooks, background work, the context meter, rate
limits, the tools an `init` lists). Not ported: `handleChunk` (each line is a transaction of its own, the TypeScript's
fallback).

#### As built in R3.4 and R3.5: send, steer, stop, and the end of a run

`huntaway-runs` now has the rest of `runs/` for Claude runs, each service a struct the composition root builds once:

- **Pure**: `queue` (`queue.ts`: `decide_send`, `combine`, `taken_at_start`, the board's commands), `finish`
  (`finish.ts`: `decide_finish`, `outcome_of`, `review_due`, the todo nudge's facts), `sets` (`runs/sets.ts`).
- **`requests::AgentRequests`** (`AgentRequests.ts`): the agent's control requests by kind. `mcp_message`s go to the
  handler the server registers (`register_mcp`: huntaway-mcp's `McpControl`, which the runs crate can't depend on), the
  board's servers are described by a `BoardServers` the server provides (the manifest for the `initialize` line, which
  HTTP servers it serves). **`can_use_tool` goes to the handler `set_permissions` gives**: the server's hands it to
  `huntaway_runs::permissions::Permissions` (R4.2: `spawn_control`, `on_cancel`, `resume` before a re-attached run is
  followed, `ended` with whether the task is idle). With none set, `NoPermissions` answers at once as the TypeScript
  `AgentRequests` does with no permissions area registered, `{subtype: "error", request_id, error: "the board doesn't
  handle \"can_use_tool\" requests"}`; any other request is answered with that error too.
- **`hooks`**: `TurnHooks` (6.2's documents register there), and `Background`, what the runs area reads and keeps of
  a run's background work: R3.7's `background::BackgroundWork` (below); `NoBackground` is for tests that leave it out.
- **`input::RunInput`** (`RunInput.ts`): steers written in order, taken in (`steered`, in the line's transaction),
  HE-113's queue for the turn's end, a turn's end closing the input (or `STEER_GRACE` for steers waiting), a stop's
  interrupt and `STOP_GRACE`, `rearm` after a restart (`BACKGROUND_GRACE` for a run between turns). Timers are tokio
  tasks, one of each kind per run, re-armed by replacing; `settled(run, Timer)` waits for one (tests).
- **`launch::LaunchFacts`** (`LaunchFacts.ts`, Claude's half): the config, the worktree set up (`Worktrees::setup`) and
  checkpointed (`Checkpoints::before_run`), the task's temp folder (`TaskTmp.ensure`, its root and folder names the
  TypeScript's), where it works, its model, effort and mode, the start prompt and system prompt (huntaway-agents'
  **`prompts::Prompts`**, `Prompts.ts`: the `PromptContext` gathered from the rows), `claude_launch`, the run's
  `config_dir` and effort recorded (a thread with no conversation yet takes its config's folder). A Codex or an ACP
  config has its own half (R6.1, R6.2, below). As the TypeScript's since: a set's lead sets up its followers'
  worktrees with its own and is granted those waiting in To do, under each one's task lock (HE-118, `set_locks`;
  `--add-dir`s, a Codex run's writable roots with their repositories' git directories, none for an ACP agent), and
  `Prompts::system` tells it of the set (`setFor`); a stack's own thread gets its open levels' worktrees (HE-105,
  `stack_dirs`); every agent's launch waits for its project's relocation (`set_relocation`) and its task's restack.
  The approval rules are `LaunchRules`: the server's reads R4.5's
  `ApprovalRules::for_task` (the assistant's and its threads'; none for the others). R7.6 added a learning subject's
  builder (`builder_of`). The hooks' launcher is
  `HUNTAWAY_EXE`, else the server's own binary (`huntaway-rs approval-hook`).
- **The stack in the prompts** (HE-105; `huntaway_agents::prompts::stack` is prompts/stack.ts): a stack's thread is told
  its levels, or the one held (`stack_brief_of`), and a level where it is in the stack and the thread that manages it
  (`stack_level_of`, from the task as it is, not as it's told), which its run has made when there's none: the flow area
  gives `Prompts` its `StackThreads` (`set_stack_threads`). `rust/server/tests/agents_told.rs` checks it on the areas as
  the composition root builds them.
- **`service::Runs`** (`Runs.ts`): `send` (with `/output-style`, `/new`, `/plan`), `send_queued`, `stop`, `abort`,
  `drop_queued`, `created`, `new_session`, `compact`, `reattach` (Recovery's adopt, then `AgentRequests::resume`
  before following, the task's `steerable`, `RunInput::rearm`, and the tasks running with no run: "Interrupted by server
  restart"), `start_waiting`, `start_unblocked` and the 30-second pass. Registering is one transaction; a launch is a
  tokio task per thread that a stop while it prepares gives up (a `watch` it selects on before the shim is asked to
  start, and checks after). Errors are `RunsError` (`SendRefused`'s reasons; `to_rpc` is the RPC's `sendRefused`).
  The usage gate, titles, `stopBackground` and `waitForReset` came with R3.6 and R3.7 (below), the output
  styles' listing with R7.2.
- **`ends::RunEnds`** (`RunEnds.ts`): the reactor's `RunExited`. **Decided**: with no reviews area (`reviews: false`,
  until R5.4), a task its project reviews goes on to In review rather than wait in In progress for a review that never
  starts. Tokens and dev servers came with R3.6 and R3.7, waits with R4.4, `PullRequests.findLater` with
  R5.3 and the workflows' columns with R7.4.
- **`run_hooks::RunHooks`** is `ClaudeHooks` for the runs area: steers taken in (`steered`), a turn's checkpoint after
  its commit (`turn_recorded`: `Checkpoints::after_turn`), the agent's requests and their cancellations, the turn
  hooks, then the end of a turn closing the input. `ClaudeOutput` also says in the thread when Claude Code refuses the
  board's tools (the `initialize` answered with an error).

The server: `runs_area::RunsArea` builds them (`main.rs`, after the MCP area; `Server::runs()`), the port is bound
before recovery so a run started then knows its MCP URL, recovery is `Runs::reattach` then `start_unblocked`, the
reactor takes `RunExited` (`RunEnds`, then `TaskBase::keep_starts`), writes a change's notes to its thread and starts
unblocked tasks; `tasks.send`, `tasks.stop` and `tasks.dropQueued` are served, `tasks.create` with `start` starts the
agent, `tasks.delete` aborts the task's runs first, `host.info` says `agents: true` unless `--no-agents`. The git area's
board writes its notices to the thread (`Threads.notice`). `test-server.sh --rust` builds ia-shim as the TypeScript
server's start does. The runs area registers its `RunLink` (a decision written on a run's input; a late answer's
message sent with `Runs::send`, a refusal as the RPC's error) with the permission prompts and the questions, and
`tasks.send` goes through `UserMessages` (sent, then the agent's questions settled and, unless queued, its prompts
skipped); the reactor expires a deleted task's prompts and applies a changed mode (`permissions_changed`).

Checked: the cases of `queue.test.ts`, `finish.test.ts` and `sets.test.ts` (`rust/runs/tests/{queue,finish,sets}.rs`,
26), and 35 of `Runs.test.ts` and `RunEnds.test.ts` on the board's services with a scripted agent
(`rust/runs/tests/runs.rs`; left out with their areas: `/output-style`'s listing, the merge lane; R3.6's usage, meter
and compaction cases were added with it). `rust/runs/scripts/runs-flow.mjs` on a TypeScript and a Rust `--seed --fake-claude`
server gives the same tasks, contexts and threads;
`tests/parity/runs-swap.sh` gives the same for a run that one host started and the other re-attached, steered, stopped
and ended, all four ways; `wire-cases.json` has `tasks.send`, `tasks.stop` and `tasks.dropQueued`'s refusals and no-ops
(no agents). By hand, the React app against the Rust host: a task started, its thread filling, a message from the
composer, a steer while it works, Stop.
#### As built in R4.2 and R4.5: permissions, questions, approval rules and the hooks

**`huntaway_runs::permissions`** (`rust/runs/src/permissions/`; `apps/server/src/permissions`, `agents/ApprovalRules.ts`,
the server half of `agents/rules.ts`):

- **`Permissions`** (`service.rs`): `ask(asker, use)` (a tool call: the rules, the thread's always-allowed tools and own
  folder, its mode, or the user), `ask_rule` (what an approval rule asks of a board call), `approve` and `asked` (the
  board's own approvals, for R4.4), `answer(id, answer, by)` (the first wins; allow-always; a plan's mode; a late
  question or plan answered by message, the message sent through the `RunLink`), `skip_for` (a user's message),
  `pending`, `approvals`, `apply_mode`, `expire_for(ExpireScope)`, `sweep(at)` and `spawn_sweeper` (every 15 s),
  `expire_orphans` (Recovery, before runs are re-attached), and for a run's control requests `on_control(run, line)`
  (or `spawn_control`, which runs it in the background: it waits for the user), `on_cancel(run, request_id)`,
  `resume(run)` (a re-attached run's unanswered `can_use_tool` prompts) and `ended(run, idle)`; `on_codex` for R6.1.
  Waiting is a `Notify` per request id, enabled before the row is read; `asking(call)` and `settled(call)` are for
  tests. The clock is the service's (`with_clock`).
- **`RunLink`** (mod.rs) is what it needs of the runs area, which is built over it: `respond(run, {subtype: "success",
  request_id, response})` (written on the input as `{type: "control_response", response}`; false when it no longer
  takes input), `send(task, text, queue)` (`Runs.send` as the user, a `SendRefused` already as the RPC's error),
  `respond_codex` and `is_acp` (defaults for R6.1), `acp_spec` (HE-147: the run's `acp.json`). R3.4 registers its own with `Permissions::register` and
  `Questions::register` (`runs_area.rs`, done); without one `NoRuns` writes nothing (a prompt stays unanswered on the input, and `resume` takes
  it up after a restart) and a late answer's message is `Unavailable`. R3.4's `AgentRequests` hands (done) `can_use_tool`
  lines to `spawn_control`, `control_cancel_request` to `on_cancel`, a re-attached run to `resume` and a run's end to
  `ended`; its `tasks.send` goes through `user_messages::UserMessages::send` (or calls `questions.settle(task,
  Replied)` and `permissions.skip_for(task)` itself, for a message that `reaches_agent`); and a Claude launch's `exe`
  for the hooks is `HUNTAWAY_EXE` or the server's own binary (`huntaway-rs <hook>` runs them).
- **`questions::Questions`**: `ask(task, call_id, card)` (the board's `request_user_input`, R4.3), `settle(task, how)`,
  `answer(task, request_id, answer)` (`threads.answerQuestion`), `on_merge_approval(MergeDecider)` for R5.5.
  **`user_messages::UserMessages`**, **`rules::ApprovalRules`** (`get`, `set`, `rules_in`, `for_task`, `decide`,
  `decide_board_tool`, `record`/`record_in`, `blocked`, `settle`, `log`; `check_rules`, `summarize`,
  `blocked_tool_uses`, `board_rule`, `view`) and **`prompts`** (reasons, answers, `mode_after_plan`,
  `with_model_effort`, the texts the agent is told).
- The rows are `huntaway_store::rows::permission` (`PromptRow`, `ExpireScope`, the statements) and
  `rows::approval_log` (the log, and `profiles.approval_rules`). `Threads::append_in(tx, …)` writes a prompt's request
  in its row's transaction.
- Served: `permissions.*`, `approvalRules.*`, `threads.answerQuestion` (a quiz card's answer is the learning area's
  from R7.6: `Questions::on_quiz_answer`). huntaway-mcp's `hooks::PermissionHooks` and
  `hooks::ApprovalRulesOf` are the server's `McpHooks` and `Rules` (`NoHooks` and `NoRules` stay for tests). The
  reactor (`lifecycle::reactor::spawn_with`) expires a deleted task's prompts and the requests to delete it, and
  applies a changed mode.
- Not ported: telemetry's `permission` event (R7.11); the Codex answer's shape (`promptAnswer`, R6.1, behind
  `RunLink::respond_codex`).

**`huntaway-hooks`** (`rust/hooks`; `apps/server/src/hooks`): `approval-hook`, `gh-hook` and `gh-run`, with
`huntaway-shared`, `huntaway-protocol`'s `json_text` and std only, as this crate's binaries and as `huntaway-rs <hook>`
(the server's `main` hands them to `huntaway_hooks::run` before it parses its own arguments). The same arguments,
environment, stdin, stdout, stderr and exit codes as the TypeScript launcher's, so a run either host launched works with either host's hooks. A
panic fails closed (exit 2; 1 for gh-run): it can't unwind in a Cranelift build, and an abort would let the call
through. gh-run's own failures (gh missing) say the OS error's text where Node says its own. A hook's median start:
1.5 ms as its own binary, 3.8 ms through the 150 MB debug `huntaway-rs`, 35 ms through the TypeScript launcher.
#### As built in R6.1: Codex

**`huntaway_agents::codex`** (`rust/agents/src/codex`) is `agents/codex/` and `codex-run.ts`, as the TypeScript splits
it: `spec` (`CodexSpec`, `codex.json` in the launch's key order; `spec_from_json`, lenient as serde was; `policy`,
`thread_params`, `is_claude_model`), `servers` (`mcp_server_config`, `codex_server`, `codex_policy`), `items` (an item
as a tool call), `requests` (`classify` → `Classified::{Prompt, Tool, Answer}`, `prompt_answer`, `codex_response`,
`request_id`, `board_tools`, `fitted`, `acp_tool`), `lines` (`decode_line` → `CodexLine` or a `LineProblem`),
`translate` (`translate(&CodexState, &CodexLine, &LineContext) → Translated` with `CodexEffect`s, `observe`,
`state_from_items`; the state keeps each call as JSON in the TypeScript's insertion order, because a subagent's state
and metadata go out again in patches as they are), `launch` (`codex_launch(&CodexLaunchInput) → CodexLaunch`; the input
reads the TypeScript's JSON of it), `queries` (`parse_models`, `rate_limits`…, and the service `CodexQueries`: models
cached 10 minutes per config folder, skills a minute, rate limits, each on a short-lived app-server, 20 s), `rpc`
(`AppServer`: `codex [-c k=v] app-server` over tokio, killed on drop) and `adapter` (`run_adapter(spec, AdapterIo)`,
the TypeScript's loop line for line over `tokio::select!`; `main` is `huntaway-rs codex-run <dir>/codex.json`, which
`huntaway_agents::run_adapter` takes before the server parses its flags, as the hooks are). A run's process structure is
the TypeScript's (the adapter under ia-shim, its stdout `out.jsonl`, its stdin the prompt then `input.jsonl`), so either
host follows a run the other's adapter writes. The launcher is `HUNTAWAY_EXE`, else the server's own binary: the Rust
host runs Codex without the TypeScript launcher (the TypeScript refuses then). `CodexQueries::title` (a reply from the
config's cheapest model in an ephemeral thread with no tools, 60 s) is a Codex config's task titles
(`ClaudeTitleModel::with_codex`) and the turn that starts its usage window (`UsageWindow::set_codex`). Not ported:
telemetry's `config_overrides` (6.9, none).

**`huntaway_runs::codex`**: `CodexOutput` (runs/codex/output.ts: a line decoded, translated with the thread's state and
written with what it tells the run in one transaction with the offset; requests to `AgentRequests::handle_codex`, a
resolution to `cancel` as `codex:<id>`; after the commit the reply being written, a config's rate limits and a
usage-limit refusal on `Usages`, and through `CodexHooks`, which `RunHooks` implements, the context meter
(`ContextMeter::on_codex_usage`, a compaction, a turn's record), the turn hooks and the end of a turn closing the
input) and `AgentOutput`, the follower's handler for every agent: a run whose folder has `codex.json`
or `acp.json` goes to `CodexOutput`, the others to `ClaudeOutput`. `AgentRequests` has `register_codex(CodexKind, …)`,
`handle_codex` and `respond_codex`; `permissions::codex::{CodexPrompts, codex_answer}` ask Codex's approvals and
questions through `Permissions::on_codex` and answer them as Codex takes them (`RunLink::respond_codex`, and `is_acp`
from the run's folder); the MCP area's `transport::codex::handle` takes the board's tools as dynamic tools.
`LaunchFacts` launches by the config's agent: Codex's half gathers the model (the task's, else the first of its
project's, profile's and host's that isn't Claude's), the effort as the model takes it (`CodexQueries::models`), the git
directory and package caches as writable roots, a reviewer's read-only sandbox (`git ls-files`/`check-ignore`), the
session's dynamic tools (`runs.board_tools`) and a rewind's `before_turn`, and records `config_dir`, `effort` and
`board_tools`. `Threads::append_from_run` writes a line's items in the line's transaction (a Codex line that isn't a
turn's end takes no write number). `configs.models` (rpc/profiles.rs) lists an ACP config's from `AcpQueries`, a Codex
config's from `CodexQueries`, none for a Claude config; `Usages::provide_limits(Agent::Codex, …)` reads a Codex config's
plan and limits through `CodexQueries`. The wait a turn's or a subagent's end settles is `huntaway_runs::waits` (`RunWaits`), as the
Claude path's.

Checked: `rust/agents/scripts/record-codex.mjs` runs the TypeScript tests themselves (fixtures.test.ts's 20 recorded
sessions, translate.test.ts, launch.test.ts, requests.test.ts, servers.test.ts, spec.test.ts, acp/map.test.ts) under a
stand-in `@effect/vitest`, recording every call they make of the modules they test (3,161 calls), and
`tests/codex_golden.rs` makes each again of the Rust module, the answers the same as JSON text, key order included (but
a refused line's issue, and `spec_from_json`'s keys, compared as values); and before every translated line of the
sessions, a state rebuilt from the thread as it is then makes the same events. `tests/codex_adapter.rs`: adapter.test.ts's
cases in-process against the old test's fake app-server and packages/testing's fake-codex (Node; skipped without it);
`rust/runs/tests/codex_output.rs`: output.test.ts's cases on the board's services. On both hosts:
`tests/parity/runs-flow.sh codex` (the flow of runs-flow.mjs with the fake codex: a run from its start to its end,
resumed, `/new`, steered, queued and stopped, moved to In progress, an approval allowed and one denied, a board tool
called as a dynamic tool) gives the same tasks and threads, their context included; `tests/parity/runs-swap.sh
--agent codex` the same all four ways; `wire-cases-models.json` (with `tests/parity/models-setup.sh`) 21 the same.

#### As built in R6.2: ACP agents

**`huntaway_agents::acp`** (`rust/agents/src/acp`) is `agents/acp/`, `acp-run.ts` and `AcpQueries`: `spec` (`AcpSpec`,
in the TypeScript's key order; `command_line`; `spec_from_json`), `launch` (`acp_launch` → a `LaunchSpec` whose `acp`
is `acp.json`), `protocol` (ACP's answers and updates, read leniently with serde, null as absent), `map` (an ACP
session's messages as Codex-shaped lines, over `&mut AcpState`, lines built in the TypeScript's insertion order and
written by `acp::js::stringify`, a copy of `huntaway_mcp::js`), `session` (model, effort and mode choices;
`ModelList`), `diff`, `rpc` (`AcpAgent`: `sh -c LAUNCH` in its own process group with the fd-3 watchdog pipe, JSON-RPC
in order, the stderr tail; `close` ends its input, gives it 3 s, then SIGTERM and SIGKILL), `setup` (initialize,
new/resume/load, the settings, `Redactor`, `agent_servers` through `huntaway-rs mcp-stdio`), `run` (the adapter's loop
over `tokio::select!`: agent messages, input lines, the 10 s cancel grace), `models` (`--list-models`) and `queries`
(`AcpQueries`: `acp-run --list-models` in a fresh temp folder, 30 s, cached 10 minutes per config; HE-150: `limits`, an
Antigravity config's plan limits from `agy usage --json`, read by `usage`, with its own sign-in copied into a 0700 home
that goes). HE-147: `mcp` names the MCP server and tool a call is of (Antigravity 1.5.25's `mcp_<server>_<tool>` split
against the run's servers, and 1.5.26's `call_mcp_tool` by the server and tool in its `rawInput`, HE-156), and `acp.json`'s `approved_mcp` lists the tools a run may call unasked: `Permissions::on_codex`
allows one only for a server the agent named itself, as a pre-approved use, still under the never and ask rules. The entry is
`acp::main` (`huntaway-rs acp-run`, handed over by `run_adapter` before the server's flags); `acp_run(args, AdapterIo)`
is the same in-process, which is how the tests drive it (`AdapterIo.cancel_grace` and `agent_env` are the tests'
knobs). The launcher for `mcp-stdio` is `HUNTAWAY_EXE`, else the adapter's own binary. `LaunchFacts`' ACP half: the
task's own model and effort, the non-Claude prompts (`acp: true`), no compaction (refused before any work), no rewind
of the conversation. To the rest of the board an ACP run is a Codex run (`AgentOutput`, `Permissions::on_codex` with
the card's `agent: "acp"`, `ToolCalls`).

Checked against what the TypeScript makes, as JSON text (`node rust/agents/scripts/record-acp.mjs` records
tests/fixtures/acp/): 24 runs of the mapping (285 steps: map.test.ts's and more), session.ts over 19 sessions, the
helpers' tables, 888 MCP call names, 688 `call_mcp_tool`s and their lookalikes, 324 approvals and 19 launches; map.test.ts's lines through the Codex translator (record-codex.mjs' `acp-map`);
adapter.test.ts's cases against fake-acp (`tests/acp_adapter.rs`, skipped without node); AcpQueriesLive.test.ts's
against a stand-in launcher; by hand, `huntaway-rs acp-run` against `node acp-run.ts` on seven specs, the same stdout
(ids aside) and stderr; and `tests/parity/runs-flow.sh acp` (the fake ACP agent; its board call through `huntaway-rs
mcp-stdio`) the same on both hosts. Where it differs: the "skipping a session/update" warning is redacted too; an
agent's exit waits up to 500 ms for its stderr to end, so its last lines are in the reason; serde reads a struct from an
array, where Effect wants an object.

#### As built in R7.11 (analytics) and R3.6 (`profiles/usage`): `huntaway-update`, `huntaway-board::usage`

- **`huntaway-update`** (`rust/update`) has, since R9.1, `supervisor`, `restarts`, `updater`, `releases` (with
  `releases::rules`, the pure rules) and `service` (04-milestones.md, R9 as built); and `analytics`: `Analytics` (`report`,
  `context_stats`, `token_stats`, over `Db::read`), `analytics::repo` (AnalyticsRepo.ts's statements, word for word,
  so SQLite breaks ties the same way, and `ThreadStore.userMessagesBetween`'s, as the threads area has no rows yet) and
  `analytics::disk::Disk` (Disk.ts: the walk on a blocking thread, paths compared as strings as Node's `path` normalises
  them, `df -Pk` through `Proc`). `analytics::parse_ts` is `parseTs` as V8 reads a time (a day past its month's end
  rolls over, hour 24 is the next day's midnight), checked against what the TypeScript gives. Errors are
  `analytics::Fail` (the contract's, or a defect). `rpc/analytics.rs` makes the services per call: they keep nothing.
- **`huntaway-board::usage::Usages`** is `profiles/Usage.ts` and `usage/limits.ts`: what each config's usage is,
  fetched from Anthropic's endpoint with the config's login or through a proxy's management API, kept in memory; the
  rate limit events, Codex's refusals, `out_until` and `session_reset` that runs (R3.x) will call. The network is
  `usage::http::Http` (`Network` is reqwest over rustls; tests answer with a fake), the clock a function. The server's
  `Board` holds one (`board.usage`): `host.usage` lists and fetches, the snapshot has what's known. Not ported: macOS's
  keychain (`claudeLogin.ts`: logins are read from the folder's `.credentials.json`, as on Linux), and a Codex config's
  limits, which the agents area reads from `codex app-server` and registers with `provide_limits` (until then, as in
  the TypeScript before its agents area is up, "Codex's usage can't be read here"). A transport failure's words are
  reqwest's, not Effect's `HttpClient`'s.
- **Checked**: the cases of `Analytics.test.ts`, `Disk.test.ts` and `Usage.test.ts`; on the wire, the plain demo
  board's cases in `wire-cases.json`, and `tests/parity/analytics-wire.sh` (the demo board with
  `tests/parity/analytics-seed.sh`'s twelve days of prompts, runs, tokens, calls, contexts and reviews, and configs
  whose folders have no usable login, and Antigravity ones with stand-in `agy`s): 40 cases over both transports, the same bytes. The disk report was also
  compared on a seeded board with a task's worktree, a stray worktree, a folder that isn't one and a hard link, each
  host on its own copy of the folder (two copies, as the projects' folders are each host's own and the worktrees the
  original's).

#### As built in R7.11 (push and telemetry): `huntaway-hosts::push`, `huntaway-platform::telemetry`

- **`huntaway-hosts`** (`rust/hosts`, new; the hosts area comes with R8) has `push`: `crypto` (push/crypto.ts on
  RustCrypto's `p256`, `hkdf`, `aes-gcm`, `sha2`: RFC 8291's `aes128gcm` checked against the RFC's example, RFC 8292's
  token; `decrypt` is packages/testing's `decryptPush`), `rules` (rules.ts, over a task's wire JSON), `web_push`
  (WebPush.ts: the `vapid_key` secret, the same JWK `{d,x,y}` the TypeScript keeps, so either host's subscriptions keep
  working on the other; one delivery over reqwest, 30 s) and `Push` (Push.ts: subscriptions, the watcher over `Events`
  with its baseline, prompts, the review's grace, replies, reports, `note_move`). Rows are
  `huntaway_store::rows::push` (`push_subscriptions`). Push's clock is its own (`Push::with_test_clock`, `advance`):
  tokio's paused clock would also time out the HTTP to the fake push service. A transport failure says Effect's words
  (`Transport error (POST <url>)`), so a device's `last_error` reads the same from both hosts.
- **`huntaway-platform::telemetry`**: `Telemetry` (Telemetry.ts and TelemetryRepo.ts: the outbox, batches and their
  tokens, the in-flight batch, backoff and setup errors, limits, `telemetry_dropped`, the minute's metrics, the agents'
  variables, `status`/`update`/`test`), `clickhouse` (the HTTP client, `split_url`, the error classes, gzip from 1 KiB),
  `schema` (`schema.sql` is the TypeScript's `SCHEMA` byte for byte), `otlp` (the variables, the OTLP/JSON mapping and
  its `KEEP` list) and `backfill` (`collect`). Rows are `huntaway_store::rows::telemetry`. The logs tee is
  `logging::TeeLayer` beside the line writer, handing lines to `Telemetry::queue_log` (`install_tee`). A row is JSON in
  the TypeScript's spread order (the task's columns, the row's, then `ts`, `host_id`, `host_name`, `version`), so the
  outbox and what reaches ClickHouse are the same text on both hosts.
- **How an area sends**: every area holds the `Db`, so the `Db` carries the host's telemetry (`db.telemetry()`, set by
  `rpc::Server::new`; none in tests that don't set it). Rows are written in transactions of their own: inside a
  `Db::tx` an area uses `tx.after_commit` (a row sent inside one is dropped with a warning, not deadlocked). Sent so
  far: `task_status` (the reactor), `run_start` (Claude's, Codex's and ACP agents' launches, `Prepared::run_start`),
  a Claude run's OTEL variables and a Codex app-server's `-c` overrides, `permission` (`ApprovalRules::record_in` after commit, and `settle` with its wait), `merge`
  merged (`MergedWatcher`), `board_tool` (`ToolCalls`, only for a call that began once the host sent), `server_start`
  and `telemetry_dropped`, `run_usage`/`run_end` (`huntaway-agents`' `Tokens`, once a run is counted: its models in
  their names' order, the TypeScript's in its output's), `side_call` (`SideCalls`) and `review` (`submit_review`'s
  submission, after its transaction). `merge` requested is `Merges`'. `automation_run` is the
  backfill's alone, as in the TypeScript.
- **The server**: `Server.push`, `Server.lag` (made by `Server::new` now; `main.rs` runs its ticker) and
  `Server.telemetry`; `main.rs` spawns the push watcher and telemetry's exporter (`spawn_exporter`: the loop, the
  minute's metrics, `server_start`) and gives telemetry the port. RPCs: `hub.push.*` (rpc/push.rs), `admin.telemetry`,
  `updateTelemetry`, `testTelemetry`, `eventLoop` (rpc/telemetry.rs). `POST /api/otlp/<run>/v1/<signal>` is in
  `http.rs`. `tasks.update` notes a move it makes (`Push::note_move`). `huntaway-rs telemetry init|test|backfill`
  (`telemetry_cli.rs`, the same flags, words and exit codes as `huntaway telemetry`).
- **Not ported**: `hub.devices.*` (pairing, `hosts/Devices.ts`, is R8's), Expo push and answer tokens (as in the
  TypeScript, for the phone app); `heap_used_bytes` is the process's anonymous resident memory (`RssAnon`), as there is
  no VM heap, and `server_start` has no `node` attribute.
- **Checked**: `crypto.test.ts`, `rules.test.ts` and `Push.test.ts`'s cases against a push service on 127.0.0.1
  (`rust/hosts/tests/push.rs`); `Telemetry.test.ts`'s, `backfill.test.ts`'s and the ClickHouse cases against a fake
  ClickHouse (`rust/platform/tests/telemetry.rs`), `otlp.test.ts`'s mapping and its receiver case
  (`rust/server/tests/otlp.rs`); on the wire, 31 cases in `wire-cases.json` (`hub.push.*`, `admin.telemetry*`,
  `admin.eventLoop`), the same bytes over both transports; `scripts/push-wire.mjs`: both hosts' test push and a
  fake agent's run's "Ready to review", sent to one recording endpoint, decrypted with each device's keys, the same
  headers, VAPID token, RFC 8188 header, record length and message; the outbox rows of a move, a run's start and its
  move to In review, the same text on both hosts (ids aside); `telemetry backfill --dry-run` and `telemetry test` give
  the same output on one folder. The UI's screens (`settings.push`, `settings.host.telemetry`) with both pages on the
  Rust host after the seeds: 1.99 % (0.48 % outside text) and 2.30 % (0.28 %).

#### As built in R7.3: automations (`huntaway-flow::automations`)

- **`huntaway-flow`** (`rust/flow`) is made with `automations` (review, merge and workflows join it, below it in the
  TypeScript order). Rows are `huntaway-store`'s `rows::automation` (AutomationRepo.ts's statements); the trigger,
  action and active hours stay JSON text, read leniently by `model::stored_trigger`/`stored_action` (stored.ts), and
  written with sorted keys (`delivery::sorted_json`, JavaScript's integer keys first) as the TypeScript writes them.
- **Cron without `croner`.** schedule.ts uses Effect's `Cron`, not croner, so `automations::cron` is Effect's rules
  ported (its segment parser and its error texts word for word, `and` for a day field that starts with `*`, Sunday as
  0 or 7, names) with schedule.ts's `cronNext` on top: the first matching wall time after a moment, up to four years
  ahead; a wall time in a daylight-saving gap runs where `Cron.next` moves it (on by the gap's length) if that matches
  too, else at the gap's end; one that happens twice, at the first. Zones are `jiff` (`schedule::host_zone()` is the
  system's, as `zoneMakeLocal`); the arithmetic is on naive milliseconds as schedule.ts's is. Checked: schedule.test.ts's
  cases, and 1056 zone × trigger × start cases (six zones incl. Lord Howe's half-hour shift, 22 triggers, eight starts
  around the 2026 changes, twelve runs each) recorded from the TypeScript host by `rust/flow/scripts/cron-fixture.mjs`
  (`src/automations/fixtures/next-runs.json`): all the same.
- **The service** is `automations::Automations` (built over `Parts`: the database, `Areas` for creating and deleting
  tasks, a `Clock`, the zone, the agents' environment, the permission prompts and the threads), made once on first use
  by `Server::automations()`. Its modules follow the TypeScript's files: `service.rs` (Automations.ts, act.ts,
  receive.ts), `routines.rs`, `scheduler.rs`, `webhooks.rs`, `precheck.rs` (bash in a process group of its own, killed
  after 120 s), `host.rs` (RoutineHost.ts's row-based default), `approvals.rs` (AutomationApprovals.ts). Messages go
  through a `Messenger` trait (`RunsMessenger` over `Runs::send`, set by `main.rs` once the runs area is built; tests use
  a fake that records them), and why a send was refused is `SendFail::why`, act.ts's `why` (a `SendRefused`'s reason
  literal, as the TypeScript's run detail says it). Tests move a `TestClock`.
- **Wiring**: `rpc/automations.rs` (`automations.*`); `POST /api/hooks/{id}/{token}` in `http.rs` (its own 1 MiB limit
  and 413); `Automations::spawn_loops()` from `main.rs` after recovery (`Scheduler.loop`: interrupted runs marked, a pass
  every 5 s, pruning hourly); the reactor's `RunExited` step after `RunEnds` (`Routines.runEnded`: the automation runs
  the run took the messages of record its cost split between them, and a routine thread reports to the assistant). The
  board tools `list/create/update/delete/run_automation` are `huntaway_mcp::automations::register`, called by `main.rs`
  after `Mcp::new` (`McpServers::add` in their stubs' places); they resolve projects and a message's task as resolve.ts
  does (no `G-`/`S-`/`A-` keys, no linked hosts).
- **Checked**: 23 of Automations.test.ts's and Routines.test.ts's cases (`rust/flow/tests/automations.rs`: schedules
  across a restart, a database error part way, missed times, active hours, webhooks with untrusted values, tokens,
  signatures, rates, replays, coalescing, ping, too many waiting, run now and test deliveries, pruning, templates,
  routines' at, owner, fresh threads and reports, prechecks, budget); 25 wire-diff cases (33 calls, the same bytes as the
  TS host, `--fail-missing` 0 over the whole file); 17 mcp-diff cases for the tools (the refusals and lists; approvals
  wait for the user and aren't diffed); on a running Rust host with fake-claude, a signed delivery that makes and starts
  a task (its run charged to the automation run), the 401, 413 and 404, and an `at` fired by the scheduler.
- **Not here**: telemetry's `automation_run` event (R7.11); the approvals' diffing (they need a user's answer). A
  repeated header is taken as its last value (Node joins them with `, `). (The assistant's `RoutineHost.register` and
  its launch's unread reports came with R7.5, below.)

#### As built in R7.4: workflows (`huntaway-flow::workflows`)

- **The module** follows workflows/ file for file: `graph` (graph.ts: the model's questions, a run as a value —
  `plan`, `settle`, `reachable`, `end_nodes`, the reasons, `pick_path`, `kept_path`, `changed_since` — and the values,
  `render`, `input_value`, `output_value`, `column_text` over an owned `ValueSource`), `check` (check.ts), `read`
  (read.ts, over `serde_json::Value`), `review_settings` (reviewSettings.ts), `store` (WorkflowStore.ts's values over
  `huntaway_store::rows::workflow`, which has its statements word for word), `engine::WorkflowEngine` (WorkflowEngine.ts
  and engine/*: `run`, `on_status`, `work_done`, `release`, `step_ended`, `submit`, `supersede`, `stop_task`,
  `stop_run_by_user`, `stop_waiting`, `stop_workflow`, `runs_of_task`, `latest_runs`, `resume`, `idle`, and the facts:
  `start_instructions`, `board_opens_pr`, `merge_instructions`, `merge_finish`, `finish_due`, `with_finish`),
  `service::Workflows` (Workflows.ts: CRUD, the column clash, `move_review_settings`) and `approvals`
  (WorkflowApprovals.ts). A run's row is rewritten under `LockKey::WorkflowRun`, a start under `LockKey::Workflows`;
  what the engine does in the background (a start the reactor asked for, an advance after a step's end) is a tokio task
  it counts, so tests wait on `idle()`. A/B tests' numbers come from `set_random`, `open_pr`'s target from
  `set_open_pr_target` (the TypeScript's `SplitRandom` and `OpenPrTarget`). A run's nodes and rounds are written with
  their keys in JavaScript's order (`graph::js_sorted`: array-index keys first); a node's fields in the contract's
  order, where the TypeScript writes its spreads' order: the same values, the same wire.
- **The server**: `FlowArea.engine` and `FlowArea.workflows` (built in `FlowArea::new` over the runs area, the git area's
  `TaskBase` and gh, the reviews and the meter); `rpc/workflows.rs` (every `workflows.*`; a refused run is `Invalid`
  `task_id` or `Conflict` `changed_meanwhile`, as rpc/workflows.ts); `tasks.stop` is `WorkflowEngine::stop_task` (which
  stops the review first); `submit_review` from a workflow thread is `WorkflowEngine::submit`; `get_task`'s
  `workflows` are `ServerLinks::workflow_runs` (taskJson.ts's summary). The reactor: a status move (`on_status`, after
  the In review rule), `ReviewFinished` (`step_ended` after `Reviews.finished`), `PromptStarted` (`supersede` after the
  reviews'), `WorkflowWorkDone`, `WorkflowRunSettled` (`release`) and `ProjectChanged` with `use_workflows` turned on
  (`move_review_settings`). Recovery calls `resume` after the reviews' reconcile. The tools are
  `huntaway_mcp::workflows::register` (main.rs, after the flow area), resolving projects and tasks with the automation
  tools' `Reach` (made `pub(crate)`).
- **The `WorkflowFacts` seam** (agents/WorkflowFacts.ts): `huntaway_board::workflow_facts` has the reader trait
  (`WorkflowFactsReader`: `start_instructions`, `board_opens_pr`, `merge_instructions`, `merge_finish`, `finish_due`,
  `with_finish`), `FinishDue` (the engine's too) and `with_due_finish`; `WorkflowEngine::new` registers its reader on
  `Areas` (`register_workflow_facts`, a weak reference, as `WorkflowEngine.registered`), read as `Areas::workflow_facts()`
  (None: no workflow, the old defaults). The reader reads on connections of its own (`Db::read`), so it's never called
  inside a transaction (on a database in memory that panics) or another read: `RunEnds::ended` reads `finish_due` (or,
  for a merging task, `merge_finish`) before the task's lock, where the TypeScript reads in `recordEnd`'s transaction,
  decides with them, offers `WorkflowWorkDone` with the due (and `merge_finished`), and ends the todo nudge with
  `with_due_finish`; `Prompts` has the areas through `set_areas` (runs_area.rs, beside `set_agent_tools`): `start` puts
  In progress's column text in place of the start prompt (read before its own read), `context_of` sets `board_pr`; the
  merge request (`Merges::request_merge`) takes the workflow's Ready for merge prompt and finish
  (`MergeRequestInput.workflow_instructions`/`workflow_finish`).
- **Checked**: check.test.ts (7 of 7) and the pure cases of values.test.ts, advance.test.ts and splits.test.ts as unit
  tests; on the board's services (`rust/flow/tests/workflows.rs`, 43 tests, its runs' ends through `RunEnds` and its
  reactor with the merge queue's `task_changed`): advance 5, triggers 10 of 10, agentSteps 3, columns 11, merge 5 of 5,
  pullRequests 2 of 3 (the push on rust/git's fake gh), reviewSettings 2, values 2, splits 1, and Workflows.ts's rules;
  not ported: a slow pull request step not holding others up (a blocking fake gh); 41
  wire-diff calls (`workflows: …` and `workflows.*` in wire-cases.json: reads, every refusal of a create, the column
  clash, writes with their event counts, a run by hand on DEMO-1 and its runs) and 19 mcp-diff cases (the tools' lists
  and refusals; approvals wait for the user and aren't diffed), the same bytes; `runs-flow.mjs`'s TES-10 (a project that
  uses workflows: In review → changed → a text step in its own thread → a message to the agent with its output, then
  out of rounds, and a run by hand) and TES-11 (another workflow's In progress column with `done_when: finish`: its
  prompt is the first prompt's, a run without `finish_work` holds the task in Needs attention, one with it is taken on
  to Backlog), and `runs-swap.sh --workflow` (a workflow's agent step whose run crosses the switch of hosts), the same
  on both hosts.
- **Not here**: read.ts's decoding failures are this reader's words (`nodes: expected an array`), not Effect's; the
  approvals aren't diffed; telemetry of runs (R7.11).

#### As built in R7.5: the assistant (`huntaway-assistant::assistant`)

- **`huntaway-assistant`** (`rust/assistant`) has `assistant` beside `docs`, `learning` and `lsp`.
  `Assistant` (get, made in one transaction that looks first; `send`; `here`/`open`, `Conflict` `in_use` for a profile
  whose assistant runs elsewhere; `whose_workspace`; `import_memory`), `memory::Memory` (the workspace checked folder by
  folder, never through a symlink; seeded; its history `<workspace>.git` beside it, git run with the TypeScript's
  environment and `-c` flags under `LockKey::Workspace`; read, write with `changed_meanwhile`, history, diff, restore,
  `change`; `for_run`, what a run is told and, before a later run's message, what changed, the notes its message names,
  kept per conversation in memory; `turn_ended`'s commit in the background, `idle` for tests), `memory::text` and
  `memory::notes` (frontmatter, keywords: `regex` without look-around, so the word edges are checked by hand),
  `brief` (the brief's and the check-in's templates, `apply` of a rating to MEMORY.md; `keep`, `brief.html` and
  `brief.json` in the workspace kept on `docs::TaskDocuments::keep_file` as the assistant's `brief` and `brief_items`
  documents, a version a day; `document`, a version with the same day's `items`, checked), `google` (the card's status,
  `setup`, `{{google}}`; the refresh token tried through a `TokenClient`, `ReqwestToken` the real one, a fake in the
  tests), `connections` (the cards: ask, check, skip, the 30 s sweep) and `suggestions` (`act`: a suggestions card's
  row picked on, under `LockKey::Suggestions`, doing what the board's button does as the user). The texts of assistant/ are here, not in
  `huntaway-prompts` (which left them to this area); `memory.ts`'s are `huntaway-prompts::texts::memory`.
- **Registered with the areas above** (`hooks.rs`, `AssistantHooks.ts`), by `huntaway-server::assistant_area` from
  `main.rs`: `huntaway_flow::automations::host::AssistantAccess` (`RoutineHost::register`: the assistant made if need
  be, synchronously, its history left to its first run; its checked workspace; `{{google}}`), `huntaway_runs::launch::
  AssistantLauncher` (`LaunchFacts::register_assistant`: the workspace as the run's folder, the memory last in its
  instructions, what changed and the routines' unread reports (`Automations::unread_reports`, `mark_read`) before its
  message; `Prepared::started` runs once the agent started), and a `TurnHook` (the brief kept after a tool call and a
  turn; the workspace committed after a turn, `assistant_reply` published for the assistant's own). The assistant sends through a `Sender` (`UserMessages` for the
  user's, `Runs::send` as the board's for a card settled). `request_connection` replaces its stub with
  `huntaway_mcp::board::connections::register`.
- **RPCs**: `rpc/assistant.rs`, every `assistant.*`, `tasks.removeTracked` (on huntaway-mcp's `untrack`) and
  `threads.checkConnection`/`skipConnection`/`actOnSuggestion`. A profile whose `assistant_host` is a linked host has
  `get` and `send` go to that host (`crate::assistant_host`, R8.2).
- **Not the same inside**: the server row and switch `setup` writes are the agent tools' SQL, written here (R7.2's
  `huntaway_agents::agent_tools::AgentTools`, which keeps no cache, came at the same time: `setup` could go through
  it); an assistant's terminal is in its workspace by its `work_dir` (`StorePlaces::cwd_of`), without asking
  `LaunchFacts::workspace_of`, which nothing calls; an imported board's workspace in the old folder is followed as the
  TypeScript does, but no rehearsal host exists to try it on (R9.4).
- **Tests**: the cases of `Memory.test.ts`, `Assistant.test.ts`, `Brief.test.ts`, `CheckIn.test.ts`' templates,
  `Google.test.ts` and `Connections.test.ts` (`rust/assistant/tests/assistant.rs`, a fake sender and token
  endpoint), `Suggestions.test.ts`' `act` (`tests/suggestions.rs`), `text.test.ts`, `notes.test.ts`,
  `briefText.test.ts`, `googleText.test.ts`' (beside the code). A brief kept by a whole server during its agent's turn
  is `apps/server/tests/e2e/runs.test.ts`' last case (both hosts), one kept by each host in turn on one folder
  `folder-swap.sh`'s step 5, and one shown and rated in either UI `apps/web/tests/ui/brief.test.mjs`. Wire: 52
  cases in `wire-cases.json` (get, memory and every refusal, write, history, diff, restore, the brief, ratings, the
  templates, Google's status and set-up, the tracked work, the cards' and suggestions' refusals, send and import with no agents),
  the same on both hosts; mcp-diff's `request_connection` of the assistant the same (its card asked).
  `rust/assistant/scripts/assistant-flow.mjs` runs the assistant with the fake claude on each host (its folder, its
  instructions' memory, the memory update before a later message, its thread and history): the same (since R3.6, its
  context meter too).

#### As built in R7.2: agent tools and task documents

- **`huntaway-agents::agent_tools`** (`rust/agents/src/agent_tools/`) is `AgentTools.ts`, `agentTools/*`,
  `BuiltinSkills.ts` and `configEnv.ts`: `validation` (the frontmatter as Claude Code reads it, the checks and their
  messages, what to clone), `effective` (what is on where, `with_board_skills`, `merge_seen`, `forget_skill`),
  `source_plan`, `files` (`discover`, `copy_skill`, `sync_skills`, on `std::fs`, links never followed), `task_skills`
  (`claude_skills`, `installed_plugins`), `output_styles`, `builtin` (`BuiltinSkills::read`: `config.skills_dir`, else
  the checkout's `skills/`), `config_env`, and `service::AgentTools`, built once in `rpc::Server::new` and held as
  `server.agent_tools`. Reads are `Db::read`, writes `Db::tx`; a source's clone runs git through `huntaway_git::Git`
  (`GIT_ALLOW_PROTOCOL`, ssh in batch mode, 180 s) under a `tokio::sync::Mutex`. A change to the host's global ones
  publishes `agent_tools_changed`; `spawn_catching_up` (main.rs) clones settings sync's new sources at the start and on
  each such event. Errors are `ToolError` with `to_rpc()`, rpc/agentTools.ts' mapping. Its rows are
  `huntaway_store::rows::agent_tools` (AgentToolsRepo.ts's SQL word for word, so rows come back in the same order; JSON
  columns read leniently, a server's config as `JsonColumn(McpServerConfig, {})`).
- **The runs** take them where the TypeScript does, each given once by `runs_area.rs` (a `set_agent_tools`, so no
  constructor changed): `LaunchFacts` passes `for_run(&task)` as the launch's `tools` (the skills folder written, the
  servers, `--allowedTools`, `--disallowedTools`), `Prompts` reads `preview` for `ghTools`/`docsTools`,
  `ClaudeOutput` records a `system/init` line's skills and servers (`record_seen`, in the line's transaction) and the
  `initialize` answer's output styles (in memory, as the TypeScript), and `/output-style` (`Runs`) lists them from
  `task_skills`. A deleted task's documents folder and its threads' skills folders go on its `task_deleted` event
  (`runs_area::spawn_folder_cleanup`; the thread's profile isn't on the event, so every profile's folder is tried), a
  deleted project's tasks' documents by a sweep on `project_deleted`.
- **`huntaway-assistant`** (`rust/assistant`, new) has `docs::TaskDocuments` (`docs/TaskDocuments.ts`): `get` for
  `tasks.document`, `keep_file` (the assistant's brief, R7.5), `follow`/`turn_ended` (which nothing on a run calls
  since HE-122, as in the TypeScript), `removed`, `sweep`. `huntaway_store::rows::document` gained its reads.
- **RPCs**: `rpc/agent_tools.rs` (every `agentTools.*`, and `tasks.skills`), `rpc/task_documents.rs`
  (`tasks.document`; the `brief` label is the assistant's, R7.5). No MCP tool reads agent tools or
  documents, so `huntaway-mcp` is unchanged.
- **A Codex task's `/` menu** also has the skills its Codex finds where it runs (`CodexQueries::skills`, given by
  `runs_area.rs` with `AgentTools::set_codex`), and the board's alone when it can't be asked.
- **Not ported**: a source clone's rename error, which quotes Rust's I/O error rather than Node's.
- **Checked**: the cases of `validation.test.ts`, `effective.test.ts`, `files.test.ts`, `outputStyles.test.ts`,
  `BuiltinSkills.test.ts`, `AgentTools.test.ts` and `AgentTools.sources.test.ts` (on local git repositories; a task's
  deletion is the folder's removal) in `rust/agents`, and `TaskDocuments.test.ts` in `rust/assistant` (but the HE-122
  case, which is the runs area's). On the wire, 72 cases in `wire-cases.json` (`agent tools: …`: the reads, every
  write with its event count, the refusals, a source that can't be cloned, the demo's three documents, `tasks.skills`
  with the demo config pointed at an empty folder first), the same bytes over both transports.
#### As built in R3.6 and R3.7: usage, titles, tokens, background work, dev servers

`huntaway-agents` (the TypeScript's `agents/`):

- **`context_meter::ContextMeter`** (`ContextMeter.ts`, `ContextStatsRepo.ts`'s statements): `on_assistant`,
  `on_result`, `record_turn`, `on_compacted`, `request_line` (`get_context_usage`, summary), `on_control_response`,
  `clear` / `clear_in` (`/new`'s transaction), `get`. The context and breakdown are written with a `task` event in one
  transaction (`save_in`). Codex's `onCodexUsage` came with R6.1.
- **`tokens`** (`tokens/count.ts`, `counts.ts`, `calls.ts`, `TokenRepo.ts`, `Tokens.ts`): `Tokens::count_pending(task)`
  (one count at a time, off the async threads) and `run_ended(task)` (in the background); `side_calls::SideCalls`
  (`call_usage`, one row a model sharing a call id). Telemetry's `run_usage`, `run_end` and `side_call` are R7.11's.
- **`titles`** (`titles/text.ts`, `Titles.ts`, `TitleModel.ts`, `configEnv.ts` as `config_env`): `Titles::generate`,
  `generate_later(task, then)`, `refresh`, `refresh_later`, saved as a compare-and-set through `Areas::tasks_change`
  with `Actor::Board`. **The model is the `TitleModel` trait**: `ClaudeTitleModel` is the TypeScript's `claude -p
  --model haiku --output-format json` one-shot (no tools, no MCP, no session, the input on stdin, in the data folder,
  the config's folder and proxy, 60 s), run with the server's `claude` (a `--fake-claude` test server's fake);
  `ScriptedTitleModel` is `TitleScript`, for tests, which never call a model. A Codex config's title (and window
  prompt) fails with why until R6.1. **`titles::stack::StackTitles`** (`StackTitles.ts`, `StackTitleRepo.ts`,
  `stackTitles/text.ts`): `changed` (the reactor's step, 5 s on tokio's clock, one writer), `update`
  (`tasks.updateStack`), `resume`.
- **`usage_window::UsageWindow`** (`UsageWindow.ts`, `WindowPrompt.ts`): the 5-hour windows a config asks to restart
  (`restart_window`), a pass every 30 s, over `ClaudeWindowPrompt` (or `NoWindowPrompt`).

`huntaway-runs`:

- **`background`** (`background.ts`, `BackgroundWork.ts`): the lenient readers of the `background*` files (older
  formats too), `work_of`, `listed`, `lost_at_end`, `left_at_end`, `may_outlive_turn` and `detachable` (HA-409, HE-95,
  HE-106), and `BackgroundWork`, the runs area's `Background` (the trait grew the calls `RunInput`, `Runs`, `RunEnds`,
  `LaunchFacts` and the line hooks make). `RunInput` has `background_changed`, `took_in`, `stop_background`
  (`bgstop-` `stop_task` requests, `BACKGROUND_STOP_GRACE`), `on_stop_response`, `FOLLOW_UP_GRACE` and the HA-409
  detach (`DETACH_AFTER`, `DETACH_RETRY`, `DETACH_FOR`; `Timer::Shells`, `Timer::Detach`).
- **`dev_servers::DevServers`** (`DevServers.ts`, `devServers/proc.ts`): `scan` (the `servers` column, written with a
  `task` event), `spawn_scanner` (every 4 s, Linux), `stop` (`tasks.stopServer`), `stop_left`, `notify_run_ended`, and
  `shells_listen` for the detach. **`leftovers::Leftovers`** (`tasks/Leftovers.ts`): the pure rules, `list`, `find`,
  `stop`, `stop_task`, from `/proc`, or `ps` and `lsof` where there's none (macOS; `Leftovers::with_ps` runs them on Linux
  for the tests). The import guard asks `lsof` there too (`import_guard::processes_with_open`), and telemetry's memory
  figures come from `ps`.
  **`port_forwards::PortForwards`** (`PortForwards.ts`): `forward` (`tasks.forwardServer`, tailcat under the watchdog,
  `HUNTAWAY_TAILCAT`), `reset`, `shutdown`.
- **`run_hooks::RunHooks`** also gives each line, after its commit and in the TypeScript's order: rate limits to
  `board.usage.on_rate_limit` (the `rate_limit_event` line, or the refusal's info), a compaction and each reply to the
  meter, a turn's end the meter's `result` reading, its breakdown request on the input and its `context_stats` row
  (with `ClaudeHooks::after_line`'s `LineDone`: the turn's cost, whether it started a turn), a turn refused for the
  usage limit the task's `limit_reset_at` (`out_until`), and the background calls (`on_assistant`, `task_started`,
  `background_tasks_changed`, a `<task-notification>` taken in, the banner's `sync`, a `stop_task`'s answer).
- **`service::Runs`**: the usage gate (a task waiting for its reset waits on; a config out of usage moves a task that
  hasn't started to another config of its agent with room, `limit_switch`, or waits, `limit_wait`), `wait_for_reset`
  (`tasks.waitForLimit`), `stop_background` (`tasks.stopBackground`), the title refreshed after a prompt that
  `worth_asking`, a described task's title written before it starts (`created`), `/new` clearing the meter,
  `compact_idle` and `spawn_compaction` (`Compaction.ts`: at start, then every minute). **`ends::RunEnds`** counts the
  run's tokens and tells the dev servers.

The server: `runs_area` builds them all (`RunsArea`'s `background`, `meter`, `tokens`, `titles`, `stack_titles`,
`dev_servers`, `port_forwards`, `usage_window`) and puts `background_wait` (`mcp/tools/wait.ts`' `backgroundWait`) in
its stub's place; `rpc/tasks.rs` serves `tasks.stopServer`, `forwardServer`, `stopBackground`, `waitForLimit` and
`updateStack`; the reactor gives `StackTitles::changed` every task change, stops what a done or deleted task's agents
left running (`stop_left`) and refreshes an unpinned title; recovery counts pending tokens and resumes the stack titles;
`main.rs` starts the compaction, the servers' scanner and the window loop and clears the shares a stopped board left.

**Checked**: the cases of `ContextMeter.test.ts` (3), `count.test.ts` and `calls.test.ts` (11), `Tokens.test.ts` and
`SideCalls.test.ts` (8), `titles/text.test.ts` (7), `TitleModel.test.ts` (2, on a fake `claude` script), `Titles.test.ts`
(6), `StackTitles.test.ts` (14), `UsageWindow.test.ts` (8), `BackgroundWork.test.ts` (11, the HA-409 detach on a real
agent process and listener), `DevServers.test.ts` (10, on real listeners), `PortForwards.test.ts` (13, on fake
tailcats), `Leftovers.test.ts` (2 of 7, the one on real processes also with `ps` and `lsof`: the five on `TaskTmp`'s remove and sweep, which stop real processes, aren't
ported), `TaskTmp.test.ts`'s removal cases (8, `rust/runs/tests/task_tmp.rs`), and `Runs.test.ts`'s and
`RunEnds.test.ts`'s usage, `/new` and idle compaction cases. `runs-flow.mjs` gives the same tasks, `tasks.context` and
threads on both hosts with fake-claude, now with a task that runs out of usage and waits for the reset (TES-6);
`runs-swap.sh` runs four more rounds with a dev server in the background, shown by the second host, ended by the stop,
told to the next prompt and dropped by the scan, all the same; `wire-cases.json` has the five RPCs' refusals (13 cases),
and `mcp-cases.json` `background_wait`'s (2).

**`TaskTmp`** (`huntaway_runs::task_tmp`): `changed`/`deleted` (the reactor's: a task's temp folder removed once it's
done with no agent in it, or deleted, with what it left running), `sweep` (`main.rs`'s sweeper, now and every 10
minutes) and `ensure`; a launch makes the folder under the same lock (`task_tmp::LOCK`). **Not ported**: telemetry's
events (R7.11), Codex's usage, titles and window (R6.1), the `wait` tool's
part in background work (R4.4). **Decided**: `Titles`' refresh reads the task, the user's replies and the queue in three
reads, not one transaction. **Danger**: the title, stack title and window models run the server's `claude`; a test that
creates a task with only a description, forms a stack or turns `restart_window` on must use `--fake-claude` (the
scripts give titles and pin them).

#### As built in R8.3: settings sync (`huntaway-hosts::settings_sync`)

- **`huntaway-hosts::settings_sync`**: `merge` is `settingsSync/merge.ts` as plain functions (`canon` writes JSON as
  `JSON.stringify` does with sorted keys, an integral float without `.0`; `merge_entry` answers `None` where the TS
  answers `local` itself; `entries_problem` counts lengths in UTF-16 code units). `SettingsSync` is `SettingsSync.ts`
  (`observe`, `entries`, `status`, `merge`, `resolve`, with `bump`, `before_sync`, `observe_in` and `apply`), each pass
  in one `db.tx`, over a [`Fields`] trait: a `Field` is its name, a `read` and a `write` over the pass's connection
  (`WriteError::Refused` for a value this host can't take), its `FieldEvent` and `absent_unknown`; `announce` emits in
  the transaction. Its clock is injectable (`with_clock`). `exchange` is `SettingsSyncExchange.ts`'s pure part:
  `SyncPeer` (`get` answers the peer's `settingsSync.get` as JSON, `merge`), `exchange_with`, `takes_part`, `synced`,
  `coalesced` (a channel of one, drained after the 200 ms wait) and `Exchange::new(sync, peers, DELAY)` with
  `schedule`, `exchange` and `follow(events)` (this host's own changes). Which links are peers, and each one's
  `board.watch` (`events_only`) that schedules an exchange, are the links' side (R8.1).
- **`huntaway-store::rows::setting_version`** (`setting_versions` as text columns), and `profile::formerly`/`holds`.
- **The server's fields** (`rust/server/src/settings_sync/`): fields.ts's `GLOBAL` (with an experiment's switch each),
  `PROFILE` and `approval_rules`; agentTools.ts's skills, servers and skill sources (`tools.rs`, on the agent tools'
  rows and checks); boardFields.ts's whole list (`board_fields.rs`: a profile's existence, rename and removal with
  `profile_former_names` and `holds`, `asana_enabled`, `telemetry`, `telemetry_titles`, `tint`, reviewers and
  summarizers by config name, the assistant's and threads' config, `tool_switches` with the built-in skills, its configs
  by name, a config's `show_usage` and `restart_window`). Writes are row writes inside the pass, as the TS's repositories
  are; `Profiles.folders` is the announce's `after_commit` (a profile sync made gets its scratch folder, one it removed
  loses its folder). `rpc/settings_sync.rs` serves `settingsSync.get`, `merge` and `resolve` (`Server::settings_sync()`,
  made on first use); `main.rs` spawns the observer (`settings_sync::spawn_observer`: a look at the start and after
  each `settings_changed`, `profiles_changed`, `approval_rules`, `agent_tools_changed`).
- **Checked**: merge.test.ts's cases and properties (every history pair for idempotence, commutativity and settling;
  20,000 seeded triples of changes made apart for associativity), SettingsSyncExchange.test.ts's schedule (tokio's
  paused clock), and SettingsSync.test.ts's cases between three boards in memory (`rust/server/tests/settings_sync.rs`,
  16: all of "a hub and two hosts", skills and servers, a profile's configs, reviewers and options by name; the skill
  source's clone and the pen are left to the agent tools' and pens' writes). Wire: `tests/parity/wire-cases-sync.json`,
  37 the same on both hosts, 2 known (a payload error's path, `rpc::decode`'s).
- **The exchange over the links** (`huntaway-hosts::sync_links`): the peers are the connected links that take part
  and that this host shares with (`shared_with`: a host that dialled in once its Mesh switch is on); a link that
  connects (or connects again) schedules an exchange and has its `board.watch` (`events_only`) followed, opened again a
  second after it ends; `main.rs` spawns it beside the observer.
- **Not ported as tests**: the skill-source case's clone and `catchUp`, and the "pen" removal case (the fields are).

#### As built in R8.1: links and the relay (`huntaway-hosts`)

- **`seal`** is `SessionSeal.ts`: `<base64url(JSON)>.<base64url(HMAC-SHA256)>`, unpadded, the session in the schema's
  order, so a seal made on either server opens on the other (checked against node:crypto's, and in every pairing).
  `huntaway_protocol::session::Session` is now the TS's `SessionShape` (kind, scopes in order, `device_id`,
  `via_link`; `Session::board()`/`hub()` where it had constants), and `rpc::Server::authorize` takes a sealed session
  from the upgrade's headers alone, as `AuthLive` does (a request header of the same name spoils it).
- **`peer`** is an Effect RPC client over a websocket (tokio-tungstenite, `wss://` over rustls): requests with the
  token in their headers (none when there is no token), chunks acknowledged as they come, `Interrupt` when a stream is
  dropped, a `Ping` every 20 s and a connection silent for 60 s dead. `PeerClient::over(end, token)` lasts as long as
  its connection; `PeerClient::reopening(connector, token)` opens a new one whenever a call finds none (a dial-in
  host's, a `hub` link's).
- **`pipe`**: `End` (a sink and a stream of `Frame`s), `dial`, `pipe(a, b, { split })` and `split_frame` (UTF-16
  units, never inside a character). Back-pressure comes with tokio's sinks: each frame is written before the next is
  read. Neither tungstenite nor axum offers permessage-deflate, so nothing piped is compressed (HE-71).
- **`connections`** is `LinkConnections.ts` without Effect: the views, the lives, the handoffs of `/api/link/stream`
  and the dial-in hosts by the RPC connection they attached on (`Call::connection`, a number per websocket or HTTP
  request) behind one mutex; a `watch` channel is `changes`. Dialled links' loops (back-off 1 s doubling to 30 s), the
  attach back on a dialled connection (`reverse`), `attach` with the trust rules in their order (`refusal`), `via_hub`
  (a `hub` link while the hub lets this host reach it back), `self_socket`, `answer`, the profiles watch that drops a
  dial-in standing in for an assistant host. `stop` writes `last_seen` as the TS's dropped stream does.
- **`relay`** (tickets, `assertedFor`, `link.ticket`'s `for_dial_in`, the `Guard` and `revoked`), **`hubs`** (`--hub`:
  hello, the attach stream, each `OpenStream` piped, back-off reset after a minute) and **`links`** (the directory,
  `link_entry`, `watch` sending only a list that differs, `add` with `host.info` asked over HTTP, `update`, `remove`,
  `join`, `hello`).
- **The server**: `crate::hosts_area::HostsArea` (built in `rpc::Server::new`, started in `main.rs` once the server
  listens: the links it dials, the hubs, the mDNS responder); `rpc/hub.rs` (`hub.hosts.*`), `rpc/link.rs` (`link.hello`,
  `link.attach`, `link.ticket`), `hosts_routes.rs` (`/api/relay/<ticket>`, `/api/link/stream/<id>`), and
  `copy_config.rs` (`hub.hosts.copyConfig` through each host's RPCs: this host's by its own registry). A stream that may
  end in a failure is `Reply::StreamThen(chunks, end)` (`link.attach` ends with `LinkRefused` when the host is dropped).
- **Checked**: `scripts/hosts-pairs.mjs` runs one scenario in each pairing (ts-ts, ts-rs, rs-ts, rs-rs, hub first):
  linking by URL and token (a wrong token first), the reverse link, the relay (`host.info`, `profiles.list`, a relayed
  `link.hello` refused, a used ticket, the refusals), settings sync both ways (`global/default_model` and its entries),
  rename and uplink, `join`, forgetting, a third server dialling in (`inbound`, the relay to it, its Mesh switch turned
  on and the hub registered as its `hub` link), and the `links` rows of each server: 32 steps the same in all four
  pairings once ids, ports, tokens and times are normalised. `rust/server/tests/hosts.rs` has hosts.test.ts's three
  cases on whole Rust servers in process; `rust/client/tests/huntaway_rs.rs` follows a linked host's board through a
  huntaway-rs hub's relay with huntaway-client; `tests/parity/wire-cases.json` has 17 `hub.hosts.*`/`link.*` cases, the
  same on both hosts.
- **R8.2** brought what was left ([below](#as-built-in-r82-dial-in-ssh-devices-the-mesh-tools-across-hosts)).
  `hub.hosts.pushUpdate` is R9.1's. `copyConfig` works to and from a Rust host since it has config archives (R7.14).

#### As built in R8.2: dial-in, SSH, devices, the mesh, tools across hosts

- **Devices** are `rust/server/src/devices.rs` (`Devices.ts`, `DeviceRepo.ts`), `rpc/devices.rs` and `public.pair`,
  built for the phone app with R9.3 at the same time: R8.2 adds that `dispatch_on` races a device's own call with its
  unpairing (`Unauthorized`, as AuthLive's `raceFirst`), its streams too (`device_stream`: the stream ends with
  `Unauthorized`), and that the relay ends a socket on unpairing only for a device's own session here
  (`Opened::device_id` is the ticket's `device`, set only for a session of kind `device` with no `via_link`, as
  Relay.ts's `device`): a socket relayed for a device of another board's through a mesh hop or a dial-in's ticket no
  longer ends at once.
- **`huntaway-hosts::mesh`** is `Mesh.ts`: `mesh_entries` (the path vector, `MAX_HOPS`, the shorter route, sorted by
  name in UTF-16 order) as `huntaway_protocol::host::Host` values, so they go out in the contract's field order as the
  TS server's schema encodes them (`role` before `status`); `Mesh` watches each connected neighbour that meshes and is
  shared with (`hub.hosts.watch`, a list like the one held is no change, watched again a second after its stream
  ends), and `Links::list`/`watch` add its entries after the links. `Relay::open` reaches a host only a neighbour links
  through it: the neighbour's ticket (`hub.hosts.openRelay` with `as` on this host's connection to it), then its
  `/api/relay/<ticket>`. A paired device's own ticket ends its relay when it is unpaired.
- **`huntaway-hosts::ssh`** is `Ssh.ts`: `check_target`, `ssh_args` (the specification), the hub's key made with
  `ssh-keygen` in `<data>/ssh`, `details` (the forced command's last JSON line; ssh's group killed once it exits, since
  the watchdog holds its pipes) and `tunnel` (a free local port, `-N -o ExitOnForwardFailure=yes -L`, up once the host's
  `/api/health` answers through it, raced with ssh's exit). Every ssh runs under `huntaway_platform::proc::WATCHDOG` in
  a process group of its own, killed when dropped. `Connections::over_ssh` dials an `ssh` link through its tunnel (its
  token updated from the forced command's), `Links::add_ssh`/`ssh_key`, `rpc/hub.rs`. **`huntaway-rs ssh-host`**
  (`rust/server/src/cli/ssh_host.rs`, R9.x's CLI) is `cli/sshHost.ts`.
- **Tools across hosts**: `huntaway_mcp::across` is `acrossHosts.ts` rule for rule (`Across::run`, over an
  `OtherHosts` the composition root gives once the hosts area is built: `ToolCalls::set_other_hosts`;
  `Board::set_across` for `track_work`'s tasks on another host). `ToolCalls::remote` (a call down: here only, as the
  profile of the caller's name) and `ToolCalls::up_call` (recorded as `up:<host>:<call id>`, run here and on this host's
  other links, never back down nor up; where it came from is kept beside the call while it is delivered, `up_from`,
  rather than in `CallInput`). `huntaway-hosts::uplink` is `Uplink.ts` (`offer`, `answer`, `call_on`, `via_client`,
  `CALL_TIMEOUT`). `rust/server/src/host_tools.rs` is `HostTools.ts` and `Uplink.otherHosts` (`LinkedHosts`, `take_up`,
  `call`, `spawn_served`: `link.upcalls` held open on each dialled connection); `rpc/tools.rs` (`tools.call`),
  `rpc/link.rs` (`link.upcalls`, `link.upcallResult`). The links a call is asked of go in the order of the `links`
  rows (the TS's map keeps the order they connected in).
- **`AssistantHost`** is `rust/server/src/assistant_host.rs`: `assistant.get`/`send` for a profile whose assistant runs
  on a linked host go to that host's profile of the same name, with `here`; offline, needing an update, no profile of
  the name there, or an error reaching it, answered as the TS answers them.
- **Checked**: `scripts/hosts-pairs.mjs` now runs 78 steps in every pairing (ts-ts, ts-rs, rs-ts, rs-rs), all the
  same, field order included: board tools across the link both ways (`tools.call` down, `link.upcalls` up, refused
  until the uplink switch and the assistant host say so, a thread tool kept on its host, a stranger with the hub
  token), and from a host that dialled in (up on its own connection, a task made on the hub once); paired devices
  (pairing off, a wrong PIN, the phone's scopes on the hub and through the relay, unpairing ending its token and its
  relayed socket, a device unpairing itself); the mesh (a further server the host links, shown and relayed to through
  the host, and showing the hub); an SSH link over `scripts/fake-ssh.mjs` (`scripts/test-server.sh --fake-ssh`)
  running the host's own `ssh-host`, and with `--real-sshd` over this machine's ssh and an sshd of the script's own
  on a free port (as this user, its keys and config in a temp folder; nothing under `~/.ssh`). Ported cases:
  `Mesh.test.ts`, `Ssh.test.ts`, `Uplink.test.ts` (unit tests),
  `acrossHosts.test.ts` and HostTools.test.ts's dispatcher cases (`rust/mcp/tests/across.rs`), and on whole Rust servers
  in process (`rust/server/tests/hosts.rs`) hosts-mesh.test.ts's chain, hosts-devices.test.ts, hosts-assistant.test.ts
  without its agent, hosts.test.ts's SSH case and the `ssh-host` cases. Wire: 27 `hub.devices.*`, `public.pair`,
  `hub.hosts.sshKey`/`addSsh`, `link.upcalls`/`upcallResult` and `tools.call` cases in `wire-cases.json`, the same on
  both hosts; mcp-diff: four calls with `host` (this host by name in another case, a list pinned here, what isn't found
  where a call is pinned, and with no links).
- **Not ported**: HostTools.test.ts's cases with two boards in one process (hops across a link, HE-26; a hub's agents
  with a host that refuses) are covered by hosts-pairs on whole servers instead; hosts-assistant.test.ts's message to
  the assistant (`assistant.send` running the host's agent) is checked only as far as the routing (`get` in process,
  `send` through the same code). Discovery's `Neighbours` (R8.3) still lists the links' `hub.hosts.list` itself.

#### As built in R7.13: the plugin host

The open question's proposal ([05](05-risks-and-open.md#open-questions), 5) is what is built: the Rust host runs the
TypeScript plugins in a Node process of their own, so the docs plugin (`@dire-kiwi/docs-huntaway`) and the example
`notes` plugin run unchanged, at the cost of Node (and `pnpm install`) on the host.

- **The plugin host** is `apps/plugin-host` (`huntaway-plugin-host`), a workspace package because it needs the
  plugins and Effect installed beside it: the docs plugin at the same tarball URL as `apps/server`'s, `@huntaway/plugin`,
  `effect`, `@effect/platform-node` and `@effect/sql-sqlite-node` (its `installed.ts` is `apps/server/src/plugins/
  installed.ts`'s list, with `notes` on a demo board as `InstalledLive` has it: a plugin added there is added here).
  `src/main.ts` is an entry point (vite.config.ts' entry list, and `runtime.test.ts`'s); `src/start.ts` is the TS
  server's `start.ts` and `host.ts` where they touch the plugin's folder and database (`<data>/plugins/<id>/` 0700,
  `plugin.db` 0600 in WAL, its migrations recorded in its own `migrations` table, `huntaway_secrets`, `files/`), so a
  folder moves between the two hosts; `src/Plugins.ts` starts them in order (a bad id, a failed migration or `make`
  listed with its error, as `Plugins.ts`), and runs pages, calls, tools (with their `offer`), instructions and routes
  (an Effect `HttpRouter.toWebHandler` for each route alone); `src/wire.ts` is the line.
- **The line**: NDJSON on the child's stdin and stdout, its log on stderr (logged by the server as `plugins`). Either
  side asks `{id, method, params}` and is answered `{id, ok}` or `{id, err: {reason, message, defect?}}`. The server
  asks `start` (the data folder, host id and name: the answer is each plugin's `plugins.list` entry, whether it has
  pages, its MCP server's listed tools, which have an `offer`, `preApproved` and `maxRequestBytes`, its calls' scopes
  and its routes), `page`, `call`, `tool`, `instructions`, `offer` and `route` (the route the server matched and
  authorised, as its plugin and its place in the plugin's routes, with the request on `http://127.0.0.1<path>`: the
  plugin host runs that route alone, so a URL its router reads differently from the server's matcher (`..`, an escaped
  `.`, a `Host` header naming another path) is a 404, never another route, as the TS server authorises and dispatches
  from one match). The plugins ask for `PluginHost`'s
  services: `boardUrl`, `profiles`, `profile`, `task` (`TaskRefs.resolve`), `project`, `sendToTask` (the runs area,
  `source: "board"`), `emit` (a `plugin` board event), and `importable`/`importRows` for `PluginImport` (the board's
  `IMPORTABLE` tables read by the Rust host, a BLOB as `{"$blob": <base64>}`).
- **`huntaway-mcp::plugins`** is `Plugins.ts`: `peer` (the line, over any reader and writer), `services` (the board's
  services, `run_context`/`caller_context`: what a plugin is told of a run, `IMPORTABLE`), and `Plugins` (`start`
  spawns `node apps/plugin-host/src/main.ts [--demo]` from the checkout: `HUNTAWAY_NODE`, `HUNTAWAY_PLUGIN_HOST` name
  others; `list`, `page`, `call` with the call's scope checked here, `route_for` and `route`). Each plugin's MCP server
  is defined on `McpServers` (`define`, `DefinedServer`: its title, instructions and offers per run, `preApproved`,
  its body limit; `defined()` is what launches serve runs, `known` includes them, `answer_for` answers
  `initialize`/`tools/list` for the run and `resources/list`/`prompts/list` with none) and its tools added as
  `RegisteredTool`s that run on the plugin host for an agent of this host (`ownThread`), through the dispatcher.
- **The server**: `plugins_area.rs` starts it once the port is bound (`boardUrl` is the Public URL setting, else
  `http://127.0.0.1:<bound port>`) and before recovery; `rpc/plugins.rs`; `http.rs` answers `/plugins/<id><path>` for a
  running plugin's route (the board token unless the route is `public`), else the UI as before; `runs_area.rs` serves
  runs the plugins' servers. A plugin that dies (not a `PluginError`) answers a defect: `plugins.page`/`call` a `Die`,
  a tool a defect.
- **A plugin host that stops** is started again (`plugins::process`: a `Keeper` with its process, a `Line` the plugins'
  parts ask through): after a second, then twice as long each time it stops again within a minute of starting, at most
  five minutes, and so is one that couldn't start the plugins. What it was asked fails at once (`unavailable`, "the plugin
  host stopped"), and so does what's asked until the next one is up; the plugins stay listed meanwhile, and runs still get
  their servers.
- **Not ported**: a host without Node or without `pnpm install` runs no plugins. A plugin page's defect over the
  websocket: the TS server answers an RPC `Defect` message there and its socket answers nothing more for that request
  (seen in folder-swap with a malformed document); the Rust host answers an `Exit` with a `Die`.
- **Checked**: `rust/mcp/tests/plugins.rs`, the cases of `Plugins.test.ts` (each plugin's database and migrations,
  the server through the dispatcher with its event and refusals, instructions and offers per run, pages per slot,
  calls' scopes, plugins that can't start, secrets, `PluginImport`), a route (and that a request runs the route it
  matched and no other: here, over the HTTP edge in `rust/server/tests/plugin_routes.rs`, and in the plugin host's
  `src/Plugins.test.ts`), and a plugin that dies, on the real plugin
  host with `apps/plugin-host/tests/plugins.ts`'s plugins (skipped, saying so, where Node or `pnpm install` isn't: CI's
  plain `cargo test`); the line in `plugins/tests.rs`. On the wire, `plugins.list` (its known difference gone) and
  `plugins.page`/`plugins.call` (the docs plugin's pages, settings, a plugin or slot or call it hasn't) in
  `wire-cases.json`; mcp-diff's docs server (its known difference gone: `tools/list`, `initialize` with the run's
  instructions for three kinds of run, `resources/list`, `prompts/list`, calls and their refusals); folder-swap with a
  board's legacy documents copied by the Rust host's plugin host and read by the TS host.

#### As built for HE-148 and HE-153: generated images

- **`huntaway-mcp::images`** is `apps/server/src/images/`, the service and the tools in one crate: what it needs (the
  board's attachments, the tasks' temp folders of `huntaway-runs`, the ACP adapter's spec of `huntaway-agents`) is below
  mcp, and nothing between them needs it. `antigravity` is `antigravity.ts`, `model` is `ImageModel.ts` (the task's
  account, else the host's `agy`; one turn of `<launcher> acp-run` in a 0700 temp folder, at most 3 at a time and 5
  minutes each), `Images` is `Images.ts` and `tools` is `ImageTools.ts`. The rows are `huntaway-store::rows::image`.
- **The `images` server** is defined as a plugin's is (`McpServers::define`, with a `serve_when` gate), not one of the
  built-in servers: `builtin::register` gives it no stubs, though its tools' definitions are recorded with the others'
  (`ToolDef::built_in("images", …)`). `McpServers::defined` now leaves out a server whose gate is closed, and gives each
  one's tools. `main.rs` registers it after the plugins, as `Main.ts` does, and before recovery.
- **The server**: `Server.images`, `rpc/images.rs` (`images.*`, read on a read-only host too). `host.info` says its
  `agent_clis`, which it had left empty.
- **`huntaway-platform`**: `config.antigravity_bin` (`HUNTAWAY_ANTIGRAVITY_BIN`), and `files` (`on_path`; a file's error
  worded as Effect's `PlatformError`, which agents are told; Node's `path.resolve`).
- **Checked**: the cases of `antigravity.test.ts` in the module and of `Images.test.ts` in `rust/mcp/tests/images.rs`
  (a stand-in launcher in `acp-run`'s place); on the wire, the `images: …` cases of `wire-cases.json`, the gallery in
  folder-swap, and `tests/parity/mcp-cases-images.json`: images made and edited on both hosts by one fake `agy`
  ([03-testing.md](03-testing.md#mcp)).

#### As built in R7.14: repos, archives, Asana, fan-outs, relocation

- **`huntaway-board::asana`** is `profiles/Asana.ts` (`me`, `task`, `search`, `task_gid`, `asana_label`, the 15 s
  timeout) over usage's `Http` trait (`usage::http::Network` gained `with_timeout`). `asana::fake` is
  packages/testing's fake (one token, two workspaces) as a function, an `Http` for tests (`FakeAsana`) and the
  `fake-asana` binary (std only: prints its URL, serves until killed). `Server.asana` is built from
  `config.asana_url`. `Profiles::update_checked` checks a token with Asana before the transaction (the old `update`,
  which can't reach Asana, refuses one as `Unavailable`), `Profiles::asana_tasks` is `profiles.asanaTasks`
  (`rpc/asana.rs`). Profiles stay in `huntaway-server` (R1.4) for now.
- **`huntaway-board::claude_login`** is `claudeLogin.ts` (keychain items by the folder's sha256, `security -i`, read
  back to check) and **`archives`** `ConfigArchives.ts` (the entry lists, strict base64, `MAX_ARCHIVE`, tar through
  tokio with its output capped, the staged login in a 0700 temp folder, `~/.claude.json`'s account keys).
  `Server.archives` serves `configs.exportArchive`/`importArchive` (`rpc/config_archives.rs`); usage reads a login
  through the same `ClaudeLogins` (`Usages::set_logins`), so a Mac's usage is the keychain's. What of
  `~/.claude.json` an import doesn't change goes back as the file has it (`RawValue`: its order, numbers and escapes),
  in one step, with the file's mode and through a symlink. **Decided**, differing from the TS host, which starts the file
  again from `{}`: one that is there but can't be read, or isn't a JSON object, is left as it is and the import fails
  with `Unavailable` saying so (the config's own files are in place by then).
- **`huntaway-git::github::clone`** is `GithubRepos.ts`' `clone`, `create`, `cloneProject`, `createProject`, as `impl
  GithubRepos` (`GithubRepos::with_projects(gh, git, areas, home)`; `new(gh)` is the lists only): `folder` (each part
  resolved as it would be once made), the `LockKey::Folder` lock held in a task of its own (`tokio::spawn`, so the work
  carries on without its caller and a second request waits and finds the project), the rollbacks, `check_repo` and
  `check_name`. `rpc/github_repos.rs` serves both methods.
- **`huntaway-git::fanout`** is `review/Fanout.ts` (in the git crate, not `huntaway-flow`: what it runs is git, gh and
  the worktrees; the runs it stops are behind `FanoutRuns`, which `rpc/fanout.rs` makes of `server.runs()` and
  `Permissions`, `NoRuns` without a runs area). `StopWait` is `FanoutStopWait` (tests shorten it). Its rows are
  `huntaway-store::rows::fanout`. `GitArea.fanout`.
- **`huntaway-git::relocation`** is `git/Relocation.ts`: `check`, `update` (the move and the write recording it in a
  task of their own), `hold` (a `Hold` guard, the git `Board::hold_project` of `ServerBoard`), `settled` and
  `is_moving` (a `watch` channel per move), `worktree_list`, the relinks (git's links, submodules, linked folders) and
  the conversations' copies. `huntaway-board::projects` gained `Relocated`, `is_history`, `projects_relocate` (the
  rest of the patch previewed, the move, the write; the paths stored alone if the write fails),
  `projects_fingerprint`, `projects_repo_root` and `projects_record_fingerprint(s)`; `projects_update` refuses a new
  folder as `Invalid`, as `Projects.update` does. Its rows are `huntaway-store::rows::relocation`. `GitArea.relocation`
  serves `projects.update`; `Board::record_fingerprint` is now async (`Worktrees.setup` awaits it); the Claude launch
  waits on `settled` (`LaunchFacts::set_relocation`); the agents' `update_project` checks and relocates
  (`huntaway_mcp::board::Board.relocation`); `main.rs` records fingerprints at start and hourly; Codex's and ACP's
  launches wait too. `Projects.gitSweeper` came later in HE-141: `Areas::spawn_projects_git_sweeper`, two loops, the
  projects not ready for worktrees every 3 s and all of them every 5 minutes, each starting with a pass at once.
- **Checked**: the cases of `Asana.test.ts` (and the profile's), `ConfigArchives.test.ts` (with the fake `security`),
  `GithubRepos.test.ts`' clone and create cases (the lists were R5.3's), `Fanout.test.ts` and `Relocation.test.ts`, on
  the fake gh and real repositories (`rust/board/tests/archives.rs`, `rust/git/tests/{github_clone,fanout,
  relocation}.rs`, `rust/git/tests/common/fake_gh.rs`); on the wire, `tests/parity/r714-wire.sh` (03-testing.md).

#### As built in R9.5: the fakes (`huntaway-testing`)

- **`huntaway-testing`** (rust/testing, no GPUI, in `default-members`) has the fakes that the Rust host's tests
  still needed Node for. They are bins, and each one says at its top what it is a port of:
  - `fake-codex` is packages/testing's fake-codex.ts: every method, marker and `FAKE_CODEX_*` knob, with the same
    lines out and in its log.
  - `fake-acp` is fake-acp.ts: every method, marker and `FAKE_ACP_*` knob, and the board's MCP calls over stdio or
    HTTP/1.1 (`http://` only).
  - `fake-app-server` is the old adapter.test.ts's fake app-server, which codex_adapter.rs used to write out as a
    `.cjs`.
  - `fake-ssh` is scripts/fake-ssh.mjs, the stand-in ssh of `rust/server/tests/hosts.rs`'s SSH case: the forced
    command's `ssh-host` and the `-L` tunnel, with `FAKE_SSH_ENV`, `_LOG`, `_REFUSE`, `_HOST`, `_PORT` and
    `_DATA_DIR`.

  An async turn runs on a thread under `huntaway_testing::Loop`, which hands the turn and the stdin loop to each other
  as Node's event loop does. So a turn runs to its first wait before the next line is read, and the lines come out
  in the same order. The library also has `rust_fakes()` (`HUNTAWAY_FAKES=rust`, or no `node`: `$HUNTAWAY_NODE`, else
  PATH's; `HUNTAWAY_FAKES=node` keeps Node's) and `bin(name)`, which finds a built fake above a test's binary (cargo's
  old and new `target` layouts).
- **Used by** `rust/agents/tests/{codex_adapter,acp_adapter}.rs` and `rust/server/tests/hosts.rs`, which now run
  with no Node at all once `cargo build -p huntaway-testing` has built the bins (skipped, saying so, without either),
  and by
  `tests/parity/{runs-flow,runs-swap,models-setup}.sh` through `tests/parity/fakes.sh`: with `HUNTAWAY_FAKES=rust` (or
  no node), the servers' `--codex-bin` and an ACP config's command (`$HUNTAWAY_FAKE_ACP` in runs-flow.mjs,
  `target/debug/fakes/fake-acp` first on the PATH in models-setup) are the Rust fakes. The Node fakes stay the
  default.
- **Checked**: `rust/testing/tests/parity.rs` runs each conversation with both fakes and compares them, the random
  ids aside. They give the same lines out, the same log and the same exit, over seven scripts: every method and
  knob, the markers, a turn interrupted or cancelled while it waits, a steer, `fake-crash`, and the board's tools
  over a stdio server, an HTTP event stream and a server that isn't there. Without Node, it runs the Rust fakes
  alone. The adapters' 26 tests pass on each (`HUNTAWAY_FAKES=rust`, and with `HUNTAWAY_NODE` pointed at nothing),
  and so do hosts.rs's 8, the SSH case included.
  With `HUNTAWAY_FAKES=rust`, `tests/parity/runs-flow.sh codex` and `acp` give "the same", and
  `models-setup.sh` with `wire-cases-models.json` gives 21 same and 0 differ.
- **Still Node, and why**:
  - Fakes with Rust twins elsewhere: `fake-claude` (huntaway-runs), `fake-gh` (huntaway-git), `fake-docker` and
    `fake-cua-driver` (huntaway-machine), `fake-asana` (huntaway-board). `scripts/test-server.sh --fake-claude`,
    `--fake-gh`, `--fake-docker` and `--fake-desktop` still give both hosts packages/testing's Node versions. That
    keeps the TypeScript and the Rust host on one fake. Switching them is a test-server.sh change.
  - The golden tests that run the TypeScript to compare: `rust/git/tests/golden{,_github}.rs`,
    `rust/hooks/tests/golden.rs` and `rust/protocol/tests/generated.rs`.
  - `rust/runs/tests/leftovers.rs`, whose leftover agents are Node processes on purpose (a run's leftovers are
    found by their command line).
  - The plugin host (apps/plugin-host), which is the product's and not a fake.
  - scripts/fake-ssh.mjs for `test-server.sh` and `scripts/hosts-pairs.mjs`, which still run it under Node.
  - The fakes no Rust test uses yet: fake-lsp, fake-ssh.ts (the TypeScript suites' own), fake-a2ui and fake-quiz (fake-claude's learning quiz,
    not ported), and the TypeScript test helpers (`TestBoard`, `legacyBoard`, `rehearsal`, fakeGitHub/Push/Spacesd…),
    which the TypeScript suites and the parity scripts use.

## The toolchain and Cranelift

```toml
# rust/rust-toolchain.toml
[toolchain]
channel = "nightly-2026-11-08"
components = ["rustc-codegen-cranelift-preview", "rust-src", "clippy", "rustfmt"]
targets = ["wasm32-unknown-unknown"]
```

```toml
# rust/.cargo/config.toml (over the root's: sccache, the test runner, split debuginfo)
[unstable]
codegen-backend = true

[profile.dev]
codegen-backend = "cranelift"       # native debug builds and every `cargo test`

[profile.release]
codegen-backend = "llvm"            # what ships

[profile.web-dev]                   # `cargo build --profile web-dev --target wasm32-unknown-unknown`
inherits = "dev"
codegen-backend = "llvm"            # Cranelift has no wasm32 backend

[profile.web]                       # the web UI a release serves
inherits = "release"
opt-level = "z"
lto = "fat"
codegen-units = 1
```

- **Which builds use Cranelift**: `cargo build`, `cargo test`, `cargo run` on the host's own target (x86_64 or
  aarch64 Linux, macOS). That is what agents and CI compile most often.
- **Which use LLVM**: `--release` (packages, the measurements), and both wasm32 profiles. `scripts/test-server.sh
  --rust` builds the server with Cranelift and the web UI with `web-dev`.
- **A crate that Cranelift cannot compile** (an `std::arch` intrinsic it does not implement, which fails at run time
  with "llvm intrinsic not supported") gets `[profile.dev.package.<crate>] codegen-backend = "llvm"`, with a comment
  naming the intrinsic. R0.1 builds the whole graph (including `wgpu`, `ring` or `aws-lc`, `rusqlite`'s C) once both
  ways and lists the overrides it needed. That per-package override works is to be checked there.
- `ia-shim` keeps its own edition and its one dependency; it builds with any stable Rust (CI's `rust` job does).

## The server's areas

Every folder of `apps/server/src`, with its size and where it goes. "Programs" are what the area runs, unchanged
from the TypeScript server unless said.

| Area (`apps/server/src/`) | Lines | Crate::module | Rust libraries; programs it runs |
| --- | ---: | --- | --- |
| `platform/` | 4,052 | `huntaway-store` (`Db`, `Migrations`, `Backup`, `columns`, `DataDir`, the identity files), `huntaway-platform` (the rest) | `rusqlite` (`bundled`, `backup`), `tokio`, `serde_json`, `tracing`, `clap` for `ServerConfig`'s flags; `reqwest` with `socks` for the SOCKS check; `/proc` read directly for `procFds` |
| `prompts/` | 2,398 | `huntaway-prompts` | None: text in `include_str!` files, filled by plain functions |
| `settings/` | 373 | `huntaway-board::settings` | — |
| `profiles/` | 2,255 | `huntaway-board::profiles` | `reqwest` (Asana); `claude` for the login check |
| `projects/` | 820 | `huntaway-board::projects` | — |
| `tasks/` | 4,604 | `huntaway-board::tasks` | — (`decide.ts`, 605 lines, stays a pure function with its table of cases) |
| `threads/` | 1,544 | `huntaway-board::threads` | — |
| `git/` | 6,299 | `huntaway-git::git` | `git`, the CLI, through `Proc` |
| `github/` | 3,648 | `huntaway-git::github` | `gh`, the CLI; `reqwest` for GraphQL where the TypeScript calls it directly |
| `agents/` | 17,476 | `huntaway-agents` (`claude`, `codex`, `acp`, `agent_tools`, `titles`, `tokens`, `stack_titles`) | `claude`, `codex app-server`, ACP agents. 3,175 of the lines are `claude/fixtures/launchSpecs.ts`, test data, which becomes JSON in `packages/testing/fixtures/` that both suites read |
| `runs/` | 7,414 | `huntaway-runs::runs` | `ia-shim`; `notify` (inotify) or polling for following `out.jsonl`, as `RunFollower` does |
| `permissions/` | 2,165 | `huntaway-runs::permissions` | — |
| `review/` | 2,226 | `huntaway-flow::review` | — |
| `merge/` | 1,365 | `huntaway-flow::merge` | — |
| `workflows/` | 3,473 | `huntaway-flow::workflows` | — |
| `automations/` | 3,394 | `huntaway-flow::automations` | Effect's `Cron` rules ported (not `croner`), checked against `schedule.ts`' cases and the TypeScript host's next runs; `jiff` for time zones ([as built](#as-built-in-r73-automations-huntaway-flowautomations)) |
| `docs/` | 299 | `huntaway-assistant::documents` | — |
| `assistant/` | 3,341 | `huntaway-assistant::assistant` | `reqwest` (Google) |
| `lsp/` | 380 | `huntaway-assistant::lsp` | The language servers it finds; `Content-Length` framing by hand, as `framing.ts` |
| `learning/` | 2,515 | `huntaway-assistant::learning` | — |
| `mcp/` | 6,644 | `huntaway-mcp` (`tool_calls`, `transport`, `tools`, `wait`) | Hand-written JSON-RPC, as now; tool input schemas written out as JSON and checked against the TypeScript server's `tools/list` (not `rmcp`, for the reasons Effect's `McpServer` was not used: [14-dropped-and-open.md](../14-dropped-and-open.md#decisions-taken-in-this-plan)) |
| `plugins/` | 432 | `huntaway-mcp::plugins` | The plugin host: a Node process, `apps/plugin-host` ([as built in R7.13](#as-built-in-r713-the-plugin-host)) |
| `images/` | 744 | `huntaway-mcp::images` | An Antigravity turn through `acp-run`; `agy` ([as built for HE-148](#as-built-for-he-148-and-he-153-generated-images)) |
| `push/` | 1,028 | `huntaway-hosts::push` | `p256` (ECDH, ECDSA for VAPID), `hkdf`, `aes-gcm`, `sha2`: RFC 8291 and 8292 as `push/crypto.ts` |
| `hosts/` | 5,258 | `huntaway-hosts::hosts` | `tokio-tungstenite` for dialled links, `ssh` (the CLI), `socket2` for mDNS's multicast interface, `if-addrs`; DNS messages by hand as `discovery/dns.ts` |
| `terminal/` | 655 | `huntaway-machine::terminal` | `tmux` (on the data folder's own socket, as now); libc's `openpty`, which **replaces the Python helper** (`python3` stops being needed; as built in R7.1, above) |
| `desktop/` | 1,653 | `huntaway-machine::desktop` | `cua-driver` |
| `spaces/` | 3,860 | `huntaway-machine::spaces` | `docker` (the CLI); Teleport: `rusty-leveldb`, `snap`, `aes` and `cbc` and `pbkdf2` for Chromium's cookies, `oo7` for the keyring |
| `browser/` | 2,404 | `huntaway-machine::browser` | Chrome over `--remote-debugging-pipe` (fds 3 and 4 through `command-fds`), CDP by hand as `cdp.ts`, `zip` for Chrome for Testing |
| `speech/`, `speech-worker.ts` | 623 | `huntaway-machine::speech`, and the worker `huntaway-speech-worker` | transcribe.cpp's prebuilt library from its npm package, loaded with `libloading` (as built in R7.10, above: not built by Cargo); the same GGUF models and catalog; `reqwest` with rustls for the download. The worker stays a process of its own, so a crash in native code does not end the server |
| `update/` | 2,249 | `huntaway-update::update` | `reqwest` (GitHub releases), `tar`, `flate2`, `semver`; `systemctl` |
| `analytics/` | 791 | `huntaway-update::analytics` | — |
| `hooks/` | 300 | `huntaway-hooks` | std, `huntaway-shared` and `huntaway-protocol` only, no tokio: a hook starts in a few milliseconds rather than 25 to 60 |
| `board/` | 85 | `huntaway-server::board` | — |
| `lifecycle/` | 506 | `huntaway-server::lifecycle` | — |
| `rpc/` | 1,473 | `huntaway-server::rpc` | `axum` (`ws`), the NDJSON framing of `huntaway-protocol` |
| `http/` | 528 | `huntaway-server::http` | `axum`, `tower-http` (static files, compression) |
| `cli/` | 5,023 | `huntaway-server::cli` | `clap`. 4,402 of the lines are `import-legacy`, which is not ported (below) |
| `Main.ts`, `ReadOnlyMain.ts`, `bin.ts`, `serve.ts`, `entry.ts` | 1,714 | `huntaway-server` (`main.rs`, `read_only.rs`, `cli/`) | — |
| `mcp-stdio.ts`, `codex-run.ts`, `acp-run.ts` | 314 | `huntaway-server` subcommands (`mcp-stdio`, `codex-run`, `acp-run`) | The adapters' own logic is in `huntaway-agents` |
| **Total** | **105,581** | | Plus 908 lines of test helpers in `tests/` folders (`mcp/tools/tests/`, `github/tests/`…), which go with the tests: 106,489 in all |

The migrations folder (21 files, 1,260 lines, about 63 `CREATE TABLE`s) goes to `huntaway-store` (below).

## The packages

| Package | Lines | Crate | Notes |
| --- | ---: | --- | --- |
| `packages/contracts` | 8,286 | `huntaway-protocol` | 248 RPCs in 41 files under `src/rpc/`, the domain types, `BoardEvent`, the thread protocol (805 lines) and its reducer, which the client needs too. The types are generated ([below](#the-protocols-types)) |
| `packages/shared` | 2,119 | `huntaway-shared` | Approval-rule matching, the shell reader, gh's argument rules, `browserUrl`, `frameCsp`, `htmlRender`, keys. Used by the hooks, the server and the UI |
| `packages/a2ui` | 3,437 | `huntaway-a2ui` | The macros and builder (ported from A2UI's Python SDK to TypeScript, now to Rust), the catalogs, `a2ui_check`'s rules. The React renderer (`@a2ui/react`) is replaced by views in `huntaway-ui` |
| `packages/client` | 3,027 | `huntaway-client` | With `apps/web/src/state` (975) |
| `packages/testing` | 5,513 | `huntaway-testing` | The fakes stay TypeScript until R9.5: both servers are tested with the same `fake-gh`. `fake-claude` has a Rust twin in `huntaway-runs` (R3.1), held to the TypeScript one's output. R9.5 ported `fake-codex` and `fake-acp` to `huntaway-testing`, held to the Node ones' lines ([as built](#as-built-in-r95-the-fakes-huntaway-testing)) |
| `packages/plugin` | 606 | — | A plugin is TypeScript on Effect; see the plugin host |
| `rust/shim` | 135 | `ia-shim` | Unchanged |

## The protocol's types

`huntaway-protocol`'s types are **generated**, not written by hand: `rust/protocol/scripts/gen.mjs` imports every file
of `packages/contracts/src`, walks the Effect Schema AST of each export and of each `Rpc`'s payload, success and
error, and writes `rust/protocol/src/contracts/` (one module per TypeScript file, every name also at its root),
`rust/protocol/src/rpc/<file>.rs` (one per file of `contracts/src/rpc`: each method a unit struct implementing
`rpc::Method` with its tag, group, scope, stream-ness and error tags, the file's `METHODS`, and a `Request` enum of its
decoded payloads) and `rpc/catalog.rs` (all 248). What the contracts have besides schemas (`threadKind.ts`, the
reducer, windows, workflow ports…) is written by hand in `domain/` and `thread/`. A change to the contracts is followed
by `node rust/protocol/scripts/gen.mjs` and `node rust/protocol/scripts/fixtures.mjs`; `tests/generated.rs` fails while
the generated files are stale.

How a schema becomes Rust (the encoded side, which is the wire's): a `Struct` is a struct with its fields in the
schema's order; an optional key is `Option<T>` left out when `None`, and `optional(NullOr(T))` is `Option<Option<T>>`;
a required `NullOr` must be present; `Literals` are enums with `as_str`, `parse` and `ALL`; a single `Literal` is a
zero-sized type in `contracts::lit`; a union of structs told apart by a literal field (`type`, `_tag`, `kind`, or a
boolean `ok`) decodes by that field's value, and any other union is untagged, tried in order as Effect does; `Int` is
`i64` and `Finite` an `f64` written as JavaScript writes numbers (`json::js_number`: `1`, `1e+21`, `0.000001`); a
`Record` is an `IndexMap`; `Unknown` is `serde_json::Value`; every `TaggedError` is a variant of `errors::RpcError`.
Brands are erased (every id is a `String`).

It is checked three ways. `tests/golden.rs` decodes and encodes back, comparing bytes, 4,428 values of every type and
every method's payload and success, sampled by Effect's `Arbitrary` and encoded by the contract's own JSON codec
(`scripts/fixtures.mjs`), and 141 real answers of a `--demo` TypeScript server to every read method
(`scripts/capture.mjs`, which leaves out what reads the machine beyond the data folder: GitHub and Google sign-ins,
skills, MCP servers). `tests/methods.rs` compares the method table with the one the script read from TypeScript.
The cases of `packages/contracts/test` are ported beside the code.

Where the Rust differs from Effect, on purpose:

- **An optional key set to `undefined`**, which Effect's JSON codec writes as `null`, reads as absent and is written
  absent. Effect reads both alike; a Rust host writes a key it has no value for as TypeScript code mostly does, by
  leaving it out. (The fixtures leave such keys out; none of the demo board's answers has one.)
- **Checks** beyond `Int`, `Finite`, `NonEmptyArray` and required keys (`isMaxLength`, `isPattern`) are not made on
  decode: the server checks what it must, as `Invalid`.
- **Strings** with a lone UTF-16 surrogate can't be held by a Rust `String` and don't decode. What the TS host wrote
  to the database (`JSON.stringify` of a string cut in UTF-16 units, a cut emoji) is read by `huntaway_store::json_text`
  with the half as U+FFFD, and is sent so: the wire differs from the TS host's there (wire-diff reads a lone surrogate
  as U+FFFD on both sides). The decoder is `huntaway_protocol::json_text` (store's is a re-export), and the NDJSON
  parser reads every line with it, so a client of a TS host (the GPUI page, `huntaway-rs rpc`) reads the escape the TS
  host sends as it is, and JSON up to 1024 levels deep, as `JSON.parse` does (HE-141,
  apps/web/tests/ui/cutText.test.mjs). The agents' output and their CLIs' and RPC answers (Claude Code's, Codex's and
  ACP agents' lines, transcripts, `--output-format json`) are read the same way in huntaway-agents and huntaway-runs,
  as the TS host's `JSON.parse` reads them (rust/agents/tests/cut_text.rs, runs-flow's TES-13).
- **What others write is read as the TypeScript reads it.** JSON from another program, a browser, the network, a user's
  file or an agent goes through `json_text` too (Chrome's CDP, Cua Driver, the plugin host, the MCP bridge and server,
  gh, the hooks' input, webhooks, language servers, the drafts the page keeps), its bytes through `json_text::text_of`
  (`TextDecoder`: a byte that isn't UTF-8 is U+FFFD, a byte order mark goes). `huntaway_platform::files::read_text` is
  `readFileString` for such a file, and `huntaway_platform::lines::TextLines` the lines of another process: tokio's
  `lines()` ends at a line that isn't UTF-8. An answer that still can't be read (deeper than 1024 levels) fails what
  waits for it (`json_text::answer_id`) rather than leaving it to a timeout, or to wait for ever.
- **A file that is there is never started again because it didn't read**: `~/.claude.json` (above), `host_id`,
  `hub_token` and `auth_token` (the start fails; the TS host makes a new one), and the desktop app's kept keys
  (`FileStore`, put aside as `<name>.broken`). `app/state.json` is the board's own and still reads as empty, as in the TS.
- **Deep JSON and the stack.** The lenient read grows the stack only for the parse (`json_text::from_str`); what is
  done with a value 1,000 levels deep afterwards (a typed `serde_json::from_value`, a clone, a write, a drop) recurses
  several frames a level, which overflowed a debug (Cranelift) build's 2 MiB tokio worker and aborted the host. So:
  - **A server reads its clients no deeper than 128 levels** (serde_json's limit; `ndjson::Parser::inbound`,
    `json_text::from_str_shallow`, lone surrogates still U+FFFD): `POST /api/rpc` and the websocket answer a request
    nested deeper with the `Defect` a line that doesn't read gets (`NdjsonDecodeError`, its cause serde_json's
    "recursion limit exceeded …"), as huntaway-rs did before the lenient read. **Decided**, differing from the TS host,
    which reads any depth and fails such a request on its payload (`host.info` answers a `Die` "Expected null"): the
    request is read before any token is checked, so a value that deep must never reach the handlers. A client's parser
    (`Parser::new`, `decode_lines`) still reads 1024 levels: it reads what a server stored.
  - **A reader that converts or keeps a deep value** reads with `json_text::from_str_then(text, f)` (or
    `from_str_as::<T>`): the parse, `f` (the typed conversion, the clones) and the drop of the read `Value` all on the
    grown stack. Claude's, Codex's and ACP's line and JSON-RPC decoders do (`decode_line`, `message_of`, `on_line`,
    `input_of`), and a hub reading a linked host (`Parser::decode_as::<FromServer>`, peer.rs).
  - **A run's output line is handled on a grown stack end to end** when it is deep
    (`huntaway_runs::output::on_stack_for_line`, `json_text::on_stack_for_async`, which polls the handler on one):
    Codex's translation converts the item it builds with `from_value`, and the thread's write, the hooks and the
    drop follow. The ACP adapter maps and writes a deep `session/update` on one too (`json_text::on_stack_for`).
  - **Defence in depth**: huntaway-rs's runtime gives its workers and blocking pool 8 MiB stacks
    (`thread_stack_size`, rust/server/src/main.rs). The adapters (`acp-adapter`, Codex's) run on their process's main
    thread. Tests run at 1,000 levels on 2 MiB threads (rust/agents/tests/deep_lines.rs, rust/runs/tests'
    `claude_output`/`codex_output`, peer.rs, json_text's and ndjson's own, rust/server/tests/serve.rs).
- **A line a client can't read** (deeper than 1024 levels, not JSON) fails only the request it answers, its
  `requestId` read from the line by a scan of the outer object's keys, and that request is interrupted at the server;
  the other calls and streams on the socket read on. Effect's client fails everything in flight, as the Rust one still
  does for a line whose request can't be told. A thread's subscription that fails before anything comes is tried again
  after 1 s, doubling to 30 s, as the board's. So too a Codex or ACP agent's JSON-RPC answer that doesn't read: it
  fails the request it answers (its `id` read off the text, `huntaway_agents::json::unreadable_response_id`), where the
  TS host drops it and the request waits for ever.
- **Key order**: JavaScript puts an object's integer keys (`"0"`, `"7"`) first. What Rust reads and writes back keeps
  the order it came in; a struct with named and rest keys (`McpServerConfig`) puts integer rest keys first; a map Rust
  builds itself is written in the order it was filled.
- **Text offsets** of the thread protocol (deltas, previews) are UTF-16 code units, as in JavaScript; an offset inside
  a two-unit character is moved past it.
- **The reducer** changes a thread's state in place and says whether it changed it, where the TypeScript returns a new
  state and keeps the identity of what didn't change.

Over the websocket, the TypeScript server's NDJSON parser waits for each message's newline: a client ends every
frame with `\n`.

## The database and the data folder

`huntaway-store` opens what the TypeScript server made and makes what it would make. The rules, each with a test in
`rust/store/tests/`:

- **The same SQLite.** `rusqlite` with `bundled`, at a SQLite no older than the one Node bundles (3.54.0 under Node
  26.12 on this machine), so neither side meets a file format the other cannot read. The same pragmas on every
  connection as `platform/Db.ts`: `foreign_keys = ON`, `synchronous = NORMAL`, `journal_size_limit = 33554432`,
  WAL, a five-second busy timeout; the files 0600.
- **The same migrations, by name.** Each TypeScript file under `apps/server/migrations/` has a Rust migration of the
  same name (`2026-11-12-initial` and the rest), recorded in the same `migrations (name, applied_at)` table; a name a
  newer build recorded is left alone, as now. Until the TypeScript server is retired, **a schema change is a migration
  in both servers in one pull request**, and the schema-parity test (each side migrates an empty database; their
  `sqlite_schema` rows are compared, normalised for whitespace) fails otherwise.
- **The same rows.** Every column is written as the TypeScript writes it: times as `DateTime`'s encoding (ISO 8601,
  milliseconds, `Z`), JSON columns as `JSON.stringify` would (no spaces, keys in the schema's order), booleans as
  integers, ids in the contract's forms. A table of cases per column family is the test.
- **The same files.** `auth_token`, `hub_token`, `import.json`, `runs/<id>/{spec.json, run.json, out.jsonl,
  input.jsonl, mcp.json, mcp-run.json, codex.json, acp.json}`, the tmux socket, attachments, `speech/models/`,
  `browser/`, `plugins/<id>/plugin.db`, `app/state.json` (shared with the desktop shell; the Rust host's own release
  updates go in `app-rs/` with a `state.json` of the same shape, [06-switch.md](06-switch.md#a-host-installed-from-a-release))
  and the rest `DataDir` names:
  their serde types are in `huntaway-store::files`, field order and optional fields as the TypeScript writes them.
  JSON is compared as values, not bytes, except where a reader depends on bytes (`out.jsonl`'s offsets are the shim's).
- **One host at a time.** The Rust host takes the same guard the TypeScript one does against a second server on the
  folder, so the two are never started on one folder together.

## What is not ported

| What | Lines | Why; what instead |
| --- | ---: | --- |
| `import-legacy` (`cli/importLegacy/`) | 4,402 | It imports a `huntaway-legacy` board once, on the switch to the Effect server. A machine still on the legacy board switches with the TypeScript server first. `huntaway-rs import-legacy` says so |
| The read-only server for a rehearsal (`ReadOnlyMain.ts`) | 451 | Ported late (R9.4), because a rehearsal folder is one of the formats a host must honour. Until then the Rust host refuses a folder whose `import.json` says `rehearsal`, naming the TypeScript server |
| Running plugins in the server's process | — | A plugin is TypeScript on the server's `effect`. The Rust host runs them in a Node process of their own, the plugin host ([R7.13](#as-built-in-r713-the-plugin-host)) |
| `codex-run`'s and `acp-run`'s TypeScript | (in `agents/`) | Ported: they become subcommands of `huntaway-rs`, started under the shim as now |
