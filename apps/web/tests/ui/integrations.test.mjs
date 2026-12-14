import assert from "node:assert/strict"
import { execFileSync, spawn } from "node:child_process"
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { createServer as createHttpServer } from "node:http"
import { createServer as createNetServer } from "node:net"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import {
  DEMO_TASKS,
  eventually,
  failure,
  gate,
  git,
  gitRepo,
  makeProfile,
  routeRpc,
  seedBoard,
  startServer,
  success,
  withBoard,
  withBrowser,
} from "./harness.mjs"

const baseRepo = { description: null, private: false, fork: false, archived: false, pushed_at: "2026-10-01T00:00:00Z" }
const ghRepo = (full_name, extra) => ({ ...baseRepo, full_name, name: full_name.split("/")[1], url: `https://github.com/${full_name}`, ...extra })
const COLOURS = new RegExp(`${String.fromCharCode(27)}\\[[0-9;]*m`, "g")
const appDir = fileURLToPath(new URL("../..", import.meta.url))
const openAddModal = (tab, wait) => ["click [title='Add project']", ...(wait ? [`wait ${wait}`] : []), `click role=radio[name=/${tab}/]`]
const cloneAndAdd = ["click role=button[name='Clone and add project']", "gone [data-modal]"]
const BROWSER_BTN = `[title="The task's browser, beside the thread"]`
const DESKTOP_BTN = `[title="What the agent sees on the host's desktop"]`
const throwLater = (msg) =>
  setTimeout(() => {
    throw new Error(msg)
  })

async function startDevServer(api) {
  const port = await new Promise((resolve) => {
    const probe = createNetServer().listen(0, "127.0.0.1", () => {
      const { port: p } = probe.address()
      probe.close(() => resolve(p))
    })
  })
  const vite = spawn(join(appDir, "node_modules/.bin/vp"), ["dev", "--host", "127.0.0.1", "--port", String(port), "--strictPort"], {
    cwd: appDir,
    env: { ...process.env, HUNTAWAY_SERVER: api.url },
    stdio: ["ignore", "pipe", "pipe"],
  })
  let log = ""
  await new Promise((resolve, reject) => {
    const done = (err) => (clearTimeout(timer), err ? reject(err) : resolve())
    const timer = setTimeout(() => (vite.kill(), done(new Error(`vite didn't start:\n${log}`))), 30000)
    const read = (d) => {
      log += d
      if (log.replace(COLOURS, "").includes(`127.0.0.1:${port}`)) done()
    }
    vite.stdout.on("data", read)
    vite.stderr.on("data", read)
    vite.on("exit", (code) => done(new Error(`vite exited with ${code}:\n${log}`)))
    vite.on("error", done)
  })
  return { url: `http://127.0.0.1:${port}`, stop: () => vite.kill() }
}

const asanaTask = (gid, name, completed = false, notes = `Steps for ${name}.`) => ({
  gid,
  name,
  completed,
  notes,
  permalink_url: `https://app.asana.com/0/1/${gid}`,
  assignee: { name: "Ivy" },
  projects: [{ name: "Web" }],
  workspace: { name: "Acme" },
})
const desktopApp = () => {
  window.huntawayDesktop = {
    browserPane: true,
    paneDebugger: {
      attach: () => Promise.resolve({ error: "not in this check" }),
      send: () => Promise.resolve({ error: "not in this check" }),
      detach: () => undefined,
      onEvent: () => () => undefined,
      onDetached: () => () => undefined,
    },
  }
}

