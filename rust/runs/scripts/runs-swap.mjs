#!/usr/bin/env node
// A run that one host started and another follows, steers, stops and ends (HE-141, R3.5; tests/parity/runs-swap.sh drives
// it): its two halves, each on one test server's env.
//
//   node rust/runs/scripts/runs-swap.mjs start --env <server env> [--agent codex]    a task whose turn goes on until it
//                                                               is stopped, started
//   node rust/runs/scripts/runs-swap.mjs finish --env <server env> [--agent codex]   steered, stopped, and its end: the
//                                                               task and its thread, normalized, on stdout
//
// The task is TES-1 of a `test-server.sh --seed --fake-claude` server's project (its description
// "fake-until-interrupted", automatic reviews off, its title pinned). With `--agent codex` the seed's config is made a
// Codex one first (the server started with `--codex-bin packages/testing/bin/fake-codex`).
import { execFileSync } from "node:child_process"
import { mkdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..")
const [step, , envFile, , agentArg] = process.argv.slice(2)
const agent = agentArg ?? "claude"
const env = Object.fromEntries(
  readFileSync(envFile, "utf8")
    .split("\n")
    .flatMap((l) => {
      const m = /^export (\w+)=(.*)$/.exec(l)
      return m === null ? [] : [[m[1], m[2]]]
    }),
)
const rpc = (method, payload) =>
  JSON.parse(execFileSync(join(root, "apps/server/bin/huntaway"), ["rpc", "--env", envFile, method, JSON.stringify(payload)], { encoding: "utf8" }))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const items = (t) => rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 }).items
const until = async (what, ok) => {
  for (let i = 0; i < 300; i++) {
    const t = rpc("tasks.get", { id: "TES-1" })
    if (ok(t)) return t
    await sleep(200)
  }
  throw new Error(`TES-1: never ${what}`)
}

if (step === "start") {
  rpc("projects.update", { id: env.HUNTAWAY_TEST_PROJECT, patch: { auto_review: false } })
  if (agent === "codex") {
    const [config] = rpc("configs.list", {}).filter((c) => c.name === "test")
    const home = join(env.HUNTAWAY_TEST_DATA_DIR, "codex-home")
    mkdirSync(home, { recursive: true })
    rpc("configs.update", { id: config.id, patch: { agent, config_dir: home } })
  }
  const t = rpc("tasks.create", { task: { project_id: env.HUNTAWAY_TEST_PROJECT, title: "Long one", description: "fake-until-interrupted", start: true } })
  rpc("tasks.update", { id: t.id, patch: { title_pinned: true } })
  // Its agent has started (its pid written) and is in its turn.
  const dir = env.HUNTAWAY_TEST_DATA_DIR
  for (let i = 0; i < 300; i++) {
    const runs = execFileSync("sh", ["-c", `cat ${dir}/runs/*/pid 2>/dev/null || true`], { encoding: "utf8" })
    if (runs.trim() !== "") break
    await sleep(200)
  }
  await sleep(500)
} else if (step === "finish") {
  const t = rpc("tasks.get", { id: "TES-1" })
  rpc("tasks.send", { id: t.id, text: "a steer" })
  // Claude Code echoes a steer as it takes it in; Codex once the model moves on, which a turn that goes on until it is
  // stopped never does: the steer starts the next turn, after the stop.
  if (agent === "claude") await until("steered", (x) => items(x).some((i) => i.type === "user_message" && i.text === "a steer"))
  else await sleep(1000)
  rpc("tasks.stop", { id: t.id })
  const done = await until("stopped", (x) => !x.running && items(x).some((i) => i.type === "user_message" && i.text === "a steer"))
  const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu
  const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/gu
  const dataDir = env.HUNTAWAY_TEST_DATA_DIR
  const normal = (v) =>
    JSON.parse(
      JSON.stringify(v, (k, x) => {
        if (typeof x === "string")
          return x
            .split(dataDir)
            .join("<data>")
            .replace(UUID, "<uuid>")
            .replace(TIME, "<time>")
            .replace(/\b(cmd|msg|call|thread|q|compact)-[0-9a-f]{8,}\b/gu, "$1-<id>")
        if (k === "duration_ms" || k === "position" || k === "context") return "<n>"
        return x
      }),
    )
  process.stdout.write(`${JSON.stringify({ task: normal(done), thread: normal(rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 })) }, null, 2)}\n`)
} else {
  console.error("usage: runs-swap.mjs start|finish --env <server env>")
  process.exit(2)
}
