#!/usr/bin/env node
// Links between hosts in every pairing of the two servers (HE-141, R8.1/R8.3; docs/plan/rust/03-testing.md): a hub and
// a host, each the TypeScript server or the Rust one (ts-ts, ts-rs, rs-ts, rs-rs, hub first), go through the same
// scenario, and each pairing's answers are compared with the TypeScript pair's.
//
//   node scripts/hosts-pairs.mjs [--only <regex>] [--keep] [--quiet] [--save <file>]
//
// The scenario, on test servers (scripts/test-server.sh --no-agents, a fresh data folder each, 127.0.0.1, no hub):
//   1. the hub links the host by URL and token (a wrong token first), and waits for the link to be connected both ways
//      (the host registers the hub as `reverse`);
//   2. a client opens the relay to the host (`hub.hosts.openRelay`, `/api/relay/<ticket>`) and calls the host's RPCs
//      through it: `host.info`, `profiles.list`, and `link.hello`, which a relayed session may not call; the ticket is
//      used once; the relay refuses this host, a path it doesn't relay and a host it doesn't link;
//   3. settings sync both ways: a synced setting changed on the hub reaches the host, one changed on the host reaches
//      the hub (`settingsSync.get` on each, `settings.get`);
//   4. the link is renamed and given its uplink, `hub.hosts.join` says how to dial in, and the link is forgotten;
//   5. a third server dials in to the hub (`--hub <url> --hub-token <its hub token>`): it shows as `inbound`, the relay
//      reaches it, and with the link's Mesh switch turned on it registers the hub as a `hub` link;
//   6. the `links` tables of each server, read from their databases (read-only, the test servers' own).
// What differs between two runs (ids, ports, tokens, tickets, times, boot ids, the hosts' builds) is normalised. The
// answers are printed for each step that differs from ts-ts; the run fails if any does.
//
// Never the live board: only test servers this script starts, each stopped (and its folder removed) at the end unless
// --keep.

import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"
import { isDeepStrictEqual } from "node:util"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 20_000

const o = { only: null, keep: false, quiet: false, save: null }
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i]
  if (a === "--only") o.only = new RegExp(process.argv[++i])
  else if (a === "--keep") o.keep = true
  else if (a === "--quiet") o.quiet = true
  else if (a === "--save") o.save = process.argv[++i]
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
  } else {
    console.error(`unknown argument ${a} (see --help)`)
    process.exit(2)
  }
}

// ---- Servers ----

