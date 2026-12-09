#!/usr/bin/env node
// A task's agent's runs, from its start to its end, on one test server (HE-141, R3.4 and R3.5, R6.1 and R6.2; docs/plan/
// rust/03-testing.md, Wire): the same steps on a TypeScript host and a Rust host, each with the fake claude (or the fake
// codex, or the fake ACP agent), give the same tasks and threads once ids, times and paths are normalized.
//
//   node rust/runs/scripts/runs-flow.mjs --env <server env> [--agent claude|codex|acp] [--out <file>]
//   node rust/runs/scripts/runs-flow.mjs --compare <a.json> <b.json>
//
// The server is a `scripts/test-server.sh --seed --fake-claude` one (`--rust` too, for the Rust host); for `--agent
// codex` started with `--codex-bin packages/testing/bin/fake-codex` too, and the seed's config is made a Codex one (its
// folder `<data dir>/codex-home`); for `--agent acp` the config is made an ACP agent's, its command
// packages/testing/bin/fake-acp (or $HUNTAWAY_FAKE_ACP, tests/parity/fakes.sh). The steps, on its project "Test"
// (TES), with automatic reviews off (the reviews area is R5.4's):
// Titles are given and pinned, so no title is written by a model (`Titles`).
//   TES-1 created with `start`: its run ends in In review; sent "hello again", which resumes its session; `/new`.
//   TES-2 created with `start`, its description "fake-until-interrupted" (a turn that goes on until it is stopped):
//         steered "a steer" while it works; queued "q1" for the turn's end, which `tasks.dropQueued` takes back; queued
//         "after the turn"; stopped, so its run ends "Stopped by user" and the queued message starts the next run.
//   TES-3 created without `start`, then sent "" (what moving it to In progress does): its run starts on its start.
//   TES-4, TES-5 "fake-ask-permission": the agent's permission prompt allowed, and denied with a message.
// Then (R5.4, R5.5) with automatic reviews and summaries on:
//   TES-6 "fake-commit fake-review-fixes-once": its run commits and ends In progress for its review; the reviewer finds
//         an issue, which goes back to its agent (a round of fixes, another commit); reviewed again, it passes, its
//         changes are summarised, and it moves to In review. Moved to Ready for merge, its agent is asked to merge. The
//         fake doesn't merge here (with no HUNTAWAY_FAKE_CLAUDE_MERGE; with `branch`, its push is refused, as the seeded
//         repository has main checked out): its run ends with the task still merging, in Needs attention, and the user
//         moves it to Done. A fake that merges and says so (`update_task`) leaves it in Done itself.
//   TES-7, TES-8 (no agents): TES-8 merges into TES-7, which is closed as not done: TES-8 is held, then sent onward
//         (`tasks.mergeTarget`).
// The server may be started with --fake-gh too, so nothing reaches GitHub.
//   TES-9 "out-of-usage": the config out of usage until its reset, then `tasks.waitForLimit`.
//   TES-10 (R7.4) "fake-commit" in a project that uses workflows: entering In review runs one (changed → a text step in
//         its own thread → a message to the agent with its output, one round); the message's run ends in In review,
//         which runs it again, out of rounds: Needs attention. Then it's run by hand on TES-1. The report has both
//         tasks' workflow runs and step threads, and the run by hand as `workflows.run` answered it.
//   TES-11 (R7.4, `WorkflowFacts`): a workflow's In progress column that waits for `finish_work` (`done_when:
//         "finish"`) holds the task: its first prompt is the column's, the run that doesn't call it ends in Needs
//         attention, and the next, which does, is taken on by the workflow to Backlog.
//   TES-12 (HE-118) a set led from TES with WEB-1 in a second project ("Web", WEB, a fresh repository): the lead's launch
//         sets up WEB-1's worktree and is given it; its run ends in In review, and WEB-1, unchanged, closed as not done.
//   TES-13 "fake-ask-permission fake-cut-emoji": as TES-4, every line of the agent's with half an emoji in it.
// The report also has what the fake claude's agent runs were started with (its log): their config folders
// (`CLAUDE_CONFIG_DIR`; runs-flow.sh gives the seed an empty one of its own) and the lead's `--add-dir`s.
// For `--agent acp` the report has each run's `acp.json` too, in the order they were written: its MCP servers and the
// tools it may call without asking (`approved_mcp`, HE-147; the images server's with --fake-agy), the board's address
// and secrets left out.
// It prints (or writes to --out) each task (`tasks.get`), its context (`tasks.context`, the meter's breakdown) and its
// thread (`threads.page`), normalized. `--compare` exits
// 1 with the differences when two such files differ.
import { execFileSync } from "node:child_process"
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..")
const args = process.argv.slice(2)
const opt = (name) => {
  const i = args.indexOf(name)
  return i < 0 ? null : args[i + 1]
}

