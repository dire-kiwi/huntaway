#!/usr/bin/env node
// Run the same MCP sessions against the TypeScript host and the Rust host (HE-141, R4.1) and diff what they answer
// (docs/plan/rust/03-testing.md, MCP): `initialize`, `tools/list` for each server and each kind of caller, and the
// errors of `tools/call` (unknown tools, bad arguments, refused calls), over `/api/mcp/<run>/<server>` with each run's
// own secret.
//
//   node scripts/mcp-diff.mjs [options]
//
// It starts a TypeScript test server (`scripts/test-server.sh --demo --no-agents`), then a TypeScript and a Rust test
// server on copies of its folder (`--from`), so both have the same board and tokens, and stops the first. Both run gh
// as the fake GitHub (`--fake-gh`), each over its own copy of tests/parity/mcp-github.json. Then it adds
// to both boards the runs the cases name (tests/parity/mcp-cases.json `runs`: a task of each kind, a live run of it,
// and the run folder's `mcp-run.json` as a launch writes it), with the same ids, so the runs' secrets are the same:
// after the servers start, since a starting server ends the runs it finds with no agent behind them. It stops both at
// the end (--keep leaves them running and prints their env files).
//
// Options:
//   --cases <file>    the cases, default tests/parity/mcp-cases.json
//   --only <regex>    only the cases whose name matches
//   --keep            leave the servers running
//   --quiet           print only what differs, and the totals
//   --show <regex>    print what the Rust host answered the cases whose name matches
//
// A case is a request to each of its `servers` for each of its `runs` (and each of its `auths`: "run", the default,
// the run's own secret; "none"; "board", the board token; "other", another run's secret): `method` (default POST),
// `body` (JSON) or `raw` (text), or `call` (a `tools/call`'s params, sent with id 7), `accept` (default
// application/json), `lastEventId`. What is compared is the status, the content type, the `allow` header and the body:
// JSON as its text (so key order counts), an event stream as its events, keepalives and progress left out and a call's
// id in an event id as "<call>", a tool's JSON text value by value. A case's `ignore` replaces in both answers "<uuid>"
// (ids the hosts made), "<data-dir>" (each host's data folder), "<id8>" (8-hex ids) or a regular expression, as the
// cases run in order on both boards (reads, then changes). A `known` difference is reported apart, with why; it fails the run once the two agree.
//
// The file's `site` ({path: html}) is served on a free port of 127.0.0.1 while the cases run, and "<site>" in a case's
// `call` or `body` is its address, so the browser's tools can load a page and their screenshots be compared (R7.7).
// The file's `fake_desktop: true` runs both hosts with test-server.sh's --fake-desktop (the fake Cua Driver, an
// unlocked screen, a driver release on an unreachable port), and its `calls` ([[method, payload]…]) are made on both
// hosts before the cases, in order: `desktop.setEnabled`, say, so runs get the `desktop` server (R7.8).
// Its `fake_docker: true` runs both hosts with --fake-docker (Spaces on packages/testing's fake Docker, each host its
// own) and one fake spacesd for both (scripts/fake-spacesd.mjs), never this machine's Docker (R7.9); its `mask`
// ([regex…]) has each match in a body's strings read as "<masked>" on both sides (a Space's id, a time, a ticket).
//
// Its `fake_agy: true` runs both hosts with agents on (the fake claude, which nothing starts) and --fake-agy, so images
// are made by packages/testing's fake Antigravity through each host's own `acp-run` (HE-148). A run's `task` may then be
// "in_project", "in_project_too" (tasks of the project `project_key` names) or "project_review" (a review of the first): "<project>",
// "<profile>" and "<task>" are the ids of that project, its profile and the first task, whose workspace has the files `setup.workspace` gives in base64.
//
// A case may take what differs between the hosts from its answer and use it later: `keep` ({name: regex}) has each
// host's first group under that name, and "<name>" in a later case's `call` or `rpc` is it. `rpc` ([method, payload])
// is an RPC with the board token instead of an MCP request (no `runs` or `servers`). `events` ({type, count}) compares
// the board events of that type the case published.
//
// A cases file may have a `setup` (R7.6's learning cases): `experiments` switched on on both hosts
// (`host.updateSettings`), `subjects` (by a run's task name: a learning subject of no project whose thread that task
// is, `{ name, scope, projects }`, `projects` the keys of the other projects it reads, HE-138), and `files` (by a run's task name: files written in that task's own folder, documents/<task
// id>, by their paths in it). `mask_times` reads every time (`2026-…T…Z`) in an answer as "<time>", so the answers of
// calls that record when they were made compare.
// Exits 1 on a difference or a known one gone, 2 on bad arguments.

