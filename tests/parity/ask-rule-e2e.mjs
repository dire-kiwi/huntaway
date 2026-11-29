#!/usr/bin/env node
// An approval rule that asks, end to end on both hosts (HE-141, R4.2 and R4.5): the profile's assistant, with a live run,
// calls a board tool its rules ask about over the board's MCP endpoint (`/api/mcp/<run>/huntaway`); the call waits on a
// permission prompt the board raises; the user denies it (`permissions.answer`), and the call fails with their message;
// called again and allowed, it runs. What each host answered along the way (the prompt as `permissions.pending` lists it,
// the task's attention, the answers, the MCP responses, the action log) is compared, ids and times normalised.
//
//   node tests/parity/ask-rule-e2e.mjs            # starts a TypeScript and a Rust test server on copies of one demo board
//   node tests/parity/ask-rule-e2e.mjs --keep     # and leaves them running
//
// The servers run no agents: the run is a row and a folder, as scripts/mcp-diff.mjs makes them. Exits 1 on a difference.

import { execFile, execFileSync } from "node:child_process"
import { promisify } from "node:util"
import crypto from "node:crypto"
import fs from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("../..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const huntaway = path.join(root, "apps/server/bin/huntaway")
const AT = "2026-11-30T00:00:00.000Z"
const keep = process.argv.includes("--keep")

function startServer(args) {
  const out = execFileSync(testServer, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] })
  const v = (k) => out.match(new RegExp(`^export ${k}=(.*)$`, "m"))?.[1]
  return { url: v("HUNTAWAY_TEST_URL"), token: v("HUNTAWAY_TEST_TOKEN"), dataDir: v("HUNTAWAY_TEST_DATA_DIR"), env: v("HUNTAWAY_TEST_ENV") }
}
const stopServer = (h) => execFileSync(testServer, ["stop", h.dataDir], { stdio: "ignore" })

const run = promisify(execFile)
/** `huntaway rpc`, without holding up the MCP call that waits meanwhile. */
const rpc = async (h, method, payload) => {
  try {
    return JSON.parse((await run(huntaway, ["rpc", "--env", h.env, method, JSON.stringify(payload)], { encoding: "utf8" })).stdout)
  } catch (e) {
    return { failed: JSON.parse(e.stdout || "null") ?? e.stderr }
  }
}

const RUN = "6d1f0c2e-5a3b-4c7d-8e9f-0a1b2c3d4e5f"
const TASK = "6d1f0c2e-5a3b-4c7d-8e9f-assistant000"

/** The profile's assistant and a live run of it, as a launch leaves them. */
function addRun(h) {
  const db = new DatabaseSync(path.join(h.dataDir, "board.db"), { timeout: 5000 })
  try {
    const profile = db.prepare("SELECT id FROM profiles ORDER BY created_at LIMIT 1").get().id
    let task = db.prepare("SELECT id FROM tasks WHERE profile_id = ? AND task_type = 'assistant'").get(profile)?.id
    if (task === undefined) {
      db.prepare(
        "INSERT INTO tasks (id, profile_id, title, status, running, task_type, last_activity_at, created_at, updated_at) VALUES (?, ?, 'Assistant', 'in_progress', 1, 'assistant', ?, ?, ?)",
      ).run(TASK, profile, AT, AT, AT)
      task = TASK
    } else db.prepare("UPDATE tasks SET running = 1 WHERE id = ?").run(task)
    db.prepare("INSERT INTO runs (id, task_id, status, created_at) VALUES (?, ?, 'running', ?)").run(RUN, task, AT)
    db.exec("PRAGMA wal_checkpoint(TRUNCATE)")
    const folder = path.join(h.dataDir, "runs", RUN)
    fs.mkdirSync(folder, { recursive: true })
    fs.writeFileSync(path.join(folder, "mcp-run.json"), JSON.stringify({ cwd: "/tmp", github_account: null, review: false, in_process: false, desktop: false }))
    return { profile, task }
  } finally {
    db.close()
  }
}

const call = (h, id) =>
  fetch(`${h.url}/api/mcp/${RUN}/huntaway`, {
    method: "POST",
    headers: {
      accept: "application/json",
      "content-type": "application/json",
      authorization: `Bearer ${crypto.createHmac("sha256", h.token).update(`mcp:${RUN}`).digest("hex")}`,
    },
    body: JSON.stringify({ jsonrpc: "2.0", id, method: "tools/call", params: { name: "a2ui_rules", arguments: {} } }),
  }).then(async (r) => ({ status: r.status, body: JSON.parse(await r.text()) }))

/** The prompt the call raised, once `permissions.pending` lists it. */
async function pending(h) {
  for (let i = 0; i < 200; i++) {
    const p = await rpc(h, "permissions.pending", {})
    if (Array.isArray(p) && p.length > 0) return p[0]
  }
  throw new Error(`${h.url}: no prompt was raised`)
}

async function scenario(h) {
  const { profile, task } = addRun(h)
  const out = {}
  out.rules = (await rpc(h, "approvalRules.set", { profile_id: profile, update: { rules: [{ tool: "mcp__huntaway__a2ui_rules", decision: "ask" }] } })).rules
  const first = call(h, 7)
  const p = await pending(h)
  out.pending = p
  const t = await rpc(h, "tasks.get", { id: task })
  out.attention = [t.status, t.attention_reason]
  out.wrong = await rpc(h, "permissions.answer", { id: p.id, answer: { decision: "deny", input: { a: 1 } } })
  out.denied = await rpc(h, "permissions.answer", { id: p.id, answer: { decision: "deny", message: "Not now" } })
  out.again = await rpc(h, "permissions.answer", { id: p.id, answer: { decision: "allow" } })
  out.first = await first
  const second = call(h, 8)
  const q = await pending(h)
  out.allowed = await rpc(h, "permissions.answer", { id: q.id, answer: { decision: "allow_always" } })
  out.second = await second
  out.left = await rpc(h, "permissions.pending", {})
  const after = await rpc(h, "tasks.get", { id: task })
  out.back = [after.status, after.attention_reason, after.auto_allow]
  out.log = await rpc(h, "approvalRules.log", { profile_id: profile })
  await rpc(h, "approvalRules.set", { profile_id: profile, update: { reset: true } })
  return out
}

const UUID = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g
const TIME = /\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z\b/g
const normal = (v) => JSON.stringify(v, null, 2).replace(UUID, "<uuid>").replace(TIME, "<time>")

async function main() {
  const source = startServer(["--demo", "--no-agents"])
  const started = []
  try {
    started.push(startServer(["--no-agents", `--from=${source.dataDir}`]))
    started.push(startServer(["--rust", "--no-agents", `--from=${source.dataDir}`]))
  } finally {
    stopServer(source)
  }
  try {
    const [ts, rust] = started
    const a = normal(await scenario(ts))
    const b = normal(await scenario(rust))
    if (a === b) {
      console.log(`the same on both hosts:\n${a}`)
      return
    }
    const al = a.split("\n")
    const bl = b.split("\n")
    for (let i = 0; i < Math.max(al.length, bl.length); i++) {
      if (al[i] !== bl[i]) console.log(`line ${i + 1}\n  ts:   ${al[i]}\n  rust: ${bl[i]}`)
    }
    process.exitCode = 1
  } finally {
    if (keep) for (const h of started) console.log(`kept ${h.url}: ${h.env}; stop: scripts/test-server.sh stop ${h.dataDir}`)
    else for (const h of started) stopServer(h)
  }
}

main().catch((e) => {
  console.error(e.stack ?? e.message)
  process.exit(1)
})
