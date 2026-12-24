# Huntaway on your desktop, drawn natively

`huntaway-desktop` is the desktop app as one Rust program on [Rune](https://github.com/anomalyco/rune), with no browser
in it: the board, a task with its thread, changes, files and terminals, the assistants, Settings, workflows, analytics,
the guide and learning. It sits beside the Electron app
([apps/desktop](../../../desktop)) and replaces nothing. The web app ([apps/web](../../../web)) says how it looks, what
it says and what its keys do.

![The board, here and on the web](screenshots/board.webp)

It connects to a board that runs already, as the phone app does, or finds this computer's own and starts its server when
it doesn't run, as the Electron app does.

```
src/lib.rs         the window and what runs once it is up
src/state.rs       the one State, and how calls to the board come back into it
src/shell.rs       sidebar | board | task, what stands over them, and the keys
src/sidebar.rs     profiles, projects, the search for one, "This app"
src/board.rs       the columns, the cards, and what moving one does
src/task.rs        a task over the board or beside it; thread.rs, tools.rs, requests.rs and composer.rs are its thread
src/changes.rs     a task's changes and the comments on them; code.rs its files; tree.rs the files beside either
src/interactive.rs the forms, buttons and cards an agent puts in a reply (A2UI), over the crate ../a2ui
src/terminal.rs    a task's terminal and its host's tools; vt.rs is the screen, vt_input.rs what keys and mouse send
src/automations.rs a routine or an automation: its line, its runs and the dialog it is written in, over src/form.rs
src/routines.rs    an assistant's routines; src/brief.rs, what it writes each morning
src/document.rs    a plan, an artifact or a diagram: what client/src/logic/html.rs reads of its page
src/browser.rs     a task's browser, streamed from its host; desk.rs what its agent sees on the host's desktop
src/page.rs        what the window shows, a board or an assistant, and where each profile was left
src/sidebar.rs     the sidebar; projects.rs its menus, groups and search; inbox.rs the threads there in their place
src/setup.rs       what a project shows until its folder can have worktrees; plugins.rs the pages of plugins
src/compare.rs     the tasks made from one prompt, beside each other
src/settings.rs    Settings and its tabs, in src/settings/; project.rs and add_project.rs a project's own
src/flows.rs       workflows and the canvas they are edited on (graph.rs)
src/analytics.rs   what was used and what the disk holds; usage.rs the accounts' limits in the sidebar
src/learn.rs       the subjects that are learnt, in src/learn/; gallery.rs a project's images; guide.rs the guide
src/notify.rs      the system's notifications
src/saved.rs       what is written and not sent, in a file only you can read, for the next launch
src/connect.rs     finding a board and pairing with it; keep.rs keeps its link in the system's keyring
src/local.rs       this computer's server: found, started, watched and stopped, in src/local/
src/windows.rs     more windows, the zoom and full screen; forward.rs, a port of another computer's made one of this
src/ui.rs          the building blocks; theme.rs the colours, icons.rs the icons (Lucide's, assets/LICENSE-lucide)
src/scenes.rs      the app's states on a made-up board, for pictures and tests
```

The client and every rule without drawing in it are the phone app's crate, [`crates/client`](../client): what a column
holds, where a dropped card lands (`logic/kanban.rs`), a thread's rows (`logic/timeline.rs`, `logic/rows.rs`), what a
tool call says (`logic/tools.rs`).

## Why it lives here

This crate is a member of the phone app's Cargo workspace, so the two apps have one Rune revision, one toolchain (the
nightly with Cranelift), one `Cargo.lock`, one build folder and one CI job. Rune is pre-release and takes a minute to
compile: two workspaces would each pin and build it. The folder's name, `apps/android`, is the older app's. If this one
goes on, moving the workspace to a name of its own is a rename and no more.

## Running it

From `apps/android` (Rust comes from `rust-toolchain.toml` by itself):

```sh
cargo run -p huntaway-desktop              # finds boards on this computer and its network, or takes a link
HUNTAWAY_BOARD="http://127.0.0.1:4000/?token=…" cargo run -p huntaway-desktop     # this board, this once
```

A board that is paired with is kept in the system's keyring. One given in `HUNTAWAY_BOARD` isn't: use that for a test
server, whose address and token `scripts/test-server.sh --seed --demo --fake-claude` prints. One that
can't be read, or is empty, is said on the connect screen: the app never opens the kept board instead.

### This computer's board

"Use this computer's board" on the connect screen is remembered: the app then finds the server at each launch or starts
it, with what the Electron app starts it with. Both read `desktop.json` in `~/.config/huntaway-effect` (`port`,
`dataDir`, `host`, `serverBin`, `serverUrl` and `token`, `skipDbBackup`), and `HUNTAWAY_PORT` and `HUNTAWAY_DATA_DIR` go
before it. The server is, in turn, `HUNTAWAY_SERVER_BIN`; an update in the data folder or the one the app was packed
with; and that of the checkout the app was built in.

**Without those it is the real board, on port 7879 and in `~/.local/share/huntaway-effect`.** To try it, set
`HUNTAWAY_DESKTOP_DIR`, `HUNTAWAY_DATA_DIR` and `HUNTAWAY_PORT` to others.

A server that something else started (its systemd service, a terminal) is used and left alone. When it stops answering,
the app waits for it and offers to start one ("Start a server" in the sidebar), rather than putting one beside it on the
same database: it may only be restarting. One that the app started itself is started again when it ends.

The server outlives the window that started it and stops with the last one that uses it. Agents go on without it.
`native-server.log` beside `desktop.json` has what it said, its token too, so only you can read it.