import { execFileSync, spawn } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import http from "node:http"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 30_000
const AT = "2026-11-30T00:00:00.000Z"

function usage(message) {
  console.error(`${message} (see --help)`)
  process.exit(2)
}

function parseArgs(argv) {
  const o = { cases: path.join(root, "tests/parity/mcp-cases.json") }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    const next = () => {
      if (i + 1 >= argv.length) usage(`${a} needs a value`)
      return argv[++i]
    }
    if (a === "--cases") o.cases = next()
    else if (a === "--only") o.only = new RegExp(next())
    else if (a === "--keep") o.keep = true
    else if (a === "--quiet") o.quiet = true
    else if (a === "--show") o.show = new RegExp(next())
    else if (a === "-h" || a === "--help") {
      const lines = fs
        .readFileSync(fileURLToPath(import.meta.url), "utf8")
        .split("\n")
        .slice(1)
      console.log(
        lines
          .slice(
            0,
            lines.findIndex((l) => !l.startsWith("//")),
          )
          .join("\n"),
      )
      process.exit(0)
    } else usage(`unknown argument ${a}`)
  }
  return o
}

/** test-server.sh's variables from a data folder's `env`. */
function readEnv(dir) {
  const vars = {}
  for (const line of fs.readFileSync(path.join(dir, "env"), "utf8").split("\n")) {
    const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
    if (m) vars[m[1]] = m[2].trim().replace(/^(['"])(.*)\1$/, "$2")
  }
  return { url: vars.HUNTAWAY_TEST_URL.replace(/\/+$/, ""), token: vars.HUNTAWAY_TEST_TOKEN ?? "", dataDir: dir, env: path.join(dir, "env") }
}

function startServer(args, env = process.env) {
  const out = execFileSync(testServer, args, { cwd: root, env, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 600_000 })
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

// ---- The runs ----

/** A run's id: the same on every host, from its name. */
const runId = (name) => {
  const h = crypto.createHash("sha256").update(`mcp-diff ${name}`).digest("hex")
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-4${h.slice(13, 16)}-8${h.slice(17, 20)}-${h.slice(20, 32)}`
}

/** What `mcp-run.json` says, as a launch writes it (`spaces`, `browser` and `learning` only when true). */
const mcpRun = (given) => {
  const out = {
    cwd: "/tmp",
    github_account: given.github_account ?? null,
    review: given.review === true,
    in_process: given.in_process === true,
    desktop: given.desktop === true,
  }
  for (const k of ["spaces", "browser", "learning"]) if (given[k] === true) out[k] = true
  return out
}

/**
 * The cases' tasks and runs, on the board of the (running) server at `dir`: a task of each kind of the demo profile,
 * a live run of each case's run, and its folder. Answers what the cases' "<project>", "<profile>" and "<task>" are.
 */
function addRuns(dir, runs, setup = {}, projectKey = null) {
  const db = new DatabaseSync(path.join(dir, "board.db"), { timeout: 5000 })
  let kept = {}
  try {
    const profile = db.prepare("SELECT id FROM profiles ORDER BY created_at LIMIT 1").get()?.id
    if (!profile) throw new Error(`no profile in ${dir}`)
    const insertTask = (id, extra) => {
      const cols = {
        id,
        profile_id: profile,
        title: `mcp-diff ${id}`,
        status: "in_progress",
        running: 1,
        last_activity_at: AT,
        created_at: AT,
        updated_at: AT,
        ...extra,
      }
      const names = Object.keys(cols)
      db.prepare(`INSERT INTO tasks (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`).run(...Object.values(cols))
      return id
    }
    const thread = insertTask(runId("task thread"), {})
    const assistant =
      db.prepare("SELECT id FROM tasks WHERE profile_id = ? AND task_type = 'assistant'").get(profile)?.id ??
      insertTask(runId("task assistant"), { task_type: "assistant" })
    const tasks = {
      thread,
      review: insertTask(runId("task review"), { kind: "review", parent_id: thread }),
      learning: insertTask(runId("task learning"), { task_type: "learning" }),
      plan: insertTask(runId("task plan"), { permission_mode: "plan" }),
      assistant,
    }
    if (projectKey !== null) {
      const project = db.prepare("SELECT id, profile_id FROM projects WHERE key = ?").get(projectKey) ?? usage("no project has the file's project_key")
      const inProject = (name, number) =>
        insertTask(runId(`task ${name}`), { profile_id: project.profile_id, project_id: project.id, number, worktree_path: path.join(dir, "workspace") })
      tasks.in_project = inProject("in_project", 901)
      tasks.in_project_too = inProject("in_project_too", 902)
      tasks.project_review = insertTask(runId("task project_review"), { project_id: project.id, kind: "review", parent_id: tasks.in_project })
      fs.mkdirSync(path.join(dir, "workspace"), { recursive: true })
      kept = { project: project.id, profile: project.profile_id, task: tasks.in_project }
      for (const [rel, data] of Object.entries(setup.workspace ?? {})) fs.writeFileSync(path.join(dir, "workspace", rel), Buffer.from(data, "base64"))
    }
    for (const [name, r] of Object.entries(runs)) {
      const id = runId(name)
      const task = tasks[r.task] ?? usage(`run ${name}'s task ${r.task} isn't one of ${Object.keys(tasks).join(", ")}`)
      db.prepare("INSERT INTO runs (id, task_id, status, created_at, ended_at) VALUES (?, ?, ?, ?, ?)").run(
        id,
        task,
        r.ended === true ? "exited" : "running",
        AT,
        r.ended === true ? AT : null,
      )
      const folder = path.join(dir, "runs", id)
      fs.mkdirSync(folder, { recursive: true })
      if (r.mcp_run) fs.writeFileSync(path.join(folder, "mcp-run.json"), JSON.stringify(mcpRun(r.mcp_run)))
    }
    // A learning subject of no project for each task `setup.subjects` names, its thread that task.
    for (const [name, subject] of Object.entries(setup.subjects ?? {})) {
      const task = tasks[name] ?? usage(`setup subject ${name}'s task isn't one of ${Object.keys(tasks).join(", ")}`)
      const id = runId(`subject ${name}`)
      const projects = (subject.projects ?? []).map((key) => db.prepare("SELECT id FROM projects WHERE profile_id = ? AND key = ?").get(profile, key).id)
      db.prepare(
        "INSERT INTO learning_subjects (id, profile_id, project_id, name, scope, task_id, projects, created_at, updated_at) VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?)",
      ).run(id, profile, subject.name, subject.scope ?? "", task, JSON.stringify(projects), AT, AT)
      db.prepare("UPDATE tasks SET learning_subject_id = ? WHERE id = ?").run(id, task)
    }
    for (const [name, files] of Object.entries(setup.files ?? {})) {
      const task = tasks[name] ?? usage(`setup files' task ${name} isn't one of ${Object.keys(tasks).join(", ")}`)
      for (const [rel, text] of Object.entries(files)) {
        const at = path.join(dir, "documents", task, rel)
        fs.mkdirSync(path.dirname(at), { recursive: true })
        fs.writeFileSync(at, text)
      }
    }
    db.exec("PRAGMA wal_checkpoint(TRUNCATE)")
    return kept
  } finally {
    db.close()
  }
}

// ---- The requests ----

const runSecret = (token, run) => crypto.createHmac("sha256", token).update(`mcp:${run}`).digest("hex")

/** The cases' web pages on a free port of 127.0.0.1: its address, and how to stop it. */
async function serveSite(pages) {
  const server = http.createServer((req, res) => {
    const body = pages[req.url ?? "/"]
    res.writeHead(body === undefined ? 404 : 200, { "content-type": "text/html" }).end(body ?? "not found")
  })
  await new Promise((done) => server.listen(0, "127.0.0.1", done))
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => server.close() }
}

/** `v` with "<site>" in its strings as the site's address, "<data-dir>" as the host's folder, and what cases kept by its name. */
function filled(v, host) {
  if (v === undefined) return v
  let text = JSON.stringify(v)
  for (const [name, value] of Object.entries({ site: host.site, "data-dir": host.dataDir, ...host.kept }))
    if (value !== null) text = text.replaceAll(`<${name}>`, value)
  return JSON.parse(text)
}

/** Every request of a case: one for each run, server and auth. */
function expand(c) {
  if (c.rpc !== undefined) return [{ ...c, label: `${c.name} [${c.rpc[0]}]` }]
  const out = []
  for (const run of c.runs)
    for (const server of c.servers)
      for (const auth of c.auths ?? ["run"]) out.push({ ...c, run, server, auth, label: `${c.name} [${run} ${server}${auth === "run" ? "" : ` ${auth}`}]` })
  return out
}

/** Calls an RPC over HTTP with the board token: its answer's text. */
async function ask(host, tag, payload) {
  const response = await fetch(`${host.url}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/ndjson", authorization: `Bearer ${host.token}` },
    body: `${JSON.stringify({ _tag: "Request", id: "1", tag, payload, headers: [] })}\n`,
    signal: AbortSignal.timeout(PATIENCE),
  })
  return response.text()
}

/** Calls an RPC, failing on anything but a success. */
async function rpc(host, tag, payload) {
  const text = await ask(host, tag, payload)
  if (!text.includes('"_tag":"Success"')) throw new Error(`${tag} on ${host.url}: ${text}`)
}

/** The host's board events of `type`, from a `board.watch` with `events_only`: `take(n)` is the next n, waited for. */
async function watchEvents(host, type) {
  const socket = new WebSocket(`${host.url.replace(/^http/, "ws")}/api/rpc`)
  const seen = []
  let wake = null
  const ready = new Promise((resolve, reject) => {
    socket.addEventListener("error", () => reject(new Error(`couldn't open a websocket to ${host.url}`)))
    socket.addEventListener("message", (e) => {
      for (const line of String(e.data)
        .split("\n")
        .filter((l) => l.trim())) {
        const m = JSON.parse(line)
        if (m._tag !== "Chunk") continue
        for (const v of m.values) {
          if (v.type === "hello") resolve()
          else if (v.type === type) seen.push(v)
        }
        socket.send(`${JSON.stringify({ _tag: "Ack", requestId: m.requestId })}\n`)
        wake?.()
      }
    })
  })
  await new Promise((resolve) => socket.addEventListener("open", resolve, { once: true }))
  const headers = [["authorization", `Bearer ${host.token}`]]
  socket.send(`${JSON.stringify({ _tag: "Request", id: "1", tag: "board.watch", payload: { events_only: true }, headers })}\n`)
  await ready
  return {
    take: async (n) => {
      const deadline = Date.now() + 5000
      while (seen.length < n && Date.now() < deadline)
        await new Promise((resolve) => {
          wake = resolve
          setTimeout(resolve, Math.max(0, deadline - Date.now()))
        })
      // All there are: one more than a case says is a difference too.
      return seen.splice(0).map((event) => Object.fromEntries(Object.entries(event).filter(([key]) => key !== "seq")))
    },
    close: () => socket.close(),
  }
}

/** The cases file's `mask_times`. */
let maskTimes = false

const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g

/** Takes what a case `keep`s from an answer's text. */
function keep(host, r, text) {
  for (const [name, pattern] of Object.entries(r.keep ?? {})) {
    const found = new RegExp(pattern).exec(text)?.[1]
    if (found === undefined) throw new Error(`${r.label}: no ${name} (${pattern}) in ${host.url}'s answer: ${text}`)
    host.kept[name] = found
  }
}

async function send(host, r) {
  if (r.rpc !== undefined) {
    const answer = await ask(host, r.rpc[0], filled(r.rpc[1] ?? null, host))
    keep(host, r, answer)
    const said = ignored(answer, r.ignore ?? [], host)
    return { body: json(maskTimes ? said.replace(TIME, "<time>") : said) }
  }
  const run = runId(r.run)
  const headers = { accept: r.accept ?? "application/json" }
  const secret =
    r.auth === "run" ? runSecret(host.token, run) : r.auth === "board" ? host.token : r.auth === "other" ? runSecret(host.token, runId("plan")) : null
  if (secret !== null) headers.authorization = `Bearer ${secret}`
  if (r.lastEventId !== undefined) headers["last-event-id"] = r.lastEventId
  const body = filled(r.call !== undefined ? { jsonrpc: "2.0", id: 7, method: "tools/call", params: r.call } : r.body, host)
  const method = r.method ?? "POST"
  const text = r.raw ?? (body === undefined ? undefined : JSON.stringify(body))
  if (text !== undefined) headers["content-type"] = "application/json"
  const response = await fetch(`${host.url}/api/mcp/${run}/${r.server}`, {
    method,
    headers,
    ...(text === undefined || method === "GET" ? {} : { body: text }),
    signal: AbortSignal.timeout(PATIENCE),
  })
  const type = response.headers.get("content-type")
  const answer = await response.text()
  keep(host, r, answer)
  const raw = ignored(answer, r.ignore ?? [], host)
  const got = maskTimes ? raw.replace(TIME, "<time>") : raw
  return {
    status: response.status,
    "content-type": type,
    ...(response.headers.get("allow") ? { allow: response.headers.get("allow") } : {}),
    body: type?.includes("text/event-stream") ? events(got) : json(got),
  }
}

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g

/**
 * A response's text with what a case `ignore`s replaced: "<uuid>" every uuid (ids the hosts made), "<data-dir>" the
 * host's data folder, "<id8>" an 8-character hex id (a tracked item's), any other entry a regular expression, as "…".
 */
function ignored(text, ignore, host) {
  let out = text
  for (const i of ignore) {
    if (i === "<uuid>") out = out.replace(UUID, "<uuid>")
    else if (i === "<data-dir>") out = out.split(host.dataDir).join("<data-dir>")
    else if (i === "<id8>") out = out.replace(/\b[0-9a-f]{8}\b/g, "<id8>")
    else out = out.replace(new RegExp(i, "g"), "…")
  }
  return out
}

function json(text) {
  if (text === "") return ""
  try {
    return JSON.parse(text)
  } catch {
    return { unparsed: text }
  }
}

/** A value with every match of `masks` in its strings read as "<masked>". */
function masked(v, masks) {
  if (masks.length === 0) return v
  if (typeof v === "string") return masks.reduce((t, m) => t.replace(m, "<masked>"), v)
  if (Array.isArray(v)) return v.map((x) => masked(x, masks))
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, masked(x, masks)]))
  return v
}

