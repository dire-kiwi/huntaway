#!/usr/bin/env node
// Call the same RPCs on the TypeScript host and the Rust host (HE-141) over HTTP and over the websocket, and diff the
// answers (docs/plan/rust/03-testing.md, Wire).
//
//   node scripts/wire-diff.mjs [options]                          # starts both hosts on copies of one demo board
//   node scripts/wire-diff.mjs --ts <env> --rust <env> [options]  # two running test servers (test-server.sh's env)
//   node scripts/wire-diff.mjs --host <env> --save <file>         # one host's answers, saved
//   node scripts/wire-diff.mjs --host <env> --expect <file>       # one host's answers against saved ones
//
// Without --ts and --rust it starts a TypeScript test server (`scripts/test-server.sh --demo --no-agents`, and
// --seed with --seed), then a Rust one on a copy of its data folder (`--rust --no-agents --from=<its data dir>`), and
// stops both at the end (--keep leaves them running and prints their env files). Both run gh as the fake GitHub
// (`--fake-gh`, each over its own copy of tests/parity/mcp-github.json), never the machine's.
//
// Options:
//   --cases <file>       the cases, default tests/parity/wire-cases.json (below)
//   --only <regex>       only the cases whose name matches
//   --transport <t>      http, ws or both (default both); a case may name its own (`transports`)
//   --seed               start the TypeScript server with --seed as well as --demo
//   --fake-desktop       run both hosts with test-server.sh's --fake-desktop (the fake Cua Driver, an unlocked screen),
//                        and a Cua Driver release on an unreachable port (HUNTAWAY_CUA_DRIVER_RELEASE), never a real one
//   --fake-docker        run both hosts with test-server.sh's --fake-docker (Spaces on packages/testing's fake Docker,
//                        each host its own) and one fake spacesd for both (scripts/fake-spacesd.mjs), never this
//                        machine's Docker
//   --fail-missing       a method the Rust host doesn't answer yet fails the run too (CI's cases are all answered)
//   --record <file>      also write the TypeScript side's messages, NDJSON, one {case, transport, sent, got, events} a line
//   --keep               leave the servers this started running
//   --quiet              print only what differs or is missing, and the totals
//
// A cases file is {"ignore": [keys], "cases": [case...]}, and may have "sql": statements run on the demo board both
// hosts get copies of, for rows no RPC makes (HE-148: an image is made by an agent's call); with --ts and --rust they
// aren't run. A case is:
//   name        what it's called in the report (default: the method)
//   method      the RPC's tag; payload its payload (default null)
//   token       "board" (default), "none" (no authorization) or "bad" (a wrong token)
//   as          save the answer's value under this name for later cases' payloads: a string "$name.path[0].id" or
//               "$name[key=value].id" in a payload is replaced by what it names (each host's own answer). A stream's
//               is the values of the chunks it took, in one list ("$watch[0].seq" is its first value's `seq`); a "/"
//               after the reference starts the rest of a path ("$profiles[name=test].id/d/notes/", a plugin page's)
//   stream     a streaming method: take this many chunks over the websocket, then interrupt it (streams aren't
//               taken over HTTP, where both hosts answer only when the stream ends)
//   transports  ["http"], ["ws"] or both
//   ignore      more keys whose values are not compared, as the file's `ignore`; "<uuid>" among them has every
//               UUID in a string read as "<uuid>" (the ids, and the folders named for them, a write makes on each host)
//   known       a difference that's expected, and why: reported as known; fails once the two agree (drop it then)
//   made        what the call made on each host, which differs between them: {"<label>": "path"} (a path into its
//               answer's value, "" for the value itself, as `as` reads them): from then on each host's value there is
//               "<label>" wherever it appears, in this case's answers and later ones'
//   until       {at, is, within}: the call is made again (over HTTP, every 200 ms, for at most `within` seconds) until
//               its answer's value has `is` at path `at` (as `made` reads paths); the last answer is compared. For
//               what a host does in the background (a Space being made)
//   events      how many board events the call is to publish (each transport's call): they are taken from a
//               `board.watch` with `events_only` the run keeps open on each host, and compared with the answer. An event
//               no case asked for is reported against the case after it (or at the end)
//
// A string in a payload that starts with "<data-dir>" has it replaced by the host's own data folder, so a write can name
// a path there (a new project's folder) that each host's answer then normalises back. One that starts with "<url>" has it
// replaced by the host's own address: a page that answers (`board.previewStatus`).
//
// What may differ between two hosts on copies of one folder is normalised before comparing: each host's data folder in
// any string is "<data-dir>", a lone UTF-16 surrogate is U+FFFD (the TypeScript host sends the half of an emoji a
// string was cut in, which a Rust string can't hold: the Rust host reads it as U+FFFD, huntaway_store::json_text), and
// the values of the `ignore` keys are "…" (boot ids, start times, fibers). The rest is
// compared as JSON text, so the order of an object's keys counts too. A difference prints the call and each path where
// the answers part, the TypeScript host's (or the saved) value first.
//
// A method the Rust host doesn't serve yet (it answers "Unknown request tag: <method>", or Unavailable with what "<method>
// on the Rust host") is reported as missing, apart from the differences. Exits 1 on a difference (or a missing method
// with --fail-missing, or a known difference that's gone), 2 on bad arguments.

