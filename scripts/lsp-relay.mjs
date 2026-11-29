#!/usr/bin/env node
// The language server relay on the TypeScript host and the Rust host (HE-141, R7.6; docs/plan/16-learning.md,
// "Language servers"), compared: the same session over `GET /api/lsp/<ticket>` on each, and what came back.
//
//   node scripts/lsp-relay.mjs [--keep] [--quiet]
//
// It starts a TypeScript and a Rust test server (`scripts/test-server.sh --seed --no-agents`, and `--rust`), each on
// its own seeded repository, switches Learning on, makes a subject of the seeded project, and puts in its repository
// a C file, a TypeScript file and the fake language server where the board looks for the project's own TypeScript one
// (packages/testing/bin/fake-lsp). Then, for each language server the host has, on each host: a ticket
// (`learning.languageServer`), the socket, a `ping` (never passed on), `initialize` (the host's folders written into
// it), `initialized`, the file opened, a hover, `shutdown` and `exit`, and how the socket closed; and the ticket used
// again (403). The servers: the fake one (TypeScript), clangd (C) and rust-analyzer (Rust), each where it's installed;
// one that isn't is reported as skipped. A server that can't start is compared by how its socket closed.
//
// What is compared is the server's answers by request id, the diagnostics it published, and the close code and reason
// (but for the last line of stderr a server that shut down when asked is quoted with, which races its exit),
// each host's repository and folder read as "<repo>" and "<work>" and a log line's time in a close's reason as
// "[<time>]". Exits 1 on a difference.

import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 60_000
const keep = process.argv.includes("--keep")
const quiet = process.argv.includes("--quiet")

const C_FILE = "int add(int a, int b) { return a + b; }\n\nint main(void) { return add(1, 2); }\n"
const TS_FILE = "export const run = () => {\n  return fake-error\n}\n"
const RS_FILE = 'fn main() {\n    let total = 1 + 2;\n    println!("{total}");\n}\n'

function readEnv(dir) {
  const vars = {}
  for (const line of fs.readFileSync(path.join(dir, "env"), "utf8").split("\n")) {
    const m = line.match(/^export ([A-Z_]+)=(.*)$/)
    if (m) vars[m[1]] = m[2]
  }
  return { url: vars.HUNTAWAY_TEST_URL, token: vars.HUNTAWAY_TEST_TOKEN, dataDir: dir, repo: vars.HUNTAWAY_TEST_REPO, project: vars.HUNTAWAY_TEST_PROJECT }
}

function startServer(args) {
  const out = execFileSync(testServer, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 600_000 })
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
  return exit._tag === "Success" ? { ok: exit.value } : { error: exit.cause }
}

/** The host's repository and the subject's thread's folder in a value, as "<repo>" and "<work>". */
function normalised(host, ticket, value) {
  let text = JSON.stringify(value)
  for (const [from, to] of [
    [ticket?.work_uri, "<work>"],
    [ticket?.repo_uri, "<repo>"],
    [host.workDir, "<work>"],
    [host.repo, "<repo>"],
  ])
    if (from) text = text.split(from).join(to)
  // A server's log line's time (clangd's `I[03:53:41.031]`), as a close's reason quotes it.
  return JSON.parse(text.replace(/\[\d\d:\d\d:\d\d\.\d+\]/g, "[<time>]"))
}

/** One session on a language server's socket: what it answered, published and how it closed. */
async function session(host, ticket, file, position) {
  const ws = new WebSocket(`${host.url.replace(/^http/, "ws")}/api/lsp/${ticket.ticket}`)
  const answers = {}
  const diagnostics = []
  const waiting = new Map()
  let closed
  const done = new Promise((resolve) => {
    ws.addEventListener("close", (e) => {
      closed = { code: e.code, reason: e.reason }
      for (const w of waiting.values()) w(undefined)
      resolve()
    })
  })
  ws.addEventListener("message", (e) => {
    const m = JSON.parse(String(e.data))
    if (m.id !== undefined && m.method === undefined) {
      answers[m.id] = m
      waiting.get(m.id)?.(m)
    } else if (m.method === "textDocument/publishDiagnostics") diagnostics.push(m.params)
    else if (m.id !== undefined && m.method !== undefined) ws.send(JSON.stringify({ jsonrpc: "2.0", id: m.id, result: null }))
  })
  const opened = await new Promise((resolve) => {
    ws.addEventListener("open", () => resolve(true))
    ws.addEventListener("error", () => resolve(false))
  })
  if (!opened) return { opened }
  const ask = (id, method, params) =>
    new Promise((resolve) => {
      if (closed) return resolve(undefined)
      const timer = setTimeout(() => resolve(undefined), PATIENCE)
      waiting.set(id, (m) => {
        clearTimeout(timer)
        resolve(m)
      })
      ws.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }))
    })
  const tell = (method, params) => closed || ws.send(JSON.stringify({ jsonrpc: "2.0", method, params }))
  ws.send("ping")
  await ask(1, "initialize", { processId: null, rootUri: null, capabilities: { textDocument: { hover: { contentFormat: ["markdown", "plaintext"] } } } })
  tell("initialized", {})
  const uri = `${ticket.repo_uri}/${file.path}`
  tell("textDocument/didOpen", { textDocument: { uri, languageId: file.language, version: 1, text: file.text } })
  await ask(2, "textDocument/hover", { textDocument: { uri }, position })
  await ask(3, "shutdown", null)
  tell("exit", null)
  await Promise.race([done, new Promise((r) => setTimeout(r, PATIENCE))])
  if (!closed) ws.close()
  return { answers, diagnostics, closed }
}