describe("github clone", () => {
  let server, profile, clones, sources
  beforeAll(async () => {
    sources = realpathSync(mkdtempSync(join(tmpdir(), "ia-sources-")))
    const fresh = gitRepo(join(sources, "fresh"))
    const seed = join(sources, "github.json")
    writeFileSync(
      seed,
      JSON.stringify({
        accounts: [{ host: "github.com", login: "me", token: "tok-me", active: true }],
        repos: { "me/fresh": { source: fresh, description: "Cloned for real", pushed_at: "2026-10-02T00:00:00Z" } },
      }),
    )
    process.env["HUNTAWAY_FAKE_GH_SEED"] = seed
    server = startServer("--fake-gh")
    profile = await makeProfile(server, "Default")
    clones = realpathSync(mkdtempSync(join(tmpdir(), "ia-clones-")))
    for (const name of ["r", "slow", "dev"]) {
      const dir = join(clones, name)
      mkdirSync(dir)
      execFileSync("git", ["init", "-q", dir])
      git(dir, "remote", "add", "origin", `git@github.com:o/${name}.git`)
    }
    mkdirSync(join(clones, "taken"))
    writeFileSync(join(clones, "taken", "notes.txt"), "mine")
    await server.rpc("profiles.update", { id: profile.id, patch: { clone_dir: clones } })
  })
  afterAll(() => {
    delete process.env["HUNTAWAY_FAKE_GH_SEED"]
    server?.stop()
    for (const dir of [clones, sources]) if (dir) rmSync(dir, { recursive: true, force: true })
  })
  const projects = () => server.rpc("projects.list", { profile_id: profile.id })

  test("adds a project from GitHub into the profile's clone folder", async () => {
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      const searches = []
      const cloning = gate()
      let holdClones = false
      await routeRpc(page, (r) => {
        if (r.tag === "projects.clone" && holdClones) return cloning.hold()
        if (r.tag !== "profiles.githubRepos") return undefined
        const q = r.payload?.q
        if (q) searches.push(q)
        const repos = q
          ? [ghRepo("acme/search-hit"), ghRepo("o/r")]
          : [ghRepo("o/r", { private: true, description: "The one" }), ghRepo("me/taken"), ghRepo("me/website"), ghRepo("o/slow")]
        return success({ account: "me", repos, error: null })
      })
      await ui.run(["goto /", ...openAddModal("GitHub", "Repository folder"), "wait me/website"])
      assert.match(await page.locator("[data-modal]").innerText(), /As me \(gh's active account\)/)
      await ui.run(["type o/r", "gone me/website", "wait acme/search-hit"])
      assert.deepEqual(await page.locator("[role=option]").evaluateAll((els) => els.map((e) => e.dataset.repo)), ["o/r", "acme/search-hit"])
      assert.deepEqual(searches, ["o/r"], "one search once typing stops")
      await ui.run(["press Control+a", "type https://github.com/someone/else/tree/main", "wait Clone someone/else"])
      await ui.run(["press Control+a", "type taken", "click [data-repo='me/taken']", "wait Clone me/taken into"])
      assert.equal(await page.locator("[data-modal] input.font-mono").inputValue(), `${clones}/taken`)
      await ui.run(["click role=button[name='Clone and add project']", "wait already exists", "click [placeholder='Search, or OWNER/REPO']"])
      await ui.run(["press Control+a", "type o/r", "click [data-repo='o/r']"])
      assert.equal(await page.locator("[data-modal] input.font-mono").inputValue(), `${clones}/r`)
      await ui.run(cloneAndAdd)
      const added = (await projects()).find((p) => p.name === "r")
      assert.equal(added?.repo_path, `${clones}/r`)
      await ui.run([`assert location.pathname === '/p/${added.id}'`, `wait css=aside >> role=button[name=/${added.key} r/]`])
      await ui.run(["click [title='Add project']", "wait me/website"])
      await ui.run(["assert document.querySelector('[role=radio][aria-checked=true]').textContent.includes('GitHub')"])
      holdClones = true
      await ui.run(["click [data-repo='o/slow']", "click role=button[name='Clone and add project']", "wait Cloning…", "press Escape", "gone [data-modal]"])
      cloning.release(undefined)
      await ui.run(["wait css=aside >> text=slow", `assert location.pathname === '/p/${added.id}'`])
    })
  })

  test("lists and clones a repository through gh", async () => {
    await withBrowser(server, {}, async (ui) => {
      await ui.run(["goto /", ...openAddModal("GitHub"), "wait Cloned for real", "click [data-repo='me/fresh']", ...cloneAndAdd])
      const added = (await projects()).find((p) => p.name === "fresh")
      assert.equal(added?.repo_path, `${clones}/fresh`)
      assert.equal(git(added.repo_path, "remote", "get-url", "origin").trim(), "https://github.com/me/fresh.git")
      await ui.run([`assert location.pathname === '/p/${added.id}'`])
    })
  })

  test("adds a project from GitHub with the dev server's StrictMode", async () => {
    const dev = await startDevServer(server)
    try {
      await withBrowser({ ...server, url: dev.url }, { timeout: 20000 }, async (ui) => {
        await routeRpc(ui.page, (r) => (r.tag === "profiles.githubRepos" ? success({ account: "me", repos: [ghRepo("o/dev")], error: null }) : undefined))
        await ui.run(["goto /", ...openAddModal("GitHub"), "click [data-repo='o/dev']", ...cloneAndAdd])
        const added = (await projects()).find((p) => p.name === "dev")
        await ui.run([`assert location.pathname === '/p/${added.id}'`])
      })
    } finally {
      dev.stop()
    }
  })
})

