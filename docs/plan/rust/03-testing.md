# 3. Testing: how the port is held to the TypeScript

The TypeScript server and the React app are the reference, and both keep running until the end of the port. So
unlike the Effect port, which had no old API to compare with ([10-testing.md](../10-testing.md)), this one compares
answers, files and pixels with the reference directly.

## The tiers

| Tier | Where | Runs | Checks |
| --- | --- | --- | --- |
| Wire | `scripts/wire-diff.mjs`, scenarios in `tests/wire/` | Node, against two test servers | The same requests to the TypeScript and the Rust server give the same answers and events |
| Protocol fixtures | `rust/protocol/tests/` | `cargo test` | Every message recorded from the TypeScript server decodes, and encodes back to the same JSON value |
| Schema | `rust/store/tests/schema.rs` | `cargo test` (runs the TypeScript migrations with Node) | Both sides' migrations make the same `sqlite_schema` |
| Folder | `tests/folder/`, `scripts/folder-swap.sh` | Node and both servers | A folder one server wrote is read the same by the other, both ways, a running agent included |
| Ported cases | beside each module, `#[cfg(test)]`, and `rust/<crate>/tests/` | `cargo test`, `tokio::time::pause()` | The cases of the TypeScript tests the module replaces (64,925 lines of server tests) |
| Recorded sessions | `packages/testing/fixtures/threads/` | `cargo test` | The 42 recorded Claude and Codex sessions produce the same items through the Rust translators |
| Prompts | `rust/prompts/tests/` | `cargo test`, fixtures from Node | Every prompt, filled with the same inputs, is the same text, byte for byte |
| Whole server | `apps/server/tests/e2e/` (25 test files), unchanged | Vitest, with `HUNTAWAY_IMPL=rust`, which has `bin/huntaway` exec `huntaway-rs` in place of Node | The TypeScript e2e suite passes against the Rust host, through the launcher |
| Whole app | `apps/web/tests/ui/` (125 files) | Playwright, four pairings (below) | Behaviour, found by text and role |
| Screens | `scripts/ui-compare.mjs`, `tests/compare/screens.json` | Playwright, one server, two pages | The GPUI page looks like the React page: mismatch under each screen's threshold, boxes in place |
| Shim | `rust/shim/tests/` | `cargo test` | As now |

