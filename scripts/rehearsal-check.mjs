#!/usr/bin/env node
// The read-only server on both hosts (HE-141, R9.4): the cases of apps/server/src/ReadOnlyMain.test.ts and
// tests/e2e/rehearsal.test.ts, over the wire, through the launcher. A rehearsal folder (scripts/rehearsal-folder.ts:
// an old board imported with `--rehearsal` by the TypeScript importer) is served by the TypeScript server and, on a copy,
// by the Rust one (HUNTAWAY_IMPL=rust); on each, every read of the contract is called and every change attempted, the
// token checked, `host.info` read; then the repository and the old folder are byte for byte what they were. The two
// hosts' outcomes are compared method by method. A switch's folder (rehearsal: false) whose old database a process has
// open is refused by both.
//
//   node scripts/rehearsal-check.mjs [--show]   # exit 1 on a failed check or an outcome that differs
import { spawn, spawnSync, execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { cpSync, mkdtempSync, mkdirSync, readdirSync, readFileSync, readlinkSync, lstatSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { createInterface } from "node:readline"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..")
const launcher = join(root, "apps/server/bin/huntaway")
const show = process.argv.includes("--show")
const sandbox = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "rehearsal-check-"))
const home = join(sandbox, "home")
mkdirSync(home, { recursive: true })

execFileSync("cargo", ["build", "-q", "-p", "huntaway-server"], { cwd: `${root}/rust`, stdio: "inherit" })

/** A folder made by rehearsal-folder.ts, kept until `done()`. */
const makeFolder = (args) =>
  new Promise((resolve, reject) => {
    const child = spawn("node", [join(root, "scripts/rehearsal-folder.ts"), ...args], { cwd: root, stdio: ["pipe", "pipe", "inherit"] })
    const lines = createInterface({ input: child.stdout })
    lines.on("line", (line) => {
      if (!line.startsWith("{")) return
      const folder = JSON.parse(line)
      resolve({ folder, done: () => new Promise((r) => (child.on("exit", r), child.stdin.end())) })
    })
    child.on("exit", (code) => reject(new Error(`rehearsal-folder.ts exited with ${code}`)))
  })

/** Every entry under `dir`, with each file's sha256 and mode. */
const snapshot = (dir) => {
  const out = []
  const walk = (d, rel) => {
    for (const name of readdirSync(d).toSorted()) {
      const p = join(d, name)
      const r = rel === "" ? name : `${rel}/${name}`
      const st = lstatSync(p)
      if (st.isSymbolicLink()) out.push(`${r} -> ${readlinkSync(p)}`)
      else if (st.isDirectory()) {
        out.push(`${r}/ ${st.mode.toString(8)}`)
        walk(p, r)
      } else out.push(`${r} ${st.mode.toString(8)} ${createHash("sha256").update(readFileSync(p)).digest("hex")}`)
    }
  }
  walk(dir, "")
  return out
}

const env = (impl) => {
  const e = {}
  for (const [k, v] of Object.entries(process.env)) if (!k.startsWith("HUNTAWAY_")) e[k] = v
  return {
    ...e,
    HOME: home,
    XDG_DATA_HOME: join(home, ".local/share"),
    XDG_CONFIG_HOME: join(home, ".config"),
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_NOSYSTEM: "1",
    ...(impl === "rust" ? { HUNTAWAY_IMPL: "rust" } : {}),
  }
}

/** `bin/huntaway serve` on `dataDir` with no `--host`: its port, its log so far, and a stop. */
const serve = (impl, dataDir) =>
  new Promise((resolve, reject) => {
    const child = spawn(launcher, ["serve", "--port", "0", "--no-agents", "--data-dir", dataDir], { env: env(impl), stdio: ["ignore", "pipe", "pipe"] })
    let log = ""
    child.stderr.on("data", (d) => (log += d))
    const lines = createInterface({ input: child.stdout })
    lines.on("line", (line) => {
      if (!line.startsWith("HUNTAWAY_READY ")) return
      const ready = JSON.parse(line.slice("HUNTAWAY_READY ".length))
      resolve({ port: ready.port, token: ready.token, log: () => log, stop: () => new Promise((r) => (child.on("exit", r), child.kill("SIGTERM"))) })
    })
    child.on("exit", (code) => reject(new Error(`${impl} exited with ${code}:\n${log}`)))
  })

/** One request over HTTP: `ok`, the failure's tag, or the defect; a stream's first chunk is `ok`. */
const call = async (port, tag, payload, token) => {
  const controller = new AbortController()
  const headers = token === null ? [] : [["authorization", `Bearer ${token}`]]
  const body = `${JSON.stringify({ _tag: "Request", id: "1", tag, payload: payload ?? null, headers })}\n`
  try {
    const res = await fetch(`http://127.0.0.1:${port}/api/rpc`, {
      method: "POST",
      body,
      headers: { "content-type": "application/ndjson" },
      signal: controller.signal,
    })
    const reader = res.body.getReader()
    let text = ""
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      text += new TextDecoder().decode(value)
      for (const line of text.split("\n").slice(0, -1)) {
        const m = JSON.parse(line)
        if (m._tag === "Chunk") return { outcome: "ok", value: m.values[0] }
        if (m._tag === "Defect") return { outcome: `defect: ${JSON.stringify(m.defect)}` }
        if (m._tag === "Exit") {
          if (m.exit._tag === "Success") return { outcome: "ok", value: m.exit.value }
          const fail = m.exit.cause.find((c) => c._tag === "Fail")
          if (fail !== undefined) return { outcome: fail.error._tag, error: fail.error }
          const die = m.exit.cause.find((c) => c._tag === "Die")
          return { outcome: `defect: ${JSON.stringify(die?.defect ?? m.exit.cause)}` }
        }
      }
    }
    return { outcome: "no exit" }
  } finally {
    controller.abort()
  }
}

