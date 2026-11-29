#!/usr/bin/env node
// Links between hosts in every pairing of the two servers (HE-141, R8.1-R8.3; docs/plan/rust/03-testing.md): a hub and
// a host, each the TypeScript server or the Rust one (ts-ts, ts-rs, rs-ts, rs-rs, hub first), go through the same
// scenario, and each pairing's answers are compared with the TypeScript pair's.
//
//   node scripts/hosts-pairs.mjs [--only <regex>] [--keep] [--quiet] [--save <file>] [--real-sshd]
//
// The scenario, on test servers (scripts/test-server.sh --no-agents, a fresh data folder each, 127.0.0.1, no hub):
//   1. the hub links the host by URL and token (a wrong token first), and waits for the link to be connected both ways
//      (the host registers the hub as `reverse`);
//   2. a client opens the relay to the host (`hub.hosts.openRelay`, `/api/relay/<ticket>`) and calls the host's RPCs
//      through it: `host.info`, `profiles.list`, and `link.hello`, which a relayed session may not call; the ticket is
//      used once; the relay refuses this host, a path it doesn't relay and a host it doesn't link;
//   3. settings sync both ways: a synced setting changed on the hub reaches the host, one changed on the host reaches
//      the hub (`settingsSync.get` on each, `settings.get`);
//   4. board tools across hosts (R8.2): an agent on each (a run put straight into its database, calling the board's MCP
//      server over HTTP): the hub's finds the host's task (down, `tools.call`), lists both boards' projects; the
//      host's is refused up until the hub lets it in (`link.upcalls` held open by the hub), then only for the profile
//      whose assistant runs there; a thread tool stays on its host; a stranger with the hub token gets `Off`;
//   5. the link is renamed and given its uplink, `hub.hosts.join` says how to dial in;
//   6. paired devices (R8.2): pairing off, a PIN (a wrong one first), the phone's session on the hub (`read` and
//      `operate` only) and through the relay on the host, unpairing (its token refused, its relayed socket ended), a
//      device unpairing itself, a board session that can't;
//   7. the mesh (R8.2): the host links a further server by URL, which the hub shows through the host and reaches
//      through the relay hop by hop, and which shows the hub through the host;
//   8. the link is forgotten; the hub links the host again over SSH (`hub.hosts.sshKey`, `addSsh`, a target that is an
//      option refused) with scripts/fake-ssh.mjs running the host's own `ssh-host`, and reaches it through the
//      tunnel;
//   9. a third server dials in to the hub (`--hub <url> --hub-token <its hub token>`): it shows as `inbound`, the relay
//      reaches it, and with the link's Mesh switch turned on it registers the hub as a `hub` link; its agent passes its
//      calls up on its own connection (`tools.call` with `up`) and the hub's reaches its board down the same link;
//  10. the `links` tables of each server, read from their databases (read-only, the test servers' own).
// What differs between two runs (ids, ports, tokens, tickets, times, boot ids, the hosts' builds) is normalised. The
// answers are printed for each step that differs from ts-ts; the run fails if any does.
//
// Never the live board: only test servers this script starts, each stopped (and its folder removed) at the end unless
// --keep.
//
// --real-sshd links over SSH with this machine's ssh and an sshd of the script's own rather than the stand-in: sshd
// (/usr/sbin/sshd, $SSHD) runs as this user on a free port of 127.0.0.1 with a host key, config and authorized_keys in
// a temp folder (the hub's key, with the host's `ssh-host` as its forced command), and ssh runs as the hub gives it
// with `-F /dev/null` (none of the user's config): nothing under ~/.ssh is read for it or written. Its answers are
// recorded as the stand-in's are (the target and port read as `me@there` and 2222), so they compare with them.

import { execFileSync, spawn } from "node:child_process"
import { createHmac } from "node:crypto"
import fs from "node:fs"
import net from "node:net"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"
import os from "node:os"
import { isDeepStrictEqual } from "node:util"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const PATIENCE = 20_000

const o = { only: null, keep: false, quiet: false, save: null, realSshd: false }
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i]
  if (a === "--only") o.only = new RegExp(process.argv[++i])
  else if (a === "--keep") o.keep = true
  else if (a === "--quiet") o.quiet = true
  else if (a === "--save") o.save = process.argv[++i]
  else if (a === "--real-sshd") o.realSshd = true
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

