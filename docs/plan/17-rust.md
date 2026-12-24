# Rust: the desktop app, and the server again

HE-179. The board's owner asked for a desktop app drawn by Rune at feature parity with the one there is, and then for the
server to be written again in Rust. Both stand beside what they are to replace: `apps/web` and `apps/desktop` are
unchanged, and `apps/server` goes on being the server until its owner moves a board to the Rust one, which passes the same tests.

## The desktop app

`apps/android/crates/desktop`, drawn by Rune and built with Cranelift ([its README](../../apps/android/crates/desktop/README.md)).

It is held to parity in three ways:

- **By the calls.** Of the 247 methods `huntaway rpc --list` names, the web app calls five that the Rust one doesn't, each
  for a reason: `browser.pane` and `browser.status` (Electron's embedded web view: the Rust app streams the browser instead),
  `git.diff` (the web's cache of single files: the Rust app has the whole diff), `hub.push.subscribe` (web push: the app
  shows notifications itself), and `plugins.call` (a plugin's own pages, which open in the browser).
- **By the components.** Each of `apps/web/src`'s screens and dialogs, gone through one by one.
- **By the [inventory](inventory/README.md)** of the shell: windows, the tray, links, the keyring, this computer's server,
  updates, notifications, recording and reading aloud.

Left out, knowing it: plugins' pages inside the window, the web's Triage page (a stub there), the window controls overlay,
the menus only macOS has, a badge on the dock (Linux has none), and cutting workflow lines by dragging with the right button.

## The server

`rust/server`: the crate `huntaway-server`, whose program is `huntaway`, a member of the workspace at the top beside
`rust/shim`. It takes the same flags and variables, has the same data folder and database, and speaks the same RPC, so the
clients, `scripts/test-server.sh` and the whole-server tests don't know which server they have.

**Every area is there, and it is for test servers only** until its owner chooses to move a board to it. Either server can
open a data folder the other made, but not both at once: give a trial of it a copy, or a folder of its own.

### Decisions

- **The contract stays in TypeScript.** `packages/contracts` is the one definition of what goes over the wire.
  `node rust/server/contract.mjs` writes from it the Rust types, the table of methods (each with its scope and the shapes of
  what it takes and gives) and the migrations' SQL. CI fails when they are out of date (`--check`). A payload is checked
  against its shape before it reaches the code, as `effect/rpc` does.
- **So do the prompts.** What agents are told is the code of `apps/server/src/prompts`. `node rust/server/prompts.mjs`
  writes it again in Rust, one module for each file, with a few hundred examples of what each says to test it by; CI fails
  when they are out of date. `memory.ts` and `pullRequests.ts` are written by hand.
- **And the tools' descriptions.** `node rust/server/tools.mjs` writes the names, descriptions and argument shapes of every
  tool agents are given (`src/mcp/tools.json`) and the page HTML previews are shown in, with the same check in CI.
- **JSON keeps its order.** An object with any fields (a tool's input, say) is a map in the order it came, as in
  JavaScript: an edited input goes back to the agent as it was shown.
- **The same database, the same migrations.** Either server can open a data folder the other made.
- **One connection, short work.** A call to SQLite is microseconds here, so it is made where it is wanted, under a lock that
  is never held across an `await`. `app.tx(|t| …)` is one transaction; what it says with `t.emit` (events for the board) and
  `t.change` (for the reactor) goes out once it is committed, in the order of the commits. Starting one inside another panics.
- **Areas are modules of functions** on `App`, one shared struct, in place of the services and layers of
  [06-server.md](06-server.md). The five patterns of [01-architecture.md](01-architecture.md) stay: decide (a pure function
  from a task, a patch and facts), commit, publish, reconcile.
- **A changed task is an `Edit`**: the task with some fields set, and which. That a field was given matters even when it is
  what it was (a status given again keeps its date), and only those are written.
- **Locks are by kind and id**, always taken in the order `platform::lock::Lock` lists them.
- **Errors are the contract's**, plus `Defect` for this server's own faults, which clients see as text.
- **What a message is made of is shared with the Rust apps.** A2UI is read by `apps/android/crates/a2ui`, the same crate.
- **Adapters are the program itself.** Codex and ACP agents, the hooks and the ssh side of a host run as `huntaway <word>`,
  under `ia-shim` where they ran under it before.
- **Plugins stay in TypeScript**, in a Node process beside the server ([15-plugins.md](15-plugins.md#with-the-rust-server)).
- **Speech** runs in a worker process that loads transcribe.cpp's library when it is wanted, and never links it.
- **Terminals** are the system's own PTYs, and Chrome, Cua Driver and Docker are spoken to directly, with no Node package.
- **A restart** (an update, or one asked for) replaces the program in place, with the same process id. There is no launcher
  watching it: a server that crashes is started again by systemd where `install-service` set that up, and not otherwise.
- **An update from source** builds with cargo. Releases still package `apps/server` (`scripts/package-server.sh`), so an
  update from a release goes back to that server: packaging the Rust one comes with the choice to move to it.
- **Nothing is allowed to be unused**, but for the contract's own types: a function nothing calls is an area not connected.

### What differs

- Websockets aren't compressed: tungstenite has no permessage-deflate.
- A payload that doesn't fit is refused in other words, and a field that may be left out is left out where `null` was sent.
- One automation that fails doesn't hold up the others of the same minute.
- An agent's process that a signal ended is shown with 128 and the signal's number.
- The server's own lag is how late a 50 ms timer runs, not Node's event loop delay, and there is no JavaScript heap to report.
- A speech model is checked against its checksum as it downloads, rather than after.
- Chrome isn't let update its own components, and input is sent to it without waiting for each answer.
- Deleting a Space deletes the records of what was teleported to it.
- A link between hosts is made anew after six days, before what let it in runs out.
- `HUNTAWAY_DEBUG=1` has the log say more.

### What is there

| Area | In `rust/server/src` |
| --- | --- |
| Config, data folder, identity, migrations and their backup, the database, locks, processes | `platform` |
| RPC over websocket and HTTP, sessions, the UI's files, relays | `rpc`, `http` |
| `board.watch`: snapshots, replay, compact, deltas | `board.rs` |
| Host settings, folders | `settings` |
| Profiles, agent configs, sign-ins, config archives; Asana | `profiles`, `asana.rs` |
| Projects; tasks, sets, pens, stacks, references and their temp folders | `projects`, `tasks` |
| Threads: their events, requests, watching and paging | `threads` |
| Claude Code, Codex and ACP agents, their models, usage and titles; skills and tools | `agents` |
| Prompts: the texts, and each thread's system prompt | `prompts`, `agents/prompt` |
| Permissions, questions, approval rules | `permissions`, `agents` |
| Runs: starting, steering, queueing, compacting, ending them; taking them up after a restart | `runs` |
| Git: worktrees, changes, checkpoints; reviews; the merge queue; GitHub | `git`, `review`, `merge`, `github` |
| The board's MCP servers, and calls that outlive a connection | `mcp` |
| Workflows, automations, webhooks | `workflows`, `automations` |
| The assistant and its memory, briefs, suggestions; learning | `assistant`, `learning` |
| Documents, images, attachments, plugins | `docs`, `images`, `plugins` |
| Terminals, language servers, a task's dev servers | `terminal`, `lsp`, `servers` |
| The browser, HTML tools, desktop control, Spaces, teleport | `browser`, `desktop`, `spaces` |
| Push, speech, analytics, telemetry, updates | `push`, `speech`, `analytics`, `telemetry`, `update` |
| Hosts, the links between them, devices, settings sync | `hosts` |
| What each change sets off | `reactor.rs` |
| `huntaway serve`, `token`, `rpc`, `install-service`, `ssh-host`, the hooks; `--demo` | `cli`, `serve.rs`, `demo` |

### Checking it

```sh
cargo test -p huntaway-server
cargo build -p huntaway-server
HUNTAWAY_TEST_BIN=$PWD/target/debug/huntaway pnpm test:e2e
HUNTAWAY_TEST_BIN=$PWD/target/debug/huntaway pnpm test:ui
HUNTAWAY_TEST_BIN=$PWD/target/debug/huntaway scripts/test-server.sh --seed --no-agents > $TMPDIR/server-env
```

The whole-server tests and the web client's browser checks don't know which server they have; CI runs the first against
both. Only the tests of the Node launcher and of building a release package are `apps/server`'s own.

Not tried by any test, for want of the thing itself: a real Docker daemon, Cua Driver and keyring, a push service and
ClickHouse, Codex and Antigravity making images, macOS, and an update from a published release.