import { execFileSync, spawn } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"
import { isDeepStrictEqual } from "node:util"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 30_000
/** The Cua Driver release `--fake-desktop` gives both hosts: nothing answers on port 1. */
const FAKE_CUA_RELEASE = JSON.stringify({ version: "0.0.0-none", url: "http://127.0.0.1:1/no-downloads", bytes: 1, sha256: "0".repeat(64) })

function usage(message) {
  console.error(`${message} (see --help)`)
  process.exit(2)
}

function parseArgs(argv) {
  const o = { cases: path.join(root, "tests/parity/wire-cases.json"), transport: "both" }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    const next = () => {
      if (i + 1 >= argv.length) usage(`${a} needs a value`)
      return argv[++i]
    }
    if (a === "--cases") o.cases = next()
    else if (a === "--ts") o.ts = next()
    else if (a === "--rust") o.rust = next()
    else if (a === "--host") o.host = next()
    else if (a === "--save") o.save = next()
    else if (a === "--expect") o.expect = next()
    else if (a === "--only") o.only = new RegExp(next())
    else if (a === "--transport") o.transport = next()
    else if (a === "--record") o.record = next()
    else if (a === "--seed") o.seed = true
    else if (a === "--fake-desktop") o.fakeDesktop = true
    else if (a === "--fake-docker") o.fakeDocker = true
    else if (a === "--fail-missing") o.failMissing = true
    else if (a === "--keep") o.keep = true
    else if (a === "--quiet") o.quiet = true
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
  if (!["http", "ws", "both"].includes(o.transport)) usage("--transport is http, ws or both")
  if (o.host ? !(o.save || o.expect) || o.ts || o.rust : o.save || o.expect) usage("--host goes with --save or --expect, and not with --ts or --rust")
  if (Boolean(o.ts) !== Boolean(o.rust)) usage("give both --ts and --rust, or neither")
  return o
}

