import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { afterAll, beforeAll } from "vite-plus/test"
import { launch, open } from "../../../../scripts/ui-check.mjs"

const script = fileURLToPath(new URL("../../../../scripts/test-server.sh", import.meta.url))

export class RpcError extends Error {
  constructor(method, error) {
    super(`${method}: ${error?._tag ?? "error"}${error?.message ? `: ${error.message}` : ""}`)
    this.tag = error?._tag
    this.error = error
  }
}

let requestId = 0

export function startServer(...args) {
  if (!args.includes("--fake-claude") && !args.includes("--no-agents")) args = [...args, "--no-agents"]
  const out = execFileSync(script, ["start", ...args], {
    encoding: "utf8",
    env: { ...process.env, HUNTAWAY_TEST_OPEN_TOKEN: "0" },
  })
  const vars = Object.fromEntries([...out.matchAll(/^(?:export )?(HUNTAWAY_TEST_\w+)=(.*)$/gm)].map((m) => [m[1], m[2]]))
  const url = vars.HUNTAWAY_TEST_URL
  const token = vars.HUNTAWAY_TEST_TOKEN
  const rpc = async (method, payload = null) => {
    const id = String(++requestId)
    const res = await fetch(`${url}/api/rpc`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}`, "content-type": "application/ndjson", connection: "close" },
      body: `${JSON.stringify({ _tag: "Request", id, tag: method, payload, headers: [] })}\n`,
    })
    const text = await res.text()
    if (!res.ok) throw new Error(`${method}: HTTP ${res.status} ${text}`)
    const exit = text
      .split("\n")
      .filter(Boolean)
      .map((l) => JSON.parse(l))
      .find((m) => m._tag === "Exit" && m.requestId === id)?.exit
    if (!exit) throw new Error(`${method}: no answer in ${text}`)
    if (exit._tag === "Success") return exit.value
    const fail = exit.cause?.find((c) => c._tag === "Fail")
    if (fail) throw new RpcError(method, fail.error)
    throw new Error(`${method}: ${JSON.stringify(exit.cause)}`)
  }
  const stop = () => execFileSync(script, ["stop", vars.HUNTAWAY_TEST_DATA_DIR], { stdio: ["ignore", "ignore", "pipe"] })
  const kill = () => process.kill(Number(readFileSync(join(vars.HUNTAWAY_TEST_DATA_DIR, "server.pid"), "utf8").trim()))
  const restart = () => execFileSync(script, ["restart", vars.HUNTAWAY_TEST_DATA_DIR], { stdio: ["ignore", "ignore", "pipe"] })
  return { url, token, dataDir: vars.HUNTAWAY_TEST_DATA_DIR, rpc, stop, kill, restart }
}

export const git = (dir, ...args) => execFileSync("git", ["-C", dir, ...args], { encoding: "utf8" })
export const gitCommit = (dir, msg, extra = []) => git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", ...extra, "-m", msg)

export function gitRepo(dir) {
  mkdirSync(dir, { recursive: true })
  execFileSync("git", ["init", "-q", dir])
  gitCommit(dir, "first", ["--allow-empty"])
  return dir
}

export const repoDir = (server, name) => gitRepo(mkdtempSync(join(server.dataDir, `repo-${name}-`)))
export const makeProfile = (server, name = "Default") => server.rpc("profiles.create", { profile: { name } })
export const makeProject = (server, profile, name, key) =>
  server.rpc("projects.create", { project: { profile_id: profile.id, name, repo_path: repoDir(server, name.toLowerCase()), ...(key ? { key } : {}) } })
export const makeTask = (server, project, fields) => server.rpc("tasks.create", { task: { project_id: project.id, ...fields } })
export const updateTask = (server, task, patch) => server.rpc("tasks.update", { id: task.id, patch })
export const tasksOf = (server, project) => server.rpc("tasks.list", { filter: { _tag: "ByProject", project_id: project.id } })
export const tasksByTitle = async (server, project) => Object.fromEntries((await tasksOf(server, project)).map((t) => [t.title, t]))

export async function seedBoard(server, tasks = []) {
  const profile = await makeProfile(server, "Default")
  const project = await makeProject(server, profile, "Demo", "DEM")
  const made = []
  for (const t of tasks) made.push(await makeTask(server, project, t))
  return { profile, project, tasks: made }
}

export async function seedAgentBoard(server) {
  const dir = join(server.dataDir, "claude-config")
  mkdirSync(dir, { recursive: true })
  const config = await server.rpc("configs.create", { config: { name: "test", config_dir: dir } })
  const profile = await server.rpc("profiles.create", { profile: { name: "Default", claude_config_ids: [config.id] } })
  const project = await makeProject(server, profile, "Demo", "DEM")
  return { config, profile, project }
}

export const DEMO_TASKS = [
  { title: "An idea for later", status: "backlog" },
  { title: "Try dragging this card to another column", status: "todo" },
  { title: "Edit this task's title and description", status: "todo" },
  { title: "Something being worked on", status: "in_progress" },
  { title: "A task waiting on an answer", status: "needs_attention" },
  { title: "Finished work to look over", status: "in_review" },
  { title: "Plan a dark mode for the demo site", status: "in_review", labels: ["plan"] },
  { title: "Merged and closed", status: "done" },
]

let failures = 0
const browsers = new Map()
const sharedBrowser = async (full = false) => {
  if (!(await browsers.get(full))?.isConnected()) browsers.set(full, launch(undefined, { shell: !full }))
  return browsers.get(full)
}
afterAll(async () => {
  for (const b of browsers.values()) await (await b)?.close()
})

function noMotion() {
  if (window !== window.top) return
  addEventListener("DOMContentLoaded", () => {
    const style = document.createElement("style")
    style.textContent =
      "*, *::before, *::after { animation-duration: 0s !important; animation-delay: 0s !important; transition-duration: 0s !important; transition-delay: 0s !important; }"
    document.head.append(style)
  })
}

export async function withBrowser(server, optsOrFn, maybeFn) {
  const [opts, fn] = typeof optsOrFn === "function" ? [{}, optsOrFn] : [optsOrFn, maybeFn]
  const { fullBrowser = false, ...rest } = opts
  const ui = await open({ url: server.url, token: server.token, log: () => {}, ...rest, browser: rest.browser ?? (await sharedBrowser(fullBrowser)) })
  await ui.context.addInitScript(noMotion)
  try {
    await fn(ui)
  } catch (e) {
    if (ui.errors.length) e.message += `\npage or console errors:\n${ui.errors.join("\n")}`
    const shot = join(tmpdir(), `ui-check-${process.pid}-${++failures}-failed.png`)
    if (
      await ui.page.screenshot({ path: shot }).then(
        () => true,
        () => false,
      )
    )
      e.message += `\nthe page at the time: ${shot} (${ui.page.url()})`
    throw e
  } finally {
    await ui.close()
  }
  if (ui.errors.length) throw new Error(`page or console errors:\n${ui.errors.join("\n")}`)
}

export async function eventually(check, ms = 5000) {
  for (const end = Date.now() + ms; ; await new Promise((r) => setTimeout(r, 25))) {
    try {
      return await check()
    } catch (e) {
      if (Date.now() > end) throw e
    }
  }
}

export async function linkHost(hub, remote, name, timeoutMs = 20000) {
  const { id } = await hub.rpc("hub.hosts.add", { url: remote.url, token: remote.token })
  if (name) await hub.rpc("hub.hosts.update", { id, name })
  await eventually(async () => assert.ok((await hub.rpc("hub.hosts.list")).some((h) => h.id === id && h.connected)), timeoutMs)
  return id
}

export function withBoard({ args = [], tasks = [], seed = "board", setup } = {}) {
  const ctx = {
    rpc: (method, payload = null) => ctx.server.rpc(method, payload),
    open: (optsOrFn, maybeFn) => withBrowser(ctx.server, optsOrFn, maybeFn),
    task: (fields, project = ctx.project) => makeTask(ctx.server, project, fields),
    projectOf: (name, key, profile = ctx.profile) => makeProject(ctx.server, profile, name, key),
    tasksOf: (project = ctx.project) => tasksOf(ctx.server, project),
    byTitle: (project = ctx.project) => tasksByTitle(ctx.server, project),
    workflows: (project = ctx.project) => ctx.server.rpc("workflows.list", { project_id: project.id }),
  }
  beforeAll(async () => {
    const serverArgs = seed === "demo" && !args.includes("--demo") ? ["--demo", ...args] : args
    ctx.server = startServer(...serverArgs)
    if (seed === "board") Object.assign(ctx, await seedBoard(ctx.server, tasks))
    else if (seed === "agent") Object.assign(ctx, await seedAgentBoard(ctx.server))
    else if (seed === "demo") {
      const [profile] = await ctx.server.rpc("profiles.list")
      const [project] = await ctx.server.rpc("projects.list", { profile_id: profile.id })
      ctx.profile = profile
      ctx.project = project
      ctx.tasks = await tasksByTitle(ctx.server, project)
    }
    if (setup) await setup(ctx)
  })
  afterAll(() => {
    ctx.server?.stop()
  })
  return ctx
}

export function withHubAndHost({ hubArgs = [], hostArgs = hubArgs, name, link = true, setup } = {}) {
  const ctx = {
    open: (optsOrFn, maybeFn) => withBrowser(ctx.hub, optsOrFn, maybeFn),
  }
  beforeAll(async () => {
    ctx.hub = startServer(...hubArgs)
    ctx.host = startServer(...hostArgs)
    if (link) ctx.hostId = await linkHost(ctx.hub, ctx.host, name)
    if (setup) await setup(ctx)
  })
  afterAll(() => {
    ctx.hub?.stop()
    ctx.host?.stop()
  })
  return ctx
}

export { replies, sampleThread, seedThread } from "./threads.mjs"

export const success = (value) => ({ _tag: "Success", value })
export const failure = (error) => ({ _tag: "Failure", cause: [{ _tag: "Fail", error }] })

export async function routeRpc(page, handle = () => undefined) {
  const calls = []
  await page.routeWebSocket(/\/api\/rpc$/, (ws) => {
    const server = ws.connectToServer()
    ws.onMessage((message) => {
      for (const line of String(message).split("\n").filter(Boolean)) {
        const request = JSON.parse(line)
        if (request._tag !== "Request") {
          server.send(`${line}\n`)
          continue
        }
        calls.push({ tag: request.tag, payload: request.payload })
        void Promise.resolve(handle(request)).then((exit) => {
          if (exit === undefined) server.send(`${line}\n`)
          else ws.send(`${JSON.stringify({ _tag: "Exit", requestId: request.id, exit })}\n`)
        })
      }
    })
  })
  return calls
}

export function gate() {
  const waiting = []
  return {
    held: () => waiting.length,
    hold: () => new Promise((resolve) => waiting.push(resolve)),
    release: (answer) => waiting.shift()?.(answer),
  }
}

export async function pick(combobox, choice) {
  await combobox.click()
  const list = combobox.page().locator(`[role=listbox][id="${await combobox.getAttribute("aria-controls")}"]`)
  const option =
    typeof choice === "string"
      ? list.locator(`[role=option][data-value="${choice}"]`)
      : "label" in choice
        ? list.getByRole("option", { name: choice.label, exact: true })
        : list.getByRole("option").nth(choice.index)
  await option.click()
}

export const pickedValue = (combobox) => combobox.getAttribute("data-value")
export const threadScroller = (page) => page.locator("[data-thread] [data-autoscroll]").first()
export const column = (page, label) => page.locator("section", { has: page.locator(`span:text-is("${label}")`) })
export const titles = (page, label) => column(page, label).locator("[data-task] > div:nth-child(2)").allTextContents()