async function againStatus(host, ticket) {
  const r = await fetch(`${host.url}/api/lsp/${ticket.ticket}`)
  return { status: r.status, body: await r.text() }
}

const SERVERS = [
  {
    name: "the fake language server",
    language: "typescript",
    file: { path: "src/run.ts", language: "typescript", text: TS_FILE },
    position: { line: 0, character: 14 },
  },
  { name: "clangd", language: "c", file: { path: "hello.c", language: "c", text: C_FILE }, position: { line: 2, character: 26 } },
  { name: "rust-analyzer", language: "rust", file: { path: "src/main.rs", language: "rust", text: RS_FILE }, position: { line: 1, character: 9 } },
]

async function prepare(host) {
  fs.mkdirSync(path.join(host.repo, "src"), { recursive: true })
  fs.writeFileSync(path.join(host.repo, "hello.c"), C_FILE)
  fs.writeFileSync(path.join(host.repo, "src/run.ts"), TS_FILE)
  fs.writeFileSync(path.join(host.repo, "src/main.rs"), RS_FILE)
  fs.writeFileSync(path.join(host.repo, "Cargo.toml"), '[package]\nname = "hello"\nversion = "0.1.0"\nedition = "2021"\n')
  fs.mkdirSync(path.join(host.repo, "node_modules/.bin"), { recursive: true })
  fs.symlinkSync(path.join(root, "packages/testing/bin/fake-lsp"), path.join(host.repo, "node_modules/.bin/typescript-language-server"))
  const on = await rpc(host, "host.updateSettings", { patch: { experiments: ["learning"] } })
  if (on.error) throw new Error(`learning on ${host.url}: ${JSON.stringify(on.error)}`)
  const made = await rpc(host, "learning.create", { subject: { project_id: host.project, name: "Language servers" } })
  if (made.error) throw new Error(`learning.create on ${host.url}: ${JSON.stringify(made.error)}`)
  host.subject = made.ok.id
  host.workDir = path.join(host.dataDir, "documents", made.ok.task_id)
}

async function run(host, s) {
  const opened = await rpc(host, "learning.languageServer", { id: host.subject, language: s.language })
  if (opened.error) return { ticket: opened.error }
  const ticket = opened.ok
  const got = await session(host, ticket, s.file, s.position)
  const again = await againStatus(host, ticket)
  // The line of the server's stderr a close quotes is the last one read when its output ended: on either host, which
  // that is races its exit when it says something as it goes (clangd's "LSP finished"). Kept apart, not compared.
  const said = got.closed?.reason?.match(/^(.* stopped)(: .*)?$/)
  if (said && got.answers?.[3]) {
    got.closed = { code: got.closed.code, reason: said[1] }
    got.stderr = said[2] ?? ""
  }
  const { stderr, ...compared } = normalised(host, ticket, { ticket: { ...ticket, ticket: "<ticket>" }, ...got, again })
  if (stderr) console.log(`  (${host.rust ? "Rust" : "TypeScript"} host: its last words${stderr})`)
  return compared
}

async function main() {
  const started = []
  let differs = 0
  try {
    const ts = startServer(["--seed", "--no-agents"])
    started.push(ts)
    const rust = startServer(["--rust", "--seed", "--no-agents"])
    rust.rust = true
    started.push(rust)
    await prepare(ts)
    await prepare(rust)
    for (const s of SERVERS) {
      const a = await run(ts, s)
      const b = await run(rust, s)
      const same = JSON.stringify(a) === JSON.stringify(b)
      const unavailable = a.ticket?.[0]?.error?._tag === "Unavailable"
      if (!same) differs++
      const what = !same ? "DIFFERS" : unavailable ? "same (the host has none)" : "same"
      console.log(`${what.padEnd(8)} ${s.name}`)
      if (!same || !quiet) {
        console.log(`  TypeScript: ${JSON.stringify(a).slice(0, quiet ? 600 : 4000)}`)
        if (!same) console.log(`  Rust:       ${JSON.stringify(b).slice(0, 4000)}`)
      }
    }
  } finally {
    if (keep) for (const h of started) console.log(`kept ${h.url}: stop: scripts/test-server.sh stop ${h.dataDir}`)
    else for (const h of started) stopServer(h)
  }
  console.log(differs === 0 ? "the relays agree" : `${differs} differ`)
  process.exitCode = differs === 0 ? 0 : 1
}

main().catch((e) => {
  console.error(e.stack ?? e.message)
  process.exit(1)
})
