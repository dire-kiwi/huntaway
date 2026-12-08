# 4. Milestones and tasks

The work as board tasks, subtasks of HE-141: one agent, one pull request, merged to `main` on its own. A task depends
on the ones named; tasks with no dependency between them run in parallel. Sizes are the TypeScript each task replaces
(non-test lines, counted as in [the README](README.md#what-was-checked-and-how)); "new" is code with no TypeScript
counterpart (a widget the browser gave the React app for free).

There are two tracks. **The host** (R0 to R9) is checked with the React app against it; **the UI** (G0 to G6) is
checked against the TypeScript server. They meet at the end, when the GPUI app runs on the Rust host.

## What every task is given

1. This plan's [README](README.md) and [01-crates.md](01-crates.md), then the pages in its row (`01`…`05` are this
   folder's; `../06` and the like are the Effect plan's).
2. The TypeScript sources it replaces, named in its row: the specification of behaviour. The Effect plan's page for the
   area says why they are as they are.
3. The TypeScript test files whose cases it ports.

## What "done" means for every task

- Every behaviour of the sources it replaces is ported, or named in the pull request as dropped with the line of
  [05-risks-and-open.md](05-risks-and-open.md) that drops it. The TypeScript tests' cases are ported; a dropped case
  is named with its reason.
- `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check` and `cargo deny check` pass, and `pnpm check` and
  `pnpm test` still do.
- **A host task**: every RPC it serves has a `wire-diff.mjs` scenario that passes, errors included. A schema change is
  a named migration in both servers. The `tests/ui` files of its area pass with the React app on the Rust host and
  are added to that pairing in `tests/pairings.json`.
- **A UI task**: each screen in its row is compared with `ui-compare.mjs` and is under its threshold; the table of
  mismatches and the diff images of the worst three are in the pull request. The `tests/ui` files of its area pass
  with the GPUI app on the TypeScript server and are added to that pairing. It was looked at in a browser.
- The pull request says what it did not verify.

## R0: foundation

HE-141's pull request did R0.1 to R0.4 in part, and some of R0.5. Done: the toolchain and Cranelift (not `cargo-deny`
or the wasm and release CI jobs); `huntaway-store` with the schema tier (`rust/store/FORMATS.md` lists what isn't
covered); `huntaway-rs` serving the board's read path, checked byte for byte against the TS server; the GPUI board on
`gpui_web` (from a fixture or, since G0.2, a host's board live over its websocket through `huntaway-client`); `test-server.sh --rust` and `--from`; and
`scripts/ui-compare.mjs`, at 1.69% on the demo board (0.32% outside text and icons). R0.5's harness followed (`scripts/wire-diff.mjs`,
`scripts/folder-swap.sh`, `ui-compare --cases`, the `rust-ui` and `parity` CI jobs; 03-testing.md has what it left). R0.5 comes after R0.1 to R0.4. Nothing else starts before R0.5, except the types (R1.2 and R1.3,
after R0.3) and the UI's foundation (G0.2 and G0.3, after R0.4).

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R0.1 | Workspace and Cranelift | The Cargo workspace, its `rust-toolchain.toml` and `.cargo/config.toml` (Cranelift for dev, LLVM for release and the web profiles), `cargo-deny`, the `rust`, `rust-wasm` and `rust-release` CI jobs; the whole graph built both ways and the per-crate LLVM overrides listed | new | — | 01 | CI green on all three jobs |
| R0.2 | huntaway-store | `Db` (pragmas, WAL, one writer), the named migrations, `Backup`, `DataDir`, the identity files, the data folder's file types | 1,700 (`platform/Db`, `Migrations`, `Backup`, `DataDir`, `columns`, `Identity`; `migrations/`) | R0.1 | 01; ../04 | The schema tier passes; a folder made by the TypeScript `--seed` opens |
| R0.3 | Protocol and server skeleton | NDJSON framing and Effect RPC's messages, `Auth` and scopes, `public.*`, `host.info`; axum on `/api/rpc` (websocket and HTTP); `serve`, `token`, `--version`, the ready line, shutdown | 2,000 (contracts' `ids`, `time`, `errors`, `session`, `rpc/public`, `host`, `serialization`; `rpc/AuthLive`, `http/`, `serve.ts`, `bin.ts`) | R0.1 | 01; ../05 | `huntaway rpc public.health` against `huntaway-rs`; recorded messages round-trip |
| R0.4 | UI and web skeleton | `huntaway-web` boots on `gpui_web` from the host's `/`, connects over a websocket and shows `host.info`; the bundled fonts load; the wasm size budget | 400 (`main.tsx`, `App.tsx`'s frame) | R0.1 | 02 | Draws in headless Chromium, WebGPU or WebGL2 |
| R0.5 | Parity harness | `test-server.sh --rust`, `--ui`, `--ui-alt`; the `huntaway_ui` cookie in both servers; `HUNTAWAY_IMPL=rust` in the launcher; `wire-diff.mjs`, `folder-swap.sh`, `ui-compare.mjs`, `tests/pairings.json`, their CI jobs; the WebGPU-on-SwiftShader check; the thresholds calibrated on two static screens | new (scripts) | R0.2, R0.3, R0.4 | 03 | `ui-compare` on the token screen and `wire-diff` on `public.*` run in CI |

