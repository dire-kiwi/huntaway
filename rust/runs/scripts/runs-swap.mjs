#!/usr/bin/env node
// A run that one host started and another follows, steers, stops and ends (HE-141, R3.5; tests/parity/runs-swap.sh drives
// it): its two halves, each on one test server's env.
//
//   node rust/runs/scripts/runs-swap.mjs start --env <server env> [--background] [--agent codex]    a task whose turn goes on until it
//                                                               is stopped, started
//   node rust/runs/scripts/runs-swap.mjs finish --env <server env> [--background] [--agent codex]   steered, stopped, and its end: the
//                                                               task and its thread, normalized, on stdout
//
// The task is TES-1 of a `test-server.sh --seed --fake-claude` server's project (its description
// "fake-until-interrupted", automatic reviews off, its title pinned). With --background (R3.7) its turn has also
// started a dev server in the background ("fake-dev-server"): the second host shows it from the run's folder
// (`background_work`), the stop ends it with the run, and the next run's prompt says what was stopped
// (`lost_background`); the output has the work shown after the switch and the start of that prompt too.
// With `--agent codex` the seed's config is made a Codex one first (the server started with `--codex-bin
// packages/testing/bin/fake-codex`).
//
//   node rust/runs/scripts/runs-swap.mjs review-start --env <env>    R5.4: TES-1 "fake-commit" with automatic reviews on,
//                                                               left once its reviewer's run is going (the fake claude
//                                                               started with HUNTAWAY_FAKE_CLAUDE_SLEEP, so it's slow)
//   node rust/runs/scripts/runs-swap.mjs review-finish --env <env>   the review's end on the other host: TES-1, its
//                                                               thread and its reviewer's, normalized, on stdout
import { execFileSync } from "node:child_process"
import { mkdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..")
const [step, , envFile] = process.argv.slice(2)
const background = process.argv.includes("--background")
const at = process.argv.indexOf("--agent")
const agent = at < 0 ? "claude" : process.argv[at + 1]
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
  const description = background ? "fake-dev-server fake-until-interrupted" : "fake-until-interrupted"
  const t = rpc("tasks.create", { task: { project_id: env.HUNTAWAY_TEST_PROJECT, title: "Long one", description, start: true } })
  rpc("tasks.update", { id: t.id, patch: { title_pinned: true } })
  // Its agent has started (its pid written) and is in its turn.
  const dir = env.HUNTAWAY_TEST_DATA_DIR
  for (let i = 0; i < 300; i++) {
    const runs = execFileSync("sh", ["-c", `cat ${dir}/runs/*/pid 2>/dev/null || true`], { encoding: "utf8" })
    if (runs.trim() !== "") break
    await sleep(200)
  }
  // Its dev server shown, with the command that started it.
  if (background) await until("showing its dev server", (x) => (x.background_work?.tasks ?? []).some((b) => b.command === "pnpm dev"))
  await sleep(500)
} else if (step === "finish") {
  const t = rpc("tasks.get", { id: "TES-1" })
  const shown = t.background_work
  rpc("tasks.send", { id: t.id, text: "a steer" })
  // Claude Code echoes a steer as it takes it in; Codex once the model moves on, which a turn that goes on until it is
  // stopped never does: the steer starts the next turn, after the stop.
  if (agent === "claude") await until("steered", (x) => items(x).some((i) => i.type === "user_message" && i.text === "a steer"))
  else await sleep(1000)
  rpc("tasks.stop", { id: t.id })
  let done = await until("stopped", (x) => !x.running && (agent === "claude" || items(x).some((i) => i.type === "user_message" && i.text === "a steer")))
  let prompt = null
  if (background) {
    // The next run is told what the stop ended.
    rpc("tasks.send", { id: t.id, text: "is it up?" })
    done = await until("ran again", (x) => !x.running && items(x).filter((i) => i.type === "turn_result").length >= 2)
    const dir = env.HUNTAWAY_TEST_DATA_DIR
    const latest = execFileSync("sh", ["-c", `ls -t ${dir}/runs/*/prompt | head -1`], { encoding: "utf8" }).trim()
    const user = readFileSync(latest, "utf8")
      .split("\n")
      .flatMap((l) => {
        try {
          const v = JSON.parse(l)
          return v.type === "user" ? [v.message.content] : []
        } catch {
          return []
        }
      })[0]
    prompt = String(user).split("\n").slice(0, 3)
    // The dev server the stop ended goes from the task's servers at the next look (every 4 s on either host).
    done = await until("its server gone", (x) => !x.running && x.servers.length === 0)
  }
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
            .replace(/toolu_[0-9a-f]+/gu, "toolu_<id>")
            .replace(/\bb[0-9a-f]{8}\b/gu, "b<id>")
            .replace(/\b(cmd|msg|call|thread|q|compact)-[0-9a-f]{8,}\b/gu, "$1-<id>")
        if (k === "duration_ms" || k === "position" || k === "context") return "<n>"
        return x
      }),
    )
  const thread = normal(rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 }))
  const out = background ? { shown: normal(shown), prompt, task: normal(done), thread } : { task: normal(done), thread }
  process.stdout.write(`${JSON.stringify(out, null, 2)}\n`)
} else if (step === "review-start") {
  rpc("projects.update", { id: env.HUNTAWAY_TEST_PROJECT, patch: { auto_review: true, auto_summary: false } })
  const t = rpc("tasks.create", { task: { project_id: env.HUNTAWAY_TEST_PROJECT, title: "Reviewed", description: "fake-commit", start: true } })
  rpc("tasks.update", { id: t.id, patch: { title_pinned: true } })
  // Its reviewer's run has started and is in its turn (the fake sleeps before it replies).
  const reviewing = await until("reviewed", (x) => x.review !== null && x.review.state === "running")
  const thread = reviewing.review.reviewers[0].thread_id
  for (let i = 0; i < 300; i++) {
    if (rpc("tasks.get", { id: thread }).running) break
    await sleep(200)
  }
  await sleep(500)
} else if (step === "review-finish") {
  const done = await until("left for review", (x) => !x.running && x.review !== null && x.review.state !== "running" && x.status === "in_review")
  const thread = done.review.reviewers[0].thread_id
  for (let i = 0; i < 300 && rpc("tasks.get", { id: thread }).running; i++) await sleep(200)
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
            .replace(/toolu_[0-9a-f]+/gu, "toolu_<id>")
            .replace(/\b[0-9a-f]{40}\b/gu, "<sha>")
            .replace(/\b[0-9a-f]{10}\b/gu, "<sha>")
        if (k === "duration_ms" || k === "position" || k === "context") return "<n>"
        return x
      }),
    )
  const page = (id) => rpc("threads.page", { task_id: id, before: 1e9, limit: 200 })
  const reviewer = rpc("tasks.get", { id: thread })
  process.stdout.write(
    `${JSON.stringify({ task: normal(done), thread: normal(page(done.id)), reviewer: normal(reviewer), reviewer_thread: normal(page(thread)) }, null, 2)}\n`,
  )
} else if (step === "workflow-start") {
  // R7.4: the project uses workflows; entering In review, TES-1 ("fake-commit") runs one whose agent step ("Notes", a
  // thread of its own) is left in its turn (the fake claude sleeps before it replies).
  rpc("projects.update", { id: env.HUNTAWAY_TEST_PROJECT, patch: { use_workflows: true, auto_review: false, auto_summary: false } })
  rpc("workflows.create", {
    workflow: {
      project_id: env.HUNTAWAY_TEST_PROJECT,
      name: "Notes",
      graph: {
        nodes: [
          { kind: "column", status: "in_review", prompt: "", id: "review", x: 0, y: 0 },
          { kind: "agent", name: "Notes", prompt: "Write notes on {{task.key}}.", output: "text", tab: "Notes", id: "notes", x: 200, y: 0 },
          { kind: "condition", check: "has_pr", id: "pr", x: 400, y: 0 },
        ],
        edges: [
          { from: "review", port: "done", to: "notes" },
          { from: "notes", port: "done", to: "pr" },
        ],
      },
    },
  })
  const t = rpc("tasks.create", { task: { project_id: env.HUNTAWAY_TEST_PROJECT, title: "Noted", description: "fake-commit", start: true } })
  rpc("tasks.update", { id: t.id, patch: { title_pinned: true } })
  const stepThread = () => {
    const [run] = rpc("workflows.runsOfTask", { task_id: t.id }).runs
    return run?.nodes.notes?.state === "running" ? run.nodes.notes.thread_id : undefined
  }
  for (let i = 0; i < 300; i++) {
    const thread = stepThread()
    if (thread !== undefined && rpc("tasks.get", { id: thread }).running) break
    await sleep(200)
  }
  await sleep(500)
} else if (step === "workflow-finish") {
  const settled = (x) => rpc("workflows.runsOfTask", { task_id: x.id }).runs.every((r) => r.state !== "running")
  const done = await until("its workflow run ended", (x) => !x.running && settled(x))
  const runs = rpc("workflows.runsOfTask", { task_id: done.id })
  const thread = runs.runs[0]?.nodes.notes?.thread_id
  for (let i = 0; i < 300 && thread !== undefined && rpc("tasks.get", { id: thread }).running; i++) await sleep(200)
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
            .replace(/toolu_[0-9a-f]+/gu, "toolu_<id>")
            .replace(/\b[0-9a-f]{40}\b/gu, "<sha>")
            .replace(/\b[0-9a-f]{10}\b/gu, "<sha>")
        if (k === "duration_ms" || k === "position" || k === "context") return "<n>"
        return x
      }),
    )
  const page = (id) => rpc("threads.page", { task_id: id, before: 1e9, limit: 200 })
  process.stdout.write(
    `${JSON.stringify({ task: normal(done), thread: normal(page(done.id)), runs: normal(runs), step: thread === undefined ? null : normal(rpc("tasks.get", { id: thread })), step_thread: thread === undefined ? null : normal(page(thread)) }, null, 2)}\n`,
  )
} else {
  console.error("usage: runs-swap.mjs start|finish|review-start|review-finish|workflow-start|workflow-finish --env <server env> [--background]")
  process.exit(2)
}