describe("github create", () => {
  const ctx = withBoard({
    args: ["--fake-gh"],
    seed: "none",
    setup: async (c) => {
      c.profile = await makeProfile(c.server, "Default")
      c.folders = realpathSync(mkdtempSync(join(tmpdir(), "ia-create-")))
    },
  })
  afterAll(() => {
    if (ctx.folders) rmSync(ctx.folders, { recursive: true, force: true })
  })

  test("creates a GitHub repository, private or public, when adding a folder", async () => {
    const projects = () => ctx.rpc("projects.list", { profile_id: ctx.profile.id })
    await ctx.open(async (ui) => {
      const { page } = ui
      const requests = []
      let [fail, pushError] = [true, null]
      await routeRpc(page, async (r) => {
        if (r.tag !== "projects.createOnGithub") return undefined
        const body = r.payload.project
        requests.push(Object.fromEntries(Object.entries(body).filter(([, v]) => v !== null)))
        if (fail) return failure({ _tag: "External", service: "GitHub", reason: "Name already exists on this account" })
        const project = await ctx.rpc("projects.create", { project: { profile_id: ctx.profile.id, name: body.name, repo_path: body.repo_path } })
        return success({ project, github: { full_name: pushError ? "acme/pushy" : "me/x", pushed: !pushError, push_error: pushError } })
      })
      await ui.run(["goto /", ...openAddModal("Folder", "Repository folder")])
      const addCount = await page.locator("[data-modal]").getByRole("button", { name: "Add project", exact: true }).count()
      assert.deepEqual([await page.getByText("Repository name").count(), addCount], [0, 1])
      await ui.run(["click role=checkbox[name=/Create a GitHub repository/]", "wait Repository name"])
      assert.equal(await page.getByRole("radio", { name: "Private" }).getAttribute("aria-checked"), "true")
      const folderInput = page.locator("[data-modal] input[type=text], [data-modal] input:not([type])").first()
      await folderInput.fill(`${ctx.folders}/mine`)
      assert.equal(await page.getByPlaceholder("mine").count(), 2, "the repository's and the project's names")
      await ui.run(["click role=button[name='Create private repository and add project']", "wait Name already exists"])
      assert.deepEqual(requests, [{ profile_id: ctx.profile.id, repo_path: `${ctx.folders}/mine`, visibility: "private", name: "" }])
      await ui.run(["click role=radio[name=Public]", "click [placeholder='your account']", "type acme", "click [placeholder=mine] >> nth=0", "type theirs"])
      fail = false
      await ui.run(["click role=button[name='Create public repository and add project']", "gone [data-modal]"])
      assert.deepEqual(requests[1], {
        profile_id: ctx.profile.id,
        repo_path: `${ctx.folders}/mine`,
        visibility: "public",
        owner: "acme",
        repo_name: "theirs",
        name: "",
      })
      const added = (await projects()).find((p) => p.repo_path === `${ctx.folders}/mine`)
      await ui.run([`assert location.pathname === '/p/${added.id}'`])
      pushError = "couldn't push to acme/pushy: remote: Permission denied"
      await ui.run([...openAddModal("Folder", "Repository folder"), "click role=checkbox[name=/Create a GitHub repository/]"])
      await folderInput.fill(`${ctx.folders}/pushy`)
      await ui.run(["click role=button[name='Create private repository and add project']", "wait Project added, but not pushed", "wait Permission denied"])
      assert.match(await page.locator("[data-modal]").innerText(), /acme\/pushy.*git push -u origin HEAD/s)
      const pushy = (await projects()).find((p) => p.repo_path === `${ctx.folders}/pushy`)
      assert.ok(pushy, "the project is added")
      assert.equal(new URL(page.url()).pathname, `/p/${added.id}`, "the board stays where it was until it's asked for")
      await ui.run(["click role=button[name='Open project']", "gone [data-modal]", `assert location.pathname === '/p/${pushy.id}'`])
    })
  })
})

