import assert from "node:assert/strict"
import { existsSync, readFileSync } from "node:fs"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import {
  column,
  DEMO_TASKS,
  eventually,
  failure,
  gate,
  makeProfile,
  makeProject,
  pick,
  replies,
  routeRpc,
  seedAgentBoard,
  seedThread,
  startServer,
  threadScroller,
  withBoard,
  withBrowser,
} from "./harness.mjs"

const at = (n) => `2026-11-01T09:${String(Math.floor(n / 60) % 60).padStart(2, "0")}:${String(n % 60).padStart(2, "0")}.000Z`
const bash = (id, command, content, { status = "completed", s = 0 } = {}) => ({
  id,
  type: "tool_call",
  name: "Bash",
  kind: "shell",
  input: { command },
  command,
  status,
  result: { content },
  created_at: at(s),
})
const noAnchoring = (page) =>
  page.addInitScript(() =>
    addEventListener("DOMContentLoaded", () =>
      document.head.append(Object.assign(document.createElement("style"), { textContent: "* { overflow-anchor: none !important; }" })),
    ),
  )
const topItem = (page) =>
  threadScroller(page).evaluate((el) => {
    const top = el.getBoundingClientRect().top
    const item = [...el.querySelector(":scope > div.mx-auto:not(.hidden)").children].find((c) => c.getBoundingClientRect().bottom > top)
    return { text: item.textContent, y: Math.round(item.getBoundingClientRect().top - top) }
  })
const itemAt = (page, text) =>
  threadScroller(page).evaluate((el, wanted) => {
    const item = [...el.querySelector(":scope > div.mx-auto:not(.hidden)").children].find((c) => c.textContent === wanted)
    return { text: wanted, y: Math.round(item.getBoundingClientRect().top - el.getBoundingClientRect().top) }
  }, text)
const scrolledAt = (page) =>
  threadScroller(page).evaluate((el) => ({ top: Math.round(el.scrollTop), gap: Math.round(el.scrollHeight - el.scrollTop - el.clientHeight) }))