/** What the reads are called with (ReadOnlyMain.test.ts's `readPayloads`). */
const readPayloads = (f) => {
  const profile = f.profile
  const day = { profile_id: profile, from: "2026-11-01T00:00:00Z", to: "2026-11-30T00:00:00Z" }
  return {
    "host.usage": { refresh: true },
    "board.watch": {},
    "board.previewStatus": { url: "https://example.com/preview" },
    "configs.models": { id: "none" },
    "projects.list": { profile_id: profile },
    "projects.get": { id: f.project },
    "projects.systemPrompt": { id: f.project, options: {} },
    "projects.branches": { id: f.project },
    "tasks.list": { filter: { _tag: "ByProject", project_id: f.project } },
    "tasks.get": { id: f.task },
    "tasks.context": { id: f.task },
    "tasks.unmerged": { id: f.task },
    "tasks.skills": { id: f.task },
    "tasks.fanout": { id: f.task },
    "tasks.document": { id: f.task },
    "pens.list": { profile_id: profile },
    "attachments.get": { id: "none", name: "none.txt" },
    "approvalRules.get": { profile_id: profile },
    "approvalRules.log": { profile_id: profile },
    "threads.watch": { task_id: f.task, limit: 50 },
    "threads.page": { task_id: f.task, before: 10, limit: 50 },
    "permissions.pending": {},
    "checkpoints.turns": { task_id: f.task },
    "checkpoints.turnDiff": { task_id: f.task, from: 0, to: 1 },
    "git.taskDiff": { id: f.task },
    "git.mergeWork": { id: f.task },
    "git.status": { id: f.task },
    "git.diff": { id: f.task, path: "notes.txt", untracked: true },
    "git.show": { id: f.task, rev: f.head },
    "git.files": { id: f.task },
    "git.readFile": { id: f.task, path: "notes.txt" },
    "git.symbol": { id: f.task, name: "notes" },
    "profiles.asanaTasks": { profile_id: profile, q: "x" },
    "profiles.githubRepos": {},
    "agentTools.project": { project_id: f.project },
    "automations.list": { project_id: f.project },
    "automations.get": { id: "none" },
    "automations.runs": { id: "none" },
    "assistant.get": { profile_id: profile },
    "assistant.memory": { profile_id: profile },
    "assistant.memoryFile": { profile_id: profile, path: "MEMORY.md" },
    "assistant.memoryHistory": { profile_id: profile },
    "assistant.memoryDiff": { profile_id: profile, rev: "HEAD" },
    "assistant.google": { profile_id: profile, check: true },
    "workflows.list": { project_id: f.project },
    "workflows.get": { id: "none" },
    "workflows.runsOfTask": { task_id: f.task },
    "learning.subjects": { project_id: f.project },
    "images.list": { project_id: f.project },
    "images.ofTask": { task_id: f.task },
    "learning.subject": { id: "none" },
    "learning.guide": { id: "none" },
    "learning.file": { id: "none", file: { root: "repo", path: "README.md" } },
    "analytics.report": day,
    "analytics.contextStats": day,
    "analytics.tokenStats": day,
    "analytics.diskUsage": { profile_id: profile },
    "hub.hosts.openRelay": { host_id: "elsewhere" },
  }
}

/** The contract's methods: tag and scope (`huntaway-rs methods`). */
const methods = execFileSync(join(root, "target/debug/huntaway-rs"), ["methods"], { encoding: "utf8" })
  .trim()
  .split("\n")
  .map((l) => {
    const [tag, scope] = l.split("\t")
    return { tag, scope }
  })