describe("asana links", () => {
  const TOKEN = "good-token"
  const TASKS = [
    asanaTask("1001", "Fix login redirect", false, "Users land on /404 after login."),
    asanaTask("1002", "Write onboarding docs"),
    asanaTask("1003", "Old bug", true),
  ]
  const asana = createHttpServer((req, res) => {
    const send = (status, body) => res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body))
    if (req.headers.authorization !== `Bearer ${TOKEN}`) {
      send(401, { errors: [{ message: "Not Authorized" }] })
      return
    }
    const url = new URL(req.url, "http://x")
    if (url.pathname === "/users/me") send(200, { data: { gid: "9", name: "Ivy", email: "ivy@example.com", workspaces: [{ gid: "100" }] } })
    else if (url.pathname === "/workspaces/100/typeahead") {
      const q = (url.searchParams.get("query") ?? "").toLowerCase()
      send(200, { data: TASKS.filter((t) => t.name.toLowerCase().includes(q)) })
    } else if (url.pathname === "/tasks/5000") send(500, { errors: [{ message: "Server Error" }] })
    else {
      const task = TASKS.find((t) => url.pathname === `/tasks/${t.gid}`)
      setTimeout(() => (task ? send(200, { data: task }) : send(404, { errors: [{ message: "Unknown object" }] })), task?.gid === "1002" ? 1500 : 0)
    }
  })

  let server, project, profile
  beforeAll(async () => {
    await new Promise((resolve) => asana.listen(0, "127.0.0.1", resolve))
    process.env["HUNTAWAY_ASANA_URL"] = `http://127.0.0.1:${asana.address().port}`
    server = startServer()
    ;({ project, profile } = await seedBoard(server, DEMO_TASKS))
  })
  afterAll(() => {
    delete process.env["HUNTAWAY_ASANA_URL"]
    server?.stop()
    asana.close()
  })
  const tasks = () => server.rpc("tasks.list", { filter: { _tag: "ByProject", project_id: project.id } })
  const expectCreatedLink = async (before, id, title) => {
    const created = (await tasks()).filter((t) => !before.has(t.id))
    assert.equal(created.length, 1)
    assert.deepEqual(created[0].external_links, [{ provider: "asana", id, url: `https://app.asana.com/0/1/${id}`, title }])
  }

  test("links a task to an Asana task from its sidebar", async () => {
    const [task] = await tasks()
    await withBrowser(server, {}, async (ui) => {
      await ui.run([`goto /p/${project.id}?task=${task.id}`, "wait Not linked to an Asana task", "click Link Asana task…", "wait Asana personal access token"])
      await ui.run(["type nope", "press Enter", "wait didn't accept the token", "click Asana personal access token", "press Control+a", `type ${TOKEN}`])
      await ui.run(["press Enter", "wait Fix login redirect", "wait Old bug", "press Escape", "gone Search Asana tasks", "click Link Asana task…"])
      await ui.run(["wait Fix login redirect", "type docs", "gone Fix login redirect", "press Enter", "gone [data-modal]", "wait text=Write onboarding docs"])
    })
    assert.deepEqual((await server.rpc("tasks.get", { id: task.id })).external_links, [
      { provider: "asana", id: "1002", url: "https://app.asana.com/0/1/1002", title: "Write onboarding docs" },
    ])
  })

  test("a new task is linked to the Asana task picked for it", async () => {
    const before = new Set((await tasks()).map((t) => t.id))
    await withBrowser(server, {}, async (ui) => {
      await ui.run([`goto /p/${project.id}`, "click New task", "click Link Asana task", "wait Fix login redirect", "press Escape"])
      await ui.run(["gone Search Asana tasks", "wait Create task", "click Link Asana task", "wait role=option[name=/Write onboarding docs/]"])
      await ui.run(["type https://app.asana.com/0/1/1001/f", "gone role=option[name=/Write onboarding docs/]", "press Enter", "gone Search Asana tasks"])
      await ui.run(["assert document.querySelector('textarea').value === 'Fix login redirect\\n\\nUsers land on /404 after login.'"])
      await ui.run(["press Control+Enter", "gone Create task"])
    })
    await expectCreatedLink(before, "1001", "Fix login redirect")
  })

  test("Enter picks only what's found for what's typed, and a draft keeps the Asana task picked", async () => {
    const before = new Set((await tasks()).map((t) => t.id))
    await withBrowser(server, {}, async (ui) => {
      await ui.run([`goto /p/${project.id}`, "click New task", "click Link Asana task", "wait role=option[name=/Fix login redirect/]"])
      await ui.run(["type https://app.asana.com/0/1/1002", "press Enter", "sleep 300"])
      await ui.run(["assert document.querySelectorAll('[data-modal]').length === 2", "assert document.querySelector('textarea').value === ''"])
      await ui.run(["gone role=option[name=/Fix login redirect/]", "press Enter", "gone Search Asana tasks"])
      await ui.run(["assert document.querySelector('textarea').value === 'Write onboarding docs\\n\\nSteps for Write onboarding docs.'"])
      await ui.run(["wait [aria-label='Unlink Write onboarding docs']", "press Escape", "gone Create task", "click New task"])
      await ui.run(["wait [aria-label='Unlink Write onboarding docs']", "assert document.querySelector('textarea').value.startsWith('Write onboarding docs')"])
      await ui.run(["press Control+Enter", "gone Create task"])
    })
    await expectCreatedLink(before, "1002", "Write onboarding docs")
  })

  test("Ctrl+Enter in the Asana dialog doesn't create the new task", async () => {
    const before = (await tasks()).length
    await withBrowser(server, {}, async (ui) => {
      await ui.run([`goto /p/${project.id}`, "click New task", "type Keep this open", "click Link Asana task"])
      await ui.run(["wait role=option[name=/Fix login redirect/]", "type https://app.asana.com/0/1/1002", "press Control+Enter", "sleep 300"])
      await ui.run(["assert document.querySelectorAll('[data-modal]').length === 2", "click Search Asana tasks", "press Control+a"])
      await ui.run(["type https://app.asana.com/0/1/5000", "wait Server Error", "press Control+Enter", "sleep 300"])
      await ui.run(["assert document.querySelectorAll('[data-modal]').length === 2", "press Escape", "gone Search Asana tasks", "wait Create task"])
      await ui.run([
        "assert document.querySelector('textarea').value === 'Keep this open'",
        "click Link Asana task",
        "wait role=option[name=/Fix login redirect/]",
      ])
      await ui.run(["press Control+Enter", "gone Search Asana tasks", "sleep 300", "assert document.querySelectorAll('[data-modal]').length === 1"])
      await ui.run([
        "wait [aria-label='Unlink Fix login redirect']",
        "wait Create task",
        "assert document.querySelector('textarea').value === 'Keep this open'",
      ])
    })
    assert.equal((await tasks()).length, before)
  })

  test("a profile with Asana turned off leaves it out", async () => {
    const all = await tasks()
    const [linked, other] = [all.find((t) => t.external_links?.length), all.find((t) => t.kind === "task" && !t.external_links?.length)]
    await server.rpc("profiles.update", { id: profile.id, patch: { asana_enabled: false } })
    try {
      await withBrowser(server, {}, async (ui) => {
        await ui.run([`goto /p/${project.id}?task=${linked.id}`, `wait [aria-label='Unlink ${linked.external_links[0].title}']`])
        await ui.run(["assert !document.body.innerText.includes('Link Asana task')", `goto /p/${project.id}?task=${other.id}`, "wait Description"])
        await ui.run(["assert !document.body.innerText.includes('Not linked to an Asana task')", `goto /p/${project.id}`, "click New task", "wait Create task"])
        await ui.run(["assert !document.body.innerText.includes('Link Asana task')"])
      })
    } finally {
      await server.rpc("profiles.update", { id: profile.id, patch: { asana_enabled: true } })
    }
  })
})