const pages = (calls) => calls.filter((c) => c.tag === "threads.page").map((c) => `before=${c.payload.before}&limit=${c.payload.limit}`)
const frames = (page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
const statusShown = (p) =>
  p
    .locator("section:has(h3:text-is('Status')) button.bg-raised")
    .innerText()
    .then((t) => t.split("\n").pop().trim())
const sidebarOf = (page) => page.getByRole("complementary", { name: "Thread inbox" })
const btn = (loc, name) => loc.getByRole("button", { name, exact: true })
const heading = (page, name) => page.getByRole("heading", { name }).waitFor()

function longThread() {
  const items = [
    { id: "legacy:1", type: "user_message", text: "Do a long job.", created_at: at(0) },
    {
      id: "A1",
      type: "tool_call",
      name: "Agent",
      kind: "subagent",
      input: { description: "Watch the logs", prompt: "Watch the logs as it goes.", run_in_background: true },
      title: "Watch the logs",
      status: "completed",
      result: { content: "Async agent launched successfully." },
      subagent: { status: "running", background: true, activity: "Tailing server.log" },
      created_at: at(1),
    },
    { id: "legacy:3:0", type: "assistant_message", text: "Watcher reading the logs.", parent_id: "A1", created_at: at(2) },
  ]
  for (let i = 1; i <= 350; i++)
    items.push(
      { id: `legacy:${3 + i}:0`, type: "assistant_message", text: `Step ${i} of the job.`, created_at: at(2 + i) },
      bash(`b${i}`, `echo ${i}`, String(i), { s: 2 + i }),
    )
  return items
}

describe("thread viewing, paging, and rendering", () => {
  const ctx = withBoard()
  const newTask = (title, fields = {}) => ctx.task({ title, status: "in_review", ...fields })
  const atTask = (t, ...s) => [`goto /p/${ctx.project.id}?task=${t.id}`, ...s]
  const seedLong = async (title) => {
    const task = await newTask(title)
    seedThread(ctx.server, task, longThread())
    return task
  }

  test("a long thread opens at its latest window and loads older pages as it's scrolled up, where it was", async () => {
    const task = await seedLong("Long job")
    await ctx.open(async (ui) => {
      const { page } = ui
      await noAnchoring(page)
      const pageGate = gate()
      let holding = true
      const calls = await routeRpc(page, (r) => (r.tag === "threads.page" && holding ? pageGate.hold() : undefined))
      await ui.run(atTask(task, "wait Step 350 of the job.", "wait Load earlier messages"))
      assert.deepEqual(
        calls.filter((c) => c.tag === "threads.watch").map((c) => c.payload),
        [{ task_id: task.id, limit: 300 }],
      )
      assert.deepEqual(
        [await page.getByText("Step 200 of the job.", { exact: true }).count(), await page.getByText("Step 201 of the job.", { exact: true }).count()],
        [0, 1],
      )
      assert.match(await page.locator("section:has([data-subagents])").innerText(), /1 done/)
      await threadScroller(page).evaluate((el) => (el.scrollTop = 0))
      await ui.run(["wait Loading earlier messages"])
      const shown = await topItem(page)
      holding = false
      pageGate.release()
      await ui.run(["wait Step 200 of the job."])
      await eventually(async () => assert.ok(Math.abs((await itemAt(page, shown.text)).y - shown.y) <= 2))
      assert.deepEqual(pages(calls).slice(0, 1), ["before=403&limit=200"])
      await eventually(async () => {
        await threadScroller(page).evaluate((el) => (el.scrollTop = 0))
        assert.equal(await page.getByText("Do a long job.", { exact: true }).count(), 1)
      }, 15_000)
      await ui.run(["gone Load earlier messages", "wait Watch the logs"])
      assert.deepEqual(pages(calls), ["before=403&limit=200", "before=203&limit=200", "before=3&limit=200"])
    })
  })

  test("a subagent from before the window opens from the Agents list, and the thread comes back where it was", async () => {
    const task = await seedLong("Long job, subagent")
    await ctx.open(async (ui) => {
      const { page } = ui
      await noAnchoring(page)
      await ui.run(atTask(task, "wait Step 350 of the job.", "wait Load earlier messages"))
      await threadScroller(page).evaluate((el) => (el.scrollTop = el.scrollHeight - el.clientHeight - 1500))
      const shown = await topItem(page)
      await ui.run(["click css=[data-subagents] button:has-text('Watch the logs')", "wait Show in thread", "wait Watcher reading the logs."])
      await ui.run(["wait Watch the logs as it goes.", "gone Load earlier messages", "gone Step 350 of the job."])
      await ui.run(["press Escape", "wait Step 350 of the job.", "gone Show in thread"])
      await eventually(async () => assert.ok(Math.abs((await itemAt(page, shown.text)).y - shown.y) <= 2))
    })
  })

  test("a failed page can be tried again", async () => {
    const task = await seedLong("Long job, offline")
    await ctx.open(async (ui) => {
      let failing = true
      await routeRpc(ui.page, (r) => (r.tag === "threads.page" && failing ? failure({ _tag: "NotFound", what: "task", id: task.id }) : undefined))
      await ui.run(atTask(task, "wait Step 350 of the job."))
      await threadScroller(ui.page).evaluate((el) => (el.scrollTop = 0))
      await ui.run(["wait Couldn't load earlier messages. Try again"])
      failing = false
      await ui.run(["click Couldn't load earlier messages. Try again", "wait Step 200 of the job."])
    })
  })

  test("a failed page while loading back to a subagent can be tried again from its view", async () => {
    const task = await seedLong("Long job, subagent offline")
    await ctx.open(async (ui) => {
      let failing = true
      await routeRpc(ui.page, (r) => (r.tag === "threads.page" && failing ? failure({ _tag: "NotFound", what: "task", id: task.id }) : undefined))
      await ui.run(atTask(task, "wait Step 350 of the job.", "click css=[data-subagents] button:has-text('Watch the logs')"))
      await ui.run(["wait Show in thread", "wait Couldn't load earlier messages. Try again", "gone Watcher reading the logs."])
      failing = false
      await ui.run(["click Couldn't load earlier messages. Try again", "wait Watcher reading the logs.", "gone Load earlier messages"])
      await ui.run(["gone Couldn't load earlier messages"])
    })
  })

  test("a page joining an expanded group of tool calls keeps it expanded, and the place", async () => {
    const task = await newTask("Long job, one group")
    seedThread(ctx.server, task, [
      { id: "legacy:1", type: "user_message", text: "Run them all.", created_at: at(0) },
      ...Array.from({ length: 400 }, (_, k) => bash(`c${k + 1}`, `command-${k + 1}`, `output-${k + 1}`, { s: k + 1 })),
      { id: "legacy:2:0", type: "assistant_message", text: "All done.", created_at: at(401) },
    ])
    await ctx.open(async (ui) => {
      const { page } = ui
      await noAnchoring(page)
      const pageGate = gate()
      await routeRpc(page, (r) => (r.tag === "threads.page" ? pageGate.hold() : undefined))
      await ui.run(atTask(task, "wait All done.", "click css=button:has-text('earlier tool calls')", "gone css=button:has-text('earlier tool calls')"))
      await ui.run(["click command-110", "wait output-110"])
      const row = (text) =>
        threadScroller(page).evaluate((el, wanted) => {
          const r = [...el.querySelectorAll("[data-tool-row]")].find((x) => x.textContent.includes(wanted))
          return r && Math.round(r.getBoundingClientRect().top - el.getBoundingClientRect().top)
        }, text)
      await threadScroller(page).evaluate((el) => {
        const r = [...el.querySelectorAll("[data-tool-row]")].find((x) => x.textContent.includes("command-110"))
        el.scrollTop += r.getBoundingClientRect().top - el.getBoundingClientRect().top - 20
      })
      const before = await row("command-110")
      await threadScroller(page).evaluate((el) => el.dispatchEvent(new Event("scroll")))
      await ui.run(["wait Loading earlier messages"])
      pageGate.release()
      await ui.run(["wait command-90"])
      await eventually(async () => assert.equal(await row("command-110"), before))
      await ui.run(["wait output-110", "gone css=button:has-text('earlier tool calls')"])
    })
  })

  test("a long thread drawn from its items loads its earlier items as it's scrolled up", async () => {
    const task = await newTask("A long one")
    seedThread(ctx.server, task, replies(400))
    await ctx.open(async (ui) => {
      const calls = await routeRpc(ui.page)
      const asked = () => calls.filter((c) => c.tag.startsWith("threads.")).map((c) => `${c.tag} ${JSON.stringify(c.payload)}`)
      await ui.run(atTask(task, "wait [data-thread=items]", "wait Reply 399", "gone Reply 50"))
      assert.deepEqual(asked(), [`threads.watch {"task_id":"${task.id}","limit":300}`])
      await threadScroller(ui.page).evaluate((el) => (el.scrollTop = 0))
      await ui.run(["wait text=/^Reply 50$/", "wait text=/^Reply 0$/", "gone Load earlier messages"])
      assert.deepEqual(asked(), [`threads.watch {"task_id":"${task.id}","limit":300}`, `threads.page {"task_id":"${task.id}","before":100,"limit":200}`])
    })
  })

  test("Settings → Experiments switches folding finished turns on and off", async () => {
    const task = await newTask("Tidy the config")
    seedThread(
      ctx.server,
      task,
      [
        { id: "legacy:1", type: "user_message", text: "Tidy the config.", created_at: at(0) },
        { id: "legacy:2:0", type: "assistant_message", text: "Looking around first.", created_at: at(1) },
        bash("toolu_ls", "ls src", "Main.ts", { s: 2 }),
        bash("toolu_cat", "cat nowhere", "cat: nowhere: No such file or directory", { status: "failed", s: 3 }),
        bash("toolu_rm", "rm -rf build", "", { s: 6 }),
        { id: "legacy:3:0", type: "assistant_message", text: "All tidy now.", created_at: at(120) },
        { id: "legacy:3:result", type: "turn_result", ok: true, duration_ms: 130_000, metadata: { num_turns: 7, total_cost_usd: 0.123 }, created_at: at(130) },
      ],
      [
        {
          id: "prompt-1",
          type: "permission",
          tool_call_id: "toolu_rm",
          name: "Bash",
          kind: "shell",
          input: { command: "rm -rf build" },
          resolution: { outcome: "allow" },
          created_at: at(4),
        },
      ],
    )
    const experiments = async () => (await ctx.rpc("host.settings")).experiments
    await ctx.open(async (ui) => {
      const { page } = ui
      const thread = `goto /p/${ctx.project.id}?task=${task.id}`
      const row = page.locator("[data-folded-turn]")
      assert.deepEqual(await experiments(), [])
      await ui.run([thread, "wait Turn complete", "wait cat nowhere", "wait Looking around first."])
      assert.equal(await row.count(), 0)
      await ui.run(["goto /settings/experiments", "wait Features that are still being tried", "click Fold finished turns"])
      await eventually(async () => assert.deepEqual(await experiments(), ["fold_turns"]))
      await eventually(async () => assert.equal(await page.getByRole("switch", { name: "Fold finished turns" }).getAttribute("aria-checked"), "true"))
      await ui.run([thread, "wait Worked for 2m 10s · 3 steps · $0.123", "wait Looking around first.", "wait All tidy now."])
      await ui.run(["gone cat nowhere", "gone Turn complete", "gone Permission for"])
      assert.deepEqual([await row.locator("[data-dot=waited]").count(), await row.locator("[data-dot=failed]").count()], [1, 1])
      const order = await page.locator("[data-thread=items]").innerText()
      assert.ok(order.indexOf("Looking around first.") < order.indexOf("Worked for") && order.indexOf("Worked for") < order.indexOf("All tidy now."), order)
      await row.click()
      await ui.run(["wait cat nowhere", "wait ls src", "wait Permission for", "wait Turn complete"])
      assert.equal(await row.getAttribute("aria-expanded"), "true")
      await row.click()
      await ui.run(["gone cat nowhere", "gone Turn complete", "goto /settings/experiments", "click Fold finished turns"])
      await eventually(async () => assert.deepEqual(await experiments(), []))
      await ui.run([thread, "wait Turn complete", "wait cat nowhere"])
      assert.equal(await row.count(), 0)
    })
  })

  test("an image in markdown is a link, and isn't loaded", async () => {
    const src = "https://images.example.invalid/p.png?k=s3cret"
    const task = await newTask("Has an image", { status: "todo", description: `Look: ![the chart](${src})` })
    await ctx.open(async (ui) => {
      const { page } = ui
      const fetched = []
      await page.route("https://images.example.invalid/**", (route) => (fetched.push(route.request().url()), route.abort()))
      await ui.run(atTask(task, "wait Look:"))
      const link = page.locator(".prose-chat a", { hasText: "the chart" })
      await link.waitFor()
      assert.deepEqual([await link.getAttribute("href"), await page.locator(".prose-chat img").count(), fetched], [src, 0, []])
    })
  })

  test("a kept page shows in the thread; full screen zooms, and Escape in the page closes just it, in the side panel too", async () => {
    const html = '<h3 style="margin:0">Runtimes</h3><div style="height:200px;background:var(--panel)"></div><button id="b">Press</button>'
    const kept = await ctx.rpc("attachments.upload", { name: "Runtimes.html", data: Buffer.from(html).toString("base64") })
    const task = await newTask("Show runtimes")
    seedThread(ctx.server, task, [
      { id: "legacy:1", type: "user_message", text: "Show me the runtimes.", created_at: at(0) },
      {
        id: "toolu_page",
        type: "tool_call",
        name: "html_render",
        kind: "mcp",
        server: "huntaway",
        input: { title: "Runtimes", html, height: 240 },
        status: "completed",
        result: { content: `The user sees the page in your thread.\n(Kept as ${kept.path}.)` },
        created_at: at(1),
      },
      { id: "legacy:2:0", type: "assistant_message", text: "Server is slowest.", created_at: at(2) },
    ])
    await ctx.open(async (ui) => {
      const { page } = ui
      const frame = page.locator('iframe[title="Runtimes"]').first()
      const dialog = page.getByRole("dialog", { name: "Runtimes" })
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}&side`, "wait Server is slowest."])
      await frame.waitFor()
      await eventually(async () => assert.ok((await frame.boundingBox()).height > 240))
      assert.equal(await page.frameLocator('iframe[title="Runtimes"]').first().locator("h3").textContent(), "Runtimes")
      await page.getByRole("button", { name: "Full screen" }).click()
      await dialog.waitFor()
      await dialog.getByRole("button", { name: "Zoom in" }).click()
      await dialog.getByText("125%").waitFor()
      assert.ok(new URL(page.url()).searchParams.has("task"))
      await dialog.getByRole("button", { name: "125%" }).click()
      await dialog.getByText("100%").waitFor()
      await dialog.frameLocator('iframe[title="Runtimes"]').locator("#b").click()
      await page.keyboard.press("Escape")
      await dialog.waitFor({ state: "detached" })
      assert.ok(new URL(page.url()).searchParams.has("task"))
      await ui.run(["wait Server is slowest."])
    })
  })

  test("a context menu stays open while the thread scrolls, unless it's on something the scroll moves", async () => {
    const card = "Try dragging this card to another column"
    await ctx.task({ title: card, status: "todo" })
    const task = await ctx.task({ title: "Long job scroll" })
    seedThread(
      ctx.server,
      task,
      Array.from({ length: 80 }, (_, i) => ({ id: `legacy:${i + 1}:0`, type: "assistant_message", text: `Step ${i + 1} of the job.`, created_at: at(i) })),
    )
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}&side`, "click Thread", "wait Step 80 of the job.", `rclick ${card}`, "wait [role=menu]"])
      const thread = page.locator("[data-autoscroll]")
      assert.ok(await thread.evaluate((el) => el.scrollHeight > el.clientHeight + 200))
      for (const to of [0, 1e6]) {
        await thread.evaluate((el, top) => (el.scrollTop = top), to)
        await frames(page)
        assert.equal(await page.locator("[role=menu]").count(), 1)
      }
      await thread.hover()
      await page.mouse.wheel(0, -600)
      await frames(page)
      assert.equal(await page.locator("[role=menu]").count(), 1)
      await ui.run(["press Escape", "gone [role=menu]"])
      const col = page.locator(`section:has-text("${card}") .overflow-y-auto`).first()
      await col.evaluate((el) => el.setAttribute("data-autoscroll", ""))
      await ui.run([`rclick ${card}`, "wait [role=menu]"])
      await col.evaluate((el) => el.dispatchEvent(new Event("scroll")))
      await ui.run(["gone [role=menu]"])
    })
  })

  test("a task changed in one tab, or elsewhere, shows in another tab's open task view", async () => {
    const task = await newTask("Live: one")
    await ctx.open(async (ui) => {
      const { page, context } = ui
      const panel = `/p/${ctx.project.id}?task=${task.id}`
      const other = await context.newPage()
      await other.goto(`${ctx.server.url}${panel}`)
      await other.locator("header h1", { hasText: "Live: one" }).waitFor()
      await ui.run([`goto ${panel}`, "wait css=header h1:has-text('Live: one')"])
      await ui.run(["dblclick css=h1[title='Double-click to rename']", "press Control+a", "type Live: renamed here", "press Enter"])
      await other.locator("header h1", { hasText: "Live: renamed here" }).waitFor()
      await ctx.rpc("tasks.update", { id: task.id, patch: { title: "Live: renamed by a script" } })
      await ui.run(["wait css=header h1:has-text('Live: renamed by a script')"])
      await other.locator("header h1", { hasText: "Live: renamed by a script" }).waitFor()
      await other.getByRole("button", { name: /^details$/i }).click()
      await eventually(async () => assert.equal(await statusShown(other), "In review"))
      await ctx.rpc("tasks.update", { id: task.id, patch: { status: "needs_attention" } })
      await eventually(async () => assert.equal(await statusShown(other), "Needs attention"))
      await ui.run(["click details"])
      await page.locator("section:has(h3:text-is('Status')) button", { hasText: "In review" }).click()
      await eventually(async () => assert.equal(await statusShown(other), "In review"))
      await other.close()
    })
  })
})

