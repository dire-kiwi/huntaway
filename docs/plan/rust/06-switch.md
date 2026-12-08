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

1. Build it: `cargo build --release -p huntaway-server -p huntaway-speech-worker` in `rust/`, `cargo build --release -p
   ia-shim` at the top (and `rust/web/build.sh` for the GPUI web build; without it the host serves the React app at `/`).
2. Stop the TypeScript server (by its service, or its PID).
3. Start the same command with `HUNTAWAY_IMPL=rust HUNTAWAY_RS_BIN=<checkout>/target/release/huntaway-rs` in its
   environment. For a user systemd service, the simplest is to run `install-service` again from a shell that has them
   (`HUNTAWAY_IMPL=rust HUNTAWAY_RS_BIN=… apps/server/bin/huntaway install-service --port <port> --data-dir <folder>`):
   the unit keeps the `HUNTAWAY_*` variables it was installed with. Or add the two `Environment=` lines to the unit
   with `systemctl --user edit` and restart it.

**Back**: remove the two variables (install the service again without them, or delete the lines) and restart. The
folder is the TypeScript server's as before.

**Rebuild & restart** (Settings → Server, a hub's Update, `--update-from`) on a checkout host builds what the restarted
launcher runs, on either host: the React UI, then `rust/web/build.sh` when the checkout has `rust/web/dist` (the GPUI
build it serves at `/`; a checkout that never built it keeps serving the React app there and isn't made to need
wasm-bindgen; the TypeScript host skips it without cargo on the PATH). The Rust host then runs `cargo build -p
huntaway-server` in `rust/` and `cargo build -p ia-shim` at the top, in the profile of the `huntaway-rs` the launcher runs: `--release` when `HUNTAWAY_RS_BIN`
is `<target>/release/huntaway-rs`, the debug build when it is `<target>/debug/huntaway-rs` or unset (`<target>` is
`CARGO_TARGET_DIR`, else the checkout's `target/`). With `HUNTAWAY_RS_BIN` anywhere else it refuses to start, saying
so, before a hub's Update changes the checkout: the restart would run that binary unchanged while reporting the new
commit. The TypeScript host builds the release ia-shim as before.

## A host installed from a release

A TypeScript release (`server/` beside its `huntaway`) always runs the TypeScript server, whatever `HUNTAWAY_IMPL`
says; a Rust release (`huntaway-rs` beside it, R9.2) always runs the Rust one. So a release host switches by running
the other release's `huntaway` on the same folder.

1. Install the Rust release beside the TypeScript one: `scripts/install-release-host.sh --rust [--version <v>]
   [--data-dir <folder>] [--port <port>]` downloads the release's `huntaway-rs-server-<v>-<os>-<arch>.tar.gz`,
   checks its sha256 and that it runs, unpacks it into `<dir>/rs-<v>/` and points `<dir>/current` at it. It prints
   the `install-service` and `serve` commands, with release updates on (`HUNTAWAY_RELEASE_UPDATES`). Stop the
   TypeScript host (its agents keep running), then run the service one.
2. **Release updates** work on it as on a TypeScript host (Settings → Server → Update and Roll back, the automatic
   checks and downloads, a hub's Update from Settings → Hosts), but onto Rust releases only: the Rust host takes a
   release's `huntaway-rs-server-<v>-<os>-<arch>.tar.gz` and never its `huntaway-server-…` (the TypeScript server),
   and keeps what it downloads in `<data folder>/app-rs/`, with its own `state.json`, where the TypeScript host keeps
   its own in `app/`. A release without a Rust package for the machine isn't offered to it; a hub that runs such a
   release and pushes an Update gets "release v has no huntaway-rs-server-… , the package this host updates from".
3. At startup each server execs the release of its own kind it last updated to (`app-rs/` for the Rust host, `app/`
   for the TypeScript one) when that is newer than itself, so a Rust host never goes back to a newer TypeScript
   release the host had updated to before the switch, and the TypeScript host started again (the way back) finds its
   `app/` as it left it.
4. Each Rust release runs its own plugin host and Node: its launcher sets `HUNTAWAY_PLUGIN_HOST` and `HUNTAWAY_NODE`
   to its `plugin-host/` and `node/` whatever the environment says, the launcher doesn't pass on to what it execs a
   variable naming its own release's files, and `install-service` leaves both out of the unit
   (`scripts/package-rust-test.sh`). Before, every later release kept the first one's, which broke plugins once
   updates pruned it.

**Back**: `scripts/install-release-host.sh --version <the TypeScript version>` points `current` back at the
TypeScript release (it is kept installed), then the printed `install-service` command, or restart the unit if it runs
`current/huntaway`.

## The desktop app

The Electron app starts its bundled server (a TypeScript release) or connects to a host's URL. Connected to a Rust host,
it works as a browser does (and gets the GPUI build or, with the cookie, the React app: below). Its bundled server stays
TypeScript until the release ships `huntaway-desktop` ([02-ui.md](02-ui.md#as-built-the-desktop-app-g62)), the GPUI
desktop app, in its place: that one starts the `huntaway` beside it (a Rust release's when packaged with
`HUNTAWAY_PACKAGE_DESKTOP=1`). It has no tray, menu, badge, notifications or deep links yet, so the Electron app stays
the one shipped until it has.

## The UI: the GPUI build at `/`, React behind a cookie

Both servers serve the GPUI web build (`web/` of a release, `rust/web/dist` of a checkout, `HUNTAWAY_WEB_DIR`) at `/`,
with the page's own origin as its host (no `?server=` needed), and the React app (`ui/`, `apps/web/dist`, `--ui-dir`)
to a browser whose `huntaway_ui` cookie is `react`. G6.3 made the GPUI build the default once the GPUI pairings passed
the UI checks whole (`tests/parity/pairings.json`, HE-141). Each build's files are served whichever the cookie names,
so a page loaded before a switch keeps working, and every answer says `Vary: Cookie`.

- **Per browser**: Settings → Experiments → *Use the new UI*, in both UIs. Switched off in the GPUI one, it sets
  `huntaway_ui=react` (a year, the whole host) and reloads into the React app; switched on in the React one, it sets
  `huntaway_ui=gpui` and reloads into the GPUI one. The React app shows it only where the host has the GPUI build.
  A GPUI page that can't run (no WebGPU nor WebGL2, a failed start, a panic) offers *Use the classic board*, the same
  cookie, where the host has the React build ([02-ui.md](02-ui.md)).
- **The GPUI build's answers** carry `Content-Security-Policy: connect-src 'self' ws://<host> wss://<host>`: the page
  talks to its own host only, whatever a link's `?server=` says.
- **Per host**: `HUNTAWAY_UI=react` in the server's environment makes the React app the default for browsers with no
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
- The UI: `/` draws the GPUI board; Settings → Experiments → *Use the new UI* off gives the React app, on the GPUI one
  again.

## What is still different

- The pairing results and the failures with their reasons: [03-testing.md](03-testing.md#the-switch-r95-and-g63) and
  [04-milestones.md](04-milestones.md#r9-updates-packages-the-switch).
- A project's system prompt preview (`projects.systemPrompt`) and a folder's setup thread (`projects.setupThread`)
  are served on the Rust host since HE-141's later passes: every file of `apps/web/tests/ui` passes with the React app
  on it.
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
removed, and `HUNTAWAY_IMPL` goes from the launcher. The Rust package keeps its `huntaway-rs-server-…` name as well,
which Rust hosts update from. Before a TypeScript host can update onto the renamed package, the Rust server must
settle as current, and roll back from, a release it was exec'd as from `app/` (it settles only `app-rs/` now, so the
TypeScript launcher's next start would mark it bad). Until then, new features go into Rust only
([04-milestones.md](04-milestones.md#working-on-a-board-while-building-its-replacement)).