describe("task browser", () => {
  const ctx = withBoard({ args: ["--fake-desktop"], setup: (c) => c.rpc("desktop.setEnabled", { enabled: true }) })
  const openPane = (ui, task, wait) => ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, `wait ${task.title}`, `click ${BROWSER_BTN}`, `wait ${wait}`])
  const pageElsewhere = async (task, url) => {
    const { ticket } = await ctx.rpc("browser.pane", { task_id: task.id })
    const ws = new WebSocket(`${ctx.server.url.replace(/^http/, "ws")}/api/browser/${ticket}`)
    ws.addEventListener("message", (e) => {
      const m = JSON.parse(String(e.data))
      if (typeof m.id !== "number") return
      ws.send(JSON.stringify({ id: m.id, result: {} }))
      if (m.method === "Page.getFrameTree") ws.send(JSON.stringify({ method: "Page.frameNavigated", params: { frame: { id: "F", url } } }))
    })
    await new Promise((resolve) => ws.addEventListener("open", resolve))
    return () => ws.close()
  }

  test("the globe opens the task's browser beside the thread, with its address bar", async () => {
    const task = await ctx.task({ title: "Browse it" })
    await ctx.open({ allowErrors: [/browser/i] }, async (ui) => {
      await openPane(ui, task, "[aria-label=Address]")
      assert.deepEqual([await ui.page.locator("canvas").count(), await ui.page.locator("webview").count()], [1, 0])
      await ui.run([`click [title="Close the browser"] >> nth=1`, "gone [aria-label=Address]"])
    })
  })

  test("in the desktop app, opening the desktop view mounts no browser pane, even for a task with an address saved", async () => {
    const task = await ctx.task({ title: "Desktop only" })
    await ctx.open(async (ui) => {
      await ui.context.addInitScript(desktopApp)
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, "wait Desktop only"])
      const { host_id } = await (await fetch(`${ctx.server.url}/api/health`)).json()
      await ui.page.evaluate(([key]) => localStorage.setItem(key, "http://127.0.0.1:9/"), [`ia.browser:${host_id}:${task.id}`])
      await ui.run(["goto /", `goto /p/${ctx.project.id}?task=${task.id}`, `wait ${DESKTOP_BTN}`, `click ${DESKTOP_BTN}`, "wait What it did"])
      assert.equal(await ui.page.locator("webview").count(), 0)
      await ui.run([`click ${BROWSER_BTN}`, "wait [aria-label=Address]"])
      await ui.page.locator("webview").waitFor({ state: "attached" })
      assert.equal(await ui.page.locator("webview").getAttribute("src"), "http://127.0.0.1:9/")
      await ui.run([`click [title="Close the browser"] >> nth=1`])
      assert.deepEqual([await ui.page.locator("webview").count(), await ui.page.locator("[aria-hidden=true] webview").count()], [1, 1])
    })
  })

  test("in the desktop app, an empty pane takes the page the task's browser opens later", async () => {
    const task = await ctx.task({ title: "Empty pane" })
    await ctx.open(async (ui) => {
      await ui.context.addInitScript(desktopApp)
      await openPane(ui, task, "Type an address above")
      assert.equal(await ui.page.locator("webview").count(), 0)
      const close = await pageElsewhere(task, "http://127.0.0.1:9/elsewhere")
      try {
        await ui.page.locator("webview").waitFor({ state: "attached", timeout: 10_000 })
        assert.equal(await ui.page.locator("webview").getAttribute("src"), "http://127.0.0.1:9/elsewhere")
      } finally {
        close()
      }
    })
  })

  test("in the desktop app on a server on another machine, the browser is streamed, not the app's own", async () => {
    const task = await ctx.task({ title: "Remote board" })
    await ctx.open({ allowErrors: [/browser/i] }, async (ui) => {
      await ui.context.addInitScript(() => {
        window.huntawayDesktop = { browserPane: true }
      })
      await openPane(ui, task, "[aria-label=Address]")
      assert.deepEqual([await ui.page.locator("canvas").count(), await ui.page.locator("webview").count()], [1, 0])
    })
  })
})