/** test-server.sh's variables from its env file (or a data folder's `env`). */
function readEnv(where) {
  const file = fs.statSync(where).isDirectory() ? path.join(where, "env") : where
  const vars = {}
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
    if (m) vars[m[1]] = m[2].trim().replace(/^(['"])(.*)\1$/, "$2")
  }
  if (!vars.HUNTAWAY_TEST_URL) throw new Error(`no HUNTAWAY_TEST_URL in ${file}`)
  return { url: vars.HUNTAWAY_TEST_URL.replace(/\/+$/, ""), token: vars.HUNTAWAY_TEST_TOKEN ?? "", dataDir: vars.HUNTAWAY_TEST_DATA_DIR, env: file }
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

/** Starts a test server (test-server.sh with `args`) and answers its env. */
function startServer(args, env = process.env) {
  const out = execFileSync(testServer, args, { cwd: root, env, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 600_000 })
  const dir = out.match(/^export HUNTAWAY_TEST_DATA_DIR=(.*)$/m)?.[1]
  if (!dir) throw new Error(`test-server.sh ${args.join(" ")} printed no data folder:\n${out}`)
  return readEnv(dir)
}

/** Runs a cases file's `sql` on the board of the (running) server at `dir`. */
function addRows(dir, sql) {
  const db = new DatabaseSync(path.join(dir, "board.db"), { timeout: 5000 })
  try {
    for (const statement of sql) if (db.prepare(statement).run().changes === 0) throw new Error(`no row came of ${statement}`)
    db.exec("PRAGMA wal_checkpoint(TRUNCATE)")
  } finally {
    db.close()
  }
}

function stopServer(host) {
  try {
    execFileSync(testServer, ["stop", host.dataDir], { cwd: root, stdio: ["ignore", "ignore", "inherit"] })
  } catch (e) {
    console.error(`stopping ${host.dataDir}: ${e.message}`)
  }
}

// ---- Calling a host ----

const authorization = (host, token = "board") => (token === "none" ? null : `Bearer ${token === "bad" ? "nope" : host.token}`)

/** One request over HTTP: answers the lines of its response, parsed, with the status. */
async function overHttp(host, id, c) {
  const auth = authorization(host, c.token)
  const sent = JSON.stringify({ _tag: "Request", id, tag: c.method, payload: c.payload ?? null, headers: [] })
  const response = await fetch(`${host.url}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/ndjson", ...(auth ? { authorization: auth } : {}) },
    body: `${sent}\n`,
    signal: AbortSignal.timeout(PATIENCE),
  })
  const text = await response.text()
  const got = text.split("\n").filter((l) => l.trim())
  return { sent: [sent], got, messages: [{ status: response.status, "content-type": response.headers.get("content-type") }, ...got.map(parse)] }
}

function parse(line) {
  try {
    return JSON.parse(line)
  } catch {
    return { unparsed: line }
  }
}

/** A websocket to a host's /api/rpc that hands out its messages in order. */
async function openSocket(host) {
  const socket = new WebSocket(`${host.url.replace(/^http/, "ws")}/api/rpc`)
  const queue = []
  const waiting = []
  let closed = null
  const push = (m) => (waiting.length ? waiting.shift().resolve(m) : queue.push(m))
  socket.addEventListener("message", (e) => {
    for (const line of String(e.data).split("\n")) if (line.trim()) push(line)
  })
  socket.addEventListener("close", () => {
    closed = new Error("the websocket closed")
    for (const w of waiting.splice(0)) w.reject(closed)
  })
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true })
    socket.addEventListener("error", () => reject(new Error(`couldn't open a websocket to ${host.url}`)), { once: true })
  })
  return {
    send: (message) => {
      const line = JSON.stringify(message)
      socket.send(`${line}\n`)
      return line
    },
    // The next message, waiting at most `patience` ms (null: as long as the socket is open, as the board's watch does).
    next: (patience = PATIENCE) => {
      if (queue.length) return Promise.resolve(queue.shift())
      if (closed) return Promise.reject(closed)
      return new Promise((resolve, reject) => {
        const timer = patience === null ? undefined : setTimeout(() => reject(new Error(`no answer from ${host.url} in ${patience / 1000}s`)), patience)
        waiting.push({
          resolve: (m) => (clearTimeout(timer), resolve(m)),
          reject: (e) => (clearTimeout(timer), reject(e)),
        })
      })
    },
    close: () => socket.close(),
  }
}

/**
 * The host's board events, from a `board.watch` with `events_only` on a websocket of its own, each chunk acknowledged:
 * `take(n)` answers the next n events (a shorter list if they don't come in time), `pending()` what came that wasn't
 * taken.
 */
async function openWatch(host) {
  const socket = await openSocket(host)
  const id = "watch"
  socket.send({ _tag: "Request", id, tag: "board.watch", payload: { events_only: true }, headers: [["authorization", authorization(host)]] })
  const events = []
  const waiting = []
  let hello = false
  const state = { closed: false }
  const wake = () => {
    for (const w of waiting.splice(0)) w()
  }
  const ready = new Promise((resolve, reject) => {
    void (async () => {
      for (;;) {
        let m
        try {
          // A quiet board sends nothing for a while: the watch waits as long as its socket is open.
          m = parse(await socket.next(null))
        } catch {
          state.closed = true
          wake()
          return
        }
        if (m.requestId !== id) continue
        if (m._tag === "Exit") {
          if (!hello) reject(new Error(`board.watch on ${host.url} ended: ${JSON.stringify(m.exit)}`))
          state.closed = true
          wake()
          return
        }
        if (m._tag !== "Chunk") continue
        for (const v of m.values) {
          if (!hello && v.type === "hello") {
            hello = true
            resolve()
          } else events.push(v)
        }
        socket.send({ _tag: "Ack", requestId: id })
        wake()
      }
    })()
  })
  await ready
  return {
    take: async (n) => {
      const deadline = Date.now() + 5000
      while (events.length < n && !state.closed && Date.now() < deadline) {
        await new Promise((resolve) => {
          waiting.push(resolve)
          setTimeout(resolve, Math.max(0, deadline - Date.now()))
        })
      }
      return events.splice(0, n)
    },
    pending: () => events.splice(0),
    close: () => socket.close(),
  }
}

/** One request over the websocket: its messages up to its Exit (a stream's first `stream` chunks, then interrupted). */
async function overSocket(socket, host, id, c) {
  const auth = authorization(host, c.token)
  const sent = [socket.send({ _tag: "Request", id, tag: c.method, payload: c.payload ?? null, headers: auth ? [["authorization", auth]] : [] })]
  const got = []
  let chunks = 0
  for (;;) {
    const line = await socket.next()
    const m = parse(line)
    if (m.requestId !== id) continue // a late message of an earlier request
    got.push(line)
    if (m._tag === "Exit") break
    if (m._tag === "Chunk") {
      chunks++
      if (c.stream && chunks >= c.stream) sent.push(socket.send({ _tag: "Interrupt", requestId: id }))
      else sent.push(socket.send({ _tag: "Ack", requestId: id }))
    }
  }
  return { sent, got, messages: got.map(parse) }
}

// ---- Payloads and normalising ----

/** What "$name.path" names in `saved`: dots, [n] and [key=value] (the first element whose key is value). */
function lookup(ref, saved) {
  const [name, ...rest] = ref.slice(1).split(/(?=[.[])/)
  if (!(name in saved)) throw new Error(`${ref}: no earlier case saved "${name}" (its \`as\`)`)
  let v = saved[name]
  for (const step of rest) {
    const m = step.match(/^\.(\w+)$|^\[(\d+)\]$|^\[(\w+)=([^\]]*)\]$/)
    if (!m) throw new Error(`${ref}: can't read ${step}`)
    if (m[1]) v = v?.[m[1]]
    else if (m[2]) v = v?.[Number(m[2])]
    else v = Array.isArray(v) ? v.find((x) => String(x?.[m[3]]) === m[4]) : undefined
    if (v === undefined) throw new Error(`${ref}: nothing at ${step}`)
  }
  return v
}

function fill(value, saved, host) {
  // "$profiles[name=test].id/d/notes/": what the reference names, then the rest of the path (a plugin page's).
  const slash = typeof value === "string" && value.startsWith("$") ? value.indexOf("/") : -1
  if (slash > 0) return `${lookup(value.slice(0, slash), saved)}${value.slice(slash)}`
  if (typeof value === "string" && value.startsWith("$")) return lookup(value, saved)
  if (typeof value === "string" && value.startsWith("<data-dir>") && host.dataDir) return host.dataDir + value.slice("<data-dir>".length)
  if (typeof value === "string" && value.startsWith("<url>")) return host.url + value.slice("<url>".length)
  if (Array.isArray(value)) return value.map((v) => fill(v, saved, host))
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fill(v, saved, host)]))
  return value
}