// ---- A real sshd (--real-sshd) ----

/** An sshd of this script's own: its folder, port and PID. */
async function startSshd() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "hosts-pairs-sshd-"))
  const port = await new Promise((resolve) => {
    const s = net.createServer().listen(0, "127.0.0.1", () => {
      const p = s.address().port
      s.close(() => resolve(p))
    })
  })
  execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", path.join(dir, "host_key"), "-C", "hosts-pairs"])
  fs.writeFileSync(path.join(dir, "authorized_keys"), "")
  fs.writeFileSync(
    path.join(dir, "sshd_config"),
    [
      `Port ${port}`,
      "ListenAddress 127.0.0.1",
      `HostKey ${dir}/host_key`,
      `PidFile ${dir}/sshd.pid`,
      `AuthorizedKeysFile ${dir}/authorized_keys`,
      "StrictModes no",
      "UsePAM no",
      "PasswordAuthentication no",
      "KbdInteractiveAuthentication no",
      "PubkeyAuthentication yes",
      `AllowUsers ${os.userInfo().username}`,
      "",
    ].join("\n"),
  )
  const log = fs.openSync(path.join(dir, "sshd.log"), "a")
  const child = spawn(process.env.SSHD ?? "/usr/sbin/sshd", ["-D", "-e", "-f", path.join(dir, "sshd_config")], { stdio: ["ignore", log, log] })
  await until(
    () => fs.readFileSync(path.join(dir, "sshd.log"), "utf8"),
    (text) => text.includes("Server listening"),
    "sshd listening",
  )
  return { dir, port, pid: child.pid, child }
}

let sshd = null