/** Starts scripts/fake-spacesd.mjs and answers its port and process once it listens. */
function startSpacesd() {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", path.join(root, "scripts/fake-spacesd.mjs")], {
      stdio: ["ignore", "pipe", "inherit"],
    })
    let out = ""
    child.stdout.on("data", (chunk) => {
      out += chunk
      const m = /^port (\d+)$/mu.exec(out)
      if (m) resolve({ port: Number(m[1]), child })
    })
    child.on("exit", (code) => reject(new Error(`fake-spacesd exited (${code})`)))
  })
}

/** An event stream's events: keepalives and progress notifications left out, a call's id in an event id as `<call>`. */
function events(text) {
  const out = []
  for (const block of text.split("\n\n")) {
    const e = {}
    for (const line of block.split("\n")) {
      if (line === "" || line.startsWith(":")) continue
      const at = line.indexOf(":")
      const key = at < 0 ? line : line.slice(0, at)
      const value = at < 0 ? "" : line.slice(at + 1).replace(/^ /, "")
      e[key] = key === "data" && e.data !== undefined ? `${e.data}\n${value}` : value
    }
    if (Object.keys(e).length === 0) continue
    if (e.id !== undefined) e.id = e.id.replace(/^([a-z][a-z0-9_]*)\.[0-9a-f-]{36}\./, "$1.<call>.")
    if (e.data !== undefined && e.data !== "") e.data = json(e.data)
    if (e.data?.method === "notifications/progress") continue
    out.push(e)
  }
  return out
}