describe("thread sidebar", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })

  test("switches between kanban and thread-first sidebar, settles threads independently of kanban status, and persists across reload", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /", "wait Something being worked on"])
      await page.getByRole("button", { name: /^Threads/ }).click()
      await page.waitForURL((u) => u.pathname.startsWith("/t/"))
      const sidebar = sidebarOf(page)
      for (const t of ["A task waiting on an answer", "Finished work to look over", "Something being worked on"]) await sidebar.getByText(t).waitFor()
      await page.locator("main").waitFor()
      await heading(page, "A task waiting on an answer")
      await sidebar.getByText("Finished work to look over").click()
      await heading(page, "Finished work to look over")
      await btn(page, "Settle").click()
      await eventually(async () => {
        const task = (await ctx.byTitle())["Finished work to look over"]
        assert.ok(task.settled_at)
        assert.equal(task.status, "in_review")
      })
      await page.reload()
      await sidebar.waitFor()
      await page.waitForURL((u) => u.pathname.startsWith("/t/"))
      await sidebar.getByRole("button", { name: /Settled/ }).click()
      await sidebar.getByText("Finished work to look over").waitFor()
      await page.getByRole("button", { name: /^Kanban/ }).click()
      await page.waitForURL((u) => u.pathname === "/profile/Default" && u.search === "")
      await column(page, "In review").getByText("Finished work to look over").waitFor()
      await page.getByRole("button", { name: /^Threads/ }).click()
      await sidebar.getByText("Finished work to look over").click()
      await btn(page, "Unsettle").click()
      await eventually(async () => assert.equal((await ctx.byTitle())["Finished work to look over"].settled_at, null))
      const search = sidebar.getByPlaceholder("Search threads…")
      await search.fill("waiting on an answer")
      await sidebar.getByText("A task waiting on an answer").waitFor()
      await eventually(async () => assert.equal(await sidebar.getByText("Something being worked on").count(), 0))
      await search.fill("")
      await sidebar.getByText("Something being worked on").waitFor()
    })
  })

  test("deleting the open thread from the sidebar navigates away, and compare view opens in threads mode", async () => {
    const fanA = await ctx.task({ title: "Fanout option A", status: "in_review", fanout_id: "fan-threads-1" })
    await ctx.task({ title: "Fanout option B", status: "in_review", fanout_id: "fan-threads-1" })
    const doomed = await ctx.task({ title: "Thread to delete", status: "needs_attention" })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /", "wait Something being worked on"])
      await page.getByRole("button", { name: /^Threads/ }).click()
      const sidebar = sidebarOf(page)
      await sidebar.getByText("Fanout option A").click()
      await heading(page, "Fanout option A")
      await btn(page, "details").click()
      await page.getByRole("button", { name: /Compare all 2/ }).click()
      await page.locator("[data-compare]").waitFor()
      await page.waitForURL((u) => u.pathname === `/t/${fanA.id}` && u.search === "?compare")
      await page.keyboard.press("Escape")
      await page.locator("[data-compare]").waitFor({ state: "hidden" })
      await page.waitForURL((u) => u.pathname === `/t/${fanA.id}` && u.search === "")
      await sidebar.getByText("Thread to delete").click()
      await heading(page, "Thread to delete")
      await sidebar.getByText("Thread to delete").click({ button: "right" })
      await page.locator("[role=menu]").getByText("Delete…").click()
      await btn(page, "Delete").click()
      await page.waitForURL((u) => u.pathname !== `/t/${doomed.id}`)
      await eventually(async () => assert.equal(await page.getByText("Task not found.").count(), 0))
    })
  })

  test("threads view stays strictly per profile and remembers each profile's open thread", async () => {
    const workProject = await makeProject(ctx.server, await makeProfile(ctx.server, "work"), "WorkApp", "WRK")
    const workTask = await ctx.task({ title: "Work profile thread", status: "needs_attention" }, workProject)
    const workSecond = await ctx.task({ title: "Second work thread", status: "in_review" }, workProject)
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /", "wait Something being worked on"])
      await page.evaluate((key) => localStorage.setItem("ia.pinnedProjects", JSON.stringify([key])), `${workProject.host_id ?? "local"}:${workProject.id}`)
      await page.reload()
      await ui.run(["wait Something being worked on"])
      await page.getByRole("button", { name: /^Threads/ }).click()
      const sidebar = sidebarOf(page)
      await sidebar.getByText("Finished work to look over").waitFor()
      assert.equal(await sidebar.getByText("Work profile thread").count(), 0)
      await sidebar.getByText("Finished work to look over").click()
      await heading(page, "Finished work to look over")
      await sidebar.getByRole("tab", { name: /^w work/i }).click()
      await sidebar.getByText("Work profile thread").waitFor()
      await sidebar.getByText("Second work thread").waitFor()
      assert.equal(await sidebar.getByText("Finished work to look over").count(), 0)
      await page.waitForURL((u) => u.pathname === `/t/${workTask.id}`)
      await btn(page, "Settle").click()
      await page.waitForURL((u) => u.pathname === `/t/${workSecond.id}`)
      await sidebar.getByRole("tab", { name: /^D Default/i }).click()
      await heading(page, "Finished work to look over")
      assert.equal(await sidebar.getByText("Second work thread").count(), 0)
    })
  })

  test("deleting the open thread from its Details tab in threads mode advances cleanly without Task not found", async () => {
    const soloProject = await makeProject(ctx.server, await makeProfile(ctx.server, "solo"), "SoloApp", "SOL")
    const first = await ctx.task({ title: "Delete me from details", status: "needs_attention" }, soloProject)
    const second = await ctx.task({ title: "Next thread after details delete", status: "in_review" }, soloProject)
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /profile/solo", "wait Delete me from details"])
      await page.getByRole("button", { name: /^Threads/ }).click()
      await page.waitForURL((u) => u.pathname === `/t/${first.id}`)
      await heading(page, "Delete me from details")
      const deleteHere = async () => {
        await btn(page, "details").click()
        await page.getByRole("button", { name: "Delete task" }).click()
        await btn(page, "Delete").click()
      }
      await deleteHere()
      await page.waitForURL((u) => u.pathname === `/t/${second.id}`)
      await heading(page, "Next thread after details delete")
      assert.equal(await page.getByText("Task not found.").count(), 0)
      await deleteHere()
      await page.waitForURL((u) => u.pathname === "/profile/solo")
      await heading(page, "No active threads")
      assert.equal(await page.getByText("Task not found.").count(), 0)
    })
  })

  test("threads sidebar New button uses inbox filter or last-used project, while the shortcut prefers the open thread's project", async () => {
    const prof = await makeProfile(ctx.server, "pickproj")
    const projA = await makeProject(ctx.server, prof, "Alpha", "ALP")
    const projB = await makeProject(ctx.server, prof, "Beta", "BET")
    const taskA = await ctx.task({ title: "Alpha thread", status: "needs_attention" }, projA)
    const taskB = await ctx.task({ title: "Beta thread", status: "in_review" }, projB)
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /profile/pickproj", "wait Beta thread"])
      await page.getByRole("button", { name: /^Threads/ }).click()
      const sidebar = sidebarOf(page)
      await sidebar.getByText("Beta thread").click()
      await page.waitForURL((u) => u.pathname === `/t/${taskB.id}`)
      const filter = sidebar.getByRole("combobox", { name: "Filter by project" })
      const closeDialog = async () => {
        await btn(page.getByRole("dialog"), "Cancel").click()
        await ui.run(["gone role=dialog"])
      }
      await pick(filter, { label: /Alpha/ })
      await btn(sidebar, "New").click()
      await page.getByRole("dialog").getByText("New task in Alpha").waitFor()
      await closeDialog()
      await page.keyboard.press("c")
      await page.getByRole("dialog").getByText("New task in Beta").waitFor()
      await closeDialog()

      await pick(filter, { label: /All projects/ })
      await sidebar.getByText("Alpha thread").click()
      await page.waitForURL((u) => u.pathname === `/t/${taskA.id}`)
      await page.evaluate((id) => localStorage.setItem("ia.newTask.project", id), projB.id)
      await btn(sidebar, "New").click()
      await page.getByRole("dialog").getByText("New task in Beta").waitFor()
      await closeDialog()
      await page.keyboard.press("c")
      await page.getByRole("dialog").getByText("New task in Alpha").waitFor()
      await closeDialog()
    })
  })
})