if (args[0] === "--compare") {
  const [a, b] = [JSON.parse(readFileSync(args[1], "utf8")), JSON.parse(readFileSync(args[2], "utf8"))]
  const diffs = []
  const walk = (x, y, at) => {
    if (JSON.stringify(x) === JSON.stringify(y)) return
    if (x !== null && y !== null && typeof x === "object" && typeof y === "object" && Array.isArray(x) === Array.isArray(y)) {
      const keys = Array.isArray(x) ? [...Array(Math.max(x.length, y.length)).keys()] : [...new Set([...Object.keys(x), ...Object.keys(y)])]
      for (const k of keys) walk(x[k], y[k], `${at}.${k}`)
      // The same keys in another order is a difference on the wire too.
      if (!Array.isArray(x) && JSON.stringify(Object.keys(x)) !== JSON.stringify(Object.keys(y))) diffs.push(`${at}: keys in another order`)
      return
    }
    diffs.push(`${at}: ${JSON.stringify(x)} vs ${JSON.stringify(y)}`)
  }
  walk(a, b, "")
  for (const d of diffs) console.log(d)
  console.log(diffs.length === 0 ? "the same" : `${diffs.length} differences`)
  process.exit(diffs.length === 0 ? 0 : 1)
}

const envFile = opt("--env")
if (envFile === null) {
  console.error("usage: runs-flow.mjs --env <server env> [--out <file>] | --compare <a> <b>")
  process.exit(2)
}
const env = Object.fromEntries(
  readFileSync(envFile, "utf8")
    .split("\n")
    .flatMap((l) => {
      const m = /^export (\w+)=(.*)$/.exec(l)
      return m === null ? [] : [[m[1], m[2]]]
    }),
)
const dataDir = env.HUNTAWAY_TEST_DATA_DIR

const rpc = (method, payload) => {
  const out = execFileSync(join(root, "apps/server/bin/huntaway"), ["rpc", "--env", envFile, method, JSON.stringify(payload)], {
    encoding: "utf8",
  })
  return JSON.parse(out)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** Waits until `ok` holds of the task (polled; this drives a server from outside, as a user would). */
const until = async (key, what, ok) => {
  for (let i = 0; i < 300; i++) {
    const t = rpc("tasks.get", { id: key })
    if (ok(t)) return t
    await sleep(200)
  }
  throw new Error(`${key}: never ${what}`)
}
const idle = (key) => until(key, "idle", (t) => !t.running)
const items = (t) => rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 }).items

rpc("projects.update", { id: env.HUNTAWAY_TEST_PROJECT, patch: { auto_review: false } })
const agent = opt("--agent") ?? "claude"
if (agent !== "claude") {
  const [config] = rpc("configs.list", {}).filter((c) => c.name === "test")
  const home = join(dataDir, `${agent}-home`)
  mkdirSync(home, { recursive: true })
  const patch =
    agent === "codex"
      ? { agent, config_dir: home }
      : { agent, config_dir: home, command: process.env.HUNTAWAY_FAKE_ACP || join(root, "packages/testing/bin/fake-acp") }
  rpc("configs.update", { id: config.id, patch })
}
const project = env.HUNTAWAY_TEST_PROJECT
const create = (title, description, start) => rpc("tasks.create", { task: { project_id: project, title, description, ...(start ? { start: true } : {}) } })