// ---- Comparing ----

/** The paths where `a` and `b` part, with each side's value. */
function differences(a, b, at = "") {
  if (JSON.stringify(a) === JSON.stringify(b)) return []
  // A tool's result is JSON in a text: where its values part, rather than the whole text.
  if (typeof a === "string" && typeof b === "string" && /^[[{]/.test(a) && /^[[{]/.test(b)) {
    try {
      const inner = differences(JSON.parse(a), JSON.parse(b), `${at}(json)`)
      if (inner.length > 0) return inner
    } catch {
      // Not JSON: compared as text.
    }
  }
  if (a && b && typeof a === "object" && typeof b === "object" && Array.isArray(a) === Array.isArray(b)) {
    const ka = Object.keys(a)
    const kb = Object.keys(b)
    if (!Array.isArray(a) && ka.join() !== kb.join() && ka.toSorted().join() === kb.toSorted().join())
      return [{ at: at || "(root)", a: `keys ${ka.join(",")}`, b: `keys ${kb.join(",")}` }]
    const out = []
    for (const k of new Set([...ka, ...kb])) out.push(...differences(a[k], b[k], `${at}${Array.isArray(a) ? `[${k}]` : `.${k}`}`))
    return out
  }
  return [{ at: at || "(root)", a, b }]
}

const short = (v) => {
  const s = JSON.stringify(v) ?? "undefined"
  return s.length > 300 ? `${s.slice(0, 300)}…` : s
}

async function main() {
  const o = parseArgs(process.argv.slice(2))
  const file = JSON.parse(fs.readFileSync(o.cases, "utf8"))
  const requests = file.cases.filter((c) => !o.only || o.only.test(c.name)).flatMap(expand)
  maskTimes = file.mask_times === true
  const started = []
  const watches = []
  const site = file.site === undefined ? null : await serveSite(file.site)
  const spacesd = file.fake_docker === true ? await startSpacesd() : null
  const masks = (file.mask ?? []).map((m) => new RegExp(m, "gu"))
  try {
    const source = startServer(["--demo", "--no-agents"])
    let ts
    let rust
    try {
      // gh is the fake GitHub on both (each its own copy of tests/parity/mcp-github.json), never the machine's.
      const gh = { ...process.env, HUNTAWAY_FAKE_GH_SEED: path.join(root, "tests/parity/mcp-github.json") }
      const desktop = [...(file.fake_desktop === true ? ["--fake-desktop"] : []), ...(spacesd !== null ? ["--fake-docker"] : [])]
      if (spacesd !== null) gh.HUNTAWAY_FAKE_SPACESD_PORT = String(spacesd.port)
      if (file.fake_desktop === true)
        gh.HUNTAWAY_CUA_DRIVER_RELEASE = JSON.stringify({ version: "0.0.0-none", url: "http://127.0.0.1:1/no-downloads", bytes: 1, sha256: "0".repeat(64) })
      const agents = file.fake_agy === true ? ["--fake-claude", "--fake-agy"] : ["--no-agents"]
      ts = startServer([...agents, "--fake-gh", ...desktop, `--from=${source.dataDir}`], gh)
      started.push(ts)
      rust = startServer(["--rust", ...agents, "--fake-gh", ...desktop, `--from=${source.dataDir}`], gh)
      started.push(rust)
    } finally {
      stopServer(source)
    }
    // Once they run: a run a starting server finds with no agent behind it, it ends.
    for (const h of [ts, rust]) {
      h.kept = addRuns(h.dataDir, file.runs, file.setup, file.project_key ?? null)
    }
    for (const [method, payload] of file.calls ?? []) for (const h of [ts, rust]) await rpc(h, method, payload)
    ts.site = rust.site = site?.url ?? null
    const experiments = file.setup?.experiments ?? []
    if (experiments.length > 0) for (const h of [ts, rust]) await rpc(h, "host.updateSettings", { patch: { experiments } })
    if (!o.quiet) console.log(`TypeScript host ${ts.url} (${ts.dataDir}), Rust host ${rust.url} (${rust.dataDir})`)
    const t = { same: 0, differs: 0, known: 0, fixed: 0 }
    const eventType = requests.find((r) => r.events)?.events.type
    if (eventType !== undefined)
      for (const h of [ts, rust]) {
        h.events = await watchEvents(h, eventType)
        watches.push(h.events)
      }
    const answered = async (h, r) => {
      const got = await send(h, r)
      return masked(r.events ? { ...got, events: await h.events.take(r.events.count) } : got, masks)
    }
    for (const r of requests) {
      const a = await answered(ts, r)
      const b = await answered(rust, r)
      const diff = differences(a, b)
      if (o.show?.test(r.name)) {
        const text = b.body?.result?.content?.[0]?.text
        console.log(`--- ${r.label}${b.body?.result?.isError ? " (error)" : ""}\n${text ?? JSON.stringify(b.body)}`)
      }
      if (r.known !== undefined) {
        if (diff.length === 0) {
          t.fixed++
          console.log(`KNOWN, NOW THE SAME ${r.label}: drop its "known" (${r.known})`)
        } else {
          t.known++
          if (!o.quiet) console.log(`known   ${r.label}: ${r.known}`)
        }
        continue
      }
      if (diff.length === 0) {
        t.same++
        if (!o.quiet) console.log(`same    ${r.label}`)
        continue
      }
      t.differs++
      console.log(`DIFFERS ${r.label}`)
      for (const d of diff.slice(0, 10)) console.log(`  at ${d.at}\n    TypeScript: ${short(d.a)}\n    Rust:       ${short(d.b)}`)
      if (diff.length > 10) console.log(`  … and ${diff.length - 10} more`)
    }
    console.log(`${t.same} same, ${t.differs} differ, ${t.known} known differences${t.fixed ? `, ${t.fixed} known ones gone` : ""}`)
    process.exitCode = t.differs || t.fixed ? 1 : 0
  } finally {
    site?.close()
    for (const w of watches) w.close()
    spacesd?.child.kill()
    if (o.keep) for (const h of started) console.log(`kept ${h.url}: . ${h.env}; stop: scripts/test-server.sh stop ${h.dataDir}`)
    else for (const h of started) stopServer(h)
  }
}

main().catch((e) => {
  console.error(e.stack ?? e.message)
  process.exit(1)
})