// A test server's data folder (test-server.sh's `mktemp -d -t huntaway-test-XXXXXX`): a folder copied with --from keeps
// rows that name the folder it was copied from (a project's repo_path, scratch_path, worktrees_root).
const TEST_DATA_DIR = /\/[^\s"]*\/huntaway-test-[A-Za-z0-9]{6}(?![A-Za-z0-9])/g

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g

function normalize(value, ignore, dataDir, made = new Map()) {
  if (typeof value === "string") {
    let s = (dataDir ? value.replaceAll(dataDir, "<data-dir>") : value).replace(TEST_DATA_DIR, "<data-dir>").toWellFormed()
    for (const [v, label] of made) s = s.replaceAll(v, label)
    return ignore.has("<uuid>") ? s.replace(UUID, "<uuid>") : s
  }
  if (Array.isArray(value)) return value.map((v) => normalize(v, ignore, dataDir, made))
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, ignore.has(k) ? "…" : normalize(v, ignore, dataDir, made)]))
  return value
}

/** What `path` names in `value` ("" for the value): dots, [n] and [key=value], as `lookup` reads them. */
function valueAt(value, where) {
  return where === "" ? value : lookup(`$v${where.startsWith("[") || where.startsWith(".") ? where : `.${where}`}`, { v: value })
}

