#!/usr/bin/env node
// Real answers of the TypeScript server for huntaway-protocol's golden test (HE-141): connects to a test server (one
// started with `scripts/test-server.sh --demo --no-agents`) over its websocket, reads `board.watch`'s hello and
// snapshot, then calls every method whose scope is `read` with payloads made from the snapshot's ids (a task's,
// project's, profile's, config's, pen's), and writes what it answered, each value as the server sent it, to
// tests/fixtures/demo/<group file>.tsv as `<tag>#success\t<json>` (or `errors.<Tag>\t<json>` for a failure).
//
//   node rust/protocol/scripts/capture.mjs --env $TMPDIR/demo-env
//
// Only methods of scope `read`, so nothing on the board changes. Ids, times and tokens are left as they came: the
// test decodes and encodes them, it doesn't compare them with anything else.
import { readFileSync, writeFileSync, mkdirSync, rmSync, readdirSync, statSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "../../..")
const contracts = join(root, "packages/contracts/src")
const E = join(root, "packages/contracts/node_modules/effect/dist/")
const { Schema, Context } = await import(pathToFileURL(E + "index.js").href)
const RpcSchema = await import(pathToFileURL(E + "rpc/RpcSchema.js").href)
const { RequiredScope } = await import(pathToFileURL(join(contracts, "session.ts")).href)

const envArg = process.argv[process.argv.indexOf("--env") + 1]
if (!process.argv.includes("--env") || !envArg) throw new Error("usage: capture.mjs --env <server env file>")
const env = Object.fromEntries(
  readFileSync(envArg, "utf8")
    .split("\n")
    .map((l) => l.match(/^export (\w+)=(.*)$/))
    .filter(Boolean)
    .map((m) => [m[1], m[2]]),
)
const url = new URL(env.HUNTAWAY_TEST_URL)
if (url.hostname !== "127.0.0.1") throw new Error("only a test server on 127.0.0.1")
const token = env.HUNTAWAY_TEST_TOKEN

// The methods, from the contracts, with the file each is in.
function tsFiles(dir) {
  const out = []
  for (const f of readdirSync(dir).sort()) {
    const p = join(dir, f)
    if (statSync(p).isDirectory()) out.push(...tsFiles(p))
    else if (f.endsWith(".ts")) out.push(p)
  }
  return out
}
const methods = new Map()
for (const file of tsFiles(join(contracts, "rpc"))) {
  const rel = file.slice(contracts.length + 1).replace(/\.ts$/, "")
  const ns = await import(pathToFileURL(file).href)
  for (const [name, v] of Object.entries(ns)) {
    if (!(v && v.requests instanceof Map) || !new RegExp(`(class|const) ${name}\\b`).test(readFileSync(file, "utf8"))) continue
    for (const [tag, rpc] of v.requests) if (!methods.has(tag) || methods.get(tag).group.requests.size > v.requests.size) methods.set(tag, { rpc, file: rel, group: v })
  }
}

// ---- the socket ------------------------------------------------------------------------------------------------

const ws = new WebSocket(`ws://${url.host}/api/rpc`)
ws.binaryType = "arraybuffer"
await new Promise((ok, fail) => {
  ws.onopen = ok
  ws.onerror = fail
})
// Each message a line: the server reads NDJSON, and waits for the newline over the websocket too.
const send = (m) => ws.send(JSON.stringify(m) + "\n")
let nextId = 0
const waiting = new Map()
ws.onmessage = (e) => {
  const text = typeof e.data === "string" ? e.data : new TextDecoder().decode(e.data)
  for (const line of text.split("\n").filter(Boolean)) {
    const m = JSON.parse(line)
    const w = waiting.get(String(m.requestId))
    if (!w) continue
    if (m._tag === "Chunk") {
      send({ _tag: "Ack", requestId: m.requestId })
      w.chunk(m.values)
    } else if (m._tag === "Exit") w.exit(m.exit)
  }
}
const headers = [["authorization", `Bearer ${token}`]]
function call(tag, payload, { chunks = 0, ms = 8000 } = {}) {
  const id = String(nextId++)
  return new Promise((ok) => {
    const values = []
    const done = (r) => {
      clearTimeout(timer)
      waiting.delete(id)
      ok(r)
    }
    const timer = setTimeout(() => {
      send({ _tag: "Interrupt", requestId: id })
      done({ values, timeout: true })
    }, ms)
    waiting.set(id, {
      chunk: (vs) => {
        values.push(...vs)
        if (chunks && values.length >= chunks) {
          send({ _tag: "Interrupt", requestId: id })
          done({ values })
        }
      },
      exit: (exit) => done({ values, exit }),
    })
    send({ _tag: "Request", id, tag, payload: payload ?? null, headers })
  })
}

// ---- what to call ----------------------------------------------------------------------------------------------

const out = new Map() // file → lines
// The home folder and the server's token, which an answer may name, as stand-ins of the same JSON shape.
const { homedir, userInfo } = await import("node:os")
const scrub = (text) =>
  text
    .split(JSON.stringify(homedir()).slice(1, -1))
    .join("/home/user")
    .split(token)
    .join("0".repeat(token.length))
    .split(userInfo().username)
    .join("user")
