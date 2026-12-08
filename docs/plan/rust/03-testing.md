# 3. Testing: how the port is held to the TypeScript

The TypeScript server and the React app are the reference, and both keep running until the end of the port. So
unlike the Effect port, which had no old API to compare with ([10-testing.md](../10-testing.md)), this one compares
answers, files and pixels with the reference directly.

## The tiers

| Tier | Where | Runs | Checks |
| --- | --- | --- | --- |
| Wire | `scripts/wire-diff.mjs`, cases in `tests/parity/wire-cases.json` | Node, against two test servers | The same requests to the TypeScript and the Rust server give the same answers and events |
| MCP | `scripts/mcp-diff.mjs`, cases in `tests/parity/mcp-cases.json` | Node, against two test servers | The same MCP requests, with the same runs' secrets, give the same answers |
| Hosts | `scripts/hosts-pairs.mjs` (`--real-sshd`: this machine's ssh and an sshd of its own; else `scripts/fake-ssh.mjs`, `test-server.sh --fake-ssh`) | Node, a hub, a host and the servers they link, in each pairing of the two servers | Links, the relay, settings sync, board tools across hosts, paired devices, the mesh, SSH and dial-in give the same answers and tables in ts-ts, ts-rs, rs-ts and rs-rs, field order included |
| Protocol fixtures | `rust/protocol/tests/` | `cargo test` | Every message recorded from the TypeScript server decodes, and encodes back to the same JSON value |
| Schema | `rust/store/tests/schema.rs` | `cargo test` (runs the TypeScript migrations with Node) | Both sides' migrations make the same `sqlite_schema` |
| Folder | `scripts/folder-swap.sh`, its reads in `tests/parity/folder-cases.json` | Node and both servers | A folder one server wrote is read the same by the other, both ways, a running agent included |
| Ported cases | beside each module, `#[cfg(test)]`, and `rust/<crate>/tests/` | `cargo test`, `tokio::time::pause()` | The cases of the TypeScript tests the module replaces (64,925 lines of server tests) |
| Recorded sessions | `packages/testing/fixtures/threads/` | `cargo test` | The 42 recorded Claude and Codex sessions produce the same items through the Rust translators |
| Prompts | `rust/prompts/tests/` | `cargo test`, fixtures from Node | Every prompt, filled with the same inputs, is the same text, byte for byte |
| Whole server | `apps/server/tests/e2e/` (25 test files), unchanged | Vitest, with `HUNTAWAY_IMPL=rust`, which has `bin/huntaway` exec `huntaway-rs` in place of Node | The TypeScript e2e suite passes against the Rust host, through the launcher |
| Whole app | `apps/web/tests/ui/` (140 files) | Playwright, four pairings (below) | Behaviour, found by text and role |
| Screens | `scripts/ui-compare.mjs`, `tests/parity/ui-cases.json` | Playwright, one server, two pages | The GPUI page looks like the React page: mismatch under each screen's threshold, boxes in place |
| Shim | `rust/shim/tests/` | `cargo test` | As now |

The rules of [10-testing.md](../10-testing.md#tiers) hold for the Rust tests too: no sleeps, no polling loops, no
wall-clock assertions in the unit and service tiers; wait for what the code produces (a `oneshot`, an event, the end
of a task) and move time with tokio's paused clock; a dependency is replaced through its trait, never by an
environment variable read by the code under test.

Tests pass alone and under load (the whole root `cargo test`, several agents building at once):

- A fake program a test writes and runs (a fake gh, claude, codex, docker, a git hook) is written with
  `huntaway_platform::proc::write_executable`, never `fs::write` and a chmod: a file this process writes is open in
  every child another test's thread forks meanwhile, and running it then fails with "Text file busy".
- Where a real process (Chrome, tailcat, a fake's script) is waited for in real time, the wait has a deadline of about
  a minute, spent only when it doesn't come, and says what it was waiting for.
- `tokio::select!` picks among ready branches at random: where two outcomes can be ready together (the desktop pane
  takes a tab and closes its headless page), the branch decides which one it reports.

## Wire

`tests/parity/wire-cases.json` is a list of RPC calls: a method, its payload, the token (the board's, none, or a wrong
one), `as` to keep an answer for later payloads (`"$profiles[name=Default].id"`, `"$tasks[key=DEMO-3].id"`), and
`stream: n` for a subscription (`board.watch`, `hub.hosts.watch`: its first n chunks, then an `Interrupt`).
`wire-diff.mjs` starts a TypeScript test server with `--demo` to make a folder, stops it, and starts a TypeScript and a
Rust test server on two copies of that folder (`test-server.sh --from=`), so both are on their first boot of the same
rows: the same ids, and the board's event numbers both start at 0 (a host numbers events per boot, and the one that
made the demo board has numbered its rows'). `--ts <env> --rust <env>` takes two running servers instead. It runs each
call on both, over HTTP (`POST /api/rpc`, one request a body) and over one websocket per host (Acks for a stream's
chunks), and compares the messages as JSON text, so the order of an object's keys counts, after normalising what may
differ: a test server's data folder in any string (a copied folder's rows name the folder it was copied from), and the
values of the `ignore` keys (`boot`, `boot_id`, `started_at`, `fiberId`). Sequence numbers are compared. A difference
prints the call and each path where the answers part, both values, and fails. A stream is taken over the websocket
only: over HTTP both hosts answer only when the stream ends.

Writes run on both hosts (R2.1 on). What a call made differs between them: a case's `made` (`{"pool": "id"}`, a path
into its answer as `as` reads it) labels each host's value, and from then on it is `<pool>` wherever it appears, in
that case's answers and later ones'; a new row's time is left out with the case's `ignore` (`created_at`). A case's
`events: n` takes the n board events the call published from a `board.watch` with `events_only` the run keeps open on
each host, and compares them with its answer; an event no case asked for is reported with the next case, or at the
end. A write case runs over HTTP only (`transports`), so it writes once. A cases file's `sql` adds rows no RPC makes to
the board both hosts get copies of (the gallery's images, HE-148). `--record` writes those events too. Every
case that publishes events says how many, so none is left to land on a later case as a stray, which would depend on
when it arrived; the watch waits for events as long as its socket is open (a quiet stretch of reads doesn't end it).

`wire-cases.json` runs the reads first, then the settings', profiles' and configs' writes (R2.1), then the cases named
`projects writes: …`, `pens writes: …` and `tasks writes: …` (R2.2 to R2.4), each area's after its own `hello`. These
make rows on each host, so: a payload
string starting with `<data-dir>` names a path in the host's own data folder (a new project's folder), which the answers
normalise back (one starting with `<url>` names a page of the host itself, for `board.previewStatus`); each write
case's `ignore` has the keys of what each host makes on its own (`id`, `created_at`,
`updated_at`, `last_activity_at`, `done_at`, `archived_at`, a pen's `thread_id`, an attachment's `path`, `seq`), and
`"<uuid>"`, which reads every UUID in a string as `<uuid>` (the ids a write makes, those it links to, and the folders
named for them); a write names one transport (`"transports": ["http"]`), so it runs once on each host, its refusals
over both. What the writes told the boards is compared too: a stream case's `as` keeps the values of the chunks it
took, so `board.watch` with `events_only` before an area's writes gives its `hello` (`$hello[0].boot`,
`$hello[0].seq`), and `board.watch` with that `since` after them replays the events the writes made, compared like any
answer (each host's tail keeps the latest event per entity, so a task made and deleted reads as its `task_deleted`).

A case can be a `known` difference, with why (`plugins.list` was one until R7.13 ran the plugins); it is reported apart and
fails the run once the two agree, so it is dropped then. `--host <env> --save <file>` and `--expect <file>` run the
cases on one host and save its answers or compare with saved ones (what `folder-swap.sh` does). `--record <file>`
writes the TypeScript side's messages, one `{case, transport, sent, got, events}` a line, for fixtures under
`rust/protocol/tests/fixtures/` and `rust/server/tests/fixtures/`, which the Rust tests check without Node.

Every RPC group gets at least one case in the task that ports it, covering its errors as well as its answers: an
`Unauthorized`, a `Forbidden` for a missing scope, a `NotFound`, an `Invalid`.

A method the Rust host does not serve yet is reported as **missing**, apart from the differences. Since R1.5 the Rust
host answers a method the contract has but it doesn't serve with the contract's `Unavailable` (`what: "<method> on the
Rust host"`), after decoding its payload and checking its session as for one it serves (`rpc/catalog.rs`): the error
the TS server gives for a feature a host can't give, which the web app shows as "<What>: <reason>". A method the
contract doesn't have is still Effect's unknown tag (a `Die`, "Unknown request tag: <method>"), which `wire-diff.mjs`
takes as missing too. `huntaway-rs methods` lists the catalog: each method's tag, scope, and `served` or
`unavailable`. Missing fails the run with `--fail-missing`, which CI passes: its cases are all methods the Rust host
serves, so one that stops answering fails, and a cases file of methods still to come can be run without it to see
what is left (`tests/parity/wire-cases-later.json`: the reads of R1.4's groups that reach unported areas).
**A real repository** (R5.2): the demo board's projects are folders the copies don't have, so `wire-cases.json` sees
only the git methods' refusals. `tests/parity/git-wire.sh` makes a fixture on a TypeScript test server (`--seed --demo
--fake-claude`, no reviews or summaries): a task's worktree in the seeded project's repository, two turns of the fake
agent that change files while they run (each with its checkpoint), then a stash and staged, unstaged, untracked and
ignored files; it stops the server by PID once its runs have ended, keeping its folder (the repository and worktree are
in it), and keeps a copy to restore it from. Then three checks, each failing the script on a difference: the reads of
`tests/parity/wire-cases-git.json` on a TypeScript and a Rust server on copies of the fixture (both read its one
worktree, so these cases leave it as it was); the writes of `tests/parity/wire-cases-git-writes.json` (stage by patch,
stash and pop, discard, two rewinds, a commit refused), each host on its own fresh fixture, `--save` on the TypeScript
one and `--expect` on the Rust one, a stash's time and commit ignored; and the folder, where the Rust host rewinds and
a TypeScript host on a copy of the folder it ran on reads the same turns and diffs (its checkpoint row and ref).
**The fake GitHub** (R5.3): `wire-diff.mjs` and `mcp-diff.mjs` start both hosts with `--fake-gh`, each over its own
copy of `tests/parity/mcp-github.json` (accounts, organizations, repositories, stacked pull requests, an issue, a run),
so no case ever runs the machine's gh; `profiles.githubAccounts` and `profiles.githubRepos` (lists, searches, an
account, a refusal) are among `wire-cases.json`'s. `tests/parity/pr-wire.sh` makes tasks whose pull requests (on
`tests/parity/pr-wire-gh.json`) fail, are closed, pending, unreadable or not there; the TypeScript host keeps #4's
checks (Fix broken checks), then a TypeScript and a Rust host on copies give the same `tasks.get`, `tasks.fixChecks`
and `tasks.unmerged` (a pending pull request's checks written, with its event), and a TypeScript host on the folder the
Rust host wrote reads the checks it kept. Below the wire, `rust/git/tests/golden_github.rs` runs the TypeScript
github area under node (`tests/golden/github.ts`): 238 questions to its pure parts (the tools' commands, targets, a
pull request read from GitHub's answer, what is news, logs, the merged watcher's query, approvals) and 33 `Gh`
operations over two copies of one fake GitHub behind a recorder of every gh call's arguments and GitHub and git
variables: the same answers, the same calls with the same environment, and the same states after.

**Push** (R7.11): `wire-cases.json` subscribes a device at 127.0.0.1's port 9 (nothing listens, so no real push
service is reached), changes it, tests it (both hosts word the failure as Effect's `HttpClient` does) and removes it;
the board's public key is each host's own. `scripts/push-wire.mjs --ts <env> --rust <env> [--run]` (two
`--seed --fake-claude` servers) subscribes a device of fresh keys on each host at one recording endpoint it runs, and
compares what arrives, decrypted: a test push, and with `--run` what a fake agent's run's end pushes ("Ready to
review", after its grace). **Telemetry**: its cases set a ClickHouse on the closed port, refuse bad URLs and names,
test one that isn't there, and turn it off; no test reaches a real ClickHouse (the crates' tests run a fake one).

A method the Rust host does not serve yet is reported as **missing**, apart from the differences: the Rust host
answers it as Effect's server answers an unknown tag (a `Die`, "Unknown request tag: <method>"), which the React app
takes as a host that needs an update (rpc.rs; [05-protocol.md](../05-protocol.md)). `wire-diff.mjs` also takes the
contract's `Unavailable` with `what: "<method> on the Rust host"` as missing, should the Rust host answer that
instead. Missing fails the run with `--fail-missing`, which CI passes: its cases are all methods the Rust host serves,
so one that stops answering fails, and a cases file of methods still to come can be run without it to see what is
left.

**R7.14's cases** (`tests/parity/r714-wire.sh`, over `tests/parity/wire-cases-r714.json`) need a fixture of their own:
a TypeScript test server (`--seed --no-agents --fake-gh`, its "test" config on an empty folder) with three tasks made
from one prompt, configs on folders of their own and two projects on repositories of their own (one moved outside the
board). Both hosts run over the fake gh (o/r cloned from a folder of the script's) and **the fake Asana**, rust/board's
`fake-asana` binary on a free port given as `$HUNTAWAY_ASANA_URL` (the same data and answers as
packages/testing/bin/fake-asana.ts). The TypeScript host on the fixture saves its answers, the fixture is restored, the
Rust host must give the same (72 answers over both transports, each write with its event count): Asana's search and
token check, `configs.exportArchive`/`importArchive` (an archive's bytes aside: tar stages the login with the time it
was read), `tasks.fanout`/`pickFanout`, `projects.clone`/`createOnGithub`, and relocation's refusals, a move and a
folder followed. Then a TypeScript host on a copy of the Rust host's folder reads the projects, tasks and profile as
the Rust host read them. `seq` is left out of its events: the TypeScript host publishes one event before the run's
watch opens.

## MCP

The agents' side of the wire (R4.1 on): `scripts/mcp-diff.mjs` runs the requests of `tests/parity/mcp-cases.json`
against a TypeScript and a Rust test server on copies of one demo board, to which it adds the same runs (a task of each
kind, a live run of it, its folder's `mcp-run.json`) once both have started, so the runs' ids and secrets are the same
on both. A case is a request (`body`, `raw` text, or a `tools/call`'s `call`; a method, an `accept`, a
`Last-Event-ID`) to each of its `servers` for each of its `runs` and `auths`; what is compared is the status, the
content type, `allow` and the body as JSON text (an event stream as its events, keepalives and progress left out, the
call's id in an event id as `<call>`). The cases cover `initialize` and `tools/list` for every server and every kind of
caller (a thread, a review, a learning thread, plan mode, a run with the machine's servers and a GitHub account), the
transport's refusals (secrets, servers, runs, methods, batches, bodies) and `tools/call`'s errors (unknown tools, every
kind of argument the schemas refuse, reviewers, plan mode, an ended run, a host it doesn't link, on an event stream
too, a reconnect for a call it never had). `known` differences are reported apart, with why, and fail once they agree:
an assistant's board call (the approval rules, R4.5); the docs plugin's server was one until R7.13 (now its
`tools/list`, `initialize` per kind of run, `resources/list`, `prompts/list` and calls are the same).
Since R4.3/R4.4 the cases call the board's tools too (78 of them): every read tool on the demo board, the thread tools'
refusals, the assistant's tracked work and suggestions, `request_user_input`'s card, waits on the fake GitHub's pull
requests, `wait`'s refusals, a wait that ends at once on a task seen otherwise and one that times out, the changes'
refusals before anything is asked, then the changes in order (a project's prompts, tasks made and started on a host
with no agents, a pen made, used, changed and deleted, a thread's `created_tasks`): 195 requests the same, 0 differ,
1 known (the docs plugin; the assistant's `request_connection` the same since R7.5, its card asked). A case's `ignore` replaces in both answers `<uuid>` (ids the hosts made), `<data-dir>` (each host's folder),
`<id8>` or a regular expression; a tool's JSON text is compared value by value; `--show <regex>` prints the Rust host's
answers. What asks the user (an approval, a wait's command) is left out: the TypeScript host's call would wait for an
answer no one gives; `rust/mcp/tests/board_tools.rs` has those cases with a user that answers.
The gh server's tools (R5.3) are called for real, on the fake GitHub (`--fake-gh` over `tests/parity/mcp-github.json`
on both hosts): views, lists, checks pending, comments, issues, runs and their logs, the API, merges (a stacked level
with merge-async, one below an unmerged level), an account gh isn't signed in to, and the refusals.

The images server's tools (HE-148, HE-153) make images on both hosts in `tests/parity/mcp-cases-images.json`
(`fake_agy: true`: agents on, and `test-server.sh --fake-agy`, packages/testing's `fake-agy` as the host's Antigravity
CLI, in a home of the server's own): whom the server is offered to, images made, edited from the gallery and from files,
attached and removed, a profile's own account, and every refusal. Each case compares the answer, with `events` the board
events it published, and `rpc` cases the rows (`images.list`); `keep` has each host's image id for later cases. A test
server without `--fake-agy` has no Antigravity CLI, so none reaches the user's account. `tests/parity/runs-flow.sh` runs
both hosts with it too, so the runs' launches include the server.

Below it, `rust/mcp/tests/decode.rs` holds the arguments' check to Effect's own messages for thousands of arguments
`rust/mcp/scripts/fixtures.mjs` made from every tool's schema, and `rust/mcp/tests/servers.rs` holds `tools/list` to
the recorded listings, without Node.

## Hooks

`scripts/hooks-diff.mjs` runs each case of `tests/parity/hook-cases.json` (approval-hook, gh-hook, gh-run against
packages/testing's fake gh) through the TypeScript launcher and through `target/debug/huntaway-rs <hook>` (or, with
`--rust-bins`, the hooks' own binaries) and compares exit codes, stdout and stderr byte for byte; `--write-golden` saves
the TypeScript's answers to `tests/parity/hooks-golden.json`, which `rust/hooks/tests/golden.rs` holds the binaries to
without Node (gh-run's cases need Node for the fake gh, and are left out without it).

## Folder

The folder is the format that matters most, because no importer stands between the two servers. `folder-swap.sh`:

1. Starts the TypeScript server on a fresh folder (`--seed --demo`), makes rows through its RPCs (tasks, one depending
   on another, in a pen, labelled, starred, moved and renamed; a project's key changed; a profile's settings; a
   config; the host's settings), restarts it so its reads are a first boot's, and saves its answers to the reads of
   `tests/parity/folder-cases.json` (`wire-diff.mjs --save`): `board.watch`'s snapshot, the lists and gets, a task by
   its project's former key, the settings.
2. Stops it (its folder kept), starts the Rust server on a copy of that folder, makes the same reads, and compares.
3. The reverse: stops it, starts the TypeScript server on a copy of the folder the Rust server ran on, and compares
   again. Until the Rust host writes, this checks only what its start leaves in the folder; when it writes (R2), the
   Rust server makes rows here as the TypeScript one does in step 1, and the TypeScript server reads them.
4. **A run across the switch** is `tests/parity/runs-swap.sh` (R3.5), a script of its own as it needs agents (the
   fake claude) where these steps run none: on a fresh `--seed --fake-claude` folder, the first host starts a task
   whose turn goes on until it is stopped; the server is restarted on the same folder and port as the other host (its
   launch file's binary swapped, `test-server.sh restart`), which re-attaches the run from its saved offset; then it
   steers it, stops it and ends it. TS→TS is the reference; TS→Rust, Rust→TS and Rust→Rust give its task and thread,
   normalized, the same. `rust/runs/examples/run-swap.rs` is the by-hand version (R3.1). With `--review` (R5.4) the
   run that crosses is a reviewer's: the first host starts a task with automatic reviews on and its review (the fake
   claude sleeping 3 s before each reply, `--fake-gh` too), the second re-attaches the reviewer's run, takes its
   `submit_review` and its end, and acts on the review; the task, its thread and the reviewer's are the same all four
   ways.

The generated images (HE-148) are rows no RPC makes: step 1 adds two to the database, the Rust host takes one off its
task and removes the other, and all the hosts list them.

The assistant's morning brief is step 5, on a folder of its own with the fake claude: each host in turn keeps one after a
turn of its assistant, and the next reads it the same (`tests/parity/folder-cases-brief.json`), then changes that day's
version rather than adding one.

Further families of rows (threads, runs, reviews, workflows, automations, documents, attachments, learning, links)
join step 1 and the cases file as the Rust host reads them.

The schema tier and the column cases of [01-crates.md](01-crates.md#the-database-and-the-data-folder) catch most
differences sooner; this tier is what says the two hosts are one.

## Ported cases

A task that ports an area lists the TypeScript test files it covers (`tasks/decide.test.ts`,
`runs/queue.test.ts`, …) and ports their cases onto the Rust services; a dropped case is named in the pull request
with its reason. Tables of cases for pure functions (`decide`, `decideFinish`, `merge/decide`, `workflows/graph`, the
translators) are written as tables in Rust too. `huntaway-testing` gives what `@huntaway/testing` gives: a `TestBoard`
of the whole server's services on an in-memory database and a temp folder, builders, a git repository with a bare
remote, a fake agent for service tests, and the fake GitHub's state. As built (R9.5), it has the fakes only
(`fake-codex`, `fake-acp`, `fake-app-server`, `fake-ssh`, with `HUNTAWAY_FAKES=rust` to choose them,
[01-crates.md](01-crates.md#as-built-in-r95-the-fakes-huntaway-testing)); the helpers stayed in each crate's
`tests/common`.

## The UI checks on the GPUI page

The 140 files of `apps/web/tests/ui` find things by visible text and role and act through Playwright. On the GPUI page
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
`tests/parity/pairings.json` for it, so nothing that passed can fail unnoticed.

### As built: the pairings (G0.3)

`apps/web/tests/ui/harness.mjs` takes the pairing from the environment: `HUNTAWAY_TEST_UI=gpui` starts each test
server with `--ui-dir rust/web/dist` (the GPUI build, which without `?server=` connects to the host that served it) and
gives `ui-check.mjs` `ui: "gpui"` (`--ui gpui`: WebGPU and WebGL on SwiftShader, and `goto` waits for the mirror's first
frame, `<body data-a11y>`, as does a check's own `page.goto` or `reload` of the board in that context: a second tab's
page compiles the 50 MB wasm again, which took longer than a step's 5 s on a GitHub runner); `HUNTAWAY_TEST_HOST=rust`
adds `--rust`. A check that fails keeps its server's log (and the fake agent's) beside its screenshot,
`<tmp>/ui-check-<pid>-<n>-server.log`, which the CI jobs upload with it. `HUNTAWAY_UI_TEST_FILES` (comma-separated names)
runs exactly those files (a name on vitest's command line is a substring filter: `sets.test.mjs` also runs
`workflowPresets.test.mjs`). `tests/parity/pairings.json` lists each pairing's passing files, and the `ui-pairing` job
of `.github/workflows/test.yml` runs them for `react-rust`, `gpui-ts` and `gpui-rust` (after `rust-ui`, whose web
build it takes); `react-ts` is the `ui` job, every file. The first counts, 30 November 2026, all 120 files:

| Pairing | Files passing | Tests passing | What fails |
| --- | ---: | ---: | --- |
| React + TypeScript | 120 | 354 of 355 (1 skipped) | — |
| React + Rust | 109 | 327 | workflows (`workflows.list`/`create` unported: workflows, workflowPresets, workflowWires), Asana links, GitHub clone, `compare` (the worktree's uncommitted change), a host page's login copy, a stack's merge, `confirmErrors`, `systemPromptPreview`, `worktreeSetup` |
| GPUI + TypeScript | 6 | 30 | below |
| GPUI + Rust | 6 | 16 (all of those files') | run on the GPUI + TypeScript files only |

GPUI + TypeScript passes `board`, `liveUpdates`, `hideProjects`, `profileBoard`, `select` and `planTheme`. The other
114 fail on the views more than on the mirror: screens and features the GPUI build doesn't have yet or has differently
(the task page's dialog and side panel, threads' cards and runs, the graph on a project's board, a card's Delete and
Archive, workflows, settings sections, the docs, guide and learning pages), text a view draws without a node yet
(element-typed children, unwrapped `StyledText`, canvas-painted charts), React class names and styles the checks read
(`.animate-slide-in-right`, `.fixed.inset-3`, `div.rounded-xl`), and React DOM details the mirror doesn't give
(`#archived-tasks`, `[data-thread]`, `[data-merge-work]`, `[data-pen-label]`, a filter menu's `menuitemcheckbox`).

The changes, code, review and merge files since (HE-141, one change): `changes`, `code`, `lineComments`, `compare`,
`mergeWork`, `mergesInto`, `fixChecks`, `previewChecks`, `reviewerOptions`, `summarizers`, `worktreeSetup`,
`githubCreate`, `asanaLinks`, `fanout`, `fanoutCodex` and `fanoutConfigs` pass on GPUI + TypeScript and GPUI + Rust
(and `worktreeSetup` on React + Rust, with the Rust host's `projects.setupThread`). What they needed besides the
views' nodes: the mirror keeps a scrolled-out element's box and scrolls it into its scroller to act on it (02-ui.md),
a line of code's pieces as spans at their columns with the highlighter's colours (`code/spans.rs`), the Add project
dialog (`new_project.rs`), the Asana picker (`asana.rs`), New task's harnesses, fan-outs and drafts (`harnesses.rs`),
the merge-work marks and merges-into badges (`board/merge_badges.rs`, `board/reads.rs`) and sections
(`task/merges.rs`), a project's own reviewers and summarizers (`settings/reviewers.rs`) and the worktree setup page
(`worktree_setup.rs`). `githubClone` passes but for its last test, which runs the React app's Vite dev server (its
StrictMode) and so has no GPUI counterpart (skipped on the GPUI page since, below).
Each screen's task adds its nodes ([02-ui.md](02-ui.md#as-built-the-accessibility-mirror-g03)) and its files to the
pairing.

The board's, the sidebar's and the pens' files (HE-141): archiveProjects, archivedTasks, backlogColumn, boardApprovals,
boardBins, boardQuery, boardViews, contextMenuScroll, deleteTask, favoriteProjects, graphPicks, lassoPens,
modalOverflow, moveBackMenu, moveTaskProject, penLabels, penViews, pens, profileSidebar, reminders, selfDrop, sets,
stacks, taskCards, uiPolish and uiState pass on GPUI + TypeScript and GPUI + Rust (and stacks on React + Rust, once a
stack's merge moved and joined each level in one write: CI's react-rust job had read a level in Ready for merge before
it was in the run). narrowLayout passes 10 of its 11 there: "a task opens full screen" reads the page's only
`textarea` (`locator('textarea').inputValue()`), and the GPUI page has two, the composer's mirror and gpui_web's IME
textarea, which the mirror can't take out of the DOM (gpui_web checks it's `document.activeElement`).

Since then the settings' pass ([02-ui.md](02-ui.md#as-built-the-settings-ui-checks-on-the-gpui-page-he-141)) added 16
files to both GPUI pairings: agentTools, hostPage, hostRelease, hostUpdate, nearbyHosts, notifications, plugins,
projectSettings, projectSettingsHelp, proxyConfig, push, releaseUpdate, settingsPanels, skillSources,
systemPromptPreview and telemetry; and hostPage and systemPromptPreview (`projects.systemPrompt` on the Rust host) to
React + Rust. The settings' files that failed on the GPUI page then pass on both GPUI pairings since (HE-141 leftovers):
acpConfig (New task's models of a Codex or ACP config, `configs.models`; a failure says the error's reason, as
`configModelsAtom` does), globalAgentToolsHost (gpui_web's IME textarea is out of the page while a field's mirror has
the keyboard), hosts (the page's socket to a host that went away logged an error for each frame sent while it closed:
frames are dropped until its close event comes) and forkedSkills (a subagent's view kept the thread's keyboard handle
out of the page, so Escape reached nothing).

notifications failed on both GPUI pairings in its first test's two-tab part: in the second tab, "Move to" in a card's
menu was never "stable" for Playwright, and a screenshot of the first tab timed out; the browser had stopped making
frames for the tabs (the native `requestAnimationFrame` Playwright's checks use didn't fire for seconds). The cause:
the shell kept the profile's place (`ia.profilePlaces`, HE-64) on every draw, and two tabs of a profile on different
pages (the first on its task, `?task=`, the second on the board) wrote theirs over each other's for good, each drawing
again on the other's `storage` event. Under `context.clock.install()` the page's `requestAnimationFrame` is the fake
clock's, which doesn't wait for the browser, so both tabs drew a GPUI frame every 16 ms of fake time and flooded
SwiftShader. The shell now keeps a place only when this tab's profile or page moves, as the React app's effect does
(`Shell::kept_place`). It passes on both GPUI pairings since (HE-141 leftovers).

The assistant's, learning's, the docs', automations', workflows' and the task panes' pass (HE-141) added 23 files to
both GPUI pairings: assistant, assistantHost, automations, brief, browser, checkIns, desktop, docLinks, docsEditor,
docsOnLinkedHost, documentCsp, driver, guide, learningGuide, learningHosts, markdownImages, plan, planDiagrams,
routines, terminal, workflowPresets, workflowWires and workflows; and workflows, workflowPresets and workflowWires to
React + Rust (`workflows.*` on the Rust host). driver.test.mjs routes pages of its own in: `goto` waits for the mirror
only on the GPUI page (one whose script loads `huntaway_web.js`). learning passes 5 of its 6: the long quiz ("a
subject from the Learn page, quizzed on every kind of card to known") passed before the thread's virtual-list mirror
came in, and with it a press on a card's field or button late in the thread (after a reload, with the page pinned to
the thread's end) is taken by the column round the rows. A quiz card the list doesn't draw is its `Question N` group
with its pill's words. The documents' Mermaid checks are the slowest on the GPUI page (its start, Mermaid's first
render) and the first to time out on a loaded machine.

learning passes on GPUI + TypeScript since (HE-141 leftovers), and on GPUI + Rust about half the time: a list's
summed height short of the scroll GPUI showed clamped the page's scroller, so its rows sat lower than drawn (the
"I don't know" press missed); and a quiz card that moved as the agent streamed left the press's release on the bare
canvas (the release now follows the press, a11y.js). On the Rust host it still failed about half the time at Q2's code
box (the scroller took the press) or after an answer (the open card undrawn in the mirror). The cause: a list
scroller's node (`a11y::list_scroller`) read the list's scroll and summed height as the view rendered, before the
list's layout in that frame, which scrolls it on to its end when it follows its tail as rows come in. The rows were
placed by their drawn boxes, so the mirror put them off by that much and took the last ones (the open card) for
scrolled out of the list; when that frame was the last drawn for a while (as the Rust host's events came, mostly) it
stayed so, and Playwright's scrolling of it moved GPUI's list wrongly. The node's scroll is read again once the list is
laid out (`Node::list`). That made it pass on GPUI + Rust, but with three GPUI pages at a time both pairings still
failed now and then waiting for the next open card, two more causes in the thread view (`thread/mod.rs`): Playwright
scrolls the thread up to press a card's Answer (the agent's reply is below it), which stops the list following its end,
and (1) each row put in below the screen then (the next card, in front of the working row) moved the thread up by
about a screen (the "keep what's on screen" step for an older page took the working row below the screen for the row
to keep, scrolled to it as the top row, as far as the end allowed, and then that far up again), until it was at its
top; (2) the next card came in below the screen, where a row the list doesn't draw is only its group and pill in the
mirror, without the fields and buttons the React page has in its DOM wherever it's scrolled. Now the keeping only
takes a row on screen, and an open quiz card the list doesn't draw is laid out for the mirror where it would be, with
its fields and buttons (`thread/undrawn.rs`; the thread stays where the user scrolled it, as React's does). learning passes on both GPUI
pairings since: 5 of 5 runs in a row on each, two at a time, and 12 of 12 with three at a time.

A rarer failure of the same file: the New subject dialog's second `fill` went into its first field. A request a11y.js
makes of GPUI (a field's focus) counted as seen by the next frame it read; GPUI can draw a frame after the mirror's
tick in the same animation frame, before the request, and that frame (still with the first field focused) gave the
keyboard back to the IME textarea, which Playwright's typing then reached. `request` now answers the number of the
last frame laid out when GPUI took it, and only a later frame counts.

githubClone's first test released the held `projects.clone` as soon as the dialog showed Cloning… and closed; the
React page sends it in the click, but the GPUI page a moment after (its spawned task), so the release found nothing
held and the clone waited for good. The test now lets it go once it's held (`eventually(held === 1)`). Its last test
runs the React app's Vite dev server (its StrictMode), which has no GPUI counterpart: it's skipped where
`HUNTAWAY_TEST_UI=gpui` (harness.mjs's `UI`). The file passes on both GPUI pairings.

With those, `tests/parity/pairings.json` lists all 120 files for GPUI + TypeScript and GPUI + Rust: notifications,
learning and githubClone each passed 5 of 5 runs in a row on each GPUI pairing, two files at a time.

Files added since are in all four lists too: `windowControls.test.mjs` (HE-140: the desktop app's window buttons,
emulated with Chromium's overlay) and `backgroundBanner.test.mjs` (the banner over the composer and Forward port, with a
listener of the test's own and `--fake-tailcat`), and `selectText.test.mjs` (text selected and copied: a message, a tool's output, a diff, a file)
and `threadFollow.test.mjs` (where a thread is scrolled as it grows, and a subagent's row shown in it).

#### On a CI runner

All 120 files on one runner took gpui-ts 34 minutes and gpui-rust past the job's 40, so `ui-pairing` runs each GPUI
pairing in quarters (vitest's `--shard=i/4` over the pairing's list, by a hash of each file's name: the same quarter on
each host; thirds grew to 25 minutes), 30 minutes a runner; react-rust stays whole. On gpui-ts three files failed there that passed on a desktop
machine. Run as the runner has it (`taskset -c 0-3`, two files at a time, 15 s a step) with busy loops on the same CPUs,
each failed on this machine too, for these causes:

- **learning** waited for its first card's `correct`. Once the agent's long reply pushed Q1 out above the screen, the
  thread's list no longer drew it, and the mirror's nodes of the rows it doesn't draw (`ThreadView::undrawn_rows`)
  were one column after the drawn rows: the first `Question N` group in the page was Q2. The scroller now puts its
  children in the order they're shown (`data-a11y-order`), so that column comes first once it has a row above the
  screen (it stays one column: threadPages finds the rows as the scroller's `div.mx-auto`); an undrawn quiz card
  also has its hint (`quiz-hint`) and its mark's feedback (`quiz-marked`).
- **settingsPanels**' profile dialog closed on the Escape meant for a help. React's help (`useDismiss`) takes Escape on
  the document in the capture phase while it's open, however it opened; the GPUI help took it only while its ? had the
  keyboard, so a help shown by the pointer (or a click that didn't leave the keyboard there) let Escape through to the
  dialog. Each help now intercepts Escape in its window while it's open (`cx.intercept_keystrokes`).
- **threadUpdates**' steer has 3 s (the fake agent's sleep) from the run's start to send its second message. Every frame
  of the running dot's pulse, a spinner or a caret's blink draws the whole window again, which on SwiftShader under
  load took about a second a frame (the page's main thread idle: the GPU process drawing), all the while the agent
  worked; Playwright's clicks wait for two animation frames, so Enter to Working… seen took 1.8 s and the click on the
  composer 2 s. The web build honours `prefers-reduced-motion` (dots, spinners and carets stand still,
  `huntaway_widgets::set_reduced_motion`, `huntaway_editor::set_still_caret`), and the checks' browser contexts ask for
  it (ui-check.mjs's `reducedMotion`, harness.mjs), as `noMotion` makes the React page's animations take no time.
  The page draws nothing while the agent works then (0 frames a second), and Enter to the second send took 1.7 to 3.1 s
  (the click 0.1 to 1.1 s: a press and its release each draw a frame). That is still most of the 3 s: with the machine
  at load 17 to 45 from other work, the steer failed about one run in four on either host, which the runner, with
  nothing else on it, doesn't see. A fake agent that waits for the steered message, rather than a sleep, would take the
  timing out of the check.

The three files, three runs (`taskset -c 0-3`, two at a time, two busy loops on the same CPUs): before, learning and
settingsPanels passed each, threadUpdates' steer failed each (and learning failed in one more run of four); after,
all three passed in 6 of 6. The settings cause on its own, the help shown by the pointer with a field's keyboard and
Escape pressed, closed the dialog 12 times of 12 before and none after. Each third of a pairing, on four CPUs of this
machine two at a time: gpui-ts 12, 14 and 14 minutes, gpui-rust 11, 14 and 11 (the job's 30 have room for a slower
runner and the build).

Two more, rare on the runner (CI run 46360190225), both found again this way (with more busy loops):

- **agentTools**' fast clicks ended with a skill still off (`["beta"]`, `["alpha"]` here). The Skills and MCP tab
  dropped what was clicked once its last save came back, and showed the read from before that save until the list had
  been read again; a switch clicked then built on that read and sent the earlier clicks undone. As the React page's
  `ProjectAgentTools` does, the clicks now show (and later ones build on them) until the read after the saves has come
  (`ToolsTab::wanted`). The file's second check holds those reads to click in that moment: before, `[alpha, beta]`
  each time; after, `[beta]`.
- **notifications**' Ready to review came before its check ("2 !== 1", on GPUI + Rust). The page's clock
  (`context.clock.install()`) also moves with real time, and the 5 s grace was counted from the task's change reaching
  the page: on SwiftShader under load, taking the change in and drawing it was one task of 1 to 4 s on the page's main
  thread, counted unless it fell inside `runFor` (and with the Rust host answering fast, the change mostly came before
  `runFor`). One run showed the note at 7.85 s of the page's time after the change, 1 s of it `runFor`. The check now
  stops the page's clock (`pauseAt`) from the change to its first look, and resumes it after the other 4 s.

Runs (two files at a time on four CPUs, five or six busy loops on them, four such runs side by side): before, agentTools
failed 2 of 34 and notifications 1 of about 60 on GPUI + Rust (notifications 0 of 15 on GPUI + TypeScript); after,
agentTools 0 of 33 and notifications 0 of 53 on GPUI + Rust, and 0 of 19 each on GPUI + TypeScript.

#### The task, thread and composer files

Of the 26 files of a task and its thread (`a2ui`, `completeMenu`, `confirmErrors`, `connectionCard`,
`detailsStatusStart`, `draftCards`, `foldTurns`, `htmlPage`, `itemThread`, `messageBox`, `newTaskAttachments`,
`newTaskTokens`, `permissions`, `rewindCommand`, `signInsCard`, `subagentThread`, `suggestionsCard`, `summaryBar`,
`taskDetails`, `taskPanel`, `taskRefs`, `threadLive`, `threadPages`, `threadUpdates`, `titleRename`, `tokenStats`), 24
pass on GPUI + TypeScript and GPUI + Rust and all 26 on React + Rust (`confirmErrors` there too: it passes as the host
is). Not yet:

- `newTaskTokens` passes on both GPUI pairings since the board's WorktreeSetup page came in (`worktree_setup.rs`).
- `subagentThread` passes since (HE-141 leftovers): the controls' fit (`useControlsFit`) is taken in the frame the
  title is measured in (a notify from inside the render waited for the next input, so after a resize the controls stayed
  beside a title of no width), the row's overflow counts as React's `scrollWidth` does, and the title is measured again
  after an edit; a review thread has its own view (`task::review_thread`, ReviewThreadView.tsx); the Agents list is
  placed within what clips the pill (React's `usePlace`); "Show in thread" stops the list following its end, which
  had scrolled it straight back; and a press on a control that moved to another parent as GPUI drew (the task header's
  tabs going to a row of their own) follows it by its role and name (a11y.js).

What made the rest pass, beside the views' features (draft cards, the Subagents section and Agents pill, the task
header and frames, the new task dialog's tokens and drafts, the Tokens tab):

- **Scrolled boxes.** A GPUI `list` is a scroller of the mirror's (`a11y::list_scroller`, on `Node::scroller`), as a
  scroll handle's box is (`Node::scroll_handle`). A script's `scrollTop = …` is caught by the element's own `scrollTop`
  setter and is GPUI's at once (asked, then drawn, before the script's next line reads where things are); a scroll the
  browser made as the content shrank isn't the page's.
- **A virtual list's rows.** The thread's rows that GPUI's list doesn't draw are nodes too (`huntaway_a11y::hook` after
  the list, `leaf_with`), at their place in the scrolled column with their text runs, as the React page has every loaded
  row in its DOM: below the screen where the list measured them, above it by the heights they had when drawn, scaled to
  the height above. `Node::in_group` makes the rows, which the list lays out as its own items, children of one element
  (`div.mx-auto`, the loader not in it), put in the order shown (`data-a11y-order`). The rows are read once the list has
  measured them and is scrolled where it stays (`a11y::mute` until then), and an older page keeps what's on screen
  where it was (the row below the loader, or an opened group of tool calls that grew above it).
- **Text.** `FracText` (the thread's plain text) and Settings' `Para` record their text; a Markdown paragraph's text
  between its links is bare text in the paragraph (`data-a11y-inline`), so a text match finds the paragraph.
- **The keyboard.** gpui_web's IME textarea is out of the page unless a GPUI field has the keyboard without its
  mirror (the page has the text fields React's has), and keys from the page's body still reach GPUI through it.
- **Presses.** A press is moved by however far its element moved as GPUI drew the frame it's on; a card that moved to
  another column is followed by its `data-task`, a control that moved to another parent by its role and name; and the
  press's moves and release are its own wherever they land, also off the mirror (a thread growing under a quiz card as
  its agent streams moved the card from under the pointer: the release reached the canvas where the card wasn't).
- **Scrolled content.** A scroller's content in the page is at least as tall as GPUI's scroll and box: a list's summed
  height can be short of the scroll it shows while a row drawn taller isn't summed yet, and the page, clamped to it,
  put the rows lower than GPUI drew them (learning's quiz cards after a reload).

## Screens

`scripts/ui-compare.mjs` opens the React page and the GPUI page on **one** test server, so both draw the same rows.
The server serves both builds at `/`: the GPUI build, and the React app to a page whose `huntaway_ui` cookie is `react`
(G6.3 built it as the release's switch, not a test-only one: [06-switch.md](06-switch.md#the-ui-the-gpui-build-at--react-behind-a-cookie)),
so routes and storage can be the same on both pages. For each screen it:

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

`tests/parity/ui-cases.json` lists the screens: a name, the route, the steps, the viewport, the seed (`--seed`,
`--demo`, or a scenario run first), the thresholds, and masked regions (a stream's frame, which is a live image).
Viewports: 1900×1000 (`ui-check.mjs`'s default, where the Done column fits), 1280×800, and 390×844 with touch (the
phone layout).

Until the accessibility mirror, a screen behind a click (a dialog, a tab, the graph view) is reached two ways: the
React page by `steps` (`ui-check.mjs`'s), the GPUI page by its `query` (`huntaway-web`'s page switches: `view=graph`,
`pen=<name>`, `new=<status>&text=…&attach=<name>`). `seed` names what makes the screen's rows: G2.3 and G2.4's screens
need `tests/parity/ui-seed.sh` run on a fresh `--demo` server first (a stack, pens, tasks that wait for others and two
from one prompt), which changes the demo board's All tab too, so the plain `board` screens run on a server of their
own (`--only`).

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

### What R0.5 built, and the calibration

`ui-compare.mjs` does less than the above so far. The GPUI page is `rust/web/dist` (rust/web/build.sh) served on a port
of its own and pointed at the test server (`?server=…&token=…`; `?fixture=1` with `--fixture`), not the same origin through
the `huntaway_ui` cookie (which G6.3 built: the React page, A, is opened with `huntaway_ui=react`). The static server answers any path with the page, so both pages
open at the screen's `path` and the GPUI one takes its route from it. With no mirror, a screen's `actions` act by
position, the same on both pages (`move`, `click`, `rclick`, `drag`, `type`, `press`, `wait`), and its `storage` and
`session` set keys both apps keep alike before they load (the view, the backlog, a board's filters); there is no
layout check (it needs the mirror, G0.3). A page is
taken once two screenshots in a row are the same. **Mismatch** is the share of pixels more than 24 apart in some
channel (not `pixelmatch`), with glyph edges counted; beside it, the mismatch **outside text and icons** (the React
page's text runs, SVGs and images, a pixel around each, left out), which is layout, boxes and colours, and is the
sharper check. The browser's fontconfig resolves the React page's sans-serif fallbacks (it asks for Inter, which it
does not bundle, then the system's sans) to Liberation Sans, the font `huntaway-ui` bundles, so a machine's own sans
does not count: Adwaita Sans in its place took the board from 1.64 % to 2.22 %, and Ubuntu's is DejaVu Sans. The same
file pins how Chromium rasterizes those glyphs, after the system's rules: grey anti-aliasing (`rgba` none), slight
hinting, the default LCD filter, no autohint or embolden, which is what the thresholds below were measured at (Arch's
defaults). GitHub's Ubuntu runners turn subpixel `rgba` (rgb) on, and the React page's every glyph then has colour
fringes the GPUI page's grey glyphs never have: 35 of 61 screens of a shard went over their threshold by text alone
(`guide` 5.31 % → 11.72 %, `settings.profiles` 0.44 % → 0.88 %) while the GPUI page's shots were byte for byte those
of this machine. With the rendering pinned, a fontconfig that turns `rgba` on gives the same React shots as one that
does not.
`--cases tests/parity/ui-cases.json` runs every screen (`name`, `path`, `query`, `size`, `scale`, `storage`,
`session`, `actions`, `steps` (ui-check.mjs's, on the React page only), `clip`, `replay`, `mask`, `threshold`,
`outside`, `why`), writes `<out>/<screen>/{a,b,diff}.png` and `<out>/table.md`, and fails on a screen
over either threshold.

Calibrated on the demo board (`test-server.sh --demo`), WebGPU on SwiftShader in headless Chromium 158; WebGL2
(`backend=webgl`) measured the same:

| Screen | Size | Measured | Threshold | Outside text, measured | Threshold |
| --- | --- | ---: | ---: | ---: | ---: |
| `board` | 1600×900 | 1.64–1.67 % | 2 % | 0.31 % | 0.5 % |
| `board.wide` | 1900×1000 | 1.40–1.42 % | 2 % | 0.29 % | 0.45 % |
| `board.x2` | 1600×900 at scale 2 | 1.24–1.28 % | 1.9 % | 0.14 % | 0.21 % |

Each is the measure and half again, capped at the board's 2 %. At 1280×800 the board measured 4.09 % (2.02 % outside
text): the React toolbar wraps its search, Filter and Sort into a second row there and the GPUI one did not.

G2.1 and G2.2 (HE-141) closed that and added the board's states, each threshold the measure and half again capped at
2 % (the search's list, rows of text, at a text screen's 3 %); every `why` in the file has its measure:

| Screen | What | Measured | Outside text |
| --- | --- | ---: | ---: |
| `board`, `board.wide`, `board.x2` | as above, on the G2 board | 1.57 %, 1.37 %, 1.16 % | 0.27 %, 0.29 %, 0.10 % |
| `board.1280` | 1280×800: the controls in the row under the header | 1.64 % | 0.24 % |
| `board.phone`, `board.phone.menu` | 390×844: one column with its tabs; the sidebar's drawer open | 1.20 %, 1.17 % | 0.20 %, 0.24 % |
| `board.filtered`, `board.filter.menu` | two statuses filtered (the filter bar's chips); Filter's menu open | 1.16 %, 1.84 % | 0.52 %, 0.32 % |
| `board.searched` | "demo" in the search, its hits listed | 2.47 % | 0.37 % |
| `board.list` | the list view | 1.21 % | 0.43 % |
| `board.hovered`, `board.merge-queue`, `board.reminders`, `board.backlog` | a card hovered; the two bins' popovers; the Backlog open | 1.56 %, 1.61 %, 1.65 %, 1.34 % | 0.27 %, 0.32 %, 0.32 %, 0.27 % |

The cards' other states need rows the demo board hasn't: on a `--demo` server given a star, reminders (one due, one
to come), a pull request, a preview, a dependency, an external link and an unread review with `huntaway rpc
tasks.update`, the board measured 1.94 % (1.66 % wide), the list 1.60 %, the sidebar's Starred folded 1.76 % and the
Reminders bin open 1.92 %. Those aren't in the cases file, whose screens are the plain demo board's (running agents,
costs, branches and attention reasons need runs, and a screen that changes the board changes the next one's).

### The thread

G3.2 added two things to a screen: `clip`, a CSS selector on the React page (its element is the screenshot, and the GPUI
page's viewport is its size), so a part of a page drawn on its own is compared (the thread's scroller,
`[data-autoscroll]`, against rust/web's `?page=thread`); and `steps`, done on both pages before the shot: `click
<text>` clicks the React element with that text (or label, or title) and the GPUI page at the same point of the clip,
so a click lands where the GPUI layout should have the thing; `wheel <dy>` scrolls both. Headless Chromium hides
scrollbars, so the GPUI page is given `scrollbars=0`, and `still=1` stops its spinner and running dot as the React
page's animations are stopped for the shot.

The threads are made by `scripts/thread-seed.sh` (`> $TMPDIR/thread-env`, then `--env $TMPDIR/thread-env --only
'^thread'`): a TS test server with `--seed` whose `claude` is `scripts/thread-claude.mjs`, Claude Code's stream-json in
the shapes of the recorded sessions, so the TS server's translator makes the items it makes of a real run, and five
tasks TES-1 to TES-5: tools (thinking, a group of nine calls, a Markdown reply, the board's follow-up about the todo
list), a subagent, a turn still running, sixty steps (308 items: the window is 300, so the page before loads when
scrolled up) and a reply being written; and for the cards (G3.3) TES-6 to TES-11: a Bash call asked about (Claude's
`can_use_tool`, which the stand-in waits on), AskUserQuestion with two questions, a plan (ExitPlanMode), the board's
request_user_input and an HTML page (`html_render`, both in-process MCP calls, `mcp_message`), and a reply with an
`<a2ui>` form. Measured on SwiftShader's WebGPU:

| Screen | Measured | Threshold | Outside text, measured | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `thread.tools` (scrolled to the end) | 3.14 % | 3.3 % | 0.89 % | 1 % |
| `thread.tools.open` (the earlier calls shown, a failed command and the todo list opened) | 2.16–2.32 % | 2.5 % | 0.00–0.02 % | 0.1 % |
| `thread.subagent` (its row opened) | 1.82–1.96 % | 2.2 % | 0.20–0.22 % | 0.3 % |
| `thread.subagent.own` (its own thread, with the bar and the composer) | 1.14 % | 1.5 % | 0.21 % | 0.32 % |
| `thread.running` | 1.02–1.15 % | 1.5 % | 0.00–0.02 % | 0.1 % |
| `thread.streaming` | 1.47 % | 2 % | 0.02 % | 0.1 % |
| `thread.long` (the end) | 2.02–2.08 % | 2.5 % | 0.00 % | 0.1 % |
| `thread.long.middle` (3000px up) | 2.24 % | 2.6 % | 0.00 % | 0.1 % |
| `thread.long.top` (the page before loaded) | 2.52–2.67 % | 2.9 % | 0.00–0.02 % | 0.1 % |
| `thread.permission` | 1.32 % | 1.6 % | 0.19 % | 0.3 % |
| `thread.question` | 2.29 % | 2.6 % | 0.26 % | 0.4 % |
| `thread.plan` (huntaway-markdown leaves out the first list item's top margin, 4px) | 2.52 % | 2.8 % | 0.23 % | 0.4 % |
| `thread.board-question` | 1.81 % | 2.1 % | 0.11 % | 0.2 % |
| `thread.a2ui` | 2.63 % | 2.9 % | 1.09 % | 1.3 % |
| `thread.html` (the page in its frame is Chromium's on both) | 0.91 % | 1.2 % | 0.00 % | 0.1 % |

What's left is text drawn by two rasterizers, but for `thread.tools`, over the plan's 3 %: in Chromium's thread each of
the Markdown reply's blocks is a 64th of a pixel higher than huntaway-markdown puts it (and than Chromium puts it on the
crate's own dev page, where the crate matches to the 64th), 0.11px over the reply, which takes the thread's end over a
half pixel, and everything above it is a pixel off. The `[data-thread]` clip of `thread.subagent.own` takes in the React
composer too, so its GPUI page is `?page=thread&composer=1` (huntaway-ui's `task::ThreadWithComposer`: the thread with the
task's composer under it); without it the case measured 0.82 % outside text, over its 0.7 %. What's left outside text
there is the tool group's second row, a pixel taller than Chromium's (the subagent's own column isn't settled as the
main thread's rows are).

### The composer

G3.4's screens are a task in progress on the plain demo board (`/profile/Default?task=DEMO-3`), reached on both pages
by `actions` (a click in the field and typing: the GPUI field is a real one), but the file, which the React page pastes
(`steps`) and the GPUI page attaches with `&attach=`. Each sits on the page around it, which alone is `task.thread`'s
1.19 %:

| Screen | Measured | Threshold | Outside text | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `composer.draft` (two lines typed) | 1.25 % | 1.5 % | 0.28 % | 0.42 % |
| `composer.mode` (the permission mode's menu) | 1.49 % | 1.6 % | 0.20 % | 0.3 % |
| `composer.completion` (the `@` list) | 1.81 % | 2.3 % | 0.18 % | 0.3 % |
| `composer.skills` (the `/` menu) | 2.23 % | 2.9 % | 0.18 % | 0.3 % |
| `composer.attachment` | 1.20 % | 1.5 % | 0.22 % | 0.33 % |
| `composer.phone` (390×844) | 2.86 % | 3.5 % | 0.76 % | 1.1 % |
| `task.background` (the background banner) | 1.07 % | 1.4 % | 0.15 % | 0.3 % |
| `task.background.phone` (390×844) | 1.46 % | 1.8 % | 0.26 % | 0.4 % |

The three over 1.5 % are rows of text over the 1.19 % page (and the phone's thread and header, `task.phone`'s);
outside text they are under 0.2 % but the phone's. The banner's two are on a `--demo --no-agents` server of their own
with `tests/parity/ui-seed-background.sh` run on it. **Recording** isn't in the cases file: the React page shows the
microphone only when the host has a speech model, and records only from a microphone, which CI's plain `--demo` server
and browser haven't. By hand, with an empty file at `<data dir>/speech/models/parakeet-unified-en-0.6b-Q8_0.gguf` (it
reads as installed) and `UI_COMPARE_ARGS` with ui-compare's flags and `--use-fake-ui-for-media-stream
--use-fake-device-for-media-stream --use-file-for-fake-audio-capture=<a silent wav>`, a screen of the actions
`[{"click": [640, 800]}, {"click": [928, 828]}, {"wait": 300}, {"move": [640, 600]}]` (the field, then the microphone)
measured 1.19 %, 0.22 % outside: the pill with the clock, the level, cancel and finish.
### The terminal, the browser and the desktop view

G3.6 added `mask` to a screen: CSS selectors on the React page whose boxes are left out of the comparison on both shots
(drawn dark blue in diff.png, and out of the count), for what neither page draws itself: the browser pane's stream of
the host's headless page (`["canvas"]`). Measured on a `--demo --no-agents --fake-desktop` TS server (and the terminal
on the Rust host too):

| Screen | Measured | Threshold | Outside text, measured | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `task.terminal` (DEMO-3's terminal: colours, attributes, `ls --color=always /`, typed by the React page's steps) | 1.84–1.97 % (Rust host 1.93 %) | 2.2 % | 0.06–0.08 % | 0.15 % |
| `task.browser` (the pane beside the Details tab, its stream masked) | 1.53 % | 1.9 % | 0.41 % | 0.55 % |
| `task.desktop` (the desktop view with the fake driver's frame) | 1.12 % | 1.4 % | 0.23 % | 0.35 % |

Both pages attach to the same tmux session, which draws its screen again for the second, so the terminal's content is
the same on both whatever the machine's shell prints. `task.desktop` needs its `setup` run by hand first (computer use
on; `desktop.check` starts the fake driver). What's left: the blurred board around the dialog (G3.1), the bold weight
(the bundled Nerd Font Bold is 700, xterm.js draws the variable font at 650), and xterm.js's DOM rows, which drift a
fraction of a cell after a glyph its font lacks (the prompt's `❯`), where huntaway-term places every cell on the grid.
The cards' behaviour is checked the same way: two more tasks of each card thread, one answered on each page with the
same `replay` clicks (`path` the React one, `query.task` the GPUI one), then both threads read with `threads.page`
and compared all but ids, times and the tasks' own names: the run's input is what the thread shows of it (the
stand-in's tool result, or its reply to the message).

### A task's documents and the Skills and MCP dialogs

R7.2's screens: the plan on the demo board's DEMO-10 (an unseeded `--demo` server; B is `?page=task&tab=plan`) and the
Skills and MCP dialogs, replayed from their buttons on a `--demo --fake-claude` server (`--only '^agents\.'`).

| Screen | Measured | Threshold | Outside text, measured | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `task.plan` (the bar and the composer; the plan's frame masked, `["iframe"]`) | 2.06–2.23 % | 2.5 % | 0.34–0.35 % | 0.5 % |
| `task.plan.source` (Source, replayed: the HTML as wrapped mono text) | 2.53–2.58 % | 2.9 % | 0.19–0.20 % | 0.3 % |
| `agents.skill-editor` (New skill) | 1.23 % | 1.5 % | 0.37 % | 0.5 % |
| `agents.server-editor` (Add MCP server, a stdio server's form) | 0.93 % | 1.3 % | 0.34 % | 0.5 % |
| `agents.source-adder` (Add from git) | 0.62 % | 1.0 % | 0.03 % | 0.1 % |

On the wire, `wire-cases.json`'s 72 `agent tools: …` cases (03's Wire): with them the whole file is 637 the same, none
missing, 6 known.

### The review, rewinding and the context

G3.5's screens run on a `--seed --fake-claude --fake-gh` server (agents on, the fake agent) with
`tests/parity/ui-seed-review.sh` run on it, a server of their own (`--only '^(review|rewind)\.'`). Measured on a TS host
and on the Rust host (the same to 0.03 %):

| Screen | Measured | Threshold | Outside text, measured | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `review.done` (a review passed on its second round, the round of fixes) | 0.88–0.89 % | 1.3 % | 0.13 % | 0.3 % |
| `review.running` (Reviewing…) | 0.68–0.69 % | 1.1 % | 0.15 % | 0.3 % |
| `review.issues` (an issue after the rounds of fixes) | 1.12 % | 1.5 % | 0.18 % | 0.35 % |
| `review.more-rounds` (its Details tab's Status) | 1.60–1.61 % | 2.0 % | 0.34 % | 0.5 % |
| `review.summary` (the bar over the composer; the thread masked) | 1.48–1.50 % | 1.9 % | 0.27 % | 0.45 % |
| `review.summary.open` | 1.44–1.45 % | 1.9 % | 0.20 % | 0.4 % |
| `rewind.note` (the note over the composer, the rewound mark) | 1.38–1.39 % | 1.8 % | 0.22 % | 0.4 % |
| `rewind.picker` (`/rewind`'s list) | 1.12 % | 1.5 % | 0.16 % | 0.3 % |
| `rewind.dialog` (the newest message picked) | 1.31 % | 1.7 % | 0.07 % | 0.2 % |
| `rewind.mark` (a user message's mark in the thread, hovered and clicked) | 1.31 % | 1.7 % | 0.07 % | 0.2 % |
| `review.context` (the context dialog) | 1.69 % | 2.1 % | 0.03 % | 0.15 % |

The thread's rows behind the summary bar are masked (`[data-autoscroll]`): the GPUI thread keeps room for its scrollbar
in the task view, which headless Chromium doesn't draw (the thread's own screens pass `scrollbars=0`, which every page
takes since HE-148's). What's left is
GPUI's whole-pixel lines (13px text on 19px lines where Chromium has 19.5) and the key items' column (G3.1).

### Generated images

HE-148's and HE-153's screens run on a `--seed --demo --no-agents` server with `scripts/images-seed.mjs` run on it: two
tasks' images, one of a deleted task and one whose file is gone, a thread that made two, and a project with none. The
pictures are drawn by `scripts/pictures.mjs` (flat shapes, a gradient, a fine pattern that shows how a picture is scaled
down); no image model runs. `thread.image`, a call that failed and one still running, is `scripts/thread-seed.sh`'s.

| Screen | Mismatch | Threshold | Outside text | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `images.board` (the header's button) | 0.86 % | 1.3 % | 0.20 % | 0.3 % |
| `images.gallery` | 0.50 % | 0.8 % | 0.04 % | 0.1 % |
| `images.gallery.phone` | 1.52 % | 2.3 % | 0.19 % | 0.4 % |
| `images.gallery.empty` | 0.38 % | 0.6 % | 0.10 % | 0.15 % |
| `images.gallery.open` (an image at full size) | 0.64 % | 1.0 % | 0.01 % | 0.1 % |
| `images.gallery.open.phone` | 2.31 % | 3.0 % | 0.00 % | 0.1 % |
| `images.gallery.remove` (the question) | 1.00 % | 1.5 % | 0.10 % | 0.15 % |
| `images.task` (the thread's images, the Images section) | 0.72 % | 1.1 % | 0.17 % | 0.3 % |
| `images.task.phone` | 1.63 % | 2.4 % | 0.83 % | 1.25 % |
| `images.task.details` (the section in Details) | 1.89 % | 2.5 % | 0.60 % | 0.9 % |
| `thread.image` | 1.02 % | 1.5 % | 0.00 % | 0.1 % |

### A task's details with a worktree

On a `--seed --demo --no-agents` server with `scripts/details-seed.mjs` run on it: a task in review with a worktree that
started from a branch, with a commit to merge and a file that isn't committed; one not started, which starts from the
first, has a picture and a file attached to its description, and another task merging into it (its column whole, 1600 by
1800); one whose thread has messages with files; and one with work to merge that another merges into, asked about before
Done.

| Screen | Mismatch | Threshold | Outside text | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `details.worktree.new` (not made yet: Starts from) | 2.00 % | 2.8 % | 0.67 % | 0.95 % |
| `details.worktree.made` (Started from, To merge, the path) | 1.94 % | 2.8 % | 0.58 % | 0.9 % |
| `details.beside.thread` (the key items) | 1.49 % | 2.2 % | 0.31 % | 0.5 % |
| `details.done.unmerged` (the question over the board) | 1.25 % | 1.8 % | 0.30 % | 0.5 % |
| `details.thread.files` (messages with files) | 0.87 % | 1.3 % | 0.23 % | 0.4 % |

What's left is the column drifting a pixel every section or so (G3.1) and the board behind without the backdrop's blur.

### Learning and the code editor

G4.3's screens, on a `--seed --fake-claude` server of their own (its agent config an empty folder) with
`tests/parity/ui-seed-learning.sh` run on it, which writes `src/add.c`, switches Learning on, makes a subject whose
fake quiz publishes a guide of two pages (an exercise's editor; an editor on `repo:src/add.c` at lines 4-6) and asks,
puts in a third page with a Mermaid diagram, makes two more projects (Shop and Notes) for a new subject to read, and
writes the subject's id to the env file as `HUNTAWAY_TEST_SUBJECT`.
ui-compare.mjs puts `${NAME}` in a screen's path from the env file (`--only '^learn\.'`).

| Screen | Measured | Threshold | Outside text, measured | Threshold |
| --- | ---: | ---: | ---: | ---: |
| `learn.project` (a project's Learn page) | 0.47–0.49 % | 1.0 % | 0.05 % | 0.2 % |
| `learn.profile` (the profile's) | 0.46–0.48 % | 1.0 % | 0.05 % | 0.2 % |
| `learn.subject` (the thread's task view and the subject's column; the thread, `main`, masked) | 1.64–1.70 % | 2.5 % | 0.10–0.11 % | 0.4 % |
| `learn.guide` (the first page: a folded answer, the exercise's editor) | 1.81–1.83 % | 2.7 % | 0.87 % | 1.3 % |
| `learn.guide.editor` (an editor on a repository file at its lines, clangd's status) | 0.84–0.86 % | 1.5 % | 0.10 % | 0.3 % |
| `learn.guide.hover` (clangd's hover open; needs clangd) | 1.07–1.09 % | 2.0 % | 0.13 % | 0.4 % |
| `learn.guide.diagram` (a Mermaid diagram by the page's mermaid.js) | 1.18–1.20 % | 2.0 % | 0.39 % | 0.6 % |
| `learn.new` (New subject) | 0.59 % | 1.0 % | 0.07 % | 0.2 % |
| `learn.new.reads` (two projects to read picked) | 0.61 % | 1.0 % | 0.09 % | 0.2 % |
| `learn.new.reads.phone` (the same on a phone) | 1.58 % | 2.0 % | 0.23 % | 0.3 % |

Behaviour: `node rust/editor/parity/code-editor.mjs --env <that env>` types the same keys into the `src/add.c` editor
on both pages (Enter, an `if` with its brackets and braces, a call with a string, a comment at Home, Shift+Tab, a pair
taken back by Backspace, Tab) as a person types them (Monaco decides what a key does from tokens it works out a moment
after a change: keys sent at once outrun it) and compares the copies `learning.file` gives back: the same. It then
opens clangd's hover on `add` in both: the same text.

### The phone

G6.1 (HE-141) gave `ui-compare.mjs` a screen's `touch` (and `--touch`): both pages in a context with Playwright's
`hasTouch` and `isMobile` (`pointer: coarse` and `hover: none` match, scrollbars overlay the page; `steps` run in one
too), and the mouse moved off the page after the actions, as no finger hovers. The `*.phone` cases are 390×844 (and
360×780 for `board.phone.360`, `guide.hosts.phone`) with touch, on an unseeded `--demo` server but `new-task.phone`,
`stack.board.phone`, `graph.phone` and `new-task.attachment.phone` (`ui-seed.sh`'s). Each threshold is the measure and
a quarter again (the old `board.phone`, `board.phone.menu`, `task.phone`, `composer.phone`, `new-task.phone` kept the
lower of theirs), its `why` the measures:

| Screens | Measured | Outside text |
| --- | ---: | ---: |
| `board.phone`, `.menu`, `.360`, `.list`, `.filtered`, `.sort.menu`, `.backlog`, `.column`, `stack.board.phone` | 1.16 % to 1.99 % | 0.19 % to 0.88 % |
| `board.phone.filter.menu`, `.card-menu`, `.searched` | 3.17 %, 3.67 %, 5.12 % | 0.40 %, 0.99 %, 0.40 % |
| `task.phone`, `composer.phone`, `composer.attachment.phone` | 3.03 %, 2.11 %, 2.16 % | 0.68 %, 0.38 %, 0.39 % |
| `settings.*.phone` (eleven tabs), `plugin.docs.phone`, `analytics.phone` | 1.20 % to 4.01 % | 0 % to 1.82 % |
| `new-task.phone`, `new-task.attachment.phone`, `graph.phone` | 4.92 %, 2.56 %, 7.80 % | 3.02 %, 0.57 %, 3.55 % |
| `guide.phone`, `guide.hosts.phone` (and the desktop `guide`, `guide.concepts`, `guide.agents`) | 7.99 %, 6.34 % (5.34 %, 4.79 %, 3.31 %) | 0.34 %, 0.33 % (0.03 % to 0.01 %) |

Many are over their kind's threshold plus the point a phone was allowed where text wraps differently: a phone's
screen is mostly text, and the mismatch counts glyph edges (two rasterisers), so the same layout measures two or three
times what it does on a desktop screen with room around its text; the guide, laid out to the pixel (0.03 % outside
text), measures 5 % to 8 % for that alone. The outside-text measure is the layout check there, and it is under the
desktop screens' but where a `why` says what differs (a menu's missing items, a wrap a word sooner, frames a pixel
lower).

## The switch (R9.5 and G6.3)

The whole verification, run in HE-141 after G6.3 and `huntaway-testing` (30 November 2026), on one checkout, each tool
starting its own test servers ([06-switch.md](06-switch.md) is how a machine switches):

| Check | Result |
| --- | --- |
| `pnpm test:e2e` with `HUNTAWAY_IMPL=rust` | 47 of 50 (23 of 25 files whole). `launcher.test.ts`'s two that stand a fake program in for node with `HUNTAWAY_NODE` fail as expected (they test the shell's loop, which `HUNTAWAY_IMPL=rust` gives `huntaway-rs`). `runs.test.ts`'s steer failed once: the Rust host wrote a steer twice when a send and the run's start wrote steers at once (fixed: one writer at a time, `RunInput::write_steers`); 6 runs of the file in a row pass since. So 48 of 50, the 2 expected |
| `node scripts/wire-diff.mjs --fail-missing` | 1069 same, 0 differ, 0 missing, 6 known |
| `node scripts/mcp-diff.mjs` | 276 same, 0 differ, 0 known |
| `scripts/folder-swap.sh` | 29 and 27 same (both cases files), 0 differ, both ways |
| `node scripts/hosts-pairs.mjs` | 4 pairings, 0 steps differ from ts-ts |
| `tests/parity/runs-flow.sh claude`, `codex`, `acp` | the same, each; `codex` with `HUNTAWAY_FAKES=rust` (rust/testing's fake-codex) too |
| `tests/parity/runs-swap.sh` (plain and its background round), `--agent codex` (also with `HUNTAWAY_FAKES=rust`), `--review`, `--workflow` | the same, all four ways each |
| `node scripts/cli-diff.mjs` | 89 same, 0 differ, 3 known (`import-legacy`, `--wizard`, `--completions zsh`) |
| `node scripts/rehearsal-check.mjs` | all checks pass; 251 of 254 outcomes the same (since `board.previewStatus` and `projects.systemPrompt` were ported), the 3 others reads the Rust host doesn't serve on a rehearsal: `workflows.list`, `workflows.get`, `workflows.runsOfTask` (a read-only server builds no flow area) |
| `pnpm test:ui` (React on TypeScript) with the GPUI build in rust/web/dist, so the servers serve it at `/` and the harness's `huntaway_ui=react` cookie gets React | 118 of 120 files at once; the other 2 (`workflowPresets`, `learning`: a page still blank, a quiz's turn, at 5 s and 20 s under the load of 120 files) pass run again on their own |
| `ui-compare.mjs` on `board`, `settings.server`, `settings.shortcuts`, `settings.experiments` | 1.57 %, 0.98 %, 0.88 %, 0.42 % (the new *Use the new UI* switch, on in the GPUI page and off in the React one by design, masked) |
| By hand: both servers, `/` with no cookie and no `?server=` | the GPUI board, live (a task made over RPC shows); Settings → Experiments → *Use the new UI* off gives the React app (`huntaway_ui=react`), on gives the GPUI one; `test-server.sh --ui react` gives React with no cookie, kept across `restart` |

Not reached: the GPUI+Rust pairing through the suite (G6.3's "done when"): 6 of 120 files, as
[above](#as-built-the-pairings-g03) (not run again here); each screen's task adds its files. The pairings' harness
serves the GPUI build with `--ui-dir rust/web/dist`, which with G6.3's servers is the only build there (no `web/`
beside it), so either cookie gets it.

**The React+Rust pairing**, `HUNTAWAY_IMPL=rust pnpm test:ui` (every file, the React app on the Rust host through the
launcher): 118 of 120 files, 352 of 354 tests, which `tests/parity/pairings.json`'s `react-rust` now lists (the 109
above, and `asanaLinks`, `compare`, `confirmErrors`, `githubClone`, `hostPage`, `stacks` and the three workflows files,
which the hosts' later work made pass), and since `systemPromptPreview.test.mjs` (`projects.systemPrompt`, the
settings' pass) and `worktreeSetup.test.mjs` (`projects.setupThread`, the changes and review pass): all 120, R9.5's
"done when".

## Tools for agents

| Tool | Change |
| --- | --- |
| `scripts/test-server.sh` | `--rust` starts `huntaway-rs` (built with Cranelift) in place of the TypeScript server, with the same flags, data folder and printed variables; `--ui react\|gpui` (G6.3) sets `HUNTAWAY_UI`, the build a page without the `huntaway_ui` cookie gets at `/` (by default the GPUI one where `rust/web/dist` is built, else React; it builds nothing). `restart` and `stop` as now. With `--no-agents` or `--fake-claude` it never runs this machine's `claude` or `codex`, which titles, models and skills would (`--claude-bin`, `--codex-bin` give it a fake). A server it starts never runs this machine's `tailcat` or `agy`: `--fake-tailcat` is a stand-in that shares nothing, `HUNTAWAY_ANTIGRAVITY_BIN` is passed on if given, and otherwise each is a path with nothing there |
| `huntaway rpc` | Unchanged: it speaks the protocol, so it works against either server. `huntaway-rs rpc` is the same command in Rust (R9.3) |
| `scripts/ui-check.mjs` | `--ui react\|gpui`: the `huntaway_ui` cookie it opens pages with (G6.3), `react` by default; with `gpui`, WebGPU on SwiftShader and a wait for the mirror after a navigation (built, G0.3) |
| `scripts/ui-compare.mjs` | New: above. A screen's `touch` (or `--touch`) is a phone's touch screen (G6.1). `node scripts/ui-compare.mjs --env $TMPDIR/server-env --cases tests/parity/ui-cases.json --out $TMPDIR/compare` (`--only <regex>` for some screens), or one screen with `--size`, `--scale`, `--path` |
| `scripts/wire-diff.mjs` | New: above. `node scripts/wire-diff.mjs` starts both servers itself; `--only <regex>`, `--transport http\|ws` |
| `scripts/folder-swap.sh` | New: above. `--keep` leaves the folders and the saved answers |
| `scripts/cli-diff.mjs` | New (R9.3): `bin/huntaway <args>` and `HUNTAWAY_IMPL=rust bin/huntaway <args>` in a sandbox each (home, XDG folders, cwd), stdout, stderr and exit code compared, `rpc` against a TypeScript test server of its own too; `--only <substring>`, `--show` |
| `scripts/rehearsal-check.mjs` | New (R9.4): a rehearsal folder (`scripts/rehearsal-folder.ts`, `@huntaway/testing`'s `importedFolder`) served read-only by each host through the launcher, every read and change of the contract called, the outcomes compared, the repository and old folder checked unchanged; and a switch's folder refused while its old database is open |
| `scripts/phone-check.mjs` | New (R9.3): apps/mobile's web build (`pnpm --filter huntaway-mobile export:web`) paired by PIN with a test server (`HUNTAWAY_IMPL=rust` for the Rust host), its board's tasks found; requests to 7878 and 7879 turned away in the browser, as the app looks there first |
| `rust/runs/scripts/runs-flow.mjs` | New (R3.4): a task's runs from start to end on one `--seed --fake-claude` server (started with `start`, resumed, `/new`; steered, queued for the turn's end, the queue taken back, stopped, the queued message's run; moved to In progress; two permission prompts, allowed and denied), its tasks and threads normalized: `--env <env> --out <file>` on each host, then `--compare <ts> <rust>`. R5.4/R5.5 added (Claude only) a review with a round of fixes, its summary and its merge request (TES-6), and a task held when what it merges into closed, then sent onward (TES-7, TES-8); start the servers with `--fake-gh` too. HE-118 added a set across two repositories (TES-12 leading WEB-1: the follower's worktree set up and granted with the lead's, closed as not done at its end), and the report has the fake claude's agent runs' config folders (`CLAUDE_CONFIG_DIR`, from its log; runs-flow.sh seeds an empty folder of its own) and the lead's `--add-dir`s |
| `tests/parity/runs-swap.sh` | New (R3.5): step 4 of the folder tier, above. `--keep` leaves the folders and the answers; `--review` (R5.4) a reviewer's run across the switch; `--agent codex` (R6.1) swaps a Codex run (the seed's config made Codex's, the fake codex as `--codex-bin`): the same all four ways |
| `rust/runs/scripts/runs-flow.mjs --agent codex\|acp` | R6.1, R6.2: the same flow with the seed's config made Codex's (the server started with `--codex-bin packages/testing/bin/fake-codex`) or an ACP agent's (its command packages/testing/bin/fake-acp), and a sixth task calling one of the board's tools (`fake-board-call a2ui_rules {}`: Codex's dynamic tool, the ACP agent's through `huntaway-rs mcp-stdio`). A steer isn't waited for: Codex echoes it once the model moves on, an ACP agent has none. An ACP flow's report has each run's `acp.json` (secrets left out), so its servers and pre-approved tools (`approved_mcp`, HE-147) are compared |
| `tests/parity/runs-flow.sh [claude\|codex\|acp]` | New (R6.1): runs-flow.mjs on a fresh TypeScript and a fresh Rust `--seed --fake-claude` server with the fake codex, compared: the same for each, the tasks' context included |
| `tests/parity/models-setup.sh` | New (R6.1, R6.2): the servers for `wire-cases-models.json` (`configs.models` of a Claude, a Codex and an ACP config, with the fakes on the servers' PATH and as `--codex-bin`: never the machine's `codex` or `agy`) |
| `rust/agents/scripts/record-codex.mjs` | New (R6.1): runs the TypeScript Codex tests (and acp/map.test.ts) under a stand-in `@effect/vitest`, recording each call they make of the modules they test; `rust/agents/tests/codex_golden.rs` makes the calls again of the Rust modules. The way to hold a pure port to its TypeScript tests without porting them by hand |
| `rust/agents/scripts/record-acp.mjs` | New (R6.2): the ACP mapping, sessions, helpers and launches recorded from the TypeScript modules (`tests/acp_golden.rs`) |
| `scripts/tw2gpui.mjs` | New: a `className` to GPUI style calls ([02-ui.md](02-ui.md#styling-fonts-and-icons)) |

CLAUDE.md's rules are unchanged: never a fixed port, never the live board, a fresh data folder under `$TMPDIR`, agents
off or faked. A Rust build's `target/` stays in the worktree; sccache shares dependencies' builds between worktrees.

## CI

Added to `.github/workflows/test.yml`; `green` needs them all.

| Job | Runs |
| --- | --- |
| `rust` | `cargo test --locked` at the root on stable (ia-shim, as a host that updates from a checkout builds it), then in `rust/` on the pinned nightly, Cranelift debug builds; `cargo clippy -- -D warnings`; `cargo fmt --check`; `cargo deny check licenses` (no GPL) |
| `rust-wasm` | `cargo build -p huntaway-web --target wasm32-unknown-unknown --profile web` (LLVM), `wasm-bindgen` at the version the lockfile has, the size budget |
| `rust-release` | `cargo build --release -p huntaway-server` (LLVM), and the release smoke test (`huntaway-rs --version`, a start to the ready line) |
| `e2e-rust` | `pnpm test:e2e` with `HUNTAWAY_IMPL=rust` and the Cranelift build of `huntaway-rs` |
| `ui (pairing, shard)` | `pnpm test:ui` for each pairing's files, four shards on the GPUI page |
| `compare (shard)` | `ui-compare.mjs` over every screen; the diff images and the table uploaded as an artefact |

**`desktop-macos.yml`** is a workflow of its own, on a pull request that changes `rust/` or the packaging scripts: on
macOS, `cargo check` of what the packages hold (the server, the hooks, the speech worker, ia-shim, the desktop app) and
`scripts/package-rust-test.sh`, which a release would otherwise be the first to build there.

What R0.5 added: **`rust-ui`** (the X11, Wayland, xkbcommon and fontconfig development packages; `cargo test -p
huntaway-ui`; `wasm-bindgen` at the lockfile's version; `rust/web/build.sh`, its `dist` uploaded for the next jobs) and
**`parity`** (`pnpm build` and the Cranelift `huntaway-rs`; `wire-diff.mjs --fail-missing`; `folder-swap.sh`).
`parity` stands for `wire` and `folder` above until they are long enough to be worth their own runners. `rust-wasm`
(the `web` profile and the size budget) and `rust-release` are not there yet; `rust-ui`'s web build is `build.sh`'s
release one.

**`compare (shard)`** (HE-141's CI fixes): the screens can't share one server, since most need rows of their own (a
seed, a `--seed` project, the fake agent's threads, a fake Docker), so `scripts/ui-compare-all.mjs` groups the screens
of `ui-cases.json` by what makes their data (a screen's `seed`, else its kind: `thread.*` on `thread-seed.sh`'s server,
`learn.*` on `ui-seed-learning.sh`'s, `agents.*` on a `--demo --fake-claude` one, the screens with a `setup` on a
`--demo --fake-desktop` one with their RPCs called, `board*` and the rest each on a plain `--demo` one), and gives each
group a fresh TypeScript test server, its seed, then `ui-compare.mjs --only` its screens; `--list` names the groups,
`--groups` runs some, `--shard i/n` a share of them by their screens. Every server is safe as the agents' rules say:
agents off or the fakes, `--codex-bin` the fake codex, `HUNTAWAY_ANTIGRAVITY_BIN` the fake ACP agent, `packages/testing/bin` first on PATH and `--seed`'s agent config
an empty folder. A screen takes 5 to 10 s (the whole file, about 200 screens, is 25 minutes on four CPUs), so the job is
three runners (`--shard 1/3` …), after `rust-ui` for its web build, with `sqlite3`, `tmux` and `clangd` installed for
the seeds and screens that need them; each uploads its screens' images and table. A screen that is added needs a group
that takes it: the script stops on a screen none does.

**The browser**: Chromium headless with WebGPU on SwiftShader (`--enable-unsafe-webgpu --enable-features=Vulkan
--use-vulkan=swiftshader --use-angle=swiftshader`), so both pages are drawn by the same software renderer on every
runner and a screenshot does not depend on a GPU. If WebGPU on SwiftShader does not run headless, both pages use WebGL2
(`gpui_wgpu`'s fallback). WebGPU on SwiftShader runs headless on the owner's machine (Chromium 158), and WebGL2 gives
the same screenshots. On GitHub's runners the GPUI page draws in Playwright's headless shell with these flags (the
`ui (gpui-ts)` and `ui (gpui-rust)` jobs' checks pass there); ui-compare's screenshots there, in the runner's
`/usr/bin/chromium`, are first measured by the `compare` job, which cannot be run before the pull request. The same
flags are used by agents on this machine.

Native snapshots of single views (`gpui_wgpu`'s headless renderer, a PNG per view state compared with a stored one)
are possible and are not in CI at first: they need a Vulkan device (lavapipe), and the parity that matters is the
browser's.