## R1: a real board, read-only, on the Rust host

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R1.1 | Platform services | `ServerConfig` (every `serve` flag and `HUNTAWAY_*` variable), `Events` (the numbered tail, replay, resync), `Changes`, `KeyedLock`, `Proc` (timeouts, caps, process groups, `agentEnv`), `Secrets`, logging in the old line format, `Lag` | 1,900 (`platform/` but the store's part and telemetry) | R0.5 | 01; ../06 Platform | Its cases ported; `serve --help` lists what the TypeScript's does |
| R1.2 | Domain types and threads | `huntaway-protocol`: every domain type, error and `BoardEvent`, the thread protocol and its reducer, with the contracts' tests | 3,500 (`packages/contracts/src` but `rpc/`) | R0.3 | ../03 | Fixtures of every type round-trip; the reducer's cases pass |
| R1.3 | RPC groups | The payloads, results, errors and scopes of all 248 methods in 41 groups | 2,800 (`contracts/src/rpc/`) | R1.2 | ../05 | A structural test: every TypeScript RPC has a Rust one with the same name, scope and error tags |
| R1.4 | Board reads | The read side of settings, profiles, agent configs, projects, tasks (`TaskRepo`, the full task wire struct, `TaskRefs`), pens, `attachments.get` | 4,500 (of `settings/`, `profiles/`, `projects/`, `tasks/`) | R1.1, R1.3 | ../06 Tasks; inv 07 §7.7–7.9, 09 | Wire scenarios for each read |
| R1.5 | Watching the board | `board.watch` (snapshot, replay, resync), `ThreadStore`, `ThreadReaders`, `threads.watch`, `threads.page`, `board.previewStatus` | 1,700 (`threads/`, `board/`) | R1.4 | ../05 The board, ../07 Threads | The React app on `huntaway-rs`, on a folder the TypeScript server made with `--demo`, draws the board and a task's thread; writes answer `Unavailable` |

**Shows:** a TypeScript host's board, served read-only by the Rust host, in the React app.

R1.2 and R1.3 are done in HE-141, with `huntaway-shared` (`packages/shared`, every case of its tests ported): the
types and the catalog are generated from the contracts ([01-crates.md](01-crates.md#the-protocols-types)), and every
case of `packages/contracts/test` is ported. The server answering a method the catalog has but it doesn't serve with
`Unavailable` (`rpc::find`), and `huntaway-rs methods`, are R1.5's and R9.3's: the catalog is there for them.

R1.4, R1.5 and R2.1 were done together in HE-141, in part ([01-crates.md](01-crates.md#as-built-in-r14-r15-and-r21)):

- **R1.4**: every read of the board, tasks, profiles and host groups that stays within the board (`tasks.list` by
  project, profile or no project and its kinds, `tasks.get` by id, key, former key, `G-`/`S-`/`A-n` and
  `<profile>:<key>`, `tasks.context`, `profiles.list`, `configs.list`, `host.settings`, `host.usage`, `host.listDirs`,
  `host.defaultPrompts`), with wire cases. Left for the areas they reach: `tasks.unmerged` and `board.previewStatus`
  (GitHub), `tasks.skills` and `configs.models` (agents), `projects.systemPrompt` (prompts); `tests/parity/
  wire-cases-later.json` has them. Pens' and projects' reads, and `attachments.get`, went with R2.2 to R2.4.
- **R1.5**: `board.watch` with every event the ported writes emit, a commit's events in one chunk, the tail, replay
  from `since`, resync and `events_only`, its cases in Rust (`rpc::tests`) and on the wire; the catalog's `Unavailable`
  and `huntaway-rs methods`; the `Reactor` and `Recovery` skeletons. Not done: `ThreadStore`, `ThreadReaders`,
  `threads.watch`, `threads.page`.
- **R2.1**: `host.updateSettings` (every key, its checks, `settings_changed`), `profiles.create/update/delete` and
  `configs.create/update/delete` with the TS server's SQL and events, the cases of `HostSettings.test.ts`,
  `Folders.test.ts`, `Profiles.test.ts` (but Asana's and `ensure`'s) and `AgentConfigs.test.ts`, and wire cases that
  write on both hosts and compare answers and events (163 same, none differ). The React app on `huntaway-rs` edits a
  profile in Settings → Profiles and switches an experiment, and the board follows. Not done: `Usage` (fetching),
  Asana, the Settings checks of `apps/web/tests/ui` in a React+Rust pairing (they need `projects.create` and an
  agent-running host: the Rust host says `agents: false`, so Settings won't add a profile on it).

## R2: a board without agents

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R2.1 | Settings, profiles, configs | `HostSettings.update`, `Profiles` and `AgentConfigs` writes, `Usage` (without archives), `host.*` | 1,800 | R1.5 | ../06 Settings; inv 02 §2.1 | Wire scenarios; Settings' profile checks in the React+Rust pairing |
| R2.2 | Projects | Create from a folder, keys and former keys, update, archive, delete, `branches`; `projects.*` | 1,000 | R2.1 | ../06 Projects | Wire scenarios; the project checks |
| R2.3 | Task decisions and writes | `tasks/decide.ts` with its cases, `Tasks.create/update/delete`, `lanes`, `checks`, `sets`, `reminders`, `Leftovers`, `Dependencies`; the `Reactor` and `Recovery` skeletons | 3,500 (`tasks/`, `lifecycle/`) | R2.2 | ../01, ../06 Tasks | The board's `tests/ui` checks (drag and drop, search, filters, two tabs) in the React+Rust pairing |
| R2.4 | Pens, attachments, demo | `Pens`, `penChecks`, `Attachments` (upload, pruner), the demo seed (`--demo`), `--open-token` | 1,200 | R2.3 | inv 02 §2.9 | `test-server.sh --rust --demo` makes the TypeScript's demo board; the folder tier's first round trip |

**Shows:** the board in the React app on the Rust host: projects, tasks, drag and drop, live across two tabs; a
folder edited by one server and read back by the other.

R2.2 as built: `huntaway-board::projects` (`impl Areas`: `projects_create`, `projects_update`, `projects_preview`,
`projects_delete`, `projects_refresh_git(s)`, `projects_branches`) with `projects::{checks, keys, repo}`, and
`huntaway_board::git`, the little of the system git it runs, to move to `huntaway-git` (R5). `projects.get` reads the
git facts again as the TypeScript does. Not served yet (`Unavailable`, "<method> on the Rust host"): a new folder in
`projects.update` (relocation, R5), `projects.delete` of a project whose tasks have worktrees (R5; served since HE-141's
`Worktrees::clear_project`), `projects.removeMergedWorktrees` (R5), `projects.systemPrompt` (prompts, R3) and `projects.setupThread` (runs, R3).
The profile checks the projects area uses (`blank`, reviewers, the GitHub account, config ids, `removeUnusedDir`,
`usedPaths`) are in `projects::checks` and `projects::repo` until `huntaway-board::profiles` (R2.1) takes them.
Checked by Projects.test.ts's cases (`rust/board/src/projects/tests.rs`) and the `projects writes:` cases of
`tests/parity/wire-cases.json` (70 calls the same on both hosts, the writes' `board.watch` events included).

R2.3 as built: the task rules, pure, in `huntaway-board::tasks` (`checks`, `lanes`, `decide`, `sets`, `reminders`,
`pen_checks`, with every case of decide.test.ts, sets.test.ts, penChecks.test.ts, the reminder cases and the parts of
merge/decide.test.ts that test lanes alone), over `TaskColumns` (`columns.rs`: what a change writes, `None` for a
column it leaves) and the facts they are given (`facts.rs`). `tasks::repo` is `TaskRepo`'s statements (a change's
columns stored as `columnsToSql` stores them); `tasks::service` is `Tasks.ts` as `impl Areas` (`tasks_create` with
sets across repositories, `tasks_update`, `tasks_change`, `tasks_delete`): the task's lock, one transaction with its
`task`, `task_deleted` and `pens` events, the change offered after the commit. `tasks::dependencies` is
`Dependencies`; `huntaway-server::lifecycle` has the reactor (the dependencies so far) and recovery skeletons. The
server serves `tasks.create`, `tasks.update` and `tasks.delete`; the other writes of the group need agents, runs,
GitHub or stacks and answer `Unavailable` ("<method> on the Rust host"). What differs from the TypeScript host, for
now: no merge area reads git and GitHub for a change (`MergeFacts` gives `GitFacts::default()`, so a move to Ready for
merge has no work to merge unless tasks merge into it), a described task kept its placeholder title (until R3.6, which writes it),
`tasks.create` with `start` makes the task and answers `Unavailable("agents")` as a `--no-agents` TypeScript host does,
`tasks.delete` of a task with a worktree is refused (worktrees, R5; deleted with it since HE-141's `TaskDeletion`), a move pushes no notification (R7.11), and the
reactor writes no thread notes (R3). Not ported here, as their callers are R3's and R5's: `Leftovers` (stopping what a
task's agent left running), `TaskTmp`, `StackThreads`, `MergeFacts`' reader. Checked by Tasks.test.ts's write cases
(`tasks/service_tests.rs`), the `tasks writes:` cases of `wire-cases.json` (75 calls the same, with the writes'
`board.watch` events), `folder-swap.sh` (the Rust host writes, the TypeScript host reads the same), and the React app on
each host: a task made with New task, dragged to In progress and renamed in its panel gives the same rows on both, and
screenshots that differ only where the Rust host lacks threads (R1.5) and plugins (0.000% outside the sidebar on the
board, 0.198% on the task's panel: its empty thread's note and the microphone). The board's `tests/ui` files can't run
on the Rust host until `profiles.create` (R2.1), which their harness makes its board with.

R2.4 as built: `huntaway-board::pens` (`pens.*`: list, create, update with its thread renamed, delete with its thread,
the pens thread and a pen's thread) on `huntaway_store::rows::pen`'s statements, and `huntaway-board::attachments`
(`attachments.upload` and `get`, the files and limits of `datadir::attachments`, the pruner every six hours from
startup), checked by every case of Pens.test.ts and Attachments.test.ts (those that put a task in a pen through
`tasks.update` are `service_tests.rs`'s) and the `pens writes:` cases of `wire-cases.json` (59 the same). The
TypeScript has no attachment HTTP routes, only the RPCs. The demo board (`--demo`) and `--open-token` were there
before (R0.3, `tests/seed.rs`).

## R3: threads and Claude runs

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R3.1 | Run folder and shim | `RunDir`, `Shim`, `RunRepo`, `RunFollower`, `Run`, `RunOutput`; the TypeScript `fake-claude` under the Rust host | 1,300 | R2.3 | ../07 The run folder | A fake run's lines are followed from the saved offset |
| R3.2 | Claude driver | Launch spec (checked against `launchSpecs`, as JSON), line schemas, state, tools, access, the translator, `runs/claude/output.ts`; the 22 recorded Claude sessions | 2,850 (`agents/claude` but fixtures; `runs/claude`) | R3.1, R1.2 | ../07 The two drivers; inv 01 §5, 08 §3.5 | Every recorded session gives the TypeScript's items |
| R3.3 | Prompts | `huntaway-prompts`: every prompt's text and its fill function, `agents/Prompts.ts`, `agents/prompts/` | 3,400 | R0.5 | ../07 Prompts | Every prompt, filled from the same fixtures, byte for byte the TypeScript's |
| R3.4 | Send, steer, stop | `Runs`, `RunInput`, `queue`, `LaunchFacts`, `AgentRequests`, `RunWaits`, `TurnHooks`, `SetupThread`, `AssistantLaunch`, `McpControl`; `tasks.send`, `stop`, `dropQueued`, `/new`, `/compact` | 3,000 | R3.2, R3.3 | ../07 The run; inv 01 §2, §9 | The thread and composer checks in the React+Rust pairing |
| R3.5 | The end of a run | `finish.ts`, `RunEnds`, `decideFinish` with its cases, the reactor's `RunExited`, re-attach at startup, `TaskDeletion`, `runs/sets.ts` | 1,000 | R3.4 | ../07 When a run ends | `restart.test.ts` and `runs.test.ts` in `e2e-rust`; the folder tier's run across the switch |
| R3.6 | Usage, titles, tokens | `Titles`, `TitleModel`, `UsageWindow`, `Tokens`, `tokens/`, `ContextMeter`, `ContextStatsRepo`, `Compaction`, `SideCalls`, `WindowPrompt`, `StackTitles`, `profiles/usage` | 2,900 | R3.5 | ../07 Titles, usage, tokens | Wire scenarios for `host.usage`, `tasks.context` |
| R3.7 | Background work, dev servers | `BackgroundWork`, `background.ts`, `DevServers`, `devServers/proc`, `PortForwards`, `TaskTmp`, model fallback | 1,600 | R3.5 | ../07; inv 02 §2.11 | Their e2e cases |

R3.2 is done in HE-141, with the threads half of R1.5 (`ThreadStore`, `Threads`, `ThreadReaders`, `threads.watch`,
`threads.page`; the plan's 2.2) in `huntaway-threads`, as [01-crates.md](01-crates.md#as-built-in-r32-threads-and-the-claude-driver)
says. Checked: every recorded Claude session (22), translate.test.ts's 36 histories, every recorded line and launch
against what the TypeScript makes of them, byte for byte; `threads.watch` and `threads.page` with `wire-diff.mjs` on
the demo board (`wire-cases.json`) and on threads fake-claude filled (`wire-cases-threads.json`, 26 cases the same: a
TypeScript test server with `--seed --fake-claude`, TES-1 sent "fake-subagent" twice and TES-2 "fake-ask-permission",
and `test-server.sh --rust --from=` its folder); those runs' `out.jsonl` replayed through `ClaudeOutput` give the
thread the TypeScript server answered with, and its run rows (`rust/runs/tests/claude_output.rs`); its first run's
folder is written byte for byte as the TypeScript server wrote it (`claude_launch.rs`). Left for R3.4: what
`runs/claude/output.ts` hands to `RunInput`, `AgentRequests`, `BackgroundWork`, `ContextMeter`, `Usage`, `RunWaits`,
`Checkpoints`, `AgentTools` and `TurnHooks` (a `ClaudeHooks` call after each line is the place), and several lines to
a transaction (`handleChunk`).

R3.4 and R3.5 are done in HE-141 for Claude runs ([01-crates.md](01-crates.md#as-built-in-r34-and-r35-send-steer-stop-and-the-end-of-a-run)):
`Runs`, `RunInput`, `queue`, `LaunchFacts` (Claude's), `AgentRequests` handing permission prompts to R4.2's `Permissions` (its `RunLink` registered), `TurnHooks`,
`RunEnds`, `finish`, `runs/sets`, the reactor's `RunExited`, re-attaching at startup and the delete's abort; the
Prompts service in huntaway-agents. Checked: the pure cases (26), 35 of `Runs.test.ts`/`RunEnds.test.ts`, the same
tasks and threads as the TypeScript host for a scripted flow (`rust/runs/scripts/runs-flow.mjs`) and for a run across the
switch both ways (`tests/parity/runs-swap.sh`), wire cases, and the React app against the Rust host by hand (start,
thread, composer, steer, Stop). `RunWaits` came later (`huntaway_runs::waits`). Not done: `AssistantLaunch` (6.7), the e2e suites in `e2e-rust` (`restart.test.ts`, `runs.test.ts`: `HUNTAWAY_IMPL=rust`
isn't wired), the thread and composer checks of `apps/web/tests/ui` run against the Rust host (their harness starts
the TypeScript server only), and what each area left out says in 01-crates.md.

R3.6 and R3.7 are done in HE-141 ([01-crates.md](01-crates.md#as-built-in-r36-and-r37-usage-titles-tokens-background-work-dev-servers)):
the context meter, tokens, side calls, task and stack titles over the `TitleModel` trait, the 5-hour windows, rate
limits and the usage gate from runs, `waitForReset`, idle compaction, background work (its files, the banner, the
graces, the banner's Stop, HA-409's detach), dev servers, port forwards, `background_wait`, and `tasks.stopServer`,
`forwardServer`, `stopBackground`, `waitForLimit`, `updateStack`. Checked by the TypeScript tests' cases, `runs-flow.mjs`
(the same `tasks.context` on both hosts, and a task out of usage), `runs-swap.sh` with a dev server across the switch,
and wire cases. `TaskTmp`'s removal and sweep came with HE-141's deletion work. Not done: telemetry, Codex's half
(R6.1).

**Shows:** a task started with a real `claude` on the Rust host, its thread streaming in the React app, steered,
stopped, and the server restarted under it. **Measure** start-up, memory and the follower's lines per second against
the TypeScript server ([10-testing.md](../10-testing.md#measurements)) before going on.

## R4: what agents ask

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R4.1 | MCP dispatcher | `ToolCalls` (at most once, resume), `tool.ts`, `jsonrpc`, `McpServers`, the control and HTTP transports, `McpCallRepo`, `McpHooks`, `resolve`, the per-run secret | 2,000 | R3.5 | ../07 Board tools | `tools/list` the TypeScript's, for every server |
| R4.2 | Permissions and questions | `Permissions` (ask, answer, modes, plans, late answers, expiry, the sweeper), `Questions`, `UserMessages`; `permissions.*` | 1,800 | R4.1 | ../07 Permissions | `permissions.test.ts` in `e2e-rust` |
| R4.3 | Board tools | The read tools, `create_task`, `update_task`, `send_to_task`, `request_user_input`, `finish_work`, pens, tracking, suggestions, connections, `submit_review`'s call (`mcp/tools/` but automations, workflows, learning, gh) | 2,200 | R4.2 | ../07 Board tools; inv 03 §2.3–2.5 | `boardTools.test.ts`, `mcp.test.ts` in `e2e-rust` |
| R4.4 | Approvals and wait | `Approvals` and the tools that always ask; `Wait`, `wait/`, `background_wait` | 1,400 | R4.3 | ../07 `wait` | Their cases |
| R4.5 | Approval rules and hooks | `huntaway-shared` (approval rules, the shell reader, gh's rules); `ApprovalRules`; `huntaway-hooks`' three binaries, which the launcher runs | 3,000 (`packages/shared`, `agents/ApprovalRules`, `rules`, `hooks/`) | R4.2 | ../06 Hook commands | `hooks.test.ts` in `e2e-rust`; a hook's median start under 5 ms |

R4.1 was done in HE-141 ahead of R3.2–R3.5 ([01-crates.md](01-crates.md#as-built-in-r41-the-mcp-dispatcher-huntaway-mcp)):
`huntaway-mcp` with the dispatcher, `mcp_calls`, the HTTP, control and Codex transports, the `mcp-stdio` bridge, every
built-in server's tools (stubs but `a2ui_rules` and `a2ui_check`) and Effect's argument check; mounted in `huntaway-rs`;
`tools/list` the TypeScript's for every server and audience, and `scripts/mcp-diff.mjs` the same on both hosts (93
requests, 3 known differences). Not done, each for the task that needs it: `resolve.ts` (finding a task or project by
key across profiles, `grants`) with R4.3's tools; calls between hosts (`acrossHosts` with links, `remote`, `upCall`,
`OtherHosts`) with R8.2 (done); the plugins' servers (`define`, HE-34) with R7.13; telemetry's `board_tool` with R7.11; the
waits behind `McpHooks` with R4.4 (the prompts and approval rules came with R4.2 and R4.5); and the line handlers that hand `McpControl` a run's `mcp_message`s, with R3.2/R3.4.

R4.2 and R4.5 were done in HE-141 ahead of R3.4 ([01-crates.md](01-crates.md#as-built-in-r42-and-r45-permissions-questions-approval-rules-and-the-hooks)):
`huntaway_runs::permissions` (Permissions, Questions, UserMessages, ApprovalRules), `permissions.*`,
`approvalRules.*` and `threads.answerQuestion` served, huntaway-mcp's real hooks, and `huntaway-hooks`' three
binaries. Checked: Permissions.test.ts (32 cases), Questions.test.ts (6), ApprovalRules.test.ts (6) and the hooks'
tests ported; `wire-diff.mjs` on the demo board (24 cases, the same but 2 known: a nested value's decode is worded by
serde), on prompts fake-claude raised on a TypeScript host and read and answered on both (`wire-cases-permissions.json`
with `tests/parity/permissions-setup.sh`, 38 the same), an ask rule end to end over MCP on both hosts
(`scripts/ask-rule-e2e.mjs`, the same), `mcp-diff.mjs`'s "an assistant's board call" the same now, and the hooks
on the same stdin as the TypeScript launcher's (`scripts/hooks-diff.mjs`, 36 of 36; `rust/hooks/tests/golden.rs`
holds the binaries to the captured answers, and the median start under 5 ms). Left for R3.4: the `RunLink` (a decision
written on the run's input, a late answer's message), `AgentRequests` handing `can_use_tool` lines on, `tasks.send`
through `UserMessages`, and so the end to end with a real fake-claude run on the Rust host, which this checks with its
own harness (the tests hand `on_control` the line, and the assistant line goes through `ClaudeOutput`).

R4.3 and R4.4 were done in HE-141 alongside R3.4, R4.2 and R5.3
([01-crates.md](01-crates.md#as-built-in-r43-and-r44-the-boards-tools-approvals-and-wait)): `huntaway_mcp::board`
has every tool of the board's server but the automations' (R7.3), workflows' (R7.4), learning's and the guide's (R7.6),
which stay stubs (the HTML previews are the browser area's, R7.7); `resolve.ts`; the approvals; `Wait`. What the runs,
prompts and pull requests give is the `Links` trait, which `huntaway-server`'s `board_links::ServerLinks` implements
over `Runs`, `Permissions`, `Questions`, the approval rules, `PrWatch` and `Gh`. Still missing: `Reviews.submit`
(R5.4), the workflows' runs (R7.4) and `BackgroundWork.sync`. `RunWaits` (a turn's end and a subagent's ending a
wait) came later, in huntaway-runs.
mcp-diff: 195 requests the same, 2 known. `permissions.approvals` and `permissions.answer` are R4.2's RPCs.

## R5: git, GitHub, review, merge

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R5.1 | Git and worktrees | `Git`, `Worktrees`, `worktree/`, `TaskBase`, `StatusScripts`, `branchNames`, `paths`, `GitHubAccess` | 3,500 | R3.4 | ../06 Git | Its cases, on real git |
| R5.2 | Changes and checkpoints | `ChangesTab`, `FilesTab`, `Checkpoints` and rewind; `git.*`, `checkpoints.*` | 2,000 | R5.1 | ../06 As built in 4.2, 4.3, HE-79 | The Changes tab's checks in the React+Rust pairing |
| R5.3 | gh and pull requests | `Gh` (accounts, hardening), `GithubRemote`, `PullRequests`, `PrWatch`, `MergedWatcher`; the `gh` MCP server; `gh-run` | 3,000 | R4.1, R5.1 | ../06 GitHub | Its cases, on the fake GitHub |
| R5.4 | Reviews | `Reviews`, `Summaries`, `ReviewStats`, `InReview`, `ReviewRepo`; the reactor's `ReviewFinished` | 1,900 | R5.1, R4.3 | ../06 Review | Its cases |
| R5.5 | Merges and stacks | `Merges`, `merge/decide.ts` with the lane cases, `MergeGate`, `MergeTargets`; `Restack`, `GhStacks`, `MergeFacts`, `RepoBranches`, `StackThreads` | 2,400 | R5.3, R5.4 | ../06 Merge | `flow.test.ts` (with Claude) in `e2e-rust` |

**Shows:** a task goes from To do to Done on the Rust host on its own: worktree, agent, pull request, reviewers, a
round of fixes, merge.

R5.3 was done in HE-141 ([01-crates.md](01-crates.md#as-built-in-r53-gh-and-pull-requests-huntaway-gitgithub)):
`huntaway-git::github` (`Gh`, the tools' commands, `GitHubAccessLive`, `PrWatch` and prWatch/'s pure parts,
`PullRequests`, `MergedWatcher`, `GithubRepos`' lists, `MergeGate.blocked`), the `fake-gh` bin, the gh MCP server's 17
tools, `tasks.unmerged`, `tasks.fixChecks`, `profiles.githubAccounts` and `profiles.githubRepos`, with their cases on the
fake GitHub, a golden test against the TypeScript (pure parts and gh's calls with their environment) and the wire
checks (03-testing.md); Fix broken checks sends through `Runs::send`, and a run's end looks up its pull request. Not
done, each for the task that needs it: the `wait` tool's pull requests (R4.3/R4.4), `InReview` (R5.4), `GhStacks`
(R5.5), `projects.clone` and `projects.createOnGithub` (R7.14), and `board.previewStatus` of a URL.

R5.4 and R5.5 were done in HE-141 ([01-crates.md](01-crates.md#as-built-in-r54-and-r55-reviews-merges-and-stacks-huntaway-flow)):
`huntaway-flow` with `review` (Reviews, Summaries, ReviewStats, ReviewRepo, InReview's watcher, `submit_review`) and
`merge` (Merges with decide.ts's lanes, request.ts, MergeGate, MergeTargets, MergeFacts, StackThreads, StackTitles but
the model's write), `huntaway-git`'s `Restack` and `GhStacks`, their reactor and recovery steps and RPCs. Checked: the
TS tests' cases (see 01-crates.md), runs-flow with a review, a round of fixes, a summary and a merge request on both
hosts with fake-claude and `--fake-gh`, `runs-swap.sh --review`, the wire cases. Not done: "done when" `flow.test.ts`
in `e2e-rust` (no `e2e-rust` suite yet; runs-flow is its stand-in), the agent's own `update_task` at the end of a merge
(R4.3), workflows' parts (R7.4), the stack titles' model (R3.6).

## R6: Codex and ACP

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R6.1 | Codex | `agents/codex/` (the adapter as `huntaway-rs codex-run`, launch spec, permission modes, lines, translator, requests, dynamic tools), `runs/codex/output.ts`, `CodexQueries`; the 20 recorded Codex sessions | 3,300 | R4.2 | ../07 Codex | `codex.test.ts` and `flow.test.ts` with Codex in `e2e-rust` |
| R6.2 | ACP agents | `agents/acp/` (the adapter as `huntaway-rs acp-run`), `AcpQueries` | 2,400 | R4.2 | ../07 ACP agents | `acp.test.ts` in `e2e-rust` |

R6.1 and R6.2 were done in HE-141 ([01-crates.md](01-crates.md#as-built-in-r61-codex)): `huntaway_agents::{codex, acp}`
(the adapters as `huntaway-rs codex-run` and `acp-run`, the same processes as the TypeScript's, so a run's folder is
either host's), `huntaway_runs::codex` (the line handler both agents' runs go to), the launch by the config's agent, the
Codex requests' glue, and `configs.models`. Checked: the TypeScript tests' own calls recorded and made again
(record-codex.mjs, record-acp.mjs), the adapters against the fakes, and on both hosts `tests/parity/runs-flow.sh codex`
and `acp` (the same tasks and threads, their context included), `runs-swap.sh --agent codex` (the same all four ways)
and `wire-cases-models.json` (21 the same). After R3.6 came: the context meter takes a Codex run's token usage,
compactions and turns, and `CodexQueries::title` writes a Codex config's titles and starts its usage window. Not done:
the e2e files themselves (`codex.test.ts`, `acp.test.ts` in `e2e-rust`, which come with R9's pairing); a Codex run's
skills in the composer (R7.2). The wait a subagent's end settles came later (`huntaway_runs::waits`).

## R7: the rest of one host

Independent of each other unless said; all need R4, and those touching git need R5.1.

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R7.1 | Terminals | `Terminals`, `Pty` on `openpty` (no Python), `attach`, `tmux`; the terminal socket ([01-crates.md](01-crates.md#as-built-in-r71-terminals)) | 650 | R5.1 | ../06 Terminal | The terminal checks in the React+Rust pairing; `scripts/terminal-swap.mjs` |
| R7.2 | Agent tools, documents | `AgentTools`, `AgentToolsRepo`, `agentTools/`, `BuiltinSkills`, `configEnv`; `TaskDocuments` | 2,500 | R4.1 | ../06 As built in 6.4 | Wire scenarios for `agentTools.*`, `taskDocuments.*` |
| R7.3 | Automations | `automations/` and their tools; `croner` against `schedule.ts`' cases | 3,900 | R4.4 | ../06 Automations | `automations.test.ts` in `e2e-rust` |
| R7.4 | Workflows | `workflows/` (`graph.ts` with its cases, the engine, the store) and their tools; the reactor's workflow steps ([01-crates.md](01-crates.md#as-built-in-r74-workflows-huntaway-flowworkflows); the `WorkflowFacts` seam into the prompts, `RunEnds` and the merge request since) | 3,750 | R5.5 | ../06 Workflows | Its cases |
| R7.5 | Assistant | `assistant/`: `Assistant`, `Memory`, `Tracked`, `Brief`, `Google`, `Connections`, `Suggestions` | 3,350 | R7.3 | ../06 Assistant | Its cases |
| R7.6 | Learning and language servers | `learning/` (`Quiz`, `Guide`, `GuideFiles`), `lsp/`, the learning tools ([01-crates.md](01-crates.md#as-built-in-r76-learning-and-language-servers)) | 3,200 | R4.3 | ../16 | `learning.test.ts`, `guide.test.ts` in `e2e-rust` |
| R7.7 | Browser and HTML pages | `browser/`: CDP over the pipe, `ChromeInstall`, `Browsers`, the viewer's socket, the `browser` tools, `HtmlRender` ([01-crates.md](01-crates.md#as-built-in-r77-the-browser-and-html-pages)) | 2,400 | R4.1 | ../06 Browser | Its cases, on this machine's Chromium |
| R7.8 | Computer use | `desktop/`: `CuaDriver`, `CuaInstall`, `DesktopClaims`, the `desktop` tools ([01-crates.md](01-crates.md#as-built-in-r78-computer-use)) | 1,650 | R4.1 | ../06 As built in 6.10 | Its cases, on the fake driver |
| R7.9 | Spaces | `spaces/`: `Docker`, `Spaces`, `SignIns`, `Teleport` (LevelDB, snappy, Chromium's cookies) ([01-crates.md](01-crates.md#as-built-in-r79-spaces)) | 3,850 | R7.7 | ../06 Spaces | Its cases, on the fake Docker |
| R7.10 | Speech | `speech/`, `huntaway-speech-worker` on transcribe.cpp | 620 (the prebuilt library, no C++ build: [01-crates.md](01-crates.md#as-built-in-r710-speech)) | R1.1 | ../06 Speech | `SpeechEngine`'s cases; a model downloaded and checked (with a fake server; a real model only behind `HUNTAWAY_SPEECH_TEST_MODEL`) |
| R7.11 | Push, analytics, telemetry | `push/` (RFC 8291, 8292), `analytics/`, `Telemetry` (the outbox, the OTLP receiver, ClickHouse), `cli/telemetry` | 3,700 | R4.2 | ../06 As built in 6.8, 6.9 | A push decrypted by the fake push service; its cases |
| R7.12 | A2UI | `huntaway-a2ui` (the macros, builder, catalogs, rules), `a2ui_check` | 3,500 (`packages/a2ui`) | R4.3 | ../07 Interactive replies | `packages/a2ui`'s cases |
| R7.13 | Plugin host | Depends on the open question: the Node plugin host (`PluginHost` over a socket, pages, calls, routes, MCP tools; `plugins/<id>/plugin.db` as now), or the docs plugin ported | 450, and new | R4.1 | ../15 | `docs.test.ts` in `e2e-rust` |
| R7.14 | Repos, archives, Asana, fanout | `GithubRepos`, `Relocation`, `Asana`, `ConfigArchives`, `dataFolders`, `claudeLogin`, `Fanout` | 2,000 | R5.3 | ../06 As built in 6.11 | Their cases |

R7.13 is built ([01-crates.md](01-crates.md#as-built-in-r713-the-plugin-host)): the open question's proposal, a Node
plugin host (`apps/plugin-host`) the Rust host starts, with `huntaway-mcp::plugins` on the server's side;
`plugins.list` and the docs plugin's MCP server are no longer known differences, and folder-swap carries a plugin's
data both ways. Its UI half (the plugins' pages and settings sections) is G5.5's
([02-ui.md](02-ui.md#as-built-plugin-pages-g55)).
R7.3 is built (`huntaway-flow::automations`, `automations.*`, the webhook route, the scheduler, the automation tools):
[01-crates.md](01-crates.md#as-built-in-r73-automations-huntaway-flowautomations). Its UI half of G5.3 (the project's
Automations section) is [02-ui.md](02-ui.md)'s.
R7.2 is built ([01-crates.md](01-crates.md#as-built-in-r72-agent-tools-and-task-documents)): `huntaway-agents::agent_tools`,
`huntaway-assistant::docs`, every `agentTools.*`, `tasks.skills` and `tasks.document` (but the assistant's `brief`,
R7.5), a run's tools at its launch and what its `init` lists; 72 wire cases the same. With it G3.5's documents
([02-ui.md](02-ui.md#as-built-a-tasks-documents-and-the-skills-and-mcp-dialogs-r72-g35s-documents)): a label's tab
and Settings → Skills and MCP's dialogs; the HTML page's frame and Mermaid wait for G0.3/G3.3 and G4.3.

R7.5 is built but for the brief's document (`huntaway-assistant::assistant`, `assistant.*`,
`tasks.removeTracked`, the connection and suggestions cards, `request_connection`, the launch's workspace and memory, the routines'
registration): [01-crates.md](01-crates.md#as-built-in-r75-the-assistant-huntaway-assistantassistant).

R7.11's analytics part is built (`huntaway-update`, `analytics.*`), with R3.6's `profiles/usage` (`host.usage`
fetches, `huntaway-board::usage`) and G5.4's views: [01-crates.md](01-crates.md#as-built-in-r711-analytics-and-r36-profilesusage-huntaway-update-huntaway-boardusage),
[02-ui.md](02-ui.md#as-built-analytics-and-usage-g54). Push, telemetry and `cli/telemetry` are built too
(`huntaway-hosts::push`, `huntaway-platform::telemetry`, `hub.push.*`, `admin.telemetry*`, the OTLP receiver, `huntaway-rs
telemetry`): [01-crates.md](01-crates.md#as-built-in-r711-push-and-telemetry-huntaway-hostspush-huntaway-platformtelemetry);
the telemetry rows of the areas not ported yet (merge requests, automations' runs) come with them. G5.4's "Telemetry tab" is the host page's Telemetry section (the React analytics page has no Telemetry
tab), built with G5.2, and Settings → Notifications' permission and push with R7.11's UI:
[02-ui.md](02-ui.md#as-built-notifications-and-push-r711s-ui).

R7.14 is built ([01-crates.md](01-crates.md#as-built-in-r714-repos-archives-asana-fan-outs-relocation)): Asana
(`huntaway-board::asana`, its fake `fake-asana`), config archives and Claude logins (`archives`, `claude_login`),
`huntaway-git`'s `github::clone` (`projects.clone`, `projects.createOnGithub`), `fanout` (`tasks.fanout`,
`tasks.pickFanout`) and `relocation` (`projects.update` with a new folder, the setup's hold, the launch's wait, the
agents' `update_project`); their TS tests' cases, and `tests/parity/r714-wire.sh` (72 answers the same, and the folder
both ways). With it G4.1's compare view ([02-ui.md](02-ui.md)). `dataFolders` (`remove_unused_dir`) was ported already.

## R8: hosts

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R8.1 | Links and the relay | `Links`, `LinkRepo`, `LinkConnections`, `Relay`, `pipe`, `SessionSeal`, `Hubs`; `hub.hosts.*`, `link.*` | 1,800 | R4.3 | ../08 | `hosts.test.ts` in `e2e-rust`, **and a TypeScript hub with a Rust host, and the reverse** |
| R8.2 | Dial-in, SSH, devices | `Ssh`, `Uplink`, `HostTools`, `AssistantHost`, `Mesh`, `Devices` and pairing, `mcp/acrossHosts`, `ssh-host` | 1,300 | R8.1, R7.5 | ../08 | The `hosts-*` e2e files |
| R8.3 | Discovery, settings sync | `Discovery` (mDNS, UDP, Tailscale), `SettingsSync`, its exchange and fields, `CopyConfig` | 2,500 | R8.1 | ../08 | `hosts-sync.test.ts` across the two languages |

R8.1 is built ([01-crates.md](01-crates.md#as-built-in-r81-links-and-the-relay-huntaway-hosts)): links by URL and
token, dial-in (`--hub`), the reverse and `hub` links, the relay, `hub.hosts.*` and `link.*`; every pairing of the two
servers gives the same answers and tables (`scripts/hosts-pairs.mjs`). R8.2 is built
([01-crates.md](01-crates.md#as-built-in-r82-dial-in-ssh-devices-the-mesh-tools-across-hosts)): SSH links and
`ssh-host`, board tools across hosts (`tools.call`, `link.upcalls`, `huntaway_mcp::across`), the mesh's directory and
relays through a neighbour, paired devices and their sessions, the assistant on a linked host; hosts-pairs runs them
in all four pairings (78 steps the same, field order included), over a stand-in ssh or, with `--real-sshd`, this
machine's ssh and an sshd of its own. R8.3 is built: settings sync
([01-crates.md](01-crates.md#as-built-in-r83-settings-sync-huntaway-hostssettings_sync), with its exchange over the
links), Discovery (`huntaway-hosts::discovery`: the DNS records, the mDNS responder and browser, Tailscale, the hosts
linked hosts link) and `hub.hosts.copyConfig`.

## R9: updates, packages, the switch

| Task | Title | Does | Size | Needs | Read | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| R9.1 | Supervisor and updates | `Supervisor`, `Restarts`, `Updater`, `HostUpdates`, `admin.*`; the launcher execs `huntaway-rs` on exit 75 | 700 | R8.1 | ../06 Startup; inv 05 §2.6 | `launcher.test.ts`, `server.test.ts` in `e2e-rust` |
| R9.2 | Releases and packages | `Releases`, `releases/`, `Service`, `Systemd`; a Rust release (one binary, the web build, the shim, the launcher), the install scripts | 1,650, and scripts | R9.1 | ../02 Releases | `releases.test.ts`; a release installed on a scratch host |
| R9.3 | The rest of the CLI; the phone | `rpc`, `dev`, `install-service`, `google-auth`, `mcp-stdio`; the phone app run against the Rust host | 820 | R9.1 | ../06 The CLI | `huntaway-rs rpc --list` the TypeScript's; the phone's screens checked |
| R9.4 | Rehearsal folders | `ReadOnlyMain`, `ImportGuard`, the read-only spawner, `AuthReadOnly` | 850 | R9.1 | ../06 A read-only server | `rehearsal.test.ts` in `e2e-rust` |
| R9.5 | The host switch | Every e2e file, wire scenario and folder round trip green; `fake-claude`, `fake-gh` and the fakes ported to `huntaway-testing`; the React+Rust pairing whole; the switch on each host (the user's); the TypeScript server kept one release as the way back, then removed | 5,500 (`packages/testing`) | R9.2, R9.3, R9.4, R7, R6 | 03 | The React+Rust pairing passes the whole suite |

R9.1, R9.3 and R9.4 are done in HE-141, with R9.2's `Releases` and `Service` (which R9.1's `admin.*` needs), and the
phone's pairing (HE-91's `Devices`, which the phone app needs of a host and R8.2 had not brought):

- **`HUNTAWAY_IMPL=rust`** in `apps/server/bin/huntaway`: every subcommand and hook execs `huntaway-rs`
  (`$HUNTAWAY_RS_BIN`, else a Rust release's `huntaway-rs` beside the launcher, else the checkout's
  `target/debug/huntaway-rs`); `serve` runs it in node's place under the launcher's loop, so restarts, crashes and an
  Update's exec go as they do for node. A TypeScript release package (`server/` beside the launcher) runs its own
  server whatever the variable says (a Rust host no longer updates onto one: R9.2's release updates below).
  `scripts/test-server.sh` keeps the variable, builds `huntaway-rs` for it, and seeds a Rust host over its RPC.
- **R9.3, the command line** (`huntaway-server::cli`): effect/cli's lexer, parser, values, help and refusals
  (`cli::parse`, `cli::help`) over `bin.ts`'s commands, so `huntaway-rs` takes and refuses the same command lines with
  the same words and exit codes; `serve`, `token`, `rpc` (`--list` is `CliRpcs`; a payload is checked as the server
  decodes it, now with where in it, `Expected string\n  at ["id"]`, on the server too), `ssh-host`, `install-service`
  (the unit's text, never installed by a test), `telemetry`, `google-auth` (the loopback PKCE flow, against a fake
  token endpoint in its tests) and `import-legacy`, which says it isn't ported (05, Q9). `methods` and `seed` are
  the Rust server's own, unlisted. Not ported: `--wizard` and `--completions`' scripts (they say so). Checked by
  `scripts/cli-diff.mjs`: 89 cases the same on both launchers (help of every command, refusals, versions, `rpc`
  against a dead, far, live-port and real test server, `ssh-host`, `token`), 3 known (`import-legacy`, `--wizard`,
  `--completions zsh`); `google-auth`'s stdout isn't compared (the TypeScript also prints a stack trace there).
- **R9.1, restarts and updates** (`huntaway-update`): `supervisor` (the restart file, exit 75, `started`, the
  launcher's going), `restarts` (the one job, `restart` and `restart_log` events), `updater` (`admin.status` with the
  checkout's, the deployment's, the release's and the service's fields; Rebuild & restart, which builds the web UI,
  then `cargo build -p huntaway-server` in `rust/` and `cargo build -p ia-shim` at the top, then execs `bin/huntaway`; `--update-from`; a hub's bundle or
  commit; `body_for`), `releases` (GitHub's list from `HUNTAWAY_RELEASE_API`, the download with `release_download`
  progress, sha256, the tarball's rules, the smoke test, staging, Update, Roll back, `settle`, `exec_installed` at
  startup) and `service` (the unit, status, install, the hand-over, behind a `Systemd` trait). `HostUpdates` (a hub's
  push to a linked host, `hub.hosts.pushUpdate`) sends `body_for` to the host's `admin.update` over R8.1's links. Checked by the cases of Supervisor.test.ts,
  Restarts', Service.test.ts, releases/rules.test.ts and Updater.test.ts (but `buildsShim`, which a cargo rebuild has no
  use for), wire cases (`admin.*`'s refusals) and `launcher.test.ts`, `releases.test.ts` and `server.test.ts` with
  `HUNTAWAY_IMPL=rust` (below).
- **R9.4, rehearsal folders** (`rpc::readonly`, `serve_read_only` in `main.rs`): `AuthReadOnly`, every change and
  every RPC of a group without reads refused by its route, `public.*`, `hub.hosts.*`, `hub.devices.*`, `speech.*` and
  the guide's read-only answers, 127.0.0.1 unless `--host`, the RPC, health and UI routes only, and none of the
  board's loops. Checked by `scripts/rehearsal-check.mjs` (an imported folder from `@huntaway/testing`, served by
  each host through the launcher: every read and change of the contract, the tokens, `host.info`, and the
  repository and old folder byte for byte as they were after; 245 of 250 outcomes the same, the others reads the Rust
  host doesn't serve yet: `board.previewStatus`, `projects.systemPrompt`, `workflows.*`), the route
  and session cases of ReadOnlyMain.test.ts, and `rehearsal.test.ts` with `HUNTAWAY_IMPL=rust`.
- **R9.2, the Rust release** (`scripts/package-rust.sh`, checked by `scripts/package-rust-check.sh`; the release
  workflow's `rust` job): the TypeScript package's layout and rules (one top folder, files and folders only, no links,
  `huntaway`, `ia-shim` and `ui/index.html`, `build.json` with the version and commit, a `.sha256`), with
  `huntaway-rs` (release profile, LLVM), the hook programs (`approval-hook`, `gh-hook`, `gh-run`), the speech worker
  (transcribe.cpp's library isn't packaged: `TRANSCRIBE_LIBRARY` names it, else voice input says there's none), `ui/`
  (the React build, which the Rust server serves at `/`), `web/` (the GPUI web build, wasm-opt'd where binaryen is
  installed), `skills/`, and the plugin host (`plugin-host/`: apps/plugin-host and `@huntaway/plugin` compiled to .js,
  its production node_modules) with the Node it runs on (`node/`, optional: without it, a host's Node 24 on the PATH,
  else no plugins). The package's `huntaway` is the launcher with a preamble: `HUNTAWAY_IMPL=rust` whatever the environment says, its own
  `huntaway-rs` whatever `HUNTAWAY_RS_BIN` says, and `HUNTAWAY_PLUGIN_HOST`/`HUNTAWAY_NODE` at its plugin host and
  Node whatever the environment says, which it doesn't pass on to the release it execs, nor `install-service` to a
  unit ([06-switch.md](06-switch.md#a-host-installed-from-a-release); `scripts/package-rust-test.sh`) (the launcher itself takes a Rust release only with `HUNTAWAY_IMPL=rust`; a later change can make it take
  `huntaway-rs` beside it with no `server/` as Rust, and the preamble goes). The workflow attaches it as
  `huntaway-rs-server-<v>-<os>-<arch>.tar.gz`, which Rust hosts update from (below). Checked: the package built here (`--version` with no `HUNTAWAY_IMPL`, served on a free port
  and a fresh folder, `/api/health`'s version and commit, the UI, the docs plugin started from `plugin-host/`, the
  approval hook through `huntaway` and on its own), a TypeScript host and a Rust host each updated onto it from a fake GitHub (checked, downloaded, smoke-tested,
  staged, Update exec'd it as the same process and it settled as current, Roll back went back), and `releases.test.ts` with
  `HUNTAWAY_IMPL=rust`. The workflow's YAML is not run here.
- **Release updates on a Rust host** (HE-141, after R9.2): the Rust host's `Releases` takes a release's
  `huntaway-rs-server-<v>-<platform>.tar.gz` (`rules::RUST_PACKAGE`; `offered`/`pick` take the package name) and
  never its `huntaway-server-…`, and keeps what it downloads in `<data dir>/app-rs/` (`releases::APP_DIR`, its own
  `state.json`) rather than the TypeScript host's `app/`, so on a folder both have run on neither execs, stages over,
  prunes or rolls back to the other's releases, and startup's "exec the release it last updated to when newer" only
  looks at its own kind. A release folder counts as complete for it only with `huntaway-rs` in it (a TypeScript
  package under the Rust name is refused at staging). A hub's push (`hub.hosts.pushUpdate`) sends the hub's version
  as before; the host updates onto that version's package of its own kind, and says when the release has none ("release
  v has no huntaway-rs-server-v-linux-x64.tar.gz with a sha256, the package this host updates from"). The TypeScript
  host is unchanged. `scripts/install-release-host.sh --rust` prints its commands with `HUNTAWAY_RELEASE_UPDATES` now.
  Checked: `huntaway-update`'s tests (the asset choice for each kind, startup ignoring `app/` and TypeScript folders,
  a check against a fake GitHub staging the Rust package of a release with both into `app-rs/`, refusing a
  TypeScript server under the Rust name, and a hub's push of a version with and without a Rust package);
  `releases.test.ts` with and without `HUNTAWAY_IMPL=rust`, whose fake releases now carry both packages (the other
  kind's never comes up): each host checks, stages its own kind into its own folder, Update execs it as the same
  process and it settles, broken releases are refused or marked bad, and Roll back goes back to the installed server;
  `install-release-host-test.sh`. The desktop app isn't in it yet (`HUNTAWAY_PACKAGE_DESKTOP=1`
  adds it; the release keeps the Electron app until G6.2's gaps close, 02-ui.md).
- **The phone**: `Devices` (`public.pair`, `hub.devices.*`, a device's `read`/`operate` session) in
  `huntaway-server::devices`. `scripts/phone-check.mjs` pairs apps/mobile's web build with a Rust host by PIN and
  finds the demo board's tasks in its Tasks tab. Through a hub's relay (R8.1) too, its socket ended on
  unpairing; its own open streams on the host (a `board.watch`) end on unpairing too since R8.2.

`pnpm test:e2e` with `HUNTAWAY_IMPL=rust` (each server, its restarts included, `huntaway-rs` under the launcher), after
merging R8.1 and R8.3's hosts: 43 of 50 pass (20 of 25 files whole, `hosts.test.ts` but its SSH case, and 3 of
`launcher.test.ts`'s 5). `hub.hosts.pushUpdate` (a hub's push, the up-to-date, ahead and other-branch hosts, 24 at
once) and `hosts-devices.test.ts` (a phone paired by PIN on the hub, its session there and through the relay on the
linked host, its relayed socket ended on unpairing) pass. With R8.2, 48 of 50 pass (24 of 25 files whole; every
`hosts-*` file, 17 tests: `hosts.test.ts`'s SSH case, `hosts-assistant`, `hosts-tools`' 2 and `hosts-mesh`'s chain
too). The 2 that fail are `launcher.test.ts`'s two that stand a fake program in for node with `HUNTAWAY_NODE` (they test the shell's loop,
which `HUNTAWAY_IMPL=rust` gives `huntaway-rs` instead; they pass on the TypeScript server).

R9.5's code is built in HE-141; the switch on each machine is the user's ([06-switch.md](06-switch.md): a checkout's
`HUNTAWAY_IMPL=rust`, a release's `scripts/install-release-host.sh --rust`, and back):

- **The fakes**: `huntaway-testing` (rust/testing, [01-crates.md](01-crates.md#as-built-in-r95-the-fakes-huntaway-testing)):
  `fake-codex`, `fake-acp`, the codex adapter test's fake app-server and `fake-ssh` in Rust, held to the Node ones
  line for line; `HUNTAWAY_FAKES=rust` (or no `node`) gives them to `codex_adapter.rs`, `acp_adapter.rs`, `hosts.rs`'s
  SSH case and `tests/parity/{runs-flow,runs-swap,models-setup}.sh`. fake-claude, fake-gh, fake-docker and
  fake-cua-driver had Rust twins already (in their areas' crates); `test-server.sh` still gives both hosts the Node
  ones, the same fake for both.
- **The verification** ([03-testing.md](03-testing.md#the-switch-r95-and-g63)): every e2e file but `launcher.test.ts`'s
  two `HUNTAWAY_NODE` cases (48 of 50) with `HUNTAWAY_IMPL=rust`, after fixing a steer written twice; wire-diff (1069
  same, 0 missing), mcp-diff, folder-swap, hosts-pairs, runs-flow (Claude, Codex, ACP) and runs-swap (every mode) the
  same; cli-diff 89 same and 3 known; the rehearsal check passing with 5 reads the Rust host doesn't serve on a
  rehearsal. The React+Rust pairing (`HUNTAWAY_IMPL=rust pnpm test:ui`): all 120 files, since `projects.systemPrompt`
  and `projects.setupThread` (`huntaway-board`'s `projects::setup`, the server's `rpc/projects.rs`, with wire cases)
  are served.
- **Not done**: the TypeScript server's removal (one release after the switch: [06-switch.md](06-switch.md#the-last-step-one-release-later)),
  and publishing the Rust package under the `huntaway-server` name, which moves every TypeScript release host onto it
  (it keeps its `huntaway-rs-server` name too, which Rust hosts update from; [06-switch.md](06-switch.md#the-last-step-one-release-later)).

## G0: the UI's foundation

G0.1 is R0.4, the skeleton. In HE-141, G0.2 is built (`rust/client`, with the GPUI board following a TS server's board
live: a title changed with `huntaway rpc tasks.update` redraws in a few milliseconds, and a server restart is followed)
and G0.3 in part: routes, storage, the token, the title and icon, visibility and focus, the frames layer, and the
accessibility mirror with the pairings' harness switch and CI job ([02-ui.md](02-ui.md#as-built-the-accessibility-mirror-g03),
[03-testing.md](03-testing.md#as-built-the-pairings-g03)); not yet notifications or the file input
([02-ui.md](02-ui.md#as-built-the-client-and-the-browsers-side-g02-g03)).

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G0.2 | huntaway-client | Sessions (one per host, reconnect, relayed), the board model (`applyBoardEvent`, optimistic moves), threads (windows, pages, the reducer), queries, mutations, invalidation; the socket trait (web and native) | 4,000 (`packages/client`, `apps/web/src/state`) | R0.4, R1.3 | — | `packages/client`'s cases; a board followed live from the TypeScript server |
| G0.3 | The browser's side | `router.ts` with its cases, storage under the same keys, **the accessibility mirror** with pointer forwarding, **the frames layer** with clipping, notifications, the file input | 800, and new | R0.4 | — | A `tests/ui` file clicks and types through the mirror; a frame under a menu is clipped |
| G0.4 | Theme, fonts, icons | The `Theme` from `index.css` and `theme.ts`, the bundled fonts, lucide's icons, `tw2gpui.mjs`; the token screen | 450 | R0.5 | token screen (1.5 %) | The first screen under its threshold |

## G1: widgets

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G1.1 | Primitives | `ui/`: controls, `Modal`, `ContextMenu`, `Select`, `Help`, `Loading`, status, time, links, `AgentIcon`; scroll areas, tooltips, images | 2,000, and new | G0.4 | a page of every primitive, both apps (1.5 %) | Keyboard and focus as the React ones |
| G1.2 | Text input | `TextField`, `TextArea` (selection, IME, undo, clipboard, auto-grow), the `@`, `/` and template completions | 800, and new | G1.1 | the composer empty, with a completion open (1.5 %) | IME composition checked in Chromium |
| G1.3 | Markdown, code, selection | `comrak` to elements, `syntect` on shiki's grammars and the board's theme, `SelectableText` | 600, and new | G1.1 | a Markdown page with every element, code in five languages (3 %, 4 %) | Tokens split as shiki's on the fixtures |

## G2: the board

In HE-141, G2.1 and G2.2 are built in part ([02-ui.md](02-ui.md#as-built-the-board-g21-g22)): the shell with its routes,
drawer and page shortcuts, the sidebar, and the board's columns, cards, list, toolbar, drag and drop and lasso, all on
huntaway-client's board, with the other pages and the task view as placeholders. Fourteen screens compare under their
thresholds (`tests/parity/ui-cases.json`). A card dragged to another column, within one and onto Ready for merge, with
Playwright's mouse on each UI against a TypeScript `--demo` server of its own, left the same `tasks.list` (status and
position of every task) on both; `huntaway-ui`'s tests drag, click and lasso on the demo fixture under GPUI's test
platform. Not yet: the `tests/ui` files (they need G0.3's accessibility mirror), and what 02-ui.md lists as not built.

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G2.1 | Shell and sidebar | `App.tsx`, the shell, `Sidebar`, `sidebar/`, notifications and push, `AgentsPill`, the move and title modals, errors, `shortcuts.ts`, page shortcuts | 3,800 | G0.2, G0.3, G1.1 | sidebar open and folded, notifications, phone menu (1.5 %) | Its `tests/ui` files in the GPUI+TypeScript pairing |
| G2.2 | Columns and cards | `Board`, `TaskBoard`, `taskBoard/`, `TaskCard`, `BoardControls`, `boardQuery`, `taskOrder`, `Lasso`, the confirm dialogs, `Dependencies`, `boardHelpers`; drag and drop | 4,200 | G2.1 | the demo board; filtered; a card dragged; the lasso; the phone board (2 %) | The board's `tests/ui` files |
| G2.3 | Stacks, pens, sets, graph | `StackCard`, `stacks`, `StackedOn`, `MergesInto`, `MergeWork`, `Pens`, `penModel`, `Sets`, `Fanout`, `GraphView` | 3,200 | G2.2 | a stack open, the pens tab, the graph view (2 %) | Their `tests/ui` files |
| G2.4 | New task | `newTask/`, `NewTaskModal`, attachments by picker, paste and drop | 2,200 | G1.2, G2.1 | empty; filled with an attachment; the phone sheet (1.5 %) | Its `tests/ui` files |

In HE-141, G2.3 and G2.4 are built in part, apart from the board's own files ([02-ui.md](02-ui.md#as-built-stacks-pens-the-graph-and-the-new-task-dialog-g23-g24)):
the pens' tabs, gathered stacks and their cards, the graph view, the set and fanout badges, and the new task dialog
with its tokens, completions, attachments and `tasks.create`. Their screens are in `tests/parity/ui-cases.json` with
the mismatch measured, over the thresholds above while the board behind them (G2.1, G2.2) and the dialog's blurred
backdrop differ; what's left of each row is listed there.

## G3: a task

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G3.1 | Task view | `TaskView`, `view/` and `details/`, the title, tabs and panes, `ExternalLinks`, `Thread.tsx`'s frame | 3,500 | G2.1 | Details of a task with a pull request; the panes resized (1.5 %) | Its `tests/ui` files |
| G3.2 | The thread | `ItemList`, `items`, `itemModel`, `threadModel`, `tools`, `turnFold`, `subagents`, `Background`, task refs and doc links | 2,800 | G3.1, G1.3 | a running turn, tool groups folded and open, a subagent, a long thread scrolled (3 %) | The thread's `tests/ui` files |
| G3.3 | Cards and replies | `requestCards`, `approvalDetails`, the connection, sign-in, suggestion and quiz cards, A2UI replies (`a2ui/`), HTML pages and mail drafts in frames | 3,000 | G3.2, G0.3 | an approval, a question, an A2UI reply, an HTML page (3 %) | `permissions`, `htmlPage` and their files |
| G3.4 | The composer | `Composer`, `drafts`, `ModeSelect`, `ModelEffort`, `Attachments`, dictation (`Dictation`, `speech/recorder`) | 1,500 | G3.2, G1.2 | empty, a draft, attachments, the mode menu, recording (1.5 %) | The composer's files |
| G3.5 | Review, rewind, documents | `Review`, `Reviewers`, `Rewind`, `Context`, `ContextStats`, `Document` with `planTheme` and `htmlFrame` in frames, Mermaid | 2,700 | G3.2, R7.7 | a review, rewind, a plan, context stats (3 %) | Their files |
| G3.6 | Terminal, browser, desktop | `huntaway-term` on `alacritty_terminal`; `Terminal`, `BrowserStream`, `BrowserBar`, `Desktop`; the streams drawn and driven | 1,400, and new | G3.1 | a terminal with output; the browser tab (stream masked) (4 %) | The terminal and browser files |
| G3.7 | Assistant and its pages | `AssistantPage`, `Memory`, `Brief`, `GoogleCard`, `Routines`, `Workflows`, `Reminders`, `ActionLog`, `ApprovalRules`, `WorktreeSetup` | 2,600 | G3.2 | the assistant, memory, brief (3 %) | Their files |

G3.6, as built in HE-141 ([02-ui.md](02-ui.md#as-built-the-terminal-the-browser-and-the-desktop-view-g36)):
`huntaway-term` is on `vte` and a grid of ours, not `alacritty_terminal`, which doesn't build for wasm32; the terminal,
the browser (masked) and the desktop view compared at 1.97 %, 1.53 % and 1.12 %
([03-testing.md](03-testing.md#the-terminal-the-browser-and-the-desktop-view)). Left: the open tools kept across a
reload, OSC 8 links and an input method's marked text in the terminal, and the browser and desktop on the Rust host
(R7's).

G3.2, as built in HE-141 ([02-ui.md](02-ui.md#as-built-the-thread-g32)): `huntaway_ui::ThreadView`, compared on nine
screens ([03-testing.md](03-testing.md#the-thread); `thread.tools` at 3.14 %, over the 3 %, and why). Left of its row:
a published document's
link under its call, task keys and document links that open something, and the thread's `tests/ui` files (its cases
are the model's unit tests and the screens so far).

G3.4, as built in HE-141 ([02-ui.md](02-ui.md#as-built-the-composer-g34)): `huntaway_ui::composer`, compared on six
screens ([03-testing.md](03-testing.md#the-composer): the `@` list, the `/` menu and the phone over 1.5 %, and why;
recording by hand), and the background banner over it. Left of its row: `/rewind` (G3.5), summaries over the composer, a Codex
or ACP config's own models, and the composer's `tests/ui` files.
G3.5, as built in HE-141 ([02-ui.md](02-ui.md#as-built-the-review-rewinding-and-the-context-g35)): `huntaway_ui::review`,
the Review tab, the summaries over the composer, the context pill, rewinding from the thread and `/rewind` (the documents
part is R7.2's, above), compared on eleven screens on a TS host and the Rust host, all under 2.1 %
([03-testing.md](03-testing.md#the-review-rewinding-and-the-context)); a rewind done on the GPUI page left the same
checkpoints and thread as one on the React page. Left of its row: the review thread's own view, `ReviewVerdict`, and
the HTML page's frame and Mermaid in a document (G0.3/G3.3, G4.3).
G3.3, as built in HE-141 ([02-ui.md](02-ui.md#as-built-cards-replies-and-frames-g33)): the cards in
`rust/ui/src/thread/cards/`, A2UI replies on huntaway-a2ui's `ThreadSurfaces`, HTML pages in frames
(`huntaway_ui::frames`, hosted by rust/web), compared on six screens ([03-testing.md](03-testing.md#the-thread), all
under 3 %), and answered the same as on the React page. Left of its row: mail drafts (the drafts experiment), a quiz's
mark, and what 02-ui.md lists as not done.

## G4: code

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G4.1 | Changes tab | `changes/`: the tree of changes, `DiffLines` virtual, compare, line comments, highlighting | 2,950 | G3.1, G1.3 | a diff split and unified, a comment, a large diff scrolled (4 %) | The Changes tab's files |
| G4.2 | Code tab | `code/`: the file tree, the file view, symbols | 1,100 | G3.1, G1.3 | a tree and a file (4 %) | Its files |
| G4.3 | Learning and the editor | `learning/`, `huntaway-editor` in place of Monaco, its LSP client over the ticket socket, Mermaid through the host | 2,950, and new (the editor) | G1.3, G1.2 | the learn page, a subject, a guide page with an editor (3 %, 4 %) | `guide`, `learning` files |

In HE-141, G4.1 and G4.2 are built but for the compare view (`Compare.tsx`, the fanout's tasks side by side, opened
from a card's model badge: it goes with the board's fanout, G2.3's rest) ([02-ui.md](02-ui.md#as-built-the-changes-and-code-tabs-g41-g42)).
Their six screens (`changes.*`, `code.*` in `tests/parity/ui-cases.json`, on a `--seed --demo` server with
`tests/parity/ui-seed-code.sh` run on it) measure 0.75 % to 3.38 %, under the 4 % of the row.

In HE-141, G4.3 is built ([02-ui.md](02-ui.md#as-built-learning-and-the-code-editor-g43)): the Learn pages, New
subject, a subject's page with its column and its guide as a tab, the guide's pages with their questions, answers and
Mermaid diagrams, and huntaway-editor's `CodeEditor` with its language server client in place of Monaco; a quiz card's
code box indents with Tab. Its ten screens (`learn.*`, [03-testing.md](03-testing.md#learning-and-the-code-editor))
measure 0.47 % to 1.83 %, under the 3 % and 4 % of the row. Left of its row: what 02-ui.md lists as not built.

## G5: settings

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G5.1 | Hosts and server | `settings/hosts/`, `settings/server/`, `HostPage`, `Hosts`, `Network`, `Server`, `HostDesktop`, versions, onboarding; the pairing QR | 3,700 | G2.1 | each tab (1.5 %) | Their files |
| G5.2 | Projects and agents | `settings/project/`, `settings/agentTools/`, `AgentTools`, `AgentStepTools`, `ClaudeConfigs`, `Assistants`, `ArchivedProjects`, `NewProjectModal`, `DirPicker`, `GithubRepos`, `TemplateField`, `Voice`, `Experiments`, `Shortcuts`, `Plugins` | 4,400 | G2.1, G1.2 | each tab (1.5 %) | Their files |
| G5.3 | Automations and workflows | `settings/automations/`, `settings/workflows/` with the canvas editor (pan, zoom, drag) | 4,200 | G2.1 | the list, an automation, the canvas at two zooms (2 %) | Their files |
| G5.4 | Analytics and usage | `settings/analytics/`, `Analytics`, `TokenStats`, `DiskUsage`, `Usage`, `Telemetry`, the charts | 4,000 | G2.1 | each chart on the demo data (3 %) | Their files |
| G5.5 | Spaces, sign-ins, plugin pages | `HostSpaces`, `SiteSignIns`, `TeleportDialog`, `Guide`, `plugins/` (`PluginFrame`, `PluginPage`), `Settings.tsx` | 1,700 | G0.3, G2.1 | the docs plugin's pages, the guide (1 % outside the frame) | Their files |

In HE-141, G5.1 and G5.2 are built in part ([02-ui.md](02-ui.md#as-built-settings-a-hosts-page-and-a-projects-settings-g51-g52)):
every settings tab (Hosts, Profiles, Archived projects, Agent configs, Skills and MCP, Plugins, Assistant,
Notifications, Keyboard shortcuts, Voice input, Server, Network access, Experiments), a host's page with its telemetry,
a project's settings (all but Skills and MCP, and G5.3's Workflows and Automations), and the profile and agent config
forms. Their screens are in `tests/parity/ui-cases.json` (`settings.*`, `project.*`, and `agents.*` on a `--demo
--fake-claude` server of their own); four are over 1.5 % and say why. What's left of the rows is listed in 02-ui.md.
G5.3's automations half is built too ([02-ui.md](02-ui.md#as-built-a-projects-automations-g53-its-automations-half)):
a project's Automations section, its editor and test delivery (`project.automations*`, under 1.2 %); and its
workflows half ([02-ui.md](02-ui.md#as-built-a-projects-workflows-g53-its-workflows-half)): the Workflows section, the
canvas editor and a task's workflow tabs (`project.workflows*`, `task.workflow-run`, under 1.6 %).
G5.5 is built: the guide (Guide.tsx, [02-ui.md](02-ui.md#as-built-the-guide-g55): `guide*`, 3.31 % to 5.34 %, 0.01 % to
0.03 % outside text, over the text screens' 3 % for lines broken inside inline code and glyph edges), the plugins' pages ([02-ui.md](02-ui.md#as-built-plugin-pages-g55)) and
a host's Spaces, site sign-ins and teleport ([02-ui.md](02-ui.md#as-built-spaces-site-sign-ins-and-teleport-g55):
`spaces.*` in `tests/parity/ui-cases.json`, under 1.5 % but Bring sign-ins, 1.58 % behind the React page's backdrop
blur).

## G6: the UI switch

| Task | Title | Does | Size | Needs | Screens (threshold) | Done when |
| --- | --- | --- | ---: | --- | --- | --- |
| G6.1 | Phone layout | Every screen at 390×844 with touch; long press, touch scrolling | — | G5 | every screen's phone state | The phone screens under threshold |
| G6.2 | Desktop app | `huntaway-desktop` in place of Electron (05, Q7: decided as proposed) | 3,300 (`apps/desktop`) | G5, R9.2 | the progress page | `Servers`' cases; a window on a started server |

G6.2 is built in HE-141 ([02-ui.md](02-ui.md#as-built-the-desktop-app-g62)): the progress page 0.23 % from Electron's,
`Servers`' cases, and a window on a `huntaway-rs` it started; and its own package's updates (Settings → Server's Update
app, `huntaway-desktop --update`: the release's `huntaway-desktop-<v>-<os>-<arch>.tar.gz`, checked by its digest,
swapped in place of the app's folder or `.app`, started, and rolled back if its window doesn't open; the release
workflow's `desktop-rust` job publishes it). Its windows have no title bar of the system's (HE-140) and it forwards
ports itself (HE-154; [02-ui.md](02-ui.md#as-built-the-windows-title-bar-and-forward-port-he-140-he-154)). Not yet the tray, menu, badge, notifications or deep links.
| G6.3 | The UI switch | The GPUI build at `/` on both servers; React behind the cookie for one release, then removed with the TypeScript server | — | G6.1, R9.5 | all | **The GPUI+Rust pairing passes the whole suite and every screen is under threshold** |

G6.1, as built in HE-141 ([02-ui.md](02-ui.md#as-built-the-phone-layout-g61)): touch, the swipe between columns and a
long press, the drawer from every page's menu button, and the phone layouts of the board, its list, menus and search,
the settings, analytics, the task, the composer, New task, the graph and the guide; 36 phone cases
([03-testing.md](03-testing.md#the-phone)), measured 1.16 % to 7.99 % (glyph edges on text-dense phone screens; outside
text 0 % to 3.55 %). Left: the screens 02-ui.md lists, and a card menu's unbuilt items.

G6.3's switch is built in HE-141 ([06-switch.md](06-switch.md#the-ui-the-gpui-build-at--react-behind-a-cookie)): both servers
(apps/server's `StaticUi`, rust/server's `ui::serve`) serve the GPUI build (`web/` of a release, `rust/web/dist`,
`HUNTAWAY_WEB_DIR`) at `/` and the React app to a page whose `huntaway_ui` cookie is `react` (`HUNTAWAY_UI=react` makes
React the default), each build's files whichever the cookie names, `Vary: Cookie`, and an `x-huntaway-ui-builds` header
naming the builds the host has; the GPUI page takes its own origin as its host and its files from the root at any
route; Settings → Experiments → *Use the new UI* in both UIs sets the cookie and reloads; both release packages ship
`web/`; `test-server.sh --ui react|gpui`; `ui-check.mjs` (so `apps/web/tests/ui`) and `ui-compare.mjs`'s React page set
`huntaway_ui=react`, and CI's `ui` jobs run with rust-ui's GPUI build in place. **Its "done when" is met**: the
GPUI+Rust and GPUI+TypeScript pairings pass all 120 files of `apps/web/tests/ui`
([03-testing.md](03-testing.md#as-built-the-pairings-g03); githubClone's dev-server test, React's own, is skipped on the
GPUI page) and every screen of `ui-compare` is under its threshold, on this machine and on GitHub's runners; so the
GPUI build is the default. Left: the React build's removal, a release after the switch.

## Order at a glance

```
R0 ─► R1 ─► R2 ─► R3 ─► R4 ─┬─► R5 ─┬─► R7 (fourteen in parallel) ─┐
                            │       └─► R6                         ├─► R9 ─┐
                            └─► R8 ────────────────────────────────┘       │
R1.3 ─► G0 ─► G1 ─► G2 ─► G3 ─► G4 ─► G5 ─► G6.1 ──────────────────────────┴─► G6.3
```

55 host tasks and 28 UI tasks: 83. The host's tasks replace about 106,000 lines of server and 23,000 of packages; the
UI's about 61,000 lines of components and state, and add what GPUI does not give (text input, selection, Markdown,
the editor, the terminal, the mirror and frames).

## Working on a board while building its replacement

The habits of [13-milestones.md](../13-milestones.md#working-on-a-board-while-building-its-replacement) hold: a pull
request merges the day it opens; a task never stacks on another's branch; one RPC group, one migration, one view per
file, so two tasks rarely edit the same lines. Two more for this port:

- **The TypeScript keeps changing** while the port is written. A feature merged to the TypeScript after its area was
  ported is ported too, in a task of its own, named after the TypeScript task (`HE-<n> in Rust`). A schema change is
  always made in both in one pull request.
- **Freeze before the switch.** From R9.5 and G6.3, new features go into Rust only.