describe("message box completions", () => {
  let notes
  const ctx = withBoard({
    setup: async (c) => {
      for (const { name, access, key, title } of [
        { name: "work", access: ["Default"], key: "WRK", title: "Deploy previews" },
        { name: "secret", access: [], key: "SEC", title: "Deploy secrets" },
      ]) {
        const p = await c.rpc("profiles.create", { profile: { name, agent_access: access } })
        await c.task({ title, status: "todo" }, await makeProject(c.server, p, `${name} project`, key))
      }
      notes = await c.task({ title: "Release notes", status: "in_review" })
    },
  })

  test("@ in the message box offers the boards that let the profile's agents in, and picks a key", async () => {
    await ctx.open(async (ui) => {
      const val = () => ui.page.locator("textarea").inputValue()
      await ui.run([`goto /t/${notes.id}`, "click thread", "click css=textarea", "type See @deplo", "wait role=option[name=/Deploy previews/]"])
      assert.ok(!(await ui.page.locator("role=listbox[name='Projects and tasks'] >> role=option").allInnerTexts()).some((o) => o.includes("secrets")))
      await ui.run(["press Enter"])
      assert.equal(await val(), "See work:WRK-1 ")
      await ui.run(["type and @release", "wait role=option[name=/Release notes/]", "press Tab"])
      assert.equal(await val(), `See work:WRK-1 and ${ctx.project.key}-${notes.number} `)
    })
  })

  test("the / menu lists a skill saved in the project, and picks it", async () => {
    await ctx.rpc("agentTools.addSkill", {
      project_id: ctx.project.id,
      skill: { content: "---\nname: release-notes\ndescription: Write the release notes.\n---\n\nWrite them.\n" },
    })
    const task = await ctx.task({ title: "Notes", status: "in_review" })
    await ctx.open(async (ui) => {
      await ui.run([`goto /t/${task.id}`, "click thread", "click css=textarea", "type /rel", "wait Write the release notes.", "press Enter"])
      assert.equal(await ui.page.locator("textarea").inputValue(), "/release-notes ")
    })
  })

  test("$ lists a Codex task's skills", async () => {
    const codex = await ctx.rpc("configs.create", { config: { name: "Codex", config_dir: "", agent: "codex" } })
    await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { claude_config_ids: [codex.id] } })
    const task = await ctx.task({ title: "Codex notes", status: "in_review", claude_config_id: codex.id })
    await ctx.open(async (ui) => {
      await ui.run([`goto /t/${task.id}`, "click thread", "click css=textarea", "type $rel", "wait $release-notes", "press Enter"])
      assert.equal(await ui.page.locator("textarea").inputValue(), "$release-notes ")
    })
  })
})