function readEnv(dir) {
  const vars = {}
  for (const line of fs.readFileSync(path.join(dir, "env"), "utf8").split("\n")) {
    const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
    if (m) vars[m[1]] = m[2].trim().replace(/^(['"])(.*)\1$/, "$2")
  }
  return { url: vars.HUNTAWAY_TEST_URL.replace(/\/+$/, ""), token: vars.HUNTAWAY_TEST_TOKEN, dataDir: vars.HUNTAWAY_TEST_DATA_DIR }
}

const started = []

function start(kind, extra = []) {
  const args = [...(kind === "rs" ? ["--rust"] : []), "--no-agents", ...extra]
  const out = execFileSync(testServer, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 600_000 })
  const dir = out.match(/^export HUNTAWAY_TEST_DATA_DIR=(.*)$/m)?.[1]
  if (!dir) throw new Error(`test-server.sh ${args.join(" ")} printed no data folder:\n${out}`)
  const host = { kind, ...readEnv(dir) }
  started.push(host)
  return host
}

function stop(host) {
  const i = started.indexOf(host)
  if (i >= 0) started.splice(i, 1)
  try {
    execFileSync(testServer, ["stop", host.dataDir], { cwd: root, stdio: ["ignore", "ignore", "inherit"] })
  } catch (e) {
    console.error(`stopping ${host.dataDir}: ${e.message}`)
  }
}

// ---- Calling a host ----

/** One RPC over HTTP with the board token: `{ value }` or `{ error }` (the tagged error, or the defect). */
async function call(host, tag, payload = null) {
  const line = JSON.stringify({ _tag: "Request", id: "0", tag, payload, headers: [["authorization", `Bearer ${host.token}`]] })
  const res = await fetch(`${host.url}/api/rpc`, { method: "POST", headers: { "content-type": "application/ndjson" }, body: `${line}\n` })
  const lines = (await res.text())
    .split("\n")
    .filter((l) => l.trim() !== "")
    .map((l) => JSON.parse(l))
  const exit = lines.find((m) => m._tag === "Exit")?.exit
  if (exit === undefined) return { error: { defect: "no exit", lines } }
  if (exit._tag === "Success") return { value: exit.value ?? null }
  const fail = exit.cause.find((c) => c._tag === "Fail")
  return { error: fail ? fail.error : (exit.cause[0]?.defect ?? exit.cause[0]) }
}

/** An RPC client over a websocket at `url` (the relay's), as the web app's: no token on its requests. */
function socketClient(url) {
  const ws = new WebSocket(url)
  const waiting = new Map()
  let next = 0
  let buffer = ""
  const opened = new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve)
    ws.addEventListener("error", () => reject(new Error(`can't open ${url}`)))
  })
  ws.addEventListener("message", (e) => {
    buffer += typeof e.data === "string" ? e.data : Buffer.from(e.data).toString("utf8")
    let nl
    while ((nl = buffer.indexOf("\n")) >= 0) {
      const m = JSON.parse(buffer.slice(0, nl))
      buffer = buffer.slice(nl + 1)
      if (m._tag === "Exit") waiting.get(String(m.requestId))?.(m.exit)
    }
  })
  ws.addEventListener("close", () => {
    for (const w of waiting.values()) w({ _tag: "Failure", cause: [{ _tag: "Die", defect: "closed" }] })
  })
  return {
    opened,
    call: async (tag, payload = null) => {
      await opened
      const id = String(next++)
      const exit = await new Promise((resolve) => {
        waiting.set(id, resolve)
        ws.send(`${JSON.stringify({ _tag: "Request", id, tag, payload, headers: [] })}\n`)
      })
      waiting.delete(id)
      if (exit._tag === "Success") return { value: exit.value ?? null }
      const fail = exit.cause.find((c) => c._tag === "Fail")
      return { error: fail ? fail.error : (exit.cause[0]?.defect ?? exit.cause[0]) }
    },
    close: () => ws.close(),
  }
}

/** Waits for `test` to hold of what `get` answers: its last answer. */
async function until(get, test, what) {
  const deadline = Date.now() + PATIENCE
  let last
  while (Date.now() < deadline) {
    last = await get()
    if (test(last)) return last
    await new Promise((r) => setTimeout(r, 150))
  }
  throw new Error(`${what} never held; last: ${JSON.stringify(last)}`)
}

const entry = (list, id) => list.value?.find((h) => h.id === id)

/** The `global/default_model` entry of a `settingsSync.get` answer. */
const entryOf = (status) => status.value?.entries?.find((e) => e.name === "global/default_model")

/** A server's `links` rows, read-only. */
function linkRows(host) {
  const db = new DatabaseSync(path.join(host.dataDir, "board.db"), { readOnly: true })
  try {
    return db
      .prepare("SELECT id, name, mode, url, token IS NOT NULL AS has_token, ssh, uplink, mesh, last_seen IS NOT NULL AS seen FROM links ORDER BY id")
      .all()
  } finally {
    db.close()
  }
}

// ---- Normalising ----

function normaliser(names) {
  const swaps = []
  for (const [value, name] of names) if (value) swaps.push([String(value), name])
  swaps.sort((a, b) => b[0].length - a[0].length)
  const text = (s) => {
    let out = s
    for (const [v, n] of swaps) out = out.split(v).join(n)
    return out
      .replace(/\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z\b/g, "<time>")
      .replace(/\b[0-9a-f]{64}\b/g, "<hex64>")
      .replace(/127\.0\.0\.1:\d+/g, "127.0.0.1:<port>")
  }
  const walk = (v, key) => {
    if (["commit", "version", "build_id", "data_dir", "hostname", "home", "agent_clis", "boot_id"].includes(key)) return "…"
    if (typeof v === "string") return text(v)
    if (Array.isArray(v)) return v.map((x) => walk(x))
    // A version vector is keyed by host ids, in their order: renamed, then sorted again.
    if (v && typeof v === "object" && key === "vv")
      return Object.fromEntries(
        Object.entries(v)
          .map(([k, x]) => [text(k), x])
          .toSorted(([a], [b]) => (a < b ? -1 : 1)),
      )
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x, k)]))
    return v
  }
  return (v) => walk(v)
}

