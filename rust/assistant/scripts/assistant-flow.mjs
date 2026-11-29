#!/usr/bin/env node
// The assistant's runs on one test server (HE-141, R7.5; docs/plan/rust/03-testing.md): the same steps on a TypeScript
// host and a Rust host, each with the fake claude, give the same assistant, thread, memory and launches once ids,
// times and paths are normalized. As rust/runs/scripts/runs-flow.mjs does for a project's task.
//
//   node rust/assistant/scripts/assistant-flow.mjs --env <server env> [--out <file>]
//   node rust/assistant/scripts/assistant-flow.mjs --compare <a.json> <b.json>
//
// The server is a `scripts/test-server.sh --seed --fake-claude` one (`--rust` too, for the Rust host). On the "test"
// profile: its assistant made (`assistant.get`), MEMORY.md written from the Memory tab, a message sent, which starts
// its agent in its workspace told its memory last in its instructions; today's log written, then a second message,
// which resumes its conversation told what changed in its memory before the message (HE-25); a third with nothing
// changed. It prints each launch as the fake claude logged it (its folder, the memory part of its instructions, its
// prompt), the assistant (`tasks.get`), its thread (`threads.page`) and its memory's history (`assistant.memoryHistory`).
import { execFileSync } from "node:child_process"
import { readFileSync, writeFileSync } from "node:fs"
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
      if (!Array.isArray(x) && JSON.stringify(Object.keys(x)) !== JSON.stringify(Object.keys(y))) diffs.push(`${at}: keys in another order`)
      return
    }
    diffs.push(`${at}: ${JSON.stringify(x)} vs ${JSON.stringify(y)}`)
  }
  walk(a, b, "")
  // What the Rust host doesn't do yet: the context meter (R3.6) measures each turn's context on the TypeScript host.
  const known = diffs.filter((d) => /^\.assistant\.context:/u.test(d))
  const real = diffs.filter((d) => !known.includes(d))
  for (const d of known) console.log(`known (R3.6, the context meter): ${d}`)
  for (const d of real) console.log(d)
  console.log(real.length === 0 ? "the same" : `${real.length} differences`)
  process.exit(real.length === 0 ? 0 : 1)
}

const envFile = opt("--env")
if (envFile === null) {
  console.error("usage: assistant-flow.mjs --env <server env> [--out <file>] | --compare <a> <b>")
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

const rpc = (method, payload) =>
  JSON.parse(execFileSync(join(root, "apps/server/bin/huntaway"), ["rpc", "--env", envFile, method, JSON.stringify(payload)], { encoding: "utf8" }))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const items = (id) => rpc("threads.page", { task_id: id, before: 1e9, limit: 200 }).items
/** Waits until the assistant's agent has finished `n` turns. */
const turns = async (id, n) => {
  for (let i = 0; i < 300; i++) {
    const t = rpc("tasks.get", { id })
    if (!t.running && items(id).filter((x) => x.type === "turn_result").length >= n) return t
    await sleep(200)
  }
  throw new Error(`the assistant never finished ${n} turns`)
}

const profile = rpc("profiles.list", null).find((p) => p.name === "test").id
const a = rpc("assistant.get", { profile_id: profile, here: true })
rpc("assistant.writeMemoryFile", { profile_id: profile, path: "MEMORY.md", content: "# Memory\n\n- The cat is called Mog\n", force: true })
rpc("assistant.send", { profile_id: profile, text: "Hello" })
await turns(a.id, 1)
const today = rpc("assistant.memory", { profile_id: profile }).today
rpc("assistant.writeMemoryFile", { profile_id: profile, path: today, content: "- Talked about Mog\n", expected: null })
rpc("assistant.send", { profile_id: profile, text: "And again" })
await turns(a.id, 2)
rpc("assistant.send", { profile_id: profile, text: "Once more" })
await turns(a.id, 3)

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu
const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)/gu
const DAY = /\d{4}-\d\d-\d\d( \([A-Z][a-z]+day\))?/gu
const normal = (v) =>
  JSON.parse(
    JSON.stringify(v, (k, x) => {
      if (typeof x === "string")
        return x
          .split(dataDir)
          .join("<data>")
          .replace(UUID, "<uuid>")
          .replace(TIME, "<time>")
          .replace(DAY, "<day>")
          .replace(/stream:[^"]*/u, "stream:<id>")
          .replace(/toolu_[0-9a-f]+/gu, "toolu_<id>")
      if (k === "duration_ms" || k === "position" || k === "sha") return "<n>"
      return x
    }),
  )
/** The memory part of a launch's instructions: from its heading to the end. */
const memoryOf = (argv) => {
  const i = argv.findIndex((x) => x === "--append-system-prompt-file")
  const file = i < 0 ? null : argv[i + 1]
  const text = file === null || file === undefined ? "" : readFileSync(file, "utf8")
  const at = text.indexOf("## Your memory")
  return at < 0 ? null : text.slice(at)
}
const launches = readFileSync(join(dataDir, "fake-claude.log"), "utf8")
  .split("\n")
  .filter((l) => l.trim() !== "")
  .map((l) => JSON.parse(l))
  // The assistant's runs, not the side calls (titles).
  .filter((l) => l.args.includes("stream-json"))
  .map((l) => ({ cwd: l.cwd, memory: memoryOf(l.args), prompt: l.prompt }))
const report = normal({
  launches,
  assistant: rpc("tasks.get", { id: a.id }),
  thread: rpc("threads.page", { task_id: a.id, before: 1e9, limit: 200 }),
  history: rpc("assistant.memoryHistory", { profile_id: profile }).commits.map((c) => ({ author: c.author, message: c.message, files: c.files })),
})
const text = `${JSON.stringify(report, null, 2)}\n`
const out = opt("--out")
if (out === null) process.stdout.write(text)
else writeFileSync(out, text)