/** Whether an answer has what a case's `until` waits for: `is` at path `at` of its success value. */
function reached(messages, until) {
  try {
    return isDeepStrictEqual(valueAt(successValue(messages), until.at), until.is)
  } catch {
    return false
  }
}

/** The value an answer's Exit succeeded with, if it did (for `as`). */
function successValue(messages) {
  const exit = messages.find((m) => m?._tag === "Exit")?.exit
  return exit?._tag === "Success" ? exit.value : undefined
}

/** The values of a stream's chunks, in order, if it sent any (for `as`). */
function chunkValues(messages) {
  const chunks = messages.filter((m) => m?._tag === "Chunk")
  return chunks.length ? chunks.flatMap((m) => m.values ?? []) : undefined
}

/** Whether the Rust host answered that it doesn't serve the method. */
function missing(messages, method) {
  const cause = messages.find((m) => m?._tag === "Exit")?.exit?.cause?.[0]
  if (cause?._tag === "Die") return cause.defect === `Unknown request tag: ${method}`
  return cause?._tag === "Fail" && cause.error?._tag === "Unavailable" && cause.error.what === `${method} on the Rust host`
}

// ---- Diffing ----

const show = (v) => {
  const s = JSON.stringify(v)
  return s === undefined ? "(absent)" : s.length > 160 ? `${s.slice(0, 157)}…` : s
}

