#!/usr/bin/env node
// A learning subject from new to known on the TypeScript host and the Rust host (HE-141, R7.6), with the fake claude's
// quiz (packages/testing/bin/fake-quiz.ts) as its agent, and what each host recorded compared.
//
//   node scripts/learning-e2e.mjs [--keep]
//
// Each host is a test server (`scripts/test-server.sh --seed --fake-claude`, and `--rust` for the Rust one: the fake
// claude runs, never a model), its agent config pointed at an empty folder. On each: Learning on, a subject of the
// seeded project whose scope is `fake-quiz fake-guide` (its agent writes and publishes a guide, registers O1 and O2 and
// asks), then each question card answered with `threads.answerQuestion` as it comes: the first with Hint (the agent
// gives one with `quiz_hint`, opening the card again), the third "I don't know" (marked wrong), the rest with an answer
// of their own (correct), until the rule says known and the agent finishes the subject. A question on its guide is
// asked once on the way and answered by the agent. Then the subject's record (`learning.subject`) and guide
// (`learning.guide`) are compared, ids and times left out. Exits 1 on a difference.

import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 120_000
const keep = process.argv.includes("--keep")

function readEnv(dir) {
  const vars = {}
  for (const line of fs.readFileSync(path.join(dir, "env"), "utf8").split("\n")) {
    const m = line.match(/^export ([A-Z_]+)=(.*)$/)
    if (m) vars[m[1]] = m[2]
  }
  return { url: vars.HUNTAWAY_TEST_URL, token: vars.HUNTAWAY_TEST_TOKEN, dataDir: dir, project: vars.HUNTAWAY_TEST_PROJECT }
}

function startServer(args, env) {
  const out = execFileSync(testServer, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 600_000, env })
  const dir = out.match(/^export HUNTAWAY_TEST_DATA_DIR=(.*)$/m)?.[1]
  if (!dir) throw new Error(`test-server.sh ${args.join(" ")} printed no data folder:\n${out}`)
  return readEnv(dir)
}

function stopServer(host) {
  try {
    execFileSync(testServer, ["stop", host.dataDir], { cwd: root, stdio: ["ignore", "ignore", "inherit"] })
  } catch (e) {
    console.error(`stopping ${host.dataDir}: ${e.message}`)
  }
}

async function rpc(host, tag, payload) {
  const response = await fetch(`${host.url}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/ndjson", authorization: `Bearer ${host.token}` },
    body: `${JSON.stringify({ _tag: "Request", id: "1", tag, payload, headers: [] })}\n`,
    signal: AbortSignal.timeout(PATIENCE),
  })
  const exit = JSON.parse((await response.text()).trim().split("\n").at(-1)).exit
  if (exit._tag !== "Success") throw new Error(`${tag} on ${host.url}: ${JSON.stringify(exit.cause)}`)
  return exit.value
}

/** What `read` gives once `holds` says so, read again as the host's state changes (a quarter of a second apart). */
async function until(what, read, holds) {
  const end = Date.now() + PATIENCE
  for (;;) {
    const v = await read()
    if (holds(v)) return v
    if (Date.now() > end) throw new Error(`waited too long for ${what}: ${JSON.stringify(v).slice(0, 800)}`)
    await new Promise((r) => setTimeout(r, 250))
  }
}

/** The subject from new to known on `host`: the record and guide it ends with, and the answers it was sent. */
async function learn(host) {
  await rpc(host, "host.updateSettings", { patch: { experiments: ["learning"] } })
  const made = await rpc(host, "learning.create", {
    subject: { project_id: host.project, name: "Fake quiz", scope: "fake-quiz fake-guide" },
  })
  const id = made.id
  const thread = made.task_id
  const idle = () => rpc(host, "tasks.get", { id: thread }).then((t) => !t.running)
  const detail = () => rpc(host, "learning.subject", { id })
  let asked = 0
  let questionAsked = false
  for (let turn = 0; turn < 30; turn++) {
    const d = await until(
      `the subject's next card (turn ${turn})`,
      async () => ({ now: await detail(), done: await idle() }),
      ({ now, done }) => done && (now.subject.status === "known" || (now.questions.at(-1)?.mark === null && now.questions.at(-1)?.request_id != null)),
    ).then((x) => x.now)
    if (d.subject.status === "known") break
    // Once, a question on the guide while a card waits: the agent answers it, and opens the card again.
    if (!questionAsked && d.questions.length === 2) {
      questionAsked = true
      const guide = await rpc(host, "learning.guide", { id })
      const page = guide.pages[0]
      await rpc(host, "learning.ask", { id, question: { page: page.path, quote: "", text: "What is this page about?" } })
      await until(
        "the guide's question answered",
        async () => ({ g: await rpc(host, "learning.guide", { id }), done: await idle() }),
        ({ g, done }) => done && g.comments[0]?.messages.length === 2,
      )
      continue
    }
    const open = (await detail()).questions.at(-1)
    asked++
    const answer =
      asked === 1 ? { choices: ["Hint"] } : asked === 3 ? { choices: ["I don't know"] } : open.options ? { choices: [open.options[0]] } : { text: "my answer" }
    await rpc(host, "threads.answerQuestion", { task_id: thread, request_id: open.request_id, ...answer })
    // The card answered: the agent's turn on it, once it has begun.
    await until(
      "the agent's turn",
      () => detail(),
      (x) => JSON.stringify(x) !== JSON.stringify(d),
    )
  }
  const last = await detail()
  const guide = await rpc(host, "learning.guide", { id })
  return { d: last, guide }
}