describe("live updates and streaming", () => {
  let server, board
  beforeAll(async () => {
    process.env.HUNTAWAY_FAKE_CLAUDE_SLEEP = "3"
    server = startServer("--fake-claude")
    delete process.env.HUNTAWAY_FAKE_CLAUDE_SLEEP
    board = await seedAgentBoard(server)
  })
  afterAll(() => server?.stop())

  const newTask = (title, fields = {}) => server.rpc("tasks.create", { task: { project_id: board.project.id, title, status: "in_review", ...fields } })
  const sendAt = (task, text, ...more) => [`goto /p/${board.project.id}?task=${task.id}`, "click css=textarea", `type ${text}`, "press Enter", ...more]

  test("a message sent from the composer starts the agent, and its reply shows", async () => {
    const task = await newTask("Updates: send")
    await withBrowser(server, {}, async (ui) => {
      await ui.run([
        `goto /p/${board.project.id}?task=${task.id}`,
        "wait No agent has worked on this yet",
        "click css=textarea",
        "type Say hello",
        "press Enter",
      ])
      await ui.run(["wait css=[data-thread] >> text=Say hello", "wait Working…", "wait Fake reply to:", "gone Working…"])
      assert.equal(await ui.page.locator("textarea").inputValue(), "")
      await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false))
    })
  })

  test("a message sent while the agent works is steered into its run", async () => {
    const task = await newTask("Updates: steer")
    await withBrowser(server, {}, async (ui) => {
      await ui.run(sendAt(task, "First message", "wait Working…"))
      await ui.run(["click css=textarea", "type Also this", "press Enter", "wait the agent reads it once it finishes its current step"])
      await ui.run(["wait css=[data-thread] >> text=Also this", "wait Fake reply to:"])
      await ui.run(["gone the agent reads it once it finishes its current step", "gone Working…"])
    })
  })

  test("Stop ends the agent's run", async () => {
    const task = await newTask("Updates: stop")
    await withBrowser(server, {}, async (ui) => {
      await ui.run(sendAt(task, "Take your time fake-until-interrupted", "wait Working…"))
      await ui.page.locator("header button", { hasText: "Stop" }).click()
      await ui.run(["gone Working…", "wait Interrupted"])
      await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false))
    })
  })

  test("a message sent while its composer is gone doesn't come back as a draft", async () => {
    const task = await newTask("Updates: gone", { status: "todo" })
    const other = await newTask("Updates: other", { status: "todo" })
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${board.project.id}?task=${task.id}&side`, "click thread", "click css=textarea", "type Send this once", "press Enter"])
      await page.locator(`[data-task="${other.id}"]`).click()
      await page.locator("header").getByText("Updates: other").first().waitFor()
      await page.locator(`[data-task="${task.id}"]`).click()
      await ui.run(["click thread", "wait css=[data-thread] >> text=Send this once"])
      assert.equal(await page.locator("textarea").inputValue(), "")
      assert.equal(await page.evaluate((id) => Object.keys(localStorage).filter((k) => k.includes(id)).length, task.id), 0)
    })
  })

  test("a thread opened again has what came while it was closed", async () => {
    const task = await newTask("Updates: reopened")
    await withBrowser(server, {}, async (ui) => {
      await ui.run(sendAt(task, "Reply while I'm away", "wait Working…", "click Close (Esc)", "gone Working…"))
      await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false), 15_000)
      await ui.page.locator(`[data-task="${task.id}"]`).click()
      await ui.run(["wait Fake reply to:"])
    })
  })

  test("the reply being written streams into the thread, which follows it at its end", async () => {
    const paragraphs = Array.from({ length: 60 }, (_, i) => `streamed ${i}`)
    Object.assign(process.env, { HUNTAWAY_FAKE_CLAUDE_TEXT: `Streaming **now**\n\n${paragraphs.join("\n\n")}`, HUNTAWAY_FAKE_CLAUDE_STREAM_SLEEP: "0.05" })
    const running = startServer("--fake-claude")
    try {
      const { project } = await seedAgentBoard(running)
      const task = await running.rpc("tasks.create", { task: { project_id: project.id, title: "Live: streaming", status: "in_review" } })
      await withBrowser(running, {}, async (ui) => {
        const { page, context } = ui
        const panel = `/p/${project.id}?task=${task.id}`
        const other = await context.newPage()
        await other.goto(`${running.url}${panel}`)
        await ui.run([`goto ${panel}`, "wait No agent has worked on this yet", "click css=textarea", "type Write a long reply fake-subagent", "press Enter"])
        await ui.run(["wait Streaming **now**"])
        await other.getByText("Streaming **now**").waitFor()
        await eventually(async () => assert.ok(await threadScroller(page).evaluate((el) => el.scrollHeight - el.clientHeight > 200)))
        assert.ok((await scrolledAt(page)).gap < 80)
        assert.equal(
          await threadScroller(page).evaluate((el) => {
            el.scrollTop = 100
            el.dispatchEvent(new Event("scroll"))
            return el.scrollTop
          }),
          100,
        )
        await ui.run(["wait streamed 40"])
        assert.equal((await scrolledAt(page)).top, 100)
        await ui.run(["gone Streaming **now**", "wait streamed 59"])
        await other.getByText("Streaming **now**").waitFor({ state: "detached" })
        await other.getByText("streamed 59", { exact: true }).waitFor()
        await other.close()
      })
    } finally {
      delete process.env.HUNTAWAY_FAKE_CLAUDE_TEXT
      delete process.env.HUNTAWAY_FAKE_CLAUDE_STREAM_SLEEP
      running.stop()
    }
  })
})

describe("rewind command", () => {
  const ctx = withBoard({ args: ["--fake-claude"], seed: "agent" })

  const calls = () => {
    const log = `${ctx.server.dataDir}/fake-claude.log`
    return existsSync(log)
      ? readFileSync(log, "utf8")
          .split("\n")
          .filter(Boolean)
          .map((l) => JSON.parse(l))
      : []
  }

  async function said(task, text, turns) {
    await ctx.rpc("tasks.send", { id: task.id, text })
    await eventually(async () => {
      assert.equal((await ctx.rpc("tasks.get", { id: task.id })).running, false)
      assert.equal((await ctx.rpc("checkpoints.turns", { task_id: task.id })).turns.length, turns)
    }, 20_000)
  }

  test("/rewind picks a message to go back to before, and puts it in the composer to reword", async () => {
    const task = await ctx.task({ title: "Greeting page" })
    await said(task, "Make it blue", 1)
    await said(task, "Add a footer with the date", 2)
    await ctx.open(async (ui) => {
      const { page } = ui
      const composer = page.getByPlaceholder("Reply to the agent…")
      const dialog = page.getByRole("dialog")
      await ui.run([`goto /t/${task.id}`, "wait Fake reply to: Add a footer with the date"])
      await composer.click()
      await ui.run(["type /rew", "wait role=option[name=/rewind/]", "press Enter", "wait role=dialog[name='Rewind's]"])
      assert.equal(await composer.inputValue(), "")
      const messages = dialog.getByRole("group", { name: "Messages to rewind to" }).getByRole("button")
      await messages.nth(1).waitFor()
      const texts = await messages.allTextContents()
      assert.deepEqual(
        texts.map((t) => [t.startsWith("Turn 2") && t.endsWith("Add a footer with the date"), t.startsWith("Turn 1") && t.endsWith("Make it blue")]),
        [
          [true, false],
          [false, true],
        ],
        texts.join(" | "),
      )
      await ui.run(["press Enter", "wait role=dialog[name='Rewind to before turn 2']"])
      await dialog.getByRole("button", { name: "Cancel" }).click()
      await ui.run(["wait role=dialog[name='Rewind's]", "press Escape", "gone role=dialog"])
      await composer.fill("/rewind")
      await ui.run(["press Enter", "wait role=dialog[name='Rewind's]"])
      await messages.filter({ hasText: "Add a footer" }).click()
      assert.equal(await dialog.getByRole("checkbox").isChecked(), true)
      await dialog.getByRole("button", { name: "Rewind", exact: true }).click()
      await ui.run(["gone role=dialog", "wait The agent's next run carries on from before turn 2"])
      await eventually(async () => assert.equal(await composer.inputValue(), "Add a footer with the date"))
      assert.notEqual((await ctx.rpc("tasks.get", { id: task.id })).rewind, null)
      await composer.fill("Add a footer with the date, in ISO format")
      await ui.run(["press Enter"])
      const run = await eventually(() => {
        const c = calls().find((x) => x.args.includes("--resume") && JSON.stringify(x.prompt).includes("in ISO format"))
        assert.ok(c)
        return c
      }, 20_000)
      assert.ok(run.args.includes("--resume-session-at"), run.args.join(" "))
    })
  })
})