/** In --real-sshd: the hub's ssh is the machine's, logged as the stand-in logs its calls; the host's `ssh-host` the key's forced command. */
async function realSsh(hub, host, sshHost) {
  const wrapper = path.join(hub.dataDir, "fake-ssh/ssh")
  fs.writeFileSync(
    wrapper,
    `#!${process.execPath}
const { appendFileSync } = require("node:fs")
const { spawn } = require("node:child_process")
const args = process.argv.slice(2)
appendFileSync(${JSON.stringify(path.join(hub.dataDir, "fake-ssh/log"))}, JSON.stringify(args) + "\\n")
const child = spawn("ssh", ["-F", "/dev/null", ...args], { stdio: "inherit" })
child.on("exit", (code) => process.exit(code ?? 1))
`,
  )
  fs.renameSync(wrapper, `${wrapper}.cjs`)
  fs.writeFileSync(wrapper, `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(`${wrapper}.cjs`)} "$@"\n`)
  fs.chmodSync(wrapper, 0o755)
  const key = (await call(hub, "hub.hosts.sshKey")).value.public_key
  const forced = `${sshHost} ssh-host --port ${new URL(host.url).port} --data-dir ${host.dataDir}`
  fs.writeFileSync(path.join(sshd.dir, "authorized_keys"), `command=${JSON.stringify(forced)} ${key}\n`)
  return { target: `${os.userInfo().username}@127.0.0.1`, port: sshd.port }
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
  let closed = false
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
    closed = true
    for (const w of waiting.values()) w({ _tag: "Failure", cause: [{ _tag: "Die", defect: "closed" }] })
  })
  return {
    opened,
    call: async (tag, payload = null) => {
      await opened
      if (closed) return { error: "closed" }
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

// ---- Agents and boards ----

const AT = "2026-11-12T00:00:00.000Z"

/** A profile named `name` on `host` (settings sync may have brought one there already): its id. */
async function profileNamed(host, name) {
  const find = async () => (await call(host, "profiles.list")).value?.find((p) => p.name === name)
  const made = await call(host, "profiles.create", { profile: { name } })
  if (made.value) return made.value.id
  return (await until(find, (p) => p !== undefined, `${name} on ${host.url}`)).id
}

/** A profile `name` with a project `key` holding one task, `title`, on `host`'s board: the profile's id. */
async function boardWith(host, name, key, title) {
  const profile = await profileNamed(host, name)
  const folder = path.join(host.dataDir, key.toLowerCase())
  fs.mkdirSync(folder, { recursive: true })
  const project = await call(host, "projects.create", { project: { profile_id: profile, name: key.toLowerCase(), key, repo_path: folder } })
  if (!project.value) throw new Error(`projects.create on ${host.url}: ${JSON.stringify(project)}`)
  const task = await call(host, "tasks.create", { task: { project_id: project.value.id, title, use_worktree: false, start: false } })
  if (!task.value) throw new Error(`tasks.create on ${host.url}: ${JSON.stringify(task)}`)
  return profile
}

/** The last event's data of an event stream, or the body as it is for a JSON answer. */
const lastData = (text) => {
  const data = text.split("\n").findLast((l) => l.startsWith("data:") && l.trim() !== "data:")
  return data === undefined ? text : data.slice("data:".length).trim()
}

/**
 * An agent of `profile` on `host`: a run of a thread of its, put into the server's database (as boardTools.test.ts
 * does), and its board tool calls over the run's MCP server: `{ text, error }`.
 */
function agentOn(host, profile, run) {
  const db = new DatabaseSync(path.join(host.dataDir, "board.db"))
  try {
    db.exec("PRAGMA busy_timeout = 5000")
    db.prepare(
      `INSERT INTO tasks (id, profile_id, title, status, task_type, number, running, last_activity_at, created_at, updated_at)
       VALUES (?, ?, 'The caller', 'in_progress', 'scratch', 1, 1, ?, ?, ?)`,
    ).run(`${run}-task`, profile, AT, AT, AT)
    db.prepare("INSERT INTO runs (id, task_id, kind, status, created_at) VALUES (?, ?, 'prompt', 'running', ?)").run(run, `${run}-task`, AT)
  } finally {
    db.close()
  }
  fs.mkdirSync(path.join(host.dataDir, "runs", run), { recursive: true })
  fs.writeFileSync(
    path.join(host.dataDir, "runs", run, "mcp-run.json"),
    '{"cwd":"/tmp","github_account":null,"review":false,"in_process":false,"desktop":false}',
  )
  const authorization = `Bearer ${createHmac("sha256", host.token).update(`mcp:${run}`).digest("hex")}`
  let id = 0
  return async (name, args) => {
    id += 1
    const res = await fetch(`${host.url}/api/mcp/${run}/huntaway`, {
      method: "POST",
      headers: { authorization, accept: "application/json, text/event-stream", "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } }),
    })
    const body = await res.text()
    try {
      const answer = JSON.parse(lastData(body))
      return { text: answer.result?.content?.[0]?.text ?? JSON.stringify(answer), error: answer.result?.isError === true }
    } catch {
      return { text: body, error: true }
    }
  }
}

/** A tool's answer as a step records it: its JSON parsed where it is JSON, and whether it was an error. */
const told = (answer) => {
  try {
    return { error: answer.error, value: JSON.parse(answer.text) }
  } catch {
    return { error: answer.error, text: answer.text }
  }
}

/** `call` on `host` with another bearer token (a paired device's, the hub token). */
const callAs = (host, token, tag, payload = null) => call({ ...host, token }, tag, payload)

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
      .replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g, "<uuid>")
      .replace(/127\.0\.0\.1:\d+/g, "127.0.0.1:<port>")
      .replace(/:\d{4,5}:127\.0\.0\.1:/g, ":<port>:127.0.0.1:")
      .replace(/ssh-ed25519 \S+/g, "ssh-ed25519 <key>")
  }
  const walk = (v, key) => {
    if (["commit", "version", "build_id", "data_dir", "hostname", "home", "agent_clis", "boot_id", "pin", "token"].includes(key)) return "…"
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
  const hub = start(hubKind, ["--fake-ssh"])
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

    // 4. Board tools across hosts.
    const hubProfile = await boardWith(hub, "personal", "HUB", "On the hub")
    const hostProfile = await boardWith(host, "personal", "LAP", "On the host")
    const hubAgent = agentOn(hub, hubProfile, "hub-run")
    record("the hub's agent finds the host's task", told(await hubAgent("get_task", { task_id: "LAP-1" })))
    const listed = told(await hubAgent("list_projects", {}))
    record("the hub's agent lists both boards' projects", { error: listed.error, keys: listed.value?.map?.((p) => p.key) ?? listed })
    const hostAgent = agentOn(host, hostProfile, "host-run")
    // The hub holds `link.upcalls` open on its connection once it is up: a call before that finds no hub at all.
    const off = await until(
      () => hostAgent("get_task", { task_id: "HUB-1" }),
      (a) => a.text.includes("doesn't let this host's agents use its board"),
      "the host's call up refused",
    )
    record("the host's agent refused up until the hub lets it in", told(off))
    await call(hub, "hub.hosts.update", { id: hostInfo.host_id, uplink: true })
    record("the host's agent with the uplink on, not its assistant's profile", told(await hostAgent("get_task", { task_id: "HUB-1" })))
    await call(hub, "profiles.update", { id: hubProfile, patch: { assistant_host: hostInfo.host_id } })
    record("the host's agent with its profile's assistant there", told(await hostAgent("get_task", { task_id: "HUB-1" })))
    record("a thread tool stays on its host", told(await hostAgent("wait", { reason: "r", tasks: ["HUB-1"] })))
    const hubHubToken = (await call(hub, "hub.hosts.join", { url: hub.url })).value.hub_token
    record(
      "a stranger with the hub token, up",
      await callAs(hub, hubHubToken, "tools.call", { profile: "personal", tool: "list_projects", args: {}, call_id: "x", up: true }),
    )
    record(
      "a stranger with the hub token, down",
      await callAs(hub, hubHubToken, "tools.call", { profile: "personal", tool: "list_projects", args: {}, call_id: null, up: false }),
    )
    await call(hub, "profiles.update", { id: hubProfile, patch: { assistant_host: null } })

    // 5. Renaming, the uplink, joining.
    record("update", await call(hub, "hub.hosts.update", { id: hostInfo.host_id, name: "renamed", uplink: true }))
    record("the renamed link", { value: entry(await call(hub, "hub.hosts.list"), hostInfo.host_id) })
    record("join", await call(hub, "hub.hosts.join", { url: `${hub.url}/` }))
    record("update a link it doesn't have", await call(hub, "hub.hosts.update", { id: "f".repeat(64), name: "x" }))
    record("tables, linked", { hub: linkRows(hub), host: linkRows(host) })

    // 6. Paired devices.
    record("pair while the board isn't pairing", await call({ ...hub, token: "" }, "public.pair", { pin: "000000", name: "Phone" }))
    const pairing = await call(hub, "hub.devices.startPairing")
    record("startPairing", pairing)
    const wrongPin = pairing.value.pin === "000000" ? "111111" : "000000"
    record("pair with a wrong PIN", await call({ ...hub, token: "" }, "public.pair", { pin: wrongPin, name: "Phone" }))
    const paired = await call({ ...hub, token: "" }, "public.pair", {
      pin: `${pairing.value.pin.slice(0, 3)} ${pairing.value.pin.slice(3)}`,
      name: "  Pixel 8 ",
    })
    record("pair", paired)
    const phoneToken = paired.value.token
    names.push([paired.value.device.id, "<device-1>"])
    norm = normaliser(names)
    record("the board's devices", await call(hub, "hub.devices.list"))
    record("the phone's hub.hosts.list", { length: (await callAs(hub, phoneToken, "hub.hosts.list")).value?.length })
    record("the phone's hub.devices.list", await callAs(hub, phoneToken, "hub.devices.list"))
    record("the phone's profiles.create", await callAs(hub, phoneToken, "profiles.create", { profile: { name: "Nope" } }))
    record("the phone's hub.devices.startPairing", await callAs(hub, phoneToken, "hub.devices.startPairing"))
    const phoneTicket = await callAs(hub, phoneToken, "hub.hosts.openRelay", { host_id: hostInfo.host_id })
    record("the phone's openRelay to the host", phoneTicket)
    const phoneRelayed = socketClient(`${hub.url.replace(/^http/, "ws")}/api/relay/${phoneTicket.value.ticket}`)
    record("the phone's relayed host.info", { host_id: (await phoneRelayed.call("host.info")).value?.host_id })
    record("the phone's relayed profiles.create", await phoneRelayed.call("profiles.create", { profile: { name: "Nope" } }))
    record("revoke", await call(hub, "hub.devices.revoke", { id: paired.value.device.id }))
    record("the phone's hub.hosts.list once unpaired", await callAs(hub, phoneToken, "hub.hosts.list"))
    const after = await Promise.race([phoneRelayed.call("host.info"), new Promise((r) => setTimeout(() => r({ value: "still answers" }), 10_000))])
    record("the phone's relayed socket once unpaired", { ended: after.value === undefined })
    phoneRelayed.close()
    record("revoke again", await call(hub, "hub.devices.revoke", { id: paired.value.device.id }))
    const second = await call({ ...hub, token: "" }, "public.pair", { pin: (await call(hub, "hub.devices.startPairing")).value.pin, name: "Tablet" })
    record("a device unpairs itself", await callAs(hub, second.value.token, "hub.devices.unpair"))
    record("its token once unpaired", await callAs(hub, second.value.token, "hub.hosts.list"))
    record("a board session can't unpair itself", await call(hub, "hub.devices.unpair"))
    await call(hub, "hub.devices.stopPairing")
    record("the board's devices at the end", await call(hub, "hub.devices.list"))

    // 7. The mesh: the host links a further server, which the hub reaches through it.
    const far = start(hostKind)
    const farInfo = (await call(far, "host.info")).value
    names.push([farInfo.host_id, "<far-id>"], [far.url, "<far-url>"], [far.token, "<far-token>"])
    norm = normaliser(names)
    await call(host, "hub.hosts.add", { url: far.url, token: far.token })
    const meshed = await until(
      () => call(hub, "hub.hosts.list"),
      (l) => entry(l, farInfo.host_id)?.connected,
      "the hub reaching the far host through the host",
    )
    record("the hub's entry for the far host", { value: entry(meshed, farInfo.host_id) })
    const farTicket = await call(hub, "hub.hosts.openRelay", { host_id: farInfo.host_id })
    record("openRelay to the far host", farTicket)
    const toFar = socketClient(`${hub.url.replace(/^http/, "ws")}/api/relay/${farTicket.value.ticket}`)
    record("relayed host.info of the far host", { host_id: (await toFar.call("host.info")).value?.host_id })
    record("relayed profiles.list of the far host", { array: Array.isArray((await toFar.call("profiles.list")).value) })
    toFar.close()
    const farSees = await until(
      () => call(far, "hub.hosts.list"),
      (l) => entry(l, hubInfo.host_id)?.connected,
      "the far host showing the hub",
    )
    record("the far host's entry for the hub", { value: entry(farSees, hubInfo.host_id) })
    stop(far)
    await until(
      () => call(hub, "hub.hosts.list"),
      (l) => entry(l, farInfo.host_id) === undefined,
      "the far host gone from the hub",
    )

    // 8. Forgetting, then linking over SSH.
    record("remove", await call(hub, "hub.hosts.remove", { id: hostInfo.host_id }))
    record("the hub's list once forgotten", await call(hub, "hub.hosts.list"))
    record("openRelay once forgotten", await call(hub, "hub.hosts.openRelay", { host_id: hostInfo.host_id }))
    const sshHost = hostKind === "rs" ? path.join(root, "target/debug/huntaway-rs") : path.join(root, "apps/server/bin/huntaway")
    fs.writeFileSync(
      path.join(hub.dataDir, "fake-ssh/env"),
      `FAKE_SSH_HOST=${sshHost}\nFAKE_SSH_PORT=${new URL(host.url).port}\nFAKE_SSH_DATA_DIR=${host.dataDir}\n`,
    )
    record("addSsh with a target that is an option", await call(hub, "hub.hosts.addSsh", { target: "-oProxyCommand=evil" }))
    record("ssh never ran for it", { ran: fs.existsSync(path.join(hub.dataDir, "fake-ssh/log")) })
    record("sshKey", await call(hub, "hub.hosts.sshKey"))
    const reach = o.realSshd ? await realSsh(hub, host, sshHost) : { target: "me@there", port: 2222 }
    // A real sshd's target and port are read as the stand-in's.
    names.push([`ssh://${reach.target}`, "ssh://me@there"])
    norm = normaliser(names)
    const asStandIn = (args) => args.map((a, i) => (a === reach.target ? "me@there" : args[i - 1] === "-p" ? "2222" : a))
    record("addSsh", await call(hub, "hub.hosts.addSsh", { target: reach.target, ssh_port: reach.port, remote_port: Number(new URL(host.url).port) }))
    const overSsh = await until(
      () => call(hub, "hub.hosts.list"),
      (l) => entry(l, hostInfo.host_id)?.connected,
      "the SSH link connected",
    )
    record("the hub's entry for the SSH link", { value: entry(overSsh, hostInfo.host_id) })
    const sshTicket = await call(hub, "hub.hosts.openRelay", { host_id: hostInfo.host_id })
    const throughSsh = socketClient(`${hub.url.replace(/^http/, "ws")}/api/relay/${sshTicket.value.ticket}`)
    record("relayed host.info through the tunnel", { host_id: (await throughSsh.call("host.info")).value?.host_id })
    throughSsh.close()
    const sshCalls = fs
      .readFileSync(path.join(hub.dataDir, "fake-ssh/log"), "utf8")
      .trim()
      .split("\n")
      .map((l) => asStandIn(JSON.parse(l).map((a) => a.replace(hub.dataDir, "<hub-data>"))))
    record("ssh's arguments", { first: sshCalls[0], tunnel: sshCalls.find((c) => c.includes("-N")) })
    const overSshRows = linkRows(hub)
    for (const row of overSshRows)
      row.ssh = row.ssh
        ?.replace(/"remote_port":\d+/, '"remote_port":<port>')
        .replace(JSON.stringify(reach.target), '"me@there"')
        .replace(`"ssh_port":${reach.port}`, '"ssh_port":2222')
    record("tables, over SSH", { hub: overSshRows })
    record("remove the SSH link", await call(hub, "hub.hosts.remove", { id: hostInfo.host_id }))
    stop(host)

    // 9. A host that dials in.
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

    // Its agent's calls up its own connection, and the hub's down the same link.
    const diallerProfile = await boardWith(dialler, "personal", "DIA", "On the dialler")
    await call(hub, "hub.hosts.update", { id: diallerInfo.host_id, uplink: true })
    await call(hub, "profiles.update", { id: hubProfile, patch: { assistant_host: diallerInfo.host_id } })
    const diallerAgent = agentOn(dialler, diallerProfile, "dialler-run")
    record(
      "the dialler's agent finds the hub's task",
      told(
        await until(
          () => diallerAgent("get_task", { task_id: "HUB-1" }),
          (a) => !a.error,
          "the dialler's call up taken",
        ),
      ),
    )
    const made = told(await diallerAgent("create_task", { project_id: "HUB", title: "From the dialler", start: false }))
    record("the dialler's agent creates a task on the hub", { error: made.error, title: made.value?.title ?? made.text })
    const hubTasks = told(await diallerAgent("list_tasks", { project_id: "HUB" }))
    record("the dialler's agent lists the hub's tasks", { error: hubTasks.error, titles: hubTasks.value?.map?.((task) => task.title)?.toSorted() ?? hubTasks })
    record("the hub's agent finds the dialler's task", told(await hubAgent("get_task", { task_id: "DIA-1" })))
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

if (o.realSshd) {
  sshd = await startSshd()
  console.log(`sshd ${sshd.pid} on 127.0.0.1:${sshd.port} (${sshd.dir})`)
}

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
    // The same values, and their fields in the same order (the wire's bytes, as wire-diff compares them).
    if (b && JSON.stringify(b.answer) === JSON.stringify(s.answer)) continue
    if (b && isDeepStrictEqual(b.answer, s.answer)) {
      differ += 1
      console.log(`\n${name} differs from ts-ts at "${s.step}" only in the order of its fields`)
      if (!o.quiet) console.log(`  ts-ts: ${JSON.stringify(b?.answer)}\n  ${name}: ${JSON.stringify(s.answer)}`)
      continue
    }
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
if (sshd) {
  process.kill(sshd.pid)
  if (!o.keep) fs.rmSync(sshd.dir, { recursive: true, force: true })
}
process.exit(differ === 0 && Object.values(results).every((r) => !r.some((s) => s.step === "FAILED")) ? 0 : 1)