/** A record with what differs between hosts (ids, times, request ids) left out. */
function normalised({ d, guide }) {
  const ids = new Map()
  const name = (v) => {
    if (!ids.has(v)) ids.set(v, `<id ${ids.size + 1}>`)
    return ids.get(v)
  }
  const text = JSON.stringify({ d, guide }, (k, v) => {
    if (typeof v !== "string") return v
    if (k.endsWith("_at") || k === "at") return "<time>"
    if (k === "request_id") return "<request>"
    if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v)) return name(v)
    return v
  })
  return JSON.parse(text)
}

/** What a host ended with, in a line. */
const summary = (x) =>
  `${x.d.subject.status}, ${x.d.questions.length} questions (${x.d.questions.map((q) => `${q.kind}:${q.mark}${q.hinted ? "+hint" : ""}`).join(" ")}), ${x.guide.pages.length} guide pages, ${x.guide.comments.length} question(s) on it`

async function main() {
  const empty = fs.mkdtempSync(path.join(process.env.TMPDIR ?? "/tmp", "learning-e2e-claude-"))
  const env = { ...process.env, HUNTAWAY_TEST_CLAUDE_CONFIG: empty }
  const started = []
  let code = 0
  try {
    const ts = startServer(["--seed", "--fake-claude"], env)
    started.push(ts)
    const rust = startServer(["--rust", "--seed", "--fake-claude"], env)
    started.push(rust)
    const [a, b] = await Promise.all([learn(ts), learn(rust)])
    const na = normalised(a)
    const nb = normalised(b)
    console.log(`TypeScript: ${summary(a)}`)
    console.log(`Rust:       ${summary(b)}`)
    if (JSON.stringify(na) === JSON.stringify(nb)) console.log("the records agree")
    else {
      code = 1
      console.log("DIFFERS")
      console.log(`  TypeScript: ${JSON.stringify(na)}`)
      console.log(`  Rust:       ${JSON.stringify(nb)}`)
    }
  } finally {
    if (keep) for (const h of started) console.log(`kept ${h.url}: stop: scripts/test-server.sh stop ${h.dataDir}`)
    else for (const h of started) stopServer(h)
    fs.rmSync(empty, { recursive: true, force: true })
  }
  process.exitCode = code
}

main().catch((e) => {
  console.error(e.stack ?? e.message)
  process.exit(1)
})