describe("desktop view", () => {
  const ctx = withBoard({ args: ["--fake-claude", "--fake-desktop"], setup: (c) => c.rpc("desktop.setEnabled", { enabled: true }) })
  const newestRun = () => {
    const runs = join(ctx.server.dataDir, "runs")
    const id = readdirSync(runs)
      .map((name) => ({ name, at: statSync(join(runs, name)).mtimeMs }))
      .toSorted((a, b) => b.at - a.at)[0]?.name
    assert.ok(id, "no run")
    const mcp = JSON.parse(readFileSync(join(runs, id, "mcp.json"), "utf8"))
    assert.ok(mcp.mcpServers.desktop, "the run has no desktop server")
    return { id, auth: mcp.mcpServers.desktop.headers.Authorization }
  }
  const call = async (run, name, args) => {
    const res = await fetch(`${ctx.server.url}/api/mcp/${run.id}/desktop`, {
      method: "POST",
      headers: { authorization: run.auth, "content-type": "application/json", accept: "application/json", connection: "close" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } }),
    })
    return (await res.json()).result.content.map((c) => c.text ?? "").join("\n")
  }

  test("the desktop view shows the window the agent used and what it did there", async () => {
    const task = await ctx.task({ title: "Use the desktop" })
    await ctx.rpc("tasks.send", { id: task.id, text: "fake-until-interrupted" })
    const run = await eventually(async () => {
      const r = newestRun()
      assert.match(await call(r, "windows", {}), /Fake Notes/)
      return r
    }, 15_000)
    assert.match(await call(run, "act", { pid: 4242, window_id: 7, steps: [{ tool: "type_text", args: { text: "hello" } }], op_id: "a1" }), /ran 1 steps/)
    await call(run, "clipboard", { text: "copied" })
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, `wait ${DESKTOP_BTN}`, `click ${DESKTOP_BTN}`, "wait What it did"])
      await ui.run(['wait copy "copied"', 'wait type "hello"', "wait window 7 of pid 4242", "wait css=img[alt='What the agent sees']"])
      const seen = new Set()
      let [prev, transitions] = [null, 0]
      await eventually(async () => {
        const src = await ui.page.locator("img[alt='What the agent sees']").getAttribute("src")
        assert.ok(src?.startsWith("data:image/"), "expected desktop frame image")
        if (src !== prev) {
          seen.add(src)
          if (prev !== null) transitions += 1
          prev = src
        }
        assert.ok(seen.size >= 2 && transitions >= 2, `waiting for alternating frames (seen=${seen.size}, transitions=${transitions})`)
      }, 10_000)
      assert.deepEqual(ui.errors, [])
      await ui.run(["click [title='Close the desktop view'] >> nth=0", "gone What it did"])
    })
    await ctx.rpc("tasks.stop", { id: task.id })
  })

  test("the button shows only on a host whose agents may use its desktop", async () => {
    const task = await ctx.task({ title: "No desktop here" })
    await ctx.rpc("desktop.setEnabled", { enabled: false })
    try {
      await ctx.open(async (ui) => {
        await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, "wait No desktop here"])
        assert.equal(await ui.page.locator(DESKTOP_BTN).count(), 0)
      })
    } finally {
      await ctx.rpc("desktop.setEnabled", { enabled: true })
    }
  })
})