// ---- The scenario ----

async function scenario(hubKind, hostKind) {
  const steps = []
  const hub = start(hubKind)
  const host = start(hostKind)
  const hubInfo = (await call(hub, "host.info")).value
  const hostInfo = (await call(host, "host.info")).value
  const names = [
    [hubInfo.host_id, "<hub-id>"],
    [hostInfo.host_id, "<host-id>"],
    [hub.url, "<hub-url>"],
    [host.url, "<host-url>"],
    [hub.token, "<hub-token>"],
    [host.token, "<host-token>"],
  ]
  const record = (step, answer) => steps.push({ step, answer })
  let norm = normaliser(names)
  try {
    // 1. Linking by URL and token.
    record("add with a wrong token", await call(hub, "hub.hosts.add", { url: host.url, token: "nope" }))
    record("add", await call(hub, "hub.hosts.add", { url: `${host.url}/`, token: host.token }))
    const linked = await until(
      () => call(hub, "hub.hosts.list"),
      (l) => entry(l, hostInfo.host_id)?.connected,
      "the hub's link connected",
    )
    record("hub's list, connected", linked)
    const back = await until(
      () => call(host, "hub.hosts.list"),
      (l) => entry(l, hubInfo.host_id)?.connected,
      "the host's reverse link connected",
    )
    record("host's list, the hub reaching it back", back)

    // 2. The relay.
    const opened = await call(hub, "hub.hosts.openRelay", { host_id: hostInfo.host_id })
    record("openRelay", opened)
    const relayed = socketClient(`${hub.url.replace(/^http/, "ws")}/api/relay/${opened.value.ticket}`)
    record("relayed host.info", await relayed.call("host.info"))
    record("relayed profiles.list", await relayed.call("profiles.list"))
    record(
      "relayed link.hello (no `link` for a relayed client)",
      await relayed.call("link.hello", {
        host_id: hostInfo.host_id,
        name: "x",
        protocol: 1,
        version: "x",
        capabilities: [],
        commit: null,
        agents: false,
        updates_from: null,
      }),
    )
    relayed.close()
    const used = await fetch(`${hub.url}/api/relay/${opened.value.ticket}`)
    record("a used ticket", { status: used.status, body: await used.json() })
    record("openRelay to the hub itself", await call(hub, "hub.hosts.openRelay", { host_id: hubInfo.host_id }))
    record("openRelay to a path it doesn't relay", await call(hub, "hub.hosts.openRelay", { host_id: hostInfo.host_id, path: "/api/hooks/x" }))
    record("openRelay to a host it doesn't link", await call(hub, "hub.hosts.openRelay", { host_id: "f".repeat(64) }))

    // 3. Settings sync, both ways.
    const syncs = (await call(host, "settingsSync.get")).value?.enabled && (await call(hub, "settingsSync.get")).value?.enabled
    record("both sync", { value: Boolean(syncs) })
    if (syncs) {
      await call(hub, "host.updateSettings", { patch: { default_model: "from-the-hub" } })
      record(
        "the hub's setting reaches the host",
        await until(
          () => call(host, "host.settings"),
          (s) => s.value?.default_model === "from-the-hub",
          "the hub's setting on the host",
        ),
      )
      await call(host, "host.updateSettings", { patch: { default_model: "from-the-host" } })
      record(
        "the host's setting reaches the hub",
        await until(
          () => call(hub, "host.settings"),
          (s) => s.value?.default_model === "from-the-host",
          "the host's setting on the hub",
        ),
      )
      const hubEntry = await until(
        () => call(hub, "settingsSync.get"),
        (s) => entryOf(s)?.value === "from-the-host",
        "the hub's entry",
      )
      record("the hub's entry for default_model", { value: entryOf(hubEntry) })
      record("the host's entry for default_model", { value: entryOf(await call(host, "settingsSync.get")) })
    }

    // 4. Renaming, the uplink, joining, forgetting.
    record("update", await call(hub, "hub.hosts.update", { id: hostInfo.host_id, name: "renamed", uplink: true }))
    record("the renamed link", { value: entry(await call(hub, "hub.hosts.list"), hostInfo.host_id) })
    record("join", await call(hub, "hub.hosts.join", { url: `${hub.url}/` }))
    record("update a link it doesn't have", await call(hub, "hub.hosts.update", { id: "f".repeat(64), name: "x" }))
    record("tables, linked", { hub: linkRows(hub), host: linkRows(host) })
    record("remove", await call(hub, "hub.hosts.remove", { id: hostInfo.host_id }))
    record("the hub's list once forgotten", await call(hub, "hub.hosts.list"))
    record("openRelay once forgotten", await call(hub, "hub.hosts.openRelay", { host_id: hostInfo.host_id }))
    stop(host)

    // 5. A host that dials in.
    const join = (await call(hub, "hub.hosts.join", { url: hub.url })).value
    const dialler = start(hostKind, ["--hub", hub.url, "--hub-token", join.hub_token])
    const diallerInfo = (await call(dialler, "host.info")).value
    names.push([diallerInfo.host_id, "<dialler-id>"], [dialler.url, "<dialler-url>"], [dialler.token, "<dialler-token>"], [join.hub_token, "<hub-hub-token>"])
    norm = normaliser(names)
    const inbound = await until(
      () => call(hub, "hub.hosts.list"),
      (l) => entry(l, diallerInfo.host_id)?.connected,
      "the dial-in connected",
    )
    record("hub's list, a host dialled in", inbound)
    const t = await call(hub, "hub.hosts.openRelay", { host_id: diallerInfo.host_id })
    record("openRelay to the dial-in", t)
    const toDialler = socketClient(`${hub.url.replace(/^http/, "ws")}/api/relay/${t.value.ticket}`)
    record("relayed host.info of the dial-in", await toDialler.call("host.info"))
    toDialler.close()
    record("the dialler's list, its Mesh switch off on the hub", await call(dialler, "hub.hosts.list"))
    record("the Mesh switch on", await call(hub, "hub.hosts.update", { id: diallerInfo.host_id, mesh: true }))
    const viaHub = await until(
      () => call(dialler, "hub.hosts.list"),
      (l) => entry(l, hubInfo.host_id)?.connected,
      "the dialler reaching the hub back",
    )
    record("the dialler's list, the hub as its `hub` link", viaHub)
    record("tables, dialled in", { hub: linkRows(hub), dialler: linkRows(dialler) })
    if (!o.keep) stop(dialler)
  } catch (e) {
    record("FAILED", { error: String(e.stack ?? e) })
  } finally {
    if (!o.keep) while (started.length > 0) stop(started[0])
  }
  return steps.map((s) => ({ step: s.step, answer: norm(s.answer) }))
}