The rules of [10-testing.md](../10-testing.md#tiers) hold for the Rust tests too: no sleeps, no polling loops, no
wall-clock assertions in the unit and service tiers; wait for what the code produces (a `oneshot`, an event, the end
of a task) and move time with tokio's paused clock; a dependency is replaced through its trait, never by an
environment variable read by the code under test.

## Wire

A scenario is a list of RPC calls with captures (`$task = tasks.create {…}`, then `tasks.get {id: $task.id}`) and
subscriptions (`board.watch`, its first events). `wire-diff.mjs` copies one seeded data folder twice (made by the
TypeScript server's `--seed` or `--demo`, so both start from the same rows), starts a TypeScript and a Rust test server
on the copies, runs the scenario on both, and compares each answer as JSON after normalising what may differ: ids
either side made (replaced by placeholders in order of appearance), times, tokens, boot ids. Sequence numbers are
compared. A difference prints the call, both answers and the path of the first difference, and fails.

Every RPC group gets at least one scenario in the task that ports it, covering its errors as well as its answers:
an `Unauthorized`, a `Forbidden` for a missing scope, a `NotFound`, an `Invalid`. `wire-diff.mjs --record` also saves
the TypeScript side's messages as NDJSON under `rust/protocol/tests/fixtures/`, which the protocol crate decodes and
encodes back without Node.

A method the Rust host does not serve yet answers the contract's `Unavailable` with `what: "<method> on the Rust
host"`, so the React app shows its own "not yet" state rather than failing, and a scenario that reaches one fails by
name.

## Folder

The folder is the format that matters most, because no importer stands between the two servers. `folder-swap.sh`:

1. Starts the TypeScript server on a fresh folder with the fake agent, runs a scenario that writes every family of
   rows (profiles, projects, tasks with stacks and dependencies, threads, runs, reviews, workflows, automations,
   documents, attachments, learning, links), and saves every read: `board.watch`'s snapshot, each thread's pages, each
   settings read.
2. Stops it, starts the Rust server on the same folder, makes the same reads, and compares.
3. The reverse: the Rust server writes, the TypeScript reads.
4. **A run across the switch**: a run started by one server under `ia-shim` (the fake agent waiting on a marker),
   the server stopped, the other started; it re-attaches from the saved offset and applies the run's end. This is
   the TypeScript's restart test with two servers.

The schema tier and the column cases of [01-crates.md](01-crates.md#the-database-and-the-data-folder) catch most
differences sooner; this tier is what says the two hosts are one.

## Ported cases

A task that ports an area lists the TypeScript test files it covers (`tasks/decide.test.ts`,
`runs/queue.test.ts`, …) and ports their cases onto the Rust services; a dropped case is named in the pull request
with its reason. Tables of cases for pure functions (`decide`, `decideFinish`, `merge/decide`, `workflows/graph`, the
translators) are written as tables in Rust too. `huntaway-testing` gives what `@huntaway/testing` gives: a `TestBoard`
of the whole server's services on an in-memory database and a temp folder, builders, a git repository with a bare
remote, a fake agent for service tests, and the fake GitHub's state.

## The UI checks on the GPUI page

The 125 files of `apps/web/tests/ui` find things by visible text and role and act through Playwright. On the GPUI page
they act through the accessibility mirror ([02-ui.md](02-ui.md#the-gaps-and-how-each-is-closed)): a mirror node has
the role, name, placeholder and title of its element, its box is the element's box, and pointer events on it reach
the canvas at the same point, so a click passes Playwright's actionability checks and lands where a user's would.
`ui-check.mjs` gets `--ui gpui`, which waits for the mirror's first frame after each navigation. A test that reads the
DOM of a React component (a class name, a style) is rewritten to read what is shown; that is the test's change, named
in the pull request.

The four pairings, each a CI job:

| UI | Server | What it shows |
| --- | --- | --- |
| React | TypeScript | Today's suite |
| React | Rust | The Rust host behaves as the TypeScript host does, for everything the UI does |
| GPUI | TypeScript | The GPUI UI behaves as the React UI does |
| GPUI | Rust | The end state. **The port is done when this pairing passes the whole suite** |

A file joins a pairing's job when the task that ports its area makes it pass there; the job runs the files listed in
`tests/pairings.json` for it, so nothing that passed can fail unnoticed.

## Screens

`scripts/ui-compare.mjs` opens the React page and the GPUI page on **one** test server, so both draw the same rows.
The server serves both builds at `/`: a test server started with `--ui-dir` and `--ui-dir-alt` serves the alternative
build to a page whose `huntaway_ui` cookie names it (a test-only switch in both servers, R0.5), so routes and
storage are the same on both pages. For each screen it:

1. Opens both pages at the screen's viewport with the same clock (`page.clock.install`, which the wasm's
   `Date.now` and `performance.now` follow too), `prefers-reduced-motion`, the caret hidden.
2. Runs the screen's steps (the `ui-check.mjs` step language: `goto`, `click`, `type`, `wait`…) on each.
3. Waits until both are still (no frame drawn for 500 ms on the GPUI page, no layout shift on the React page), and
   takes a screenshot of each.
4. Compares: **mismatch** is the share of pixels that differ by more than `pixelmatch`'s threshold 0.1, anti-aliased
   pixels not counted; **layout** is the largest distance between the boxes of elements matched by role and name (the
   DOM's on the React page, the mirror's on the GPUI page).
5. Writes `<out>/<screen>/{react.png, gpui.png, diff.png}` and a table of every screen's mismatch, layout distance
   and threshold, and fails on any screen over either threshold.

`tests/compare/screens.json` lists the screens: a name, the route, the steps, the viewport, the seed (`--seed`,
`--demo`, or a scenario run first), the thresholds, and masked regions (a stream's frame, which is a live image).
Viewports: 1900×1000 (`ui-check.mjs`'s default, where the Done column fits), 1280×800, and 390×844 with touch (the
phone layout).

### Thresholds

Two text rasterisers never agree pixel for pixel: Chromium draws glyphs with Skia and FreeType, `gpui_wgpu` with
cosmic-text and swash into an atlas. With the same fonts, the same sizes and the same layout, the difference is on
glyph edges, which is where anti-aliased pixels are, and `pixelmatch` leaves those out. So the proposal is a pixel
threshold that a layout or colour mistake exceeds and glyph edges do not, and a layout threshold that is near exact:

| Screen kind | Examples | Mismatch | Layout |
| --- | --- | ---: | ---: |
| Chrome and forms | the sidebar, settings tabs, modals, the token screen | 1.5 % | 2 px |
| The board | columns and cards, stacks, pens, the graph view | 2 % | 2 px |
| Text | the thread, Markdown, documents' outlines, the guide | 3 % | 3 px |
| Code | diffs, the Code tab, the editor, the terminal | 4 % | 2 px |
| Charts | analytics, token stats, disk usage | 3 % | 3 px |

R0.5 calibrates these on two static screens before any is relied on: each threshold is set at what the first passing
comparison measured plus half again, and from then on **a screen's threshold only goes down**. A task that cannot meet
one says why in its pull request and lists it in [05-risks-and-open.md](05-risks-and-open.md).

## Tools for agents

| Tool | Change |
| --- | --- |
| `scripts/test-server.sh` | `--rust` starts `huntaway-rs` (built with Cranelift) in place of the TypeScript server, with the same flags, data folder and printed variables; `--ui react\|gpui` chooses the build at `/` (`gpui` builds `huntaway-web` with the `web-dev` profile); `--ui-alt` serves the other for `ui-compare.mjs`. `restart` and `stop` as now |
| `huntaway rpc` | Unchanged: it speaks the protocol, so it works against either server. `huntaway-rs rpc` is the same command in Rust (R9.3) |
| `scripts/ui-check.mjs` | `--ui gpui`: wait for the mirror after a navigation |
| `scripts/ui-compare.mjs` | New: above. `node scripts/ui-compare.mjs --env $TMPDIR/server-env --screen board.default --out $TMPDIR/compare` |
| `scripts/wire-diff.mjs` | New: above |
| `scripts/folder-swap.sh` | New: above |
| `scripts/tw2gpui.mjs` | New: a `className` to GPUI style calls ([02-ui.md](02-ui.md#styling-fonts-and-icons)) |

CLAUDE.md's rules are unchanged: never a fixed port, never the live board, a fresh data folder under `$TMPDIR`, agents
off or faked. A Rust build's `target/` stays in the worktree; sccache shares dependencies' builds between worktrees.

## CI

Added to `.github/workflows/test.yml`; `green` needs them all.

| Job | Runs |
| --- | --- |
| `rust` | `cargo test --locked` for the workspace on the pinned nightly, Cranelift debug builds; `cargo clippy -- -D warnings`; `cargo fmt --check`; `cargo deny check licenses` (no GPL) |
| `rust-wasm` | `cargo build -p huntaway-web --target wasm32-unknown-unknown --profile web` (LLVM), `wasm-bindgen` at the version the lockfile has, the size budget |
| `rust-release` | `cargo build --release -p huntaway-server` (LLVM), and the release smoke test (`huntaway-rs --version`, a start to the ready line) |
| `wire` | `wire-diff.mjs` over every scenario |
| `folder` | `folder-swap.sh` |
| `e2e-rust` | `pnpm test:e2e` with `HUNTAWAY_IMPL=rust` and the Cranelift build of `huntaway-rs` |
| `ui (pairing, shard)` | `pnpm test:ui` for each pairing's files, three shards as now |
| `compare (shard)` | `ui-compare.mjs` over every screen; the diff images and the table uploaded as an artefact |

**The browser**: Chromium headless with WebGPU on SwiftShader (`--enable-unsafe-webgpu --enable-features=Vulkan
--use-vulkan=swiftshader --use-angle=swiftshader`), so both pages are drawn by the same software renderer on every
runner and a screenshot does not depend on a GPU. If WebGPU on SwiftShader does not run headless, both pages use WebGL2
(`gpui_wgpu`'s fallback). Which one works is checked in R0.5; the same flags are used by agents on this machine.

Native snapshots of single views (`gpui_wgpu`'s headless renderer, a PNG per view state compared with a stored one)
are possible and are not in CI at first: they need a Vulkan device (lavapipe), and the parity that matters is the
browser's.
