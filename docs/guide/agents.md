# Agents: Codex and the board's tools

## Codex agents

A thread whose config is a Codex one runs `huntaway codex-run` under ia-shim instead of
`claude -p`. That adapter starts `codex app-server`, starts (or resumes) the thread's Codex
thread, sends the prompt, steers messages sent meanwhile into the turn (`turn/steer`), and exits
when its input ends with no turn going. Codex's events are kept in the run's
output as they are, and the server writes them into the thread's items as they come (see
[docs/threads.md](https://github.com/dire-kiwi/huntaway-legacy/blob/master/docs/threads.md), "Codex writes items directly", in
the old repository), shown like Claude's: commands as Bash calls, file
changes as diffs, the plan as a todo list, MCP calls under their server's name. The board's
tools (as Codex dynamic tools), the project's MCP servers and skills, `/compact`, steering, stopping (`turn/interrupt`), queued messages and
reviews work the same.

Codex's native subagents appear in the thread and **Agents** list with their own transcripts,
permissions and lifecycle status, including nested agents and follow-up work on the same child.
Ask explicitly, for example: "Use two subagents to inspect the server and app, then combine their
findings." [Current Codex releases enable subagents by default](https://learn.chatgpt.com/docs/agent-configuration/subagents); Huntaway respects the Codex
config's `agents.enabled` setting and concurrency limit. Subagents share the task's worktree
and inherit its permissions and MCP servers.

Codex asks for approval through the board, like Claude's permission prompts: the adapter writes the app-server's
requests (approvals, questions, the board's tools' calls) to the run's output, and the board answers each on the run's
input, so a request still open when the server restarts is asked again. Permission modes
map onto Codex's approval policy and sandbox (writes stay in the working directory, the
repository's git directory and package caches such as `~/.npm`, `~/.cargo/registry` and
`~/.local/share/pnpm` (or where `CARGO_HOME`, `XDG_CACHE_HOME` and `XDG_DATA_HOME` put them),
which are made before the run if they don't exist yet, with network access):

| Mode         | Codex                                                          |
| ------------ | -------------------------------------------------------------- |
| Ask          | asks before anything but known-safe commands (`untrusted`)     |
| Accept edits | edits in the sandbox go ahead, asks to leave it (`on-request`) |
| Auto         | Codex's own reviewer decides (`on-request`, `auto_review`)     |
| Plan         | read-only sandbox, Codex's plan mode                           |
| Don't ask    | never asks; what the sandbox blocks fails (`never`)            |
| Bypass       | no sandbox, never asks (`danger-full-access`)                  |