/** The paths where `a` and `b` differ (values, or the order of keys), up to `max`. */
function differences(a, b, at = "", out = [], max = 8) {
  if (out.length >= max) return out
  if (a && b && typeof a === "object" && typeof b === "object" && Array.isArray(a) === Array.isArray(b)) {
    if (Array.isArray(a)) {
      if (a.length !== b.length) out.push(`${at || "."}: ${a.length} items, ${b.length} on the Rust host`)
      for (let i = 0; i < Math.min(a.length, b.length); i++) differences(a[i], b[i], `${at}[${i}]`, out, max)
      return out
    }
    const ka = Object.keys(a)
    const kb = Object.keys(b)
    for (const k of ka) if (!(k in b)) out.push(`${at}.${k}: ${show(a[k])}, absent on the Rust host`)
    for (const k of kb) if (!(k in a)) out.push(`${at}.${k}: absent, ${show(b[k])} on the Rust host`)
    for (const k of ka) if (k in b) differences(a[k], b[k], `${at}.${k}`, out, max)
    const shared = ka.filter((k) => k in b)
    if (out.length < max && shared.join() !== kb.filter((k) => k in a).join())
      out.push(`${at || "."}: keys in another order: ${shared.join(", ")}; on the Rust host ${kb.filter((k) => k in a).join(", ")}`)
    return out
  }
  if (!isDeepStrictEqual(a, b)) out.push(`${at || "."}: ${show(a)}, ${show(b)} on the Rust host`)
  return out.slice(0, max)
}

// ---- Running ----

/** Runs the cases on `host`, over the transports each takes: answers {name, transport, dataDir, messages, sent, got}. */
async function runAll(host, cases, transports) {
  const saved = {}
  const answers = []
  // What each case made on this host, by its value here: its label in every answer (`made`).
  const made = new Map()
  answers.made = made
  const socket = transports.includes("ws") ? await openSocket(host) : null
  const watch = cases.some((c) => c.events) ? await openWatch(host) : null
  let n = 0
  try {
    for (const c of cases) {
      let payload
      try {
        payload = fill(c.payload ?? null, saved, host)
      } catch (e) {
        answers.push({ name: c.name, transport: "-", dataDir: host.dataDir, made, error: e.message })
        continue
      }
      const call = { ...c, payload }
      // Events no case asked for, published since the last case that took its own.
      const stray = watch?.pending() ?? []
      for (const t of (c.transports ?? (c.stream ? ["ws"] : ["http", "ws"])).filter((x) => transports.includes(x))) {
        const id = String(++n)
        try {
          let r = t === "http" ? await overHttp(host, id, call) : await overSocket(socket, host, id, call)
          // `until`: asked again (over HTTP) until what it answers has the value it waits for, or its time is up.
          for (const end = Date.now() + (c.until?.within ?? 0) * 1000; c.until && !reached(r.messages, c.until) && Date.now() < end;) {
            await new Promise((resolve) => setTimeout(resolve, 200))
            r = await overHttp(host, String(++n), call)
          }
          if (stray.length) r.messages.unshift({ events_before: stray.splice(0) })
          if (c.events) r.messages.push({ events: await watch.take(c.events) })
          answers.push({ name: c.name, transport: t, dataDir: host.dataDir, made, ...r })
          const value = c.stream ? chunkValues(r.messages) : successValue(r.messages)
          if (c.as && !(c.as in saved) && value !== undefined) saved[c.as] = value
          for (const [label, where] of Object.entries(c.made ?? {})) {
            let v
            try {
              v = valueAt(value, where)
            } catch {
              continue
            }
            if (typeof v === "string" && v !== "" && ![...made.keys()].includes(v)) made.set(v, `<${label}>`)
          }
        } catch (e) {
          answers.push({ name: c.name, transport: t, dataDir: host.dataDir, made, error: e.message })
        }
      }
    }
    const left = watch?.pending() ?? []
    if (left.length) answers.push({ name: LEFT_OVER, transport: "-", dataDir: host.dataDir, made, sent: [], got: [], messages: [{ events: left }] })
  } finally {
    socket?.close()
    watch?.close()
  }
  return answers
}

/** The name the events no case took are reported under. */
const LEFT_OVER = "(events after the last case)"