### Packing it

`scripts/desktop.sh` builds it optimised and makes a tarball of the program, its icon and its menu entry, with a server
of [scripts/package-server.sh](../../../../scripts/package-server.sh) inside when `--server` names one. It isn't part
of a release yet, and doesn't update itself: the server it carries does, as with the Electron app.

On Linux it needs a GPU driver for Vulkan and, to build, nothing but Rust and a C compiler.

## Its keys

The web board's, for what is here: `c` New task, `/` search tasks, `g` or Ctrl+K go to a project, `p` and `P` the next
and the last profile, `1`–`9` answer the question that waits, Escape closes what is open. In the composer, Enter sends,
Shift+Enter starts a line, Alt+Enter queues, and Shift+Tab changes the permission mode.

Ctrl+Shift+N opens a window, Ctrl+`=`, Ctrl+`-` and Ctrl+0 change the size of everything, and F11 fills the screen.

In Changes, `j` and `k` go from file to file, `t` finds one, `n` comments on the picked lines, `|` puts the diff side by
side, and Escape goes back to all the files. After a click in the diff the arrow keys move a line at a time, and Enter
comments on it. In Code, `t` finds a file, Alt+← goes back, and Escape closes the panel at the right.

A terminal that was clicked takes every key, Escape too. Ctrl+C copies while something is selected in it, Ctrl+V and
Shift+Insert paste, and Shift+Page Up and Page Down scroll it. Hold Shift to select in a program that has the mouse.

## Checking it

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
- The scenes, drawn without a window or a server. They need the `tooling` feature: Rune leaves its headless half out of
  a build without it, so the app refuses the flags rather than open a window.

  ```sh
  cargo run -p huntaway-desktop --features tooling -- --list-scenes
  cargo run -p huntaway-desktop --features tooling -- --scene task --snap $TMPDIR/task.png --size 1440x900
  ```

- Against a real server with the fake agent: `a_real_board_is_used_and_forgotten` in `src/tests.rs` says how. It pairs,
  watches a change made elsewhere arrive, moves a card, sends a message, and answers a permission, a question and a plan. `a_real_shell_…`
  in `src/tests/panes.rs` opens a task's terminal and its browser; it signs in with the board's token, as a paired
  device may use neither.

- `this_computers_server_is_started_and_stopped`, also in `src/tests.rs`, starts the checkout's server in a folder and on
  a port of its own.

`screenshots/` has the same test board in this app and the web app: the board, a thread, and each kind of request.

## What differs from the web app

The triage view, a placeholder on the web, isn't here. Of what is:

- The Electron app opens this computer's board by itself. This one asks the first time, for it can use another's.
- Each window is a process. The first of those on a board shows its notifications, and what is written in a window and
  not sent stays in that window, until a later launch has it.
- It has a light look. The web app is dark only. "This app" at the foot of the sidebar picks it.
- Search lists what it finds in a menu under its field.
- The lasso is drawn with Ctrl and the left button, from beside the cards: Rune says nothing of a drag of the right
  one, which the web's uses. A stack's card is dragged by its tasks, not by the notes on
  what it is stacked on.
- A list to pick a task or an account from is searched as it opens, where the web has the browser's own.
- An error of a task's Details that belongs to no field is in one bar at the top.
- New task's list of what completes a word is under what is written, not at the caret. A task that a closed dialog's host
  refused is what the dialog opens with next.
- Rune draws no HTML: a page an agent drew opens in the system's browser, in the sandbox that the web board has it in,
  and a mail written in HTML is shown as text.
- In an interactive reply, a picture, a film or a sound on the web is a link, as it is there; one that comes in the reply
  itself is drawn when it is a picture, and is a link that does nothing otherwise. A date is written
  (`2026-11-20T09:30`), not picked. The dialog a card opens has a title and a button that closes it.
- A plan is drawn from the parts that plans are made of, its diagrams with Rune's own Mermaid. Of an artifact, and of a
  plan that is a page of its own, the text is shown, with a button that opens it in the browser. A question of a plan is
  read there and answered in the thread. A link to a document of the board opens in the browser.
- Of a plugin's page and its part of a task's Details the text is shown; a button opens the page in the browser. What a
  plugin tells its pages meanwhile is there when they are asked for again, each half minute.
- A project whose folder isn't ready for worktrees shows its setup thread with its tabs, where the web has the thread
  alone.
- An assistant's brief is its text, with a button that opens the page in the browser.
- The times of a routine are in one field, between commas, and the days of a brief are ones of a menu.
- Rune draws 17 kinds of Mermaid diagrams: one it doesn't know is shown as it is written.
- Moving a task with unmerged work to Done asks first, as on the web, but the host says so a moment later, so it waits
  while you type, have a text field's menu open, hold a mouse button or have a task open over the board. Its Cancel has
  the focus. A task that was moved or deleted meanwhile isn't asked about.
- A review is marked read once its task is open in the window that has the focus; the web asks only that it can be seen.
- What a refused change of a task says is under the open task's header.
- The composer's lists of commands and of projects and tasks are over its field, not at the caret.
- Beside each other, compared tasks each scroll by themselves, under what is said of them.
- A terminal's cursor blinks only while it has the keyboard. The tools that are open are forgotten when the app quits,
  and their host ends them a while later.
- A task's browser is always streamed from its host. In the Electron app it is a pane of the app's own when the task is
  on this computer.
- Back in the Code tab also goes to the README that a folder opened with.
- A picture or a file is saved with the system's dialog, where the web downloads it.
