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
// packages/testing/bin/fake-acp. The steps, on its project "Test" (TES), with automatic reviews off (the reviews area is
// R5.4's):
// Titles are given and pinned, so no title is written by a model (`Titles`).
//   TES-1 created with `start`: its run ends in In review; sent "hello again", which resumes its session; `/new`.
//   TES-2 created with `start`, its description "fake-until-interrupted" (a turn that goes on until it is stopped):
//         steered "a steer" while it works; queued "q1" for the turn's end, which `tasks.dropQueued` takes back; queued
//         "after the turn"; stopped, so its run ends "Stopped by user" and the queued message starts the next run.
//   TES-3 created without `start`, then sent "" (what moving it to In progress does): its run starts on its start.
//   TES-4, TES-5 "fake-ask-permission": the agent's permission prompt allowed, and denied with a message.
//   TES-6 "out-of-usage": the config out of usage until its reset, then `tasks.waitForLimit`.
// It prints (or writes to --out) each task (`tasks.get`), its context (`tasks.context`, the meter's breakdown) and its
// thread (`threads.page`), normalized. `--compare` exits
// 1 with the differences when two such files differ.
import { execFileSync } from "node:child_process"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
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
  const patch = agent === "codex" ? { agent, config_dir: home } : { agent, config_dir: home, command: join(root, "packages/testing/bin/fake-acp") }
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
if (agent === "claude") {
  // TES-6: its agent runs out of usage ("out-of-usage": a rate limit event and a turn refused for the limit), so the task
  // notes when it resets; "Carry on then" (`tasks.waitForLimit`) has it wait for the reset (R3.6).
  const six = create("Out of usage", "out-of-usage", true).id
  pin(six)
  await until("TES-6", "out of usage", (t) => !t.running && t.limit_reset_at !== null && t.status === "needs_attention")
  waited = rpc("tasks.waitForLimit", { id: six })
  keys.push("TES-6")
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
        )
      // How long a fake turn took, and what a turn's tokens cost, aren't the hosts' to say.
      if (k === "duration_ms" || k === "position") return "<n>"
      return x
    }),
  )
const report = {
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
}
const text = `${JSON.stringify(report, null, 2)}\n`
const out = opt("--out")
if (out === null) process.stdout.write(text)
else writeFileSync(out, text)