Reviewers run in a read-only sandbox that can still write the temp directories, the package caches
and the worktree's git-ignored directories (such as `target` or `node_modules`, but not `.claude`
or `.codex`), so they can build the work and run its tests without being able to change it. This
uses a Codex permission profile (`huntaway-review`, a beta feature); a Codex that doesn't take it
gets a plain read-only sandbox. A thread's model and effort are Codex's own (the new task
dialog lists the config's models); Claude models set on its project, profile or host are
skipped. Auto-compacting idle sessions is Claude-only.

## The agent's todo list

Agents keep a list of the steps they're working on, which the thread shows as a checklist (**Updated todos**): Codex
with its plan (`update_plan`), Claude with its TodoWrite tool. Claude Code gives that tool only to older models
(Sonnet 4.6, Haiku 4.5 and before) by default, so the board starts Claude runs with `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`
and `CLAUDE_CODE_ENABLE_TASKS=0` (TodoWrite rather than its TaskCreate, TaskUpdate and TaskList tools).

The task's card shows the list as the agent's latest update left it: its first five items, and how many more it has.
Once every item is done, the list is gone from the card, as Claude Code clears its own then.

A task whose list has unfinished items stays in **In progress** until the list is complete: it can go to **Needs
attention**, but nowhere else.

- When a run ends that would move it on (to **In review**, say, or to the workflow that takes it on from there), it stays,
  and the board sends the agent the unfinished items, asking it to finish them or take off those that no longer apply.
  If the run that follows still leaves the list unfinished, the task goes to **Needs attention** ("Todo list
  unfinished: …") instead of the agent being asked again. Runs that stop, fail or wait for you aren't held.
- An agent's `update_task` can't move the task out of **In progress**, and says what's unfinished.
- When you move it (dragging its card, its card's menu, **Complete**, or the status list in its _Details_ tab), the board
  shows the unfinished items and asks first: **Move anyway** moves it all the same, for a list the agent left behind.

Moves the board makes itself (a workflow's, a merged pull request's, a review's) aren't held.

## Background work and dev servers

An agent often leaves a command running when its turn ends: a dev server for you to look at, a watcher, or a build it
waits on (the Bash tool's `run_in_background`). Claude Code doesn't exit while it has any, so the run stays, and takes
your next message at once.

- **A shell doesn't keep the task working.** Once the agent's turn has ended with only shells left, the task shows as
  idle (a monitor icon on its card, no **Working…** in its thread), and a banner above the message field lists them:
  "Background: _Start the dev server_ · running 4m". A background subagent still keeps it working, and so does a shell
  the agent says it waits on (its `background_wait` tool, for a long build or test run).
- **A dev server doesn't keep the task in _In progress_** (Linux hosts). When a task's turn ends with only dev servers
  left (shells the agent started with Bash and doesn't wait on, whose commands look like a server's, such as `astro dev`
  or `pnpm preview`, and which listen on a port), the board ends the run as if they'd ended, and leaves them running:
  the task moves on to _In review_ (or _Needs attention_, if the agent asked you something) and is reviewed, with its
  dev server still up for you to look at, listed as "outlives its run". Your next message starts a new run, whose
  prompt tells the agent what was left running (it can no longer read or stop them as its background tasks). Whatever
  the task's agents left running is stopped once the task is _Done_ or deleted. Anything else left going, such as a
  build or test run, keeps the run as before, so the agent hears when it ends; so do a Monitor and a subagent, and any
  shell on macOS and Windows, where the board can't find them again.
- **Each shell has a Stop of its own**, which ends it and leaves the agent be (Claude Code's `stop_task`). Once none is
  left, the run ends as it would have without them. The run's own Stop says **Stop all** then: it ends the run, and the
  background work with it.
- **The agent is told what stopped.** When a run ends with background work going (a Stop, a restart that couldn't follow
  the run, the run killed), or you stop a shell, the agent's next prompt starts with a note listing it (up to ten), once,
  so it doesn't tell you a dev server is up when it isn't.
- **Servers are found by their port** (Linux hosts). Every run has `HUNTAWAY_TASK_ID` in its environment, which what it
  starts inherits. Every few seconds, while a task has a run going, ended one lately or lists servers, the board matches
  the TCP ports being listened on (`/proc/net/tcp`) to processes carrying it, and lists them in the banner as
  "localhost:4331" with **Open** and **Stop** (which signals that server's process group, never the agent's). A server
  that outlives its run (started with `nohup` or `setsid`) is still listed, as "outlives its run", until it stops. On
  macOS and Windows no servers are listed.
- **Forward port** reaches a server from another computer, wherever the board's host is, with
  [tailcat](https://tailscale.com/tailcat) (no Tailscale account, and nothing changes on either machine's network). The
  host runs `tailcat serve` for that port, which needs tailcat installed there (or `HUNTAWAY_TAILCAT` naming it). In the
  desktop app that's all: the app runs `tailcat forward` itself (tailcat on this computer too) and opens the server at
  `127.0.0.1` on the same port, so an agent's links to it work here too (or on a free port, which the banner shows, when
  something on this computer already has that one). It keeps the forward until the app quits (or the server is shared again, with a new address,
  which it forwards instead). In a browser the banner shows the command to run on your computer, `tailcat forward tc… 4331`,
  after which the server is `localhost:4331` there. The address is a key to the server, so keep it to yourself; each
  share gets a new one, and it lasts until the server stops (or the board restarts). While it lasts, the server's row
  says "Shared with tailcat", on every computer and tab looking at the task; once it ends that goes, and so does the
  command, as its address no longer works. Forward port gives the same address again while the share lasts, and a new
  one after.
  The desktop app leaves the button out for a task on its own machine (no `serverUrl` in desktop.json), where the server
  is localhost already. A browser always shows it, even at `localhost`, which may be a tunnel from another computer.

## Interactive replies

An agent can answer with UI as well as text: a card, a choice to pick from, a short form, buttons. The board draws it
in the thread where it is in the reply, in the board's own look, and what you pick or fill in goes back to the agent as
your message (shown in the thread as what you clicked: open it to see what it sent). It's
[A2UI](https://a2ui.org): the agent writes a block of A2UI Express between `<a2ui>` and `</a2ui>` lines.

- **Switch it on** in Settings → Experiments, _Interactive replies (A2UI)_: new runs are then told they can use it
  (and when not to), and read the rules with the `a2ui_rules` tool before their first block. A block an agent writes
  anyway is drawn either way.
- **After you click**, the whole surface is locked ("Sent to the agent") until the agent answers, so agents give each
  question a surface of its own. An agent that changes a
  surface (to show what it did with your choice) draws the new version where the reply it's in is, and the earlier
  copy says it was updated below.
- **Shortcuts**: besides A2UI's own components, agents have the board's `Choice` (a question, options and a Choose
  button) and `Confirm` (two buttons), so the most common asks cost them one line.
- **A block that's wrong** isn't drawn: the thread says why, with its source behind a click. Agents can check one with
  the `a2ui_check` tool before sending it.
- **Images, video and sound** from the web aren't loaded, as in the thread's text: they're links, so a URL can't
  carry anything out just by being shown.
- **On the phone** a block is a note to open the task on the board in a browser.

## Pages in the thread

An agent can answer with a page rather than only text: a chart, a table, a diagram, a collage of screenshots, a
mockup. Ask for one ("show this as a chart") and it writes a self-contained HTML page and calls the board's
`html_render`, and the page shows in the thread where the call is, above its written reply, as wide as the reply
column and as tall as the page. It's drawn in the board's colours (your profile's tint too), its scripts run in a
sandbox away from the board, and nothing outside it loads but scripts, styles and fonts from cdnjs, jsDelivr, unpkg and
Google Fonts. A link you click in it opens in a new tab (if the page tries to open one by itself, the board asks
first). Its buttons, on hover (always shown on a touch screen), download the page or open it full screen, where it can
be zoomed; Escape closes it.

Agents can put local images in a page by their absolute paths (say, screenshots they took): the board puts them in the
page when it keeps it, so it still works once the files are gone. Only files that are images go in. The page is kept
with the board's attachments, for as long as the thread refers to it; deleting the task deletes it.

Before showing a page, an agent checks it with `html_preview`, which loads it in the board's headless browser (the one
each task's browser uses, downloaded the first time) as the thread would show it, and answers with a screenshot, how
tall the page is, and what its console said, including what the page's policy refused to load. Both tools work in plan
mode; reviewers don't get them. A page can't size itself to the window (`100vh` and the like are refused), since its
frame grows to fit it.

## Agent tools (MCP)

Each run gets the `huntaway` MCP server, which the board serves itself, in process for Claude runs,
as dynamic tools (a `huntaway` namespace, answered on the run's input) for Codex sessions started
since they were, and over HTTP for older Codex sessions (Codex can't give a session it resumes new
dynamic tools), sessions whose Codex wouldn't take dynamic tools, and compactions (see _How runs reach the board's MCP
servers_ below). A newer Codex session's subagents don't have them (Codex doesn't pass a thread's dynamic tools on to the
threads it spawns): their parent does. The tools:
`list_projects`, `list_tasks`, `get_task`, `get_task_field`, `create_task`, `update_task`, `send_to_task`,
`delete_task` (once the user confirms), `get_project`, `update_project` (a project's settings), `create_project`,
`request_user_input`, `wait` (block until something happens, showing the task as waiting; see
_Waiting_), `background_wait` (keep the task working while a background command it waits on runs; see _Background work
and dev servers_), and the pen tools (see _Pens_ in [Using the board](board.md)): `list_pens`,
`create_pen`, `update_pen` and `delete_pen`, with `pen` on `create_task`, `update_task` and
`list_tasks`; a pen is active (a tab on the board) or inactive, `active` on `create_pen`,
`update_pen` and `list_pens`; in a pen's own thread, `create_task` defaults `pen`
to its pen (for tasks on its own profile's board, on its host; an empty `pen` is none) and
`list_tasks` with no `project_id` or `pen` lists its pen's tasks. Review threads
also get `submit_review`. `create_task` and `update_task` take `merges_into` (see
_Merging into another task_ in [Concepts](concepts.md)), and task summaries show `merges_into` and
`merging_into_it`. Subprojects are gone: `merges_into` replaces them, and an old board's subprojects import as ordinary tasks.
`create_task` and `update_task` take `start_from` (see _Starting from elsewhere_), and task
summaries say what a task started from. `create_task` starts the new task's agent unless it's given
`start: false`, which agents pass when the user asks for a
task not to be started; a task created with a status other than `todo` or `in_progress` (`backlog`,
`done`) only starts with `start: true`. `update_task` moving a `todo` or `backlog` task that hasn't run yet to
`in_progress` starts its agent too, as dragging it there does. (The board's _New task_ dialog
works as before.) `create_task` and `update_task` take the task's `model` (an alias such as `fable`,
`opus`, `sonnet` or `haiku`, a full Claude model id, or a Codex model for a task on a Codex config)
and `effort` (`minimal`, `low`, `medium`, `high`, `xhigh`, `max` or `ultra`), checked as the board
checks them; left out, the project's, profile's or board's default is used, and on
`update_task` an empty string clears either. Agents set them only when the user asks or the task
calls for it. As with the thread's model picker, a change applies from the agent's next run, and
task summaries show a task's own `model` and `effort`.

Agents can't keep waking each other indefinitely. A message an agent sends with `send_to_task`, or a
task it starts with `create_task` or `update_task`, counts one more hop than the message that started (or was last
steered into) the agent's turn. A message from you, or the board's own, counts none. After three in a row (A messages
B, B answers, A follows up, B answers), the next `send_to_task` is refused: the agent is told to stop and report to you
instead, and the thread shows the refusal as a tool error. A task it creates past that point is made but not started,
and `run_workflow` is refused too. Writing to either agent starts the count again. The count is kept across a server
restart, and across hosts and profiles' boards.

To turn this limit off for a project, switch on _Let agents keep waking each other without you_ in the project's
settings, under Agents (`unlimited_agent_messages`, off by default). Its agents may then keep waking each other, and
using tokens, without you. When a message or task goes to another project, on any profile's board or host, the limit is
skipped only if both projects have it off. Threads in no project (scratch tasks, pens, the profile's assistant) always
keep it; a project's own assistant follows its project. Only you can change the setting: `get_project` shows it, but
`update_project` doesn't take it.

`get_task` gives a bounded overview of a task: small fields stay inline, `field_lengths` lists every available field's
length, and `omitted_fields` names those left out. Values over 1,000 serialized bytes are omitted, with a 6,000-byte
budget for inline values in total. Read any field with `get_task_field`, for example
`{"task_id":"IA-132","field":"last_message","offset":0,"limit":2000}`. Follow its `next_offset` until it is null.
Offsets and lengths count Unicode characters, starting at zero; the default limit is 2,000 and the maximum is 4,000.
String fields return plain text in `content`; other fields (such as `review` and `created_tasks`) return pretty JSON,
including `null` for a null value, with `format` saying `text` or `json`. Pages reflect the current field value, so a
task changing between calls may change them. Both tools use the same profile access and task-key resolution as other
board tools. On a task in a stack (see _Stack levels_ in [Concepts](concepts.md)), `get_task` has the stack's
`stack_title` and `stack_description`.

Each run also gets the `gh` MCP server, also served by the board, which runs the GitHub CLI for the
agent. MCP servers run outside Claude Code's Bash sandbox, where `gh` and `git push` often can't
reach GitHub or the user's login, so these work either way. They run in the agent's working
directory (or `dir`, or against `repo`): `pr_create`, `pr_view`, `pr_list`, `pr_checks`,
`pr_diff`, `pr_comment`, `pr_edit`, `pr_merge`, `issue_view`, `issue_list`, `issue_create`,
`issue_comment`, `run_list`, `run_view`, `api` (`gh api`), `gh` (any gh command) and `git_push`.
Their git runs with the repository's hooks and `core.fsmonitor` turned off: the agent can write
those, and they'd run its code outside the sandbox (a `pre-push` hook doesn't run for `git_push`).
For the same reason they don't run in a repository whose own config (local or worktree, not the
user's) sets a command or a way around TLS: `core.sshCommand`, `core.gitProxy`, `core.askPass`,
`core.alternateRefsCommand`, a credential helper, a remote's `receivepack`, `uploadpack`, `proxy`
or `vcs`, `http.*` proxies and TLS checks, `protocol.*.allow`, filter and diff drivers, a
submodule's `update` command and signing programs (`gpg.*program`). They don't push to or fetch
from a path on this machine (`protocol.file.allow=never`), whose git would run without their
settings, nor recurse into submodules (whose own config isn't checked; the `gh` tool refuses
`--recurse-submodules`). The account's token is in a push's environment only for one over HTTPS.
The read-only ones run without asking; the rest go through permission prompts like any tool, and
review threads don't get them. The exception is `pr_merge` while a Claude task is merging (moved
to _Ready for merge_, including while that merge waits in _Needs attention_): it runs without
asking then, so a merge doesn't stall when auto mode's check fails to answer. Reviewers find the
pull request with these tools rather than `gh` in the shell, and Codex agents are told to use them
for GitHub: `gh` in Codex's sandbox may not reach GitHub or the user's login, and Codex's own
GitHub app (the `codex_apps` server's `github_*` tools) only reaches repositories the ChatGPT
GitHub app was installed on. A project can turn the server off like any other (it's listed
under its MCP servers once a run has had it), or replace it with a server of its own named `gh`.
It needs `gh` installed and signed in (`gh auth login`) on the host.

While a run has this server, agents are told to use it rather than the gh CLI. Claude runs also
get a PreToolUse hook (`huntaway gh-hook`, passed with `--settings`) that denies Bash commands
running `gh` (`cd x && gh pr view`, `$(gh …)`, `bash -c 'gh …'` and the like) and says to use the
tools instead. Codex has no such hook, so Codex agents are only told. A project that turns the
server off, or has its own `gh`, gets neither.

**Docs.** Each run also gets the `docs` MCP server, for documents the user reads on the board: reports, plans,
research. It is the docs plugin's (HE-42: `@dire-kiwi/docs-huntaway` from
[dire-kiwi/docs](https://github.com/dire-kiwi/docs), included in this build; the board had it built in before, HA-280).
Its tools are the hosted docs app's (`publish_document`, `create_upload_url`, `list_documents`, `get_document`, `read_page`,
`move_document`, `set_document_labels`, `list_labels`, `get_feedback` and `list_components`, with the same schemas,
checks, errors and warnings, from the site's own renderer), but the documents are kept on the host, in the profile of
the run's task: each publish makes a new version (`mode: "merge"` keeps the previous version's other pages), slugs are
unique per profile, and a new document goes in a folder named after the task's project unless the agent gives
`folder`. Images go in `images` or inline as data: URIs, are converted to AVIF on the host and refused over 500 KB once
converted; the server takes requests of up to 64 MB (the board's own servers 32 MB). An image file can instead be sent
over HTTP: `create_upload_url` gives a URL on the board (`/plugins/docs/uploads/<token>`, for an hour) that the agent
`curl`s the file to, and `images` names it by the id that answers (`{ name, upload }`). A page published as HTML is a
mockup, which the user can change in the board's design editor. `get_feedback` gives the comments and form answers
the user left on the board's pages. Sharing (`share_document`) isn't there. Its tools run without asking (in
`--allowedTools`, or approved in Codex's config), its instructions say how to use it, and agents are told to publish
write-ups there and give the user the URL it returns: `<board>/docs/<profile id>/d/<slug>/` (the host's _Public URL_,
or its own address), with `-/v/<n>/` for a version, which opens as the plugin's page (see [board.md](board.md)). A
project can turn the server off (its runs then have no `docs` server at all, nor the note about it), or replace it
with its own named `docs`.

**Computer use.** On a host where it's turned on, runs also get the `desktop` MCP server (HA-273): the agent sees and
uses the host's own desktop (native apps' windows) through [Cua Driver](https://github.com/trycua/cua) (MIT). It's off
by default. On the host's page (Settings → Hosts → the host), _Computer use_ has **Install Cua Driver**, which downloads
the release Huntaway pins (`apps/server/src/desktop/cua.ts`'s `CUA_VERSION`; Cua marks every driver release a
prerelease) from GitHub, checks its size and SHA-256, and unpacks it into `<data dir>/cua-driver/<version>/`; **Check**,
which starts the driver and shows what it may do; and the switch that lets the host's agents use it, from their next
run. `HUNTAWAY_CUA_DRIVER` runs another build instead, and a `cua-driver` on PATH is used when none is installed.

- The server runs one `cua-driver mcp` for the host (on Linux it owns the driver's runtime), started
  when an agent first needs it and stopped after 10 minutes without a call. It needs the graphical
  session: a host started as a service picks up `WAYLAND_DISPLAY`, `DISPLAY` and the session bus
  from `systemctl --user show-environment` (or a `wayland-N` socket), and sets
  `CUA_DRIVER_RS_ENABLE_WAYLAND=1` on Wayland.
- Agents don't get Cua's own MCP server but ours, shaped after `agentcast`
  ([pingdotgg/t3code#28050](https://github.com/pingdotgg/t3code/pull/28050)): `health`, `apps`,
  `windows`, `read` (a window's accessibility tree, `query` and `since` to keep it small), `screen`,
  `zoom`, `verify` and `op_status` only look and need no approval; `act` (a batch of steps, Cua's
  `run_steps`, which reports what changed), `launch` and `clipboard` ask first, unless the run is in
  Bypass. A reviewer only looks, and so does a thread in plan mode until its plan is approved: the
  server refuses the rest per call, so the same run can act once the plan is approved. On Codex, an
  approval rule that asks or refuses a reading tool (say `mcp__desktop__*`) makes it ask, as on
  Claude. Their arguments are Cua's, and each task's calls are Cua's session `huntaway-<key>`.
- Nothing but `health` and `op_status` runs while the screen is locked (logind's `LockedHint`, or a
  screen locker running), and only one task drives the desktop at a time: another's actions are
  refused until two minutes after its last. Actions are journaled (`desktop_ops`): one the agent
  names with `op_id` runs at most once, so after a lost answer it asks `op_status` instead of acting
  again.
- The task panel's monitor button (shown when the host has computer use on) opens a view beside the
  thread: the window the agent last read or acted on, live while the driver runs (a capture that
  leaves the agent's snapshot alone), and what it did there. The `desktop.frame` and
  `desktop.ops` RPC methods are what it reads.
- Agents share the host's one keyboard, pointer and focus with whoever is at it, so they're told to
  keep to the background and leave the desktop as they found it. On Hyprland, Cua's background input
  needs its experimental plugin; without it the driver refuses background input, and an agent can
  only act in the foreground, which it has to ask for. A project can turn the server off, like any
  other.

**GitHub accounts.** gh can be signed in to several accounts on a host (`gh auth login` once for
each), and each profile can pick which one its agents act as there (_GitHub account_ in Settings →
Profiles → Edit, per host); a project can pick its own in its settings, overriding the profile's.
The default is gh's active account. The run's launch records the account for the `gh` server
(see below), which runs each call with that account's token (`gh auth token --user`) and no
other credentials, so switching gh's active account doesn't matter. gh gets a config folder of its
own for the call (`GH_CONFIG_DIR`, private to the user and removed afterwards) with a login for the
account's host only, so it has no token for any other host, whatever the call names; no tokens in
the environment; `GH_HOST` set to the account's host; and on Linux no session bus, so it can't
fall back on the system keyring's logins. A call that goes to another host is refused before it
runs: `--hostname`, a repository given as `HOST/OWNER/REPO` or a URL with `--repo` (or `--source`,
`--branch-repo`), and the arguments that say where the command goes, which gh's own help for the
command tells apart (a pull request's or issue's URL, an API endpoint's, a repository as
`HOST/OWNER/REPO`, `[USER@]HOST:PATH` or a URL). What the call only says (a body, fields, a search
query, a repository's homepage) doesn't count. One about a repository whose remotes are on another
host fails.
`git_push` takes a remote's name, all of whose push URLs (as git rewrites them) must be on the
account's host; it uses the account's token over HTTPS, and pushes over SSH use the host's SSH
keys (or the SSH alias the remote names). Worktree setup and merged-worktree cleanup also use
the selected account for fetches from HTTPS remotes on its GitHub host, without changing git's
saved configuration. SSH and local fetches keep git's usual authentication. If a fetch fails,
setup logs the reason in the warning's details and branches from the locally available copy.
The host's own gh calls for a task (finding its pull
request, checking a merged one before removing its worktree) and the commands of the agent's
`wait` calls use the same account, as do the reads of a wait's pull request. A wait's command doesn't get the token: `gh` on its `PATH` is a
script that runs `huntaway gh-run`, which checks each call's targets as the tools do and runs gh
with the token. The `gh` tool (and `gh` in a wait's command) refuses `gh auth` (`gh auth token`
would put the token in the thread), `config get` of a host's settings (with `-h`/`--host`, or of
`oauth_token`, which prints the token too), `gh extension` and changes to gh's aliases and settings
(`alias set`, `alias import`, `alias delete`, `config set`, `config clear-cache`), whatever the
thread's permission mode. gh's command has to come first (only `--help` and `--version` may come
before it), and so does `alias`'s and `config`'s subcommand. An account that isn't signed in to gh fails the tool call
(and a `wait` with a command, without running it) with a message saying so, and the host skips its
own lookups. The `profiles.githubAccounts` RPC method lists the accounts gh is signed in to on a host,
and profiles and projects take `github_account` (a login, or `HOST/LOGIN` for a GitHub
Enterprise host; null for the default). Agents can't change it with `update_project`.

**How runs reach the board's MCP servers.** The board serves both servers itself, so a run has no
MCP helper process of its own.

A Claude run that takes input (every run but a `/compact`) has the board's tools as an in-process
("SDK") MCP server of Claude Code's, over its control protocol, as its permission prompts are (HA-221,
`apps/server/src/mcp/transport/control.ts`). The run's input starts with an `initialize` control
request that registers the `huntaway` server (`sdkMcpServers`), with no time limit on its calls and
none moved to the background, and gives Claude Code its handshake's results (`sdkMcpServerManifests`:
its `initialize` and `tools/list`, the reviewers' tools for a review thread), so it needn't ask for
them before the first turn. Claude Code sends each MCP message as an `mcp_message` control request
on the run's output (`out.jsonl`), and gets the server's JSON-RPC answer in a `control_response` on
its input (`input.jsonl`). A tool call is a board call like any other (the same dispatch, the same
policy: reviewers' and planning threads' limits, approvals, approval rules, linked hosts), recorded
in `mcp_calls` as `stdio:<run id>:<request id>` with what answering it takes, and its task is its
run's: the run's `mcp.json` has no board server, and the board's HTTP server refuses the run (it has
only `gh` there). After a restart the run's output is followed from its saved offset, past the calls
already read, so those still going (a `wait`, an approval that `delete_task` or `update_project`
asked for) are taken up again from `mcp_calls` and answered when they're done: a `wait` keeps its
deadline and what it watches. A call that may have taken effect before the restart cut it short
(`create_task`, say) isn't run again, and the agent is told so. A call Claude Code gives up on (its
turn was interrupted, or a tool call beside it failed) isn't answered: a `wait` ends, and an approval
that `delete_task` or `update_project` asked for expires, so it can't be given once the agent has
moved on. Claude Code says so with a `notifications/cancelled` MCP message (`mcp_message`) naming the
call's JSON-RPC id, which the board finds among the run's open calls in `mcp_calls`; a permission
prompt it gives up on is a `control_cancel_request` instead.

Older Codex sessions and compactions reach the board's tools over MCP's streamable HTTP transport, and every
run reaches the `gh` server and the plugins' (`docs`) that way, at `/api/mcp/<run id>/huntaway`, `/api/mcp/<run id>/gh` and `/api/mcp/<run id>/docs` on
the host's internal address (`127.0.0.1:<port>`, the host that runs the agent). Each run's `mcp.json` has them as `http` servers with a bearer token of the
run's own (an HMAC of the run's id with the host's token), which only acts as that run: the server
says which run a call is for, not the agent, and the agent never holds the host's token. What the
`gh` server needs of the run (its working directory and GitHub account) is in the run's folder
(`mcp-run.json`), not in the request. Claude Code gives an HTTP server's call 5 minutes
without news before it aborts it, so the entries set `timeout` (a day for the board's, as
`MCP_TOOL_TIMEOUT`, and 15 minutes for gh's).

Each tool call is answered as a server-sent event stream that starts with an event id (and a
`retry` time of 5 seconds). When the stream breaks, as a server restart does, Claude Code and
Codex reconnect with that id (`Last-Event-ID`) and get the call's answer on the new stream: the
board's call picks up where it was (a permission prompt or `wait` carries on, a finished call
answers what it recorded, and a call the restart cut short says so). A `gh` call's output is lost if the server restarted while it ran, and the agent is told
it may or may not have taken effect. Claude Code tries twice, 5 seconds apart, before it gives
the call up (the agent then sees that it failed); a restart takes a second or two. Codex keeps
trying, with backoff. Claude Code also drops a call 90 seconds after its connection broke unless
the call has made progress since, so the streams send progress notifications every 20 seconds
(and as soon as a client reconnects).
