# 6. The switch: a machine from the TypeScript host to the Rust host, and back

R9.5 and G6.3. **The switch is the user's own step, on each machine; nothing in this repository makes it.** The Rust
host opens the TypeScript host's data folder as it is (the same `board.db`, migrations, run folders, tokens and
identity: [README.md](README.md#decisions)), so a machine switches by stopping one server and starting the other on
the same folder, and switches back the same way. No importer runs and nothing is converted. Agents run under `ia-shim`
either way and outlive the server, so a run that is going on when the servers change is picked up by the other one
(`tests/parity/runs-swap.sh`, [03-testing.md](03-testing.md#folder)).

The UI is a separate switch: both servers serve the GPUI web build at `/` and the React app behind a cookie (below).

## Before

- Stop nothing yet. Note the server's port, data folder and how it is started (`systemctl --user cat huntaway…`, the
  desktop app, a shell).
- Optional, recommended: a rehearsal on a copy. `scripts/test-server.sh --rust --from=<data folder> --no-agents`
  starts the Rust host on a copy of the folder on a free port (with no agents: nothing runs on the copy); open it,
  look around, stop it with `scripts/test-server.sh stop <its data dir>`. Never point `--from` at a folder whose server
  you mean to keep running and then write to the copy's repositories: the worktrees are shared paths.
- The machine's Node stays: the Rust host still runs the TypeScript plugins (the docs plugin) in its plugin host on
  Node 24 (`plugin-host/` and `node/` in a Rust release; a checkout's `apps/plugin-host`).

## A host run from a checkout (`apps/server/bin/huntaway`)

The launcher runs the Rust server in node's place when `HUNTAWAY_IMPL=rust` is in its environment (R9.1): every
subcommand, the hooks agents run, restarts (exit 75) and Rebuild & restart alike. It runs `$HUNTAWAY_RS_BIN`, else
`target/debug/huntaway-rs` of the checkout.

1. Build it: `cargo build --release -p huntaway-server -p ia-shim -p huntaway-speech-worker` (and
   `rust/web/build.sh` for the GPUI web build; without it the host serves the React app at `/`).
2. Stop the TypeScript server (by its service, or its PID).
3. Start the same command with `HUNTAWAY_IMPL=rust HUNTAWAY_RS_BIN=<checkout>/target/release/huntaway-rs` in its
   environment. For a user systemd service, the simplest is to run `install-service` again from a shell that has them
   (`HUNTAWAY_IMPL=rust HUNTAWAY_RS_BIN=… apps/server/bin/huntaway install-service --port <port> --data-dir <folder>`):
   the unit keeps the `HUNTAWAY_*` variables it was installed with. Or add the two `Environment=` lines to the unit
   with `systemctl --user edit` and restart it.

**Back**: remove the two variables (install the service again without them, or delete the lines) and restart. The
folder is the TypeScript server's as before.

## A host installed from a release

A TypeScript release (`server/` beside its `huntaway`) always runs the TypeScript server, whatever `HUNTAWAY_IMPL`
says; a Rust release (`huntaway-rs` beside it, R9.2) always runs the Rust one. So a release host switches by running
the other release's `huntaway` on the same folder.

1. Install the Rust release beside the TypeScript one: `scripts/install-release-host.sh --rust [--version <v>]
   [--data-dir <folder>] [--port <port>]` downloads the release's `huntaway-rs-server-<v>-<os>-<arch>.tar.gz`,
   checks its sha256 and that it runs, unpacks it into `<dir>/rs-<v>/` and points `<dir>/current` at it. It prints
   the `install-service` and `serve` commands. Stop the TypeScript host (its agents keep running), then run the
   service one.
2. **Release updates stay off on it** (the printed commands leave out `HUNTAWAY_RELEASE_UPDATES`): a release's
   `huntaway-server-…` tarball is still the TypeScript server, and an Update would take the host back to it. That
   changes when a release publishes the Rust package under the `huntaway-server` name (the last step below).
3. At startup a server execs the release it last updated to (`<data folder>/app/`) when that is newer than itself.
   Install a Rust release at least as new as the newest TypeScript release the host has updated to.

**Back**: `scripts/install-release-host.sh --version <the TypeScript version>` points `current` back at the
TypeScript release (it is kept installed), then the printed `install-service` command, or restart the unit if it runs
`current/huntaway`.

## The desktop app

The Electron app starts its bundled server (a TypeScript release) or connects to a host's URL. Connected to a Rust
host, it works as a browser does (and gets the GPUI build, below). Its bundled server stays TypeScript until the
release ships `huntaway-desktop` ([02-ui.md](02-ui.md#as-built-the-desktop-app-g62)), the GPUI desktop app, in its
place: that one starts the `huntaway` beside it (a Rust release's when packaged with `HUNTAWAY_PACKAGE_DESKTOP=1`).
It has no tray, menu, badge, notifications or deep links yet, so the Electron app stays the one shipped until it has.

## The UI: React at `/` until the GPUI UI is done, the GPUI build behind a cookie

Both servers serve the React app (`ui/`, `apps/web/dist`, `--ui-dir`) at `/`, and the GPUI web build (`web/` of a
release, `rust/web/dist` of a checkout, `HUNTAWAY_WEB_DIR`) to a browser whose `huntaway_ui` cookie is `gpui`, with
the page's own origin as its host (no `?server=` needed). The plan's G6.3 makes the GPUI build the default; that waits
for its "done when" (the GPUI+Rust pairing passing the UI checks whole, `tests/parity/pairings.json`), because the
default is what every host's board shows once it updates. Flipping it is the one-line `default_from` /
`defaultUi` change in rust/server/src/ui.rs and apps/server/src/http/routes.ts. Each build's files are served whichever the cookie
names, so a page loaded before a switch keeps working, and every answer says `Vary: Cookie`.

- **Per browser**: Settings → Experiments → *Use the new UI*, in both UIs. Switched off in the GPUI one, it sets
  `huntaway_ui=react` (a year, the whole host) and reloads into the React app; switched on in the React one, it sets
  `huntaway_ui=gpui` and reloads into the GPUI one. The React app shows it only where the host has the GPUI build.
- **Per host**: `HUNTAWAY_UI=gpui` in the server's environment makes the GPUI build the default for browsers with no
  cookie (a cookie still picks). `install-service` keeps it in the unit.
- A host with no GPUI build (a release packaged with `HUNTAWAY_PACKAGE_WEB=0`, a checkout that never ran
  `rust/web/build.sh`) serves the React app at `/`, and one with no React build the GPUI one.
- Cookies are per host name, not per port: on `127.0.0.1` the choice holds for every Huntaway on the machine.
- Tests: `scripts/test-server.sh --ui react|gpui` sets `HUNTAWAY_UI` for a test server; `scripts/ui-check.mjs`
  (and so `apps/web/tests/ui` and `ui-compare`'s React page) sets `huntaway_ui=react` unless given `--ui gpui`.

The React build is kept for one release as the way back, then removed with the TypeScript server
([04-milestones.md](04-milestones.md#g6-the-ui-switch)).

## What to check after

- `curl -s http://127.0.0.1:<port>/api/health`: the same `host_id`, and the `version` and `commit` of the build you
  started; Settings → Server shows what runs.
- The board: the same profiles, projects, tasks and their threads; a task's Changes and Code tabs; a terminal.
- A run: start a task (or send to one) and see its turn finish, its thread grow and its card move; a run that was going
  across the switch finishes and is recorded once.
- Linked hosts: a hub's Settings → Hosts shows the host up; the phone app's Tasks tab loads (a paired phone stays
  paired: `Devices` is the same table).
- The server's log (`<data folder>/server.log`, or `journalctl --user -u <unit>`) has no `ERROR` lines after startup.
- The UI: `/` draws the GPUI board; Settings → Experiments → *Use the new UI* off gives the React app, on gives the
  GPUI one again.

## What is still different

- The pairing results and the failures with their reasons: [03-testing.md](03-testing.md#the-switch-r95-and-g63) and
  [04-milestones.md](04-milestones.md#r9-updates-packages-the-switch).
- A project's system prompt preview (`projects.systemPrompt`) isn't ported: the React app on the Rust host shows it
  unavailable (the only one of `apps/web/tests/ui`'s 120 files that fails on the Rust host). A folder's setup thread
  (`projects.setupThread`) is (HE-141).
- The wire's `known` cases and what the Rust host answers `Unavailable`: [03-testing.md](03-testing.md#wire)
  (`node scripts/wire-diff.mjs --fail-missing` prints them).
- The command line: `import-legacy`, `--wizard` and `--completions`' scripts aren't ported (R9.3,
  [04-milestones.md](04-milestones.md#r9-updates-packages-the-switch)).
- Rehearsal folders: reads the Rust host doesn't serve yet (`board.previewStatus`, `projects.systemPrompt`,
  `workflows.*` on a read-only server, R9.4).
- The GPUI page: what a canvas page loses (find in page, the browser's own text selection and accessibility tree,
  extensions): [02-ui.md](02-ui.md#what-a-canvas-page-loses); each screen's measured difference from the React page:
  [03-testing.md](03-testing.md#screens).
- The desktop app: above.
- The open questions and risks: [05-risks-and-open.md](05-risks-and-open.md).

## The last step: one release later

When every machine has switched and stayed: the release workflow names the Rust package `huntaway-server-…` (so
release updates and the desktop app's server go to it), the TypeScript server, `apps/web` and the cookie switch are
removed, and `HUNTAWAY_IMPL` goes from the launcher. Until then, new features go into Rust only
([04-milestones.md](04-milestones.md#working-on-a-board-while-building-its-replacement)).