describe("ui-check driver", () => {
  const ctx = withBoard({ seed: "none" })
  const FRAMED = `<!doctype html><body><iframe sandbox="allow-scripts" srcdoc="<!doctype html><h1>Dark mode</h1>"></iframe></body>`

  test("a sandboxed frame raises no errors, and errors in the page and the frame are still caught", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await page.route(`${ctx.server.url}/ui-check-frame`, (route) => route.fulfill({ contentType: "text/html", body: FRAMED }))
      await ui.run(["goto /ui-check-frame", "wait css=iframe"])
      await page.frameLocator("iframe").first().getByRole("heading", { name: "Dark mode", exact: true }).waitFor()
      await page.waitForTimeout(300)
      assert.deepEqual(ui.errors, [])
      await page.evaluate(throwLater, "boom in the page")
      await page
        .frames()
        .find((f) => f !== page.mainFrame())
        .evaluate(throwLater, "boom in the frame")
      await page.waitForTimeout(300)
      assert.equal(ui.errors.length, 2, ui.errors.join("\n"))
      assert.match(ui.errors.join("\n"), /boom in the page[^]*boom in the frame|boom in the frame[^]*boom in the page/)
      ui.errors.length = 0
    })
  })

  test("an exact match that renders while a target is looked up wins over a partial one", async () => {
    let render
    await ctx.open({ onMiss: () => render?.() }, async (ui) => {
      const { page } = ui
      await page.route(`${ctx.server.url}/ui-check-race`, (route) => route.fulfill({ contentType: "text/html", body: "<!doctype html><body></body>" }))
      await ui.run(["goto /ui-check-race"])
      render = async () => {
        render = undefined
        await page.evaluate(() => {
          document.body.innerHTML = `<div onclick="window.clicked = 'card'">Terminal rendering</div><button onclick="window.clicked = 'tab'">terminal</button>`
        })
      }
      await ui.run(["click terminal"])
      assert.deepEqual([render, await page.evaluate(() => window.clicked)], [undefined, "tab"])
    })
  })
})