let failed = 0
/** A change refused before it acted: by `Auth`, or as its payload was decoded before `Auth`, or as unknown. */
const refusedBefore = (o) => o === "Forbidden" || o === 'defect: "Expected object"' || o.startsWith('defect: "Unknown request tag')
const check = (ok, what) => {
  if (!ok) failed++
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`)
}

const { folder, done } = await makeFolder([])
const before = { repo: snapshot(folder.repo), old: snapshot(folder.oldDir) }
const payloads = readPayloads(folder)
const results = {}
try {
  for (const impl of ["ts", "rust"]) {
    const copy = join(sandbox, `data-${impl}`)
    cpSync(folder.dataDir, copy, { recursive: true })
    const server = await serve(impl, copy)
    try {
      check(server.token === null || server.token === folder.token, `${impl}: the ready line's token is the rehearsal's`)
      check(server.log().includes(`listening on http://127.0.0.1:${server.port}`), `${impl}: listens on 127.0.0.1 with no --host`)
      const out = {}
      for (const m of methods) {
        const read = m.scope === "read" || m.scope === "public"
        out[m.tag] = await call(server.port, m.tag, read ? payloads[m.tag] : undefined, folder.token)
      }
      out["anonymous host.info"] = await call(server.port, "host.info", undefined, null)
      out["wrong token tasks.get"] = await call(server.port, "tasks.get", { id: folder.task }, "not-the-token")
      results[impl] = out
      const info = out["host.info"].value
      check(
        JSON.stringify([info?.read_only, info?.rehearsal, info?.agents, info?.capabilities]) ===
          JSON.stringify([true, { from: folder.oldDir, imported_at: folder.record.at }, false, ["read_only"]]),
        `${impl}: host.info says read-only, the rehearsal and no agents`,
      )
      const refusedReads = methods.filter(
        (m) =>
          m.scope === "read" &&
          /RefusedOnReadOnly|^Forbidden$|^Unauthorized$/.test(out[m.tag].outcome) &&
          !/^(desktop|terminal|spaces|telemetry|settingsSync|link|tools|configArchives|admin)\./.test(m.tag),
      )
      check(
        refusedReads.length === 0,
        `${impl}: no read of a group with reads is refused (${refusedReads.map((m) => `${m.tag}: ${out[m.tag].outcome}`).join(", ")})`,
      )
      const changes = methods.filter((m) => m.scope !== "read" && m.scope !== "public")
      // Over the wire a change goes with no payload, so most are refused as the payload is decoded, before `Auth`
      // (ReadOnlyMain.test.ts runs the server without serialization to reach `Auth`); those that take none, by `Auth`.
      const notForbidden = changes.filter((m) => !refusedBefore(out[m.tag].outcome))
      check(
        changes.length > 100 && notForbidden.length === 0,
        `${impl}: all ${changes.length} changes are refused, ${changes.filter((m) => out[m.tag].outcome === "Forbidden").length} by Auth (${notForbidden.map((m) => `${m.tag}: ${out[m.tag].outcome}`).join(", ")})`,
      )
      check(
        out["anonymous host.info"].outcome === "Unauthorized" && out["wrong token tasks.get"].outcome === "Unauthorized",
        `${impl}: no token or a wrong one is Unauthorized`,
      )
      check(out["public.openToken"].outcome === "NotFound", `${impl}: the open token is never given`)
      const statusFiles = out["git.status"].value?.files?.map((f) => f.path)
      check(
        JSON.stringify(statusFiles) === JSON.stringify(["notes.txt"]),
        `${impl}: git.status reads the old folder's worktree (${JSON.stringify(statusFiles ?? out["git.status"].outcome)})`,
      )
    } finally {
      await server.stop()
    }
    check(JSON.stringify(snapshot(folder.repo)) === JSON.stringify(before.repo), `${impl}: the repository is as it was`)
    check(JSON.stringify(snapshot(folder.oldDir)) === JSON.stringify(before.old), `${impl}: the old folder is as it was`)
  }
  // The outcomes, method by method.
  let same = 0
  const differ = []
  for (const key of Object.keys(results.ts)) {
    const a = results.ts[key].outcome
    const b = results.rust[key].outcome
    if (a === b) same++
    else differ.push(`${key}: ts ${a}, rust ${b}`)
  }
  for (const d of differ) console.log(`  differs  ${d}`)
  console.log(`outcomes: ${same} the same, ${differ.length} differ`)
  if (show) for (const key of Object.keys(results.ts)) console.log(`  ${key}: ${results.ts[key].outcome}`)
} finally {
  await done()
}

// A switch's folder, with the old server (as far as the guard can tell) holding its database open: neither starts.
{
  const { folder: sw, done: swDone } = await makeFolder(["--switch"])
  const holder = spawn("sh", ["-c", 'exec 3<"$1"; echo open; exec sleep 600', "sh", `${sw.oldDir}/huntaway-2.db`], { stdio: ["ignore", "pipe", "ignore"] })
  await new Promise((r) => holder.stdout.once("data", r))
  try {
    for (const impl of ["ts", "rust"]) {
      const r = spawnSync(launcher, ["serve", "--port", "0", "--host", "127.0.0.1", "--no-agents", "--data-dir", sw.dataDir], {
        env: env(impl),
        encoding: "utf8",
        timeout: 30_000,
      })
      check(
        r.status === 1 && !r.stdout.includes("HUNTAWAY_READY") && r.stderr.includes(`process ${holder.pid}`) && r.stderr.includes("stop the old server"),
        `${impl}: a switch's server refuses while the old database is open (${r.status}: ${r.stderr.trim().split("\n").at(-1)})`,
      )
    }
  } finally {
    holder.kill("SIGKILL")
    await swDone()
  }
}
rmSync(sandbox, { recursive: true, force: true })
console.log(failed === 0 ? "\nall checks passed" : `\n${failed} checks failed`)
process.exit(failed === 0 ? 0 : 1)
