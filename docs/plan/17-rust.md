# Rust: the desktop app, and the server again

HE-179. The board's owner asked for a desktop app drawn by Rune at feature parity with the one there is, and then for the
server to be written again in Rust. Both stand beside what they are to replace: `apps/web` and `apps/desktop` are
unchanged, and `apps/server` goes on being the server until the Rust one passes the same tests.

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

**Until every area below is there, it is for test servers only.** Give it a data folder of its own: never a board's.

### Decisions

- **The contract stays in TypeScript.** `packages/contracts` is the one definition of what goes over the wire.
  `node rust/server/contract.mjs` writes from it the Rust types, the table of methods (each with its scope and the shapes of
  what it takes and gives) and the migrations' SQL. CI fails when they are out of date (`--check`). A payload is checked
  against its shape before it reaches the code, as `effect/rpc` does.
- **So do the prompts.** What agents are told is the code of `apps/server/src/prompts`. `node rust/server/prompts.mjs`
  writes it again in Rust, one module for each file, with a few hundred examples of what each says to test it by; CI fails
  when they are out of date. `memory.ts` and `pullRequests.ts` are left for writing by hand, with their areas.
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
- **A method that isn't there yet** is answered as one an older host doesn't know, and the clients say that it needs an update.

Known to differ: websockets aren't compressed (tungstenite has no permessage-deflate), a payload that doesn't fit is
described in other words, and a field that may be left out is left out where the old server sent `null`.

### What is there

| Area | In `rust/server/src` | State |
| --- | --- | --- |
| Config, data folder, identity, migrations and their backup | `platform` | done |
| RPC over websocket and HTTP, sessions, the UI's files | `rpc`, `http` | done, but for calls passed on by other hosts |
| `board.watch`: snapshots, replay, compact, deltas | `board.rs` | done |
| Host settings, folders, devices | `settings`, `hosts/devices.rs` | done |
| Profiles, agent configs, Asana | `profiles`, `asana.rs` | done, but for config archives and models |
| Projects | `projects` | done, but for moving a repository, cloning and GitHub |
| Tasks, sets, pens, references, their temp folders | `tasks` | done |
| `huntaway serve`, `token`, `rpc` | `cli`, `serve.rs` | done |
| Threads: their events, requests, watching and paging | `threads` | done |
| Claude Code's output, read into a thread | `agents/claude` | done |
| Prompts: the texts, and each thread's system prompt | `prompts`, `agents/prompt` | done, but for the assistant's memory |
| Skills and MCP servers, usage limits, the context meter, token counts | `agents`, `profiles` | done |
| Titles, a stack's too | `agents` | done, for Claude Code |
| Permissions, questions, approval rules | `permissions`, `agents` | done |
| Runs: starting, steering, queueing, compacting, ending them; taking them up after a restart | `runs` | done, for Claude Code |
| The reactor: what each change sets off | `reactor.rs` | done for the areas that are here |
| Codex, ACP, the board's tools | | to come |
| Git: worktrees, changes, checkpoints, reviews, merges, GitHub | `git` | to come |
| Hosts, workflows, automations, the assistant, learning, the rest | | to come |

### Checking it

```sh
cargo test -p huntaway-server
cargo build -p huntaway-server
HUNTAWAY_TEST_BIN=$PWD/target/debug/huntaway scripts/test-server.sh --seed --no-agents > $TMPDIR/server-env
```

The areas are compared by making the same calls to both servers and reading the answers side by side, ids and times aside;
the whole-server tests (`pnpm test:e2e`) come next, run against `target/debug/huntaway`.
