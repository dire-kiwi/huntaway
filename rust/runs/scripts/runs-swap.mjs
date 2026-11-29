#!/usr/bin/env node
// A run that one host started and another follows, steers, stops and ends (HE-141, R3.5; tests/parity/runs-swap.sh drives
// it): its two halves, each on one test server's env.
//
//   node rust/runs/scripts/runs-swap.mjs start --env <server env>    a task whose turn goes on until it is stopped, started
//   node rust/runs/scripts/runs-swap.mjs finish --env <server env>   steered, stopped, and its end: the task and its thread,
//                                                               normalized, on stdout
//
// The task is TES-1 of a `test-server.sh --seed --fake-claude` server's project (its description
// "fake-until-interrupted", automatic reviews off, its title pinned).
//
//   node rust/runs/scripts/runs-swap.mjs review-start --env <env>    R5.4: TES-1 "fake-commit" with automatic reviews on,
//                                                               left once its reviewer's run is going (the fake claude
//                                                               started with HUNTAWAY_FAKE_CLAUDE_SLEEP, so it's slow)
//   node rust/runs/scripts/runs-swap.mjs review-finish --env <env>   the review's end on the other host: TES-1, its
//                                                               thread and its reviewer's, normalized, on stdout
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..")
const [step, , envFile] = process.argv.slice(2)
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
  await until("steered", (x) => items(x).some((i) => i.type === "user_message" && i.text === "a steer"))
  rpc("tasks.stop", { id: t.id })
  const done = await until("stopped", (x) => !x.running)
  const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu
  const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/gu
  const dataDir = env.HUNTAWAY_TEST_DATA_DIR
  const normal = (v) =>
    JSON.parse(
      JSON.stringify(v, (k, x) => {
        if (typeof x === "string") return x.split(dataDir).join("<data>").replace(UUID, "<uuid>").replace(TIME, "<time>")
        if (k === "duration_ms" || k === "position" || k === "context") return "<n>"
        return x
      }),
    )
  process.stdout.write(`${JSON.stringify({ task: normal(done), thread: normal(rpc("threads.page", { task_id: t.id, before: 1e9, limit: 200 })) }, null, 2)}\n`)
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
} else {
  console.error("usage: runs-swap.mjs start|finish|review-start|review-finish --env <server env>")
  process.exit(2)
}