const pairings = [
  ["ts", "ts"],
  ["ts", "rs"],
  ["rs", "ts"],
  ["rs", "rs"],
].filter(([a, b]) => !o.only || o.only.test(`${a}-${b}`))

const results = {}
for (const [hub, host] of pairings) {
  const name = `${hub}-${host}`
  console.log(`${name}: hub ${hub === "ts" ? "TypeScript" : "Rust"}, host ${host === "ts" ? "TypeScript" : "Rust"}`)
  results[name] = await scenario(hub, host)
  const failed = results[name].find((s) => s.step === "FAILED")
  if (failed) console.log(`  failed: ${failed.answer.error}`)
}
if (o.save) fs.writeFileSync(o.save, `${JSON.stringify(results, null, 2)}\n`)

let differ = 0
const base = results["ts-ts"]
for (const [name, steps] of Object.entries(results)) {
  if (name === "ts-ts" || !base) continue
  for (const s of steps) {
    const b = base.find((x) => x.step === s.step)
    if (b && isDeepStrictEqual(b.answer, s.answer)) continue
    differ += 1
    console.log(`\n${name} differs from ts-ts at "${s.step}":`)
    if (!o.quiet) {
      console.log(`  ts-ts: ${JSON.stringify(b?.answer)}`)
      console.log(`  ${name}: ${JSON.stringify(s.answer)}`)
    }
  }
  for (const b of base)
    if (!steps.some((s) => s.step === b.step)) {
      differ += 1
      console.log(`\n${name} has no "${b.step}"`)
    }
}
console.log(`\n${Object.keys(results).length} pairings, ${differ} steps differ from ts-ts`)
process.exit(differ === 0 && Object.values(results).every((r) => !r.some((s) => s.step === "FAILED")) ? 0 : 1)