function loadCases(o) {
  const file = JSON.parse(fs.readFileSync(o.cases, "utf8"))
  const cases = file.cases ?? []
  for (const c of cases) c.name ??= c.method
  const names = new Set()
  for (const c of cases) {
    if (!c.method) usage(`${o.cases}: a case without a method`)
    if (names.has(c.name)) usage(`${o.cases}: two cases named ${c.name}`)
    names.add(c.name)
  }
  // Cases a later one's payload refers to run even when --only leaves them out.
  const wanted = (c) => !o.only || o.only.test(c.name)
  const needed = new Set(
    cases
      .filter(wanted)
      .flatMap((c) => JSON.stringify(c.payload ?? null).match(/"\$\w+/g) ?? [])
      .map((r) => r.slice(2)),
  )
  return { sql: file.sql ?? [], ignore: file.ignore ?? [], cases: cases.filter((c) => wanted(c) || needed.has(c.as)) }
}

/** Compares the TypeScript side's answers (`a`) with the Rust side's (`b`): prints the report, answers the totals. */
const byKey = (xs) => new Map(xs.map((x) => [`${x.name} ${x.transport}`, x]))

function compare(cases, a, b, ignoreAll, o, label) {
  const totals = { same: 0, differs: 0, missing: 0, known: 0, fixed: 0 }
  const bs = byKey(b)
  for (const x of a) {
    const c = cases.find((k) => k.name === x.name) ?? (x.name === LEFT_OVER ? { name: LEFT_OVER, method: "-" } : null)
    if (!c) continue
    const y = bs.get(`${x.name} ${x.transport}`)
    const ignore = new Set([...ignoreAll, ...(c.ignore ?? [])])
    const what = `${x.name} (${x.transport})`
    if (x.error || !y || y.error) {
      totals.differs++
      console.log(`DIFFERS  ${what}: ${x.error ? `TypeScript: ${x.error}` : ""}${y?.error ? ` ${label}: ${y.error}` : y ? "" : ` no answer from ${label}`}`)
      continue
    }
    if (missing(y.messages, c.method) && !missing(x.messages, c.method)) {
      totals.missing++
      console.log(`missing  ${what}: ${label} doesn't answer ${c.method} yet`)
      continue
    }
    const na = x.messages.map((m) => normalize(m, ignore, x.dataDir, x.made))
    const nb = y.messages.map((m) => normalize(m, ignore, y.dataDir, y.made))
    const same = JSON.stringify(na) === JSON.stringify(nb)
    if (c.known) {
      if (same) {
        totals.fixed++
        console.log(`FIXED    ${what}: the same now, though the case says "${c.known}": drop its \`known\``)
      } else {
        totals.known++
        if (!o.quiet) console.log(`known    ${what}: ${c.known}`)
      }
      continue
    }
    if (same) {
      totals.same++
      if (!o.quiet) console.log(`same     ${what}`)
      continue
    }
    totals.differs++
    console.log(`DIFFERS  ${what}`)
    const sent = x.sent.map((s) => s.replace(/Bearer [0-9a-f]{16,}/g, "Bearer …")).map((s) => (s.length > 200 ? `${s.slice(0, 197)}…` : s))
    console.log(`  sent: ${sent.join("\n        ")}`)
    if (na.length !== nb.length) console.log(`  ${na.length} messages from the TypeScript host, ${nb.length} from ${label}`)
    for (let i = 0; i < Math.max(na.length, nb.length); i++) {
      const lines = differences(na[i], nb[i], i === 0 && x.transport === "http" ? "http" : `[${i}]`)
      for (const l of lines) console.log(`  ${l.replaceAll("the Rust host", label)}`)
    }
  }
  const extra = b.find((y) => y.name === LEFT_OVER && !a.some((x) => x.name === LEFT_OVER))
  if (extra) {
    totals.differs++
    console.log(`DIFFERS  ${LEFT_OVER}: none from the TypeScript host; ${label}: ${JSON.stringify(extra.messages[0].events).slice(0, 300)}`)
  }
  return totals
}

/** A TypeScript answer as `--record` writes it. */
function recorded({ name, transport, sent, got, messages }) {
  const events = messages?.find((m) => m?.events)?.events
  return JSON.stringify({ case: name, transport, sent, got, ...(events ? { events } : {}) })
}

async function main() {
  const o = parseArgs(process.argv.slice(2))
  const { sql, ignore, cases } = loadCases(o)
  const transports = o.transport === "both" ? ["http", "ws"] : [o.transport]

  if (o.host) {
    const host = readEnv(o.host)
    const answers = await runAll(host, cases, transports)
    if (o.save) {
      const keep = answers.map(({ name, transport, messages, sent, error }) => ({
        name,
        transport,
        sent,
        error,
        messages: messages?.map((m) => normalize(m, new Set(), host.dataDir, answers.made)),
      }))
      fs.writeFileSync(o.save, `${JSON.stringify(keep, null, 1)}\n`)
      const failed = answers.filter((x) => x.error)
      for (const x of failed) console.log(`ERROR    ${x.name} (${x.transport}): ${x.error}`)
      console.log(`saved ${answers.length} answers from ${host.url} to ${o.save}`)
      process.exit(failed.length ? 1 : 0)
    }
    const expected = JSON.parse(fs.readFileSync(o.expect, "utf8"))
    const t = compare(cases, expected, answers, ignore, o, host.url)
    return report(t, o)
  }

  const started = []
  let ts
  let rust
  const spacesd = o.fakeDocker ? await startSpacesd() : null
  try {
    if (o.ts) {
      ts = readEnv(o.ts)
      rust = readEnv(o.rust)
    } else {
      // Both hosts start on copies of one folder, so each is on its first boot with it: the board's event numbers
      // start again at each boot, and the server that made the demo board has numbered its rows' events.
      const source = startServer(["--demo", "--no-agents", ...(o.seed ? ["--seed"] : [])])
      try {
        if (sql.length > 0) addRows(source.dataDir, sql)
        // gh is the fake GitHub on both (each its own copy of tests/parity/mcp-github.json), never the machine's.
        const gh = { ...process.env, HUNTAWAY_FAKE_GH_SEED: path.join(root, "tests/parity/mcp-github.json") }
        if (o.fakeDesktop) gh.HUNTAWAY_CUA_DRIVER_RELEASE = FAKE_CUA_RELEASE
        if (spacesd !== null) gh.HUNTAWAY_FAKE_SPACESD_PORT = String(spacesd.port)
        const desktop = [...(o.fakeDesktop ? ["--fake-desktop"] : []), ...(o.fakeDocker ? ["--fake-docker"] : [])]
        ts = startServer(["--no-agents", "--fake-gh", ...desktop, `--from=${source.dataDir}`], gh)
        started.push(ts)
        rust = startServer(["--rust", "--no-agents", "--fake-gh", ...desktop, `--from=${source.dataDir}`], gh)
        started.push(rust)
      } finally {
        stopServer(source)
      }
      if (!o.quiet) console.log(`TypeScript host ${ts.url} (${ts.dataDir}), Rust host ${rust.url} (${rust.dataDir})`)
    }
    const a = await runAll(ts, cases, transports)
    const b = await runAll(rust, cases, transports)
    if (o.record) fs.writeFileSync(o.record, a.map(recorded).join("\n") + "\n")
    return report(compare(cases, a, b, ignore, o, "the Rust host"), o)
  } finally {
    if (o.keep) for (const h of started) console.log(`kept ${h.url}: . ${h.env}; stop: scripts/test-server.sh stop ${h.dataDir}`)
    else for (const h of started) stopServer(h)
    spacesd?.child.kill()
  }
}

function report(t, o) {
  console.log(`${t.same} same, ${t.differs} differ, ${t.missing} missing, ${t.known} known differences${t.fixed ? `, ${t.fixed} known ones gone` : ""}`)
  process.exitCode = t.differs || t.fixed || (o.failMissing && t.missing) ? 1 : 0
}

main().catch((e) => {
  console.error(e.stack ?? e.message)
  process.exit(1)
})