// TES-1: a run from its start to its end, a message that resumes it, and `/new`.
// Titles are pinned, so that the user's messages don't have them written again (`Titles`).
const pin = (id) => rpc("tasks.update", { id, patch: { title_pinned: true } })
const one = create("Say hi", "Reply hi", true).id
await idle("TES-1")
pin(one)
rpc("tasks.send", { id: one, text: "hello again" })
await until("TES-1", "ran again", (t) => !t.running && items(t).filter((i) => i.type === "turn_result").length >= 2)
rpc("tasks.send", { id: one, text: "/new" })

// TES-2: steered, queued for the turn's end, the queue taken back and queued again, stopped.
const two = create("Long one", "fake-until-interrupted", true).id
pin(two)
await until("TES-2", "working", (t) => t.running && items(t).some((i) => i.type === "assistant_message" || i.type === "user_message"))
await sleep(500)
rpc("tasks.send", { id: two, text: "a steer" })
// Claude Code echoes a steer as it takes it in; Codex once the model moves on (a turn that goes on until it is stopped
// never does: the steer starts the next turn), and an ACP agent has no steer (it starts the next turn too).
if (agent === "claude") await until("TES-2", "steered", (t) => items(t).some((i) => i.type === "user_message" && i.text === "a steer"))
else await sleep(1000)
rpc("tasks.send", { id: two, text: "q1", queue: true })
const dropped = rpc("tasks.dropQueued", { id: two })
rpc("tasks.send", { id: two, text: "after the turn", queue: true })
const stopped = rpc("tasks.stop", { id: two })
await until("TES-2", "ran the queued message", (t) => !t.running && items(t).some((i) => i.type === "user_message" && i.text === "after the turn"))
await idle("TES-2")

// TES-3: started as moving it to In progress does.
const three = create("Moved", "Do it", false).id
rpc("tasks.send", { id: three, text: "" })
await until("TES-3", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))

// TES-4 and TES-5: the agent asks for permission (a Bash call, `can_use_tool` on its output); the user allows it, and
// in the other denies it with a message.
const prompted = async (key, id) => {
  for (let i = 0; i < 300; i++) {
    const [p] = rpc("permissions.pending", { task_id: id })
    if (p !== undefined) return p
    await sleep(200)
  }
  throw new Error(`${key}: never asked`)
}
const four = create("Ask me", "fake-ask-permission", true).id
rpc("permissions.answer", { id: (await prompted("TES-4", four)).id, answer: { decision: "allow" } })
await until("TES-4", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))
const five = create("Ask me again", "fake-ask-permission", true).id
rpc("permissions.answer", { id: (await prompted("TES-5", five)).id, answer: { decision: "deny", message: "not now" } })
await until("TES-5", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))