const record = (file, name, value) => {
  if (!out.has(file)) out.set(file, [])
  const line = `${name}\t${scrub(JSON.stringify(value))}`
  if (!out.get(file).includes(line)) out.get(file).push(line)
}
function recordExit(tag, exit) {
  const { file } = methods.get(tag)
  const f = file.replace(/\//g, "_")
  if (!exit) return false
  if (exit._tag === "Success") {
    if (exit.value !== undefined) record(f, `${tag}#success`, exit.value)
    return true
  }
  for (const c of exit.cause ?? []) if (c._tag === "Fail" && c.error?._tag) record(f, `errors.${c.error._tag}`, c.error)
  return false
}

const watch = await call("board.watch", {}, { chunks: 2 })
if (watch.values.length < 2) throw new Error(`board.watch: ${JSON.stringify(watch).slice(0, 500)}`)
const [hello, snapshot] = watch.values
record("rpc_board", "board.watch#success", hello)
record("rpc_board", "board.watch#success", snapshot)
const tasks = snapshot.tasks
const ids = {
  task: tasks.map((t) => t.id),
  project: [...snapshot.projects, ...snapshot.archived_projects].map((p) => p.id),
  profile: snapshot.profiles.map((p) => p.id),
  config: snapshot.configs.map((c) => c.id),
  pen: snapshot.pens.map((p) => p.id),
}
// The tasks worth a call each: one of every status, type and thread kind, and the ones with the most on them.
const pick = []
const seenKind = new Set()
for (const t of [...tasks].sort((a, b) => JSON.stringify(b).length - JSON.stringify(a).length)) {
  const k = `${t.status}/${t.task_type}/${t.kind}/${t.project_id === null}`
  if (seenKind.has(k) && pick.length >= 6) continue
  seenKind.add(k)
  pick.push(t.id)
}
for (const t of tasks) record("task", "task.Task", t)

// Payload candidates for an id-like field.
const pools = {
  id: [...pick, ...ids.project, ...ids.profile, ...ids.config, ...ids.pen],
  task_id: pick,
  project_id: ids.project,
  profile_id: ids.profile,
  config_id: ids.config,
  pen_id: ids.pen,
}
const extra = {
  "tasks.list": [
    ...ids.project.map((project_id) => ({ filter: { _tag: "ByProject", project_id } })),
    ...ids.project.map((project_id) => ({ filter: { _tag: "ByProject", project_id, kind: "review" } })),
    ...ids.profile.map((profile_id) => ({ filter: { _tag: "ByProfile", profile_id, include_assistant: true } })),
    ...ids.profile.map((profile_id) => ({ filter: { _tag: "Projectless", profile_id, include_assistant: true, include_pens: true, include_pen_threads: true } })),
  ],
  "projects.list": ids.profile.flatMap((profile_id) => [{ profile_id }, { profile_id, archived: true }]),
  "threads.page": pick.map((task_id) => ({ task_id, before: 1000000, limit: 50 })),
}
const streams = { "threads.watch": (p) => pick.map((task_id) => ({ task_id, limit: 200 })) }

// What reads the machine beyond the test server's data folder (the user's GitHub login, their Google sign-in): not
// captured, so no fixture holds anything of theirs; nor their own skills and MCP servers.
const OUTSIDE = new Set(["profiles.githubRepos", "profiles.githubAccounts", "assistant.google", "tasks.skills", "agentTools.get", "agentTools.project"])
let calls = 0
for (const [tag, { rpc }] of methods) {
  if (tag === "board.watch") continue
  const scope = Context.get(rpc.annotations, RequiredScope)
  if (scope !== "read" && !tag.startsWith("public.")) continue
  if (OUTSIDE.has(tag) || tag.startsWith("githubRepos.") || tag.startsWith("asana.")) continue
  const stream = RpcSchema.isStreamSchema(rpc.successSchema)
  const decodes = (p) => {
    try {
      Schema.decodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema))(p)
      return true
    } catch {
      return false
    }
  }
  let candidates = extra[tag] ?? streams[tag]?.() ?? []
  if (!candidates.length) {
    const ast = rpc.payloadSchema.ast
    if (ast._tag !== "Objects") candidates = [null]
    else {
      const required = ast.propertySignatures.filter((p) => !p.type.context?.isOptional).map((p) => String(p.name))
      if (required.length === 0) candidates = [{}]
      else if (required.length === 1 && pools[required[0]]) candidates = pools[required[0]].map((v) => ({ [required[0]]: v }))
      else if (required.every((r) => pools[r])) candidates = pools[required[0]].map((v) => Object.fromEntries(required.map((r) => [r, r === required[0] ? v : pools[r][0]])))
    }
  }
  let ok = 0
  for (const p of candidates.filter(decodes)) {
    calls++
    const r = await call(tag, p, stream ? { chunks: 3, ms: 3000 } : {})
    if (stream) {
      for (const v of r.values) record(methods.get(tag).file.replace(/\//g, "_"), `${tag}#success`, v)
      if (r.values.length) ok++
      recordExit(tag, r.exit)
    } else if (recordExit(tag, r.exit)) ok++
    // A method of a task's or a project's: a few answers are enough.
    if (ok >= (tag.startsWith("threads.") || tag === "tasks.get" ? 8 : 3)) break
  }
}
ws.close()

const dir = join(root, "rust/protocol/tests/fixtures/demo")
rmSync(dir, { recursive: true, force: true })
mkdirSync(dir, { recursive: true })
let lines = 0
for (const [file, ls] of out) {
  writeFileSync(join(dir, `${file}.tsv`), ls.join("\n") + "\n")
  lines += ls.length
}
console.error(`${calls} calls, ${lines} answers in ${out.size} files`)