const keys = ["TES-1", "TES-2", "TES-3", "TES-4", "TES-5"]
let waited = null
let reviewed = null
let mergedSix = null
let onward = null
let byHand = null
let workflowRuns = null
if (agent === "claude") {
  // TES-6: a review with a round of fixes, its summary, and its merge.
  rpc("projects.update", { id: project, patch: { auto_review: true, auto_summary: true, review_rounds: 2 } })
  const six = create("Reviewed", "fake-commit fake-review-fixes-once", true).id
  pin(six)
  const settled = (t) =>
    !t.running && t.review !== null && t.review.state !== "running" && t.summaries.every((x) => x.state !== "running") && t.status !== "in_progress"
  reviewed = await until("TES-6", "reviewed", (t) => settled(t) && t.review.state === "passed" && t.summaries.length > 0)
  rpc("tasks.update", { id: six, patch: { status: "ready_for_merge" } })
  const asked = (t) => items(t).some((i) => i.type === "user_message" && String(i.text).startsWith('The user moved this task to "Ready for merge".'))
  // The fake merges and says so (HUNTAWAY_FAKE_CLAUDE_MERGE=branch), or doesn't: its run ends with the task still
  // merging, in Needs attention, and the user moves it to Done.
  const afterMerge = await until("TES-6", "asked to merge", (t) => !t.running && asked(t) && (t.status === "done" || t.status === "needs_attention"))
  mergedSix = afterMerge.status === "done" ? afterMerge : rpc("tasks.update", { id: six, patch: { status: "done", resolution: "done" } })

  // TES-7 and TES-8: what merges into a task closed without being merged is held, then sent onward.
  const seven = create("Target", "Closed", false).id
  const eight = create("Into it", "Held", false).id
  pin(seven)
  pin(eight)
  rpc("tasks.update", { id: eight, patch: { merges_into: seven } })
  rpc("tasks.update", { id: seven, patch: { status: "done", resolution: "not_done" } })
  await until("TES-8", "held", (t) => t.status === "needs_attention")
  onward = rpc("tasks.mergeTarget", { id: eight, to: "onward" })
  keys.push("TES-6", "TES-7", "TES-8")

  // TES-9: its agent runs out of usage ("out-of-usage": a rate limit event and a turn refused for the limit), so the task
  // notes when it resets; "Carry on then" (`tasks.waitForLimit`) has it wait for the reset (R3.6).
  const nine = create("Out of usage", "out-of-usage", true).id
  pin(nine)
  await until("TES-9", "out of usage", (t) => !t.running && t.limit_reset_at !== null && t.status === "needs_attention")
  waited = rpc("tasks.waitForLimit", { id: nine })
  keys.push("TES-9")

  // TES-10 (R7.4): the project uses workflows. Its workflow starts as the task enters In review: a check that its work
  // changed, a text step ("Notes", its own thread) and a message to the task's agent with what it wrote, one round.
  // The message starts the agent again, whose run ends in In review, which runs the workflow again: out of rounds, the
  // task needs attention. Then the workflow is run by hand from its start, on TES-1.
  rpc("projects.update", { id: project, patch: { use_workflows: true, auto_review: false, auto_summary: false } })
  const flow = rpc("workflows.create", {
    workflow: {
      project_id: project,
      name: "Notes",
      graph: {
        nodes: [
          { kind: "trigger", on: "manual", id: "start", x: 0, y: 0 },
          { kind: "column", status: "in_review", prompt: "", id: "review", x: 0, y: 120 },
          { kind: "condition", check: "changed", id: "changed", x: 200, y: 120 },
          { kind: "agent", name: "Notes", prompt: "Write notes on {{task.key}}.", output: "text", tab: "Notes", id: "notes", x: 400, y: 120 },
          { kind: "send_to_task", message: "The notes: {{notes.text}}", max_rounds: 1, id: "tell", x: 600, y: 120 },
        ],
        edges: [
          { from: "start", port: "out", to: "notes" },
          { from: "review", port: "done", to: "changed" },
          { from: "changed", port: "yes", to: "notes" },
          { from: "notes", port: "done", to: "tell" },
        ],
      },
    },
  })
  const ten = create("Worked on", "fake-commit", true).id
  pin(ten)
  const settledRuns = (t) => rpc("workflows.runsOfTask", { task_id: t.id }).runs.every((r) => r.state !== "running")
  await until("TES-10", "out of rounds", (t) => !t.running && t.status === "needs_attention" && settledRuns(t))
  byHand = rpc("workflows.run", { id: flow.id, task_id: one })
  await until("TES-1", "its workflow run", (t) => !t.running && settledRuns(t))
  workflowRuns = ["TES-10", "TES-1"].map((key) => {
    const t = rpc("tasks.get", { id: key })
    const runs = rpc("workflows.runsOfTask", { task_id: t.id })
    const steps = [...new Set(runs.runs.flatMap((r) => Object.values(r.nodes).flatMap((n) => (n.thread_id === undefined ? [] : [n.thread_id]))))]
    return {
      runs,
      threads: steps.map((id) => ({ task: rpc("tasks.get", { id }), thread: rpc("threads.page", { task_id: id, before: 1e9, limit: 200 }) })),
    }
  })
  keys.push("TES-10")

  // TES-11 (the `WorkflowFacts` seam): another workflow's In progress column, which waits for `finish_work`, holds the
  // task its run worked on. Its first prompt is the column's (and says how to finish); the run ends without
  // `finish_work`: Needs attention. Sent a message whose run calls it ("fake-board-call"), the workflow takes the task
  // on from the column, to Backlog.
  rpc("workflows.create", {
    workflow: {
      project_id: project,
      name: "Work",
      graph: {
        nodes: [
          { kind: "column", status: "in_progress", prompt: "Build {{task.title}}.", done_when: "finish", id: "work", x: 0, y: 0 },
          { kind: "column", status: "backlog", prompt: "", id: "out", x: 200, y: 0 },
        ],
        edges: [{ from: "work", port: "done", to: "out" }],
      },
    },
  })
  const eleven = create("Held", "Hold it", true).id
  pin(eleven)
  await until("TES-11", "held for finish_work", (t) => !t.running && t.status === "needs_attention")
  rpc("tasks.send", { id: eleven, text: "fake-board-call finish_work {}" })
  await until("TES-11", "taken on by its workflow", (t) => !t.running && t.status === "backlog" && settledRuns(t))
  workflowRuns.push({ runs: rpc("workflows.runsOfTask", { task_id: eleven }), threads: [] })
  keys.push("TES-11")

  // TES-12 (HE-118): a set across repositories, led from TES with WEB-1 in a second project's repository. The lead's
  // launch sets up WEB-1's worktree with its own and is given it (`--add-dir`, the run's grant); its run ends with its
  // work finished, and WEB-1, with no changes, is closed as not done.
  rpc("projects.update", { id: project, patch: { use_workflows: false } })
  const webRepo = join(dataDir, "repo-web")
  const git = (...a) => execFileSync("git", ["-C", webRepo, ...a], { encoding: "utf8" })
  execFileSync("git", ["init", "-q", "-b", "main", webRepo])
  writeFileSync(join(webRepo, "README.md"), "# Web\n")
  git("add", "README.md")
  git("-c", "user.name=test", "-c", "user.email=test@example.invalid", "commit", "-qm", "Initial commit")
  const web = rpc("projects.create", { project: { profile_id: env.HUNTAWAY_TEST_PROFILE, name: "Web", key: "WEB", repo_path: webRepo } })
  rpc("projects.update", { id: web.id, patch: { auto_review: false } })
  const lead = rpc("tasks.create", { task: { project_id: project, title: "Across", description: "Reply hi", also_in: [web.id], start: true } }).id
  pin(lead)
  await until("TES-12", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))
  await until("WEB-1", "closed by its lead's end", (t) => t.status !== "todo")
  keys.push("TES-12", "WEB-1")

  // TES-13 (HE-141): every line the agent writes has half an emoji in it ("fake-cut-emoji", a lone surrogate escape,
  // which `JSON.parse` reads and serde_json refuses): its permission prompt is asked, its tool call completes, and its
  // turn ends.
  const thirteen = create("Cut", "fake-ask-permission fake-cut-emoji", true).id
  pin(thirteen)
  rpc("permissions.answer", { id: (await prompted("TES-13", thirteen)).id, answer: { decision: "allow" } })
  await until("TES-13", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))
  keys.push("TES-13")
} else {
  // TES-6 (Codex and ACP agents): a call of the board's tools (a dynamic tool's for Codex, the board's MCP server's
  // through `mcp-stdio` for the ACP agent), one both hosts serve (`a2ui_rules`).
  create("Board call", "fake-board-call a2ui_rules {}", true)
  await until("TES-6", "ran", (t) => !t.running && items(t).some((i) => i.type === "turn_result"))
  keys.push("TES-6")
}

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu
const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/gu
const normal = (v) =>
  JSON.parse(
    JSON.stringify(v, (k, x) => {
      if (typeof x === "string")
        return (
          x
            .split(dataDir)
            .join("<data>")
            .replace(UUID, "<uuid>")
            .replace(TIME, "<time>")
            .replace(/stream:[^"]*/u, "stream:<id>")
            .replace(/toolu_[0-9a-f]+/gu, "toolu_<id>")
            // The fake codex's and fake ACP agent's own ids.
            .replace(/\b(cmd|msg|call|thread|q|compact|turn|session|tool|item|sess)-[0-9a-f]{8,}\b/gu, "$1-<id>")
            // The ACP adapter's seed for a run's item ids (`<seed>:msg:1`), and fake-acp's call ids.
            .replace(/\b[0-9a-z]{6,16}:(msg|tool|q|think|plan|turn|item|reasoning)\b/gu, "<seed>:$1")
            .replace(/\bcall_[0-9a-f]{12}\b/gu, "call_<id>")
            // When a fake limit resets: the fake says so from its clock.
            .replace(/resets \d{1,2}:\d\d(am|pm)/gu, "resets <clock>")
            // A task's temp folder, named for its data folder and task.
            .replace(/\/ha-[0-9a-f]{8}\/[0-9a-f]{12}\b/gu, "/<temp>")
            // Commits: each host's run makes its own.
            .replace(/\b[0-9a-f]{40}\b/gu, "<sha>")
            .replace(/\b[0-9a-f]{10}\b/gu, "<sha>")
            // A short commit the fake cut its quote of a prompt at (TES-10's notes, quoted again).
            .replace(/\(commit [0-9a-f]{1,9} \(/gu, "(commit <sha> (")
        )
      // How long a fake turn took, and what a turn's tokens cost, aren't the hosts' to say.
      if (k === "duration_ms" || k === "position") return "<n>"
      return x
    }),
  )
// What the fake claude's agent runs (not the servers' side calls: titles and the like) were started with: the config
// folders (`CLAUDE_CONFIG_DIR`), and the folders TES-12's lead was given besides its temp folder.
const started = (() => {
  let text = ""
  try {
    text = readFileSync(join(dataDir, "fake-claude.log"), "utf8")
  } catch {
    return null
  }
  const runs = text
    .split("\n")
    .filter((l) => l !== "")
    .map((l) => JSON.parse(l))
    .filter((e) => e.args.includes("--input-format"))
  const addDirs = (e) => e.args.flatMap((a, i) => (e.args[i - 1] === "--add-dir" && a !== e.tmpdir ? [a] : []))
  return normal({
    config_dirs: [...new Set(runs.map((e) => e.config_dir))].sort(),
    lead_dirs: runs.filter((e) => String(e.prompt).includes("TES-12: Across")).map(addDirs),
  })
})()
// Each ACP run's spec. What differs by host or run is left out: the program that bridges the board's tools, the port,
// and the values of headers and variables, which are secrets.
const specs = () => {
  const runs = join(dataDir, "runs")
  const files = readdirSync(runs)
    .map((id) => join(runs, id, "acp.json"))
    .filter((f) => existsSync(f))
    .sort((a, b) => statSync(a).mtimeMs - statSync(b).mtimeMs)
  const unnamed = (list) => list?.map((x) => ({ ...x, value: "<value>" }))
  return files.map((f) => {
    const spec = JSON.parse(readFileSync(f, "utf8"))
    const servers = spec.mcp_servers.map((m) => ({
      ...m,
      ...(m.command === undefined ? {} : { command: "<huntaway>" }),
      ...(m.url === undefined ? {} : { url: m.url.replace(/127\.0\.0\.1:\d+/u, "<host>") }),
      ...(m.headers === undefined ? {} : { headers: unnamed(m.headers) }),
      ...(m.env === undefined ? {} : { env: unnamed(m.env) }),
    }))
    return normal({ ...spec, mcp_servers: servers })
  })
}
const report = {
  started,
  specs: agent === "acp" ? specs() : null,
  dropped: normal({ queued_message: dropped.queued_message }),
  stopped,
  waited: waited === null ? null : normal({ waiting: waited.waiting, status: waited.status, limit_reset_at: waited.limit_reset_at }),
  tasks: keys.map((key) => {
    const t = rpc("tasks.get", { id: key })
    return {
      task: normal(t),
      context: normal(rpc("tasks.context", { id: t.id })),
      thread: normal(rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 })),
    }
  }),
  // TES-6's reviewer's and summarizer's threads.
  threads: (reviewed === null ? [] : [...reviewed.review.reviewers.map((r) => r.thread_id), ...reviewed.summaries.map((x) => x.thread_id)]).map((id) => {
    const t = rpc("tasks.get", { id })
    return { task: normal(t), thread: normal(rpc("threads.page", { task_id: id, before: 1e9, limit: 200 })) }
  }),
  merged: mergedSix === null ? null : normal(mergedSix),
  onward: onward === null ? null : normal(onward),
  byHand: byHand === null ? null : normal(byHand),
  workflows: workflowRuns === null ? null : normal(workflowRuns),
}
const text = `${JSON.stringify(report, null, 2)}\n`
const out = opt("--out")
if (out === null) process.stdout.write(text)
else writeFileSync(out, text)
