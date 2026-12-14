import assert from "node:assert/strict"
import { existsSync, mkdirSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { beforeAll, describe, test } from "vite-plus/test"
import * as h from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

const ago = (s) => new Date(Date.now() - s * 1000).toISOString()
const later = (s) => new Date(Date.now() + s * 1000).toISOString()
const revBase = { thread_id: "none", head: null, summary: "summary", fixes: 0, extra_rounds: 0, reviewers: [] }
const review = (state, issues = []) => ({ ...revBase, state, issues, updated_at: ago(60) })
const go = (ctx, q = "") => `goto /p/${ctx.project.id}${q}`
const u = (ctx, t, patch) => h.updateTask(ctx.server, t, patch)
const getTask = (ctx, id) => ctx.rpc("tasks.get", { id })
const cardSel = (t) => `[data-task="${t.id}"]`
const mClick = (t) => `click [role=menu] >> text=${t}`
const previewOf = async (ctx, task) => (await getTask(ctx, task.id)).preview_url
const sections = (page, scope) =>
  page.locator(`${scope.slice(4)} section h3, ${scope.slice(4)} section > div:first-child > button[aria-expanded]`).allTextContents()

const reachable = async (menu, last) => {
  const box = await menu.boundingBox()
  assert.ok(box.y >= 0 && box.y + box.height <= 600 && box.x >= 0 && box.x + box.width <= 1280, `the menu fits the window: ${JSON.stringify(box)}`)
  const item = menu.locator(":scope > [role^=menuitem]").last()
  await item.scrollIntoViewIfNeeded()
  const r = await item.boundingBox()
  assert.ok(r.y >= box.y && r.y + r.height <= box.y + box.height + 1 && r.y + r.height <= 600, `the last item is reachable: ${JSON.stringify(r)}`)
  assert.match(await item.textContent(), last)
}

const logged = (ctx, text) =>
  existsSync(`${ctx.server.dataDir}/fake-claude.log`) && readFileSync(`${ctx.server.dataDir}/fake-claude.log`, "utf8").includes(text)

const emptyProject = async (ctx, name, key) => {
  const dir = join(ctx.server.dataDir, name.toLowerCase())
  mkdirSync(dir)
  return [await ctx.rpc("projects.create", { project: { profile_id: ctx.profile.id, name, repo_path: dir, key } }), dir]
}

const savedTitle = (ctx, task, old) =>
  h.eventually(async () => {
    const saved = await getTask(ctx, task.id)
    assert.notEqual(saved.title, old)
    return [saved.title, saved.title_pinned]
  })

const columnOf = (page, title) =>
  page.evaluate(
    (t) =>
      [...document.querySelectorAll("[data-task]")]
        .find((c) => c.textContent.includes(t))
        ?.closest("section")
        ?.querySelector("span.font-medium")?.textContent,
    title,
  )

const waitIn = (server, project, title) =>
  h.eventually(async () => {
    const found = (await h.tasksOf(server, project)).find((t) => t.title === title)
    assert.ok(found)
    return found
  })

const cardRows = (page) =>
  page.evaluate(() =>
    Object.fromEntries(
      [...document.querySelectorAll("[data-task]")].map((card) => {
        const [row, title] = [card.firstElementChild, card.children[1].textContent]
        const [key, state] = [row.firstElementChild, row.lastElementChild]
        const whole = (el) => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= card.getBoundingClientRect().right
        const [height, width, text] = [row.getBoundingClientRect().height, card.getBoundingClientRect().width, row.innerText.replace(/\s+/g, " ")]
        return [title, { height, width, key: whole(key), state: whole(state), text, stateTitle: state.title, stateClass: state.className }]
      }),
    ),
  )

describe("task cards", () => {
  const ctx = h.withBoard({ seed: "demo" })
  const agentWait = { reason: "Waiting for CI on the release branch to finish", since: ago(600), until: later(1800), tasks: [], call_id: "call", run_id: "run" }
  const askReason = "Which of the two layouts should the sidebar use? I need your call before I go on."
  const revIssues = review("issues", Array(12).fill("an issue"))
  const revRun = review("running")
  const STATES = {
    "Card: at work": { running: true, run_started_at: ago(4140), starred: true, remind_at: ago(7200), branch: "ia/a", cost_usd: 4.12 },
    "Card: waiting agent": { running: true, run_started_at: ago(1380), agent_wait: agentWait },
    "Card: needs you": { status: "needs_attention", attention_reason: askReason, starred: true, remind_at: ago(86400) },
    "Card: reviewed": { status: "in_review", review: revIssues, preview_url: "http://127.0.0.1:1/", pr_url: "https://github.com/o/r/pull/7", branch: "ia/b" },
    "Card: everything": {
      status: "in_review",
      labels: ["plan"],
      starred: true,
      remind_at: ago(10800),
      review: revRun,
      depends: true,
      branch: "ia/c",
      cost_usd: 12.75,
    },
    "Card: approval while working": { status: "needs_attention", running: true, run_started_at: ago(600), attention_reason: "Allow Bash: cargo test?" },
    "Card: approval while merging": {
      status: "needs_attention",
      running: true,
      merging: true,
      run_started_at: ago(900),
      attention_reason: "Allow Bash: git push?",
    },
    "Card: won't fix": { status: "done", resolution: "wont_fix", done_at: ago(3600), last_activity_at: ago(3600) },
  }
  test("task cards keep their status bar on one line, and show words once there's room", async () => {
    for (const title of Object.keys(STATES)) await ctx.task({ title, status: "in_progress" })
    const dep = await ctx.task({ title: "Card: dependency", status: "todo" })
    const dress = (t) => {
      const s = STATES[t.title]
      if (!s) return t
      const { depends, ...fields } = s
      return { ...t, ...fields, ...(depends ? { depends_on: [dep.id] } : {}) }
    }
    await ctx.open({ allowErrors: [/127\.0\.0\.1:1\//] }, async (ui) => {
      const { page } = ui
      await routeSockets(page, {
        rewrite: (tag, v) =>
          tag !== "board.watch" ? v : v.type === "snapshot" ? { ...v, tasks: v.tasks.map(dress) } : v.type === "task" ? { ...v, task: dress(v.task) } : v,
      })
      await page.setViewportSize({ width: 1250, height: 900 })
      await ui.run([go(ctx), "wait Card: everything", "wait Card: won't fix"])
      let cards = await cardRows(page)
      for (const title of [...Object.keys(STATES), "Card: dependency"]) {
        const c = cards[title]
        assert.ok(c && c.width < 280 && c.height <= 18 && c.key && c.state, `${title}: ${JSON.stringify(c)}`)
      }
      assert.match(cards["Card: reviewed"].text, /12(?! issues)/)
      assert.doesNotMatch(cards["Card: won't fix"].text, /Won't fix/)
      const state = (title) => [cards[title].stateTitle, cards[title].stateClass, cards[title].text]
      assert.match(state("Card: needs you")[0], /^Needs your input · /)
      for (const [title, run] of [
        ["Card: approval while working", /working since/],
        ["Card: approval while merging", /merging since/],
      ]) {
        const [tip, cls, text] = state(title)
        assert.match(tip, /^Needs your input · /, title)
        assert.match(tip, run, title)
        assert.match(cls, /text-st-attention/, title)
        assert.match(text, /\d+m \d\ds$/, title)
      }
      assert.match(state("Card: at work")[0], /^Working since/)
      assert.match(state("Card: at work")[1], /text-st-progress/)
      assert.match(state("Card: waiting agent")[0], /^Waiting for CI/)
      await page.setViewportSize({ width: 2700, height: 900 })
      await page.waitForFunction(() => document.querySelector("[data-task]").getBoundingClientRect().width >= 280)
      cards = await cardRows(page)
      assert.match(cards["Card: reviewed"].text, /12 issues/)
      assert.match(cards["Card: won't fix"].text, /Won't fix · 1h ago/)
      assert.match(cards["Card: everything"].text, /plan.*-\d+.*reviewing/)
      for (const [title, c] of Object.entries(cards)) assert.ok(c.height <= 18, `${title}: its status bar is ${c.height}px high: ${c.text}`)
    })
  })
  test("a card lists its agent's todos, five of them and how many more", () =>
    ctx.open(async (ui) => {
      await ui.run([go(ctx), "wait Something being worked on"])
      const list = ui.page.locator("[data-task]", { hasText: "Something being worked on" }).locator("[aria-label='Todo list'] li")
      await list.last().waitFor()
      const items = await list.evaluateAll((els) => els.map((el) => [el.innerText.replace(/\s+/g, " ").trim(), el.className]))
      assert.equal(items.length, 6, JSON.stringify(items))
      assert.match(items[0][0], /^✓ Read how the board stores tasks$/)
      assert.match(items[0][1], /line-through/)
      assert.match(items[2][0], /^◐ Show it on the task's card$/)
      assert.match(items[4][0], /^○ Add it to the demo board$/)
      assert.equal(items[5][0], "(2 more items)")
      assert.equal(await ui.page.locator("[data-task]", { hasText: "Try dragging this card" }).locator("[aria-label='Todo list']").count(), 0)
    }))
})

describe("task details", () => {
  const ctx = h.withBoard({ seed: "demo" })
  const [KEY, DETAILS] = ["css=[data-key-items]", "css=[data-details]"]
  test("the column beside the thread has the task's key items, and nothing to set by hand", async () => {
    const [work, waiting] = [ctx.tasks["Something being worked on"], ctx.tasks["A task waiting on an answer"]]
    await u(ctx, work, { pr_url: "https://github.com/acme/demo/pull/12", preview_url: "http://127.0.0.1:9/try", depends_on: [waiting.id] })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx, `?task=${work.id}`), `wait ${KEY}`])
      assert.deepEqual(await sections(page, KEY), ["Status", "Todo list", "Pull request", "Preview", "Depends on"])
      const k = KEY.slice(4)
      assert.equal(await page.locator(`${k} [data-status]`).getAttribute("data-status"), "in_progress")
      assert.deepEqual(
        [await page.locator(`${k} button`, { hasText: "In review" }).count(), await page.locator(`${k} [aria-label='Todo list'] li`).count()],
        [0, 7],
      )
      await ui.run([`wait ${KEY} >> text=2/7`, `wait ${KEY} >> text=#12`, `wait ${KEY} >> text=127.0.0.1:9/try`])
      await ui.run([`wait ${KEY} >> text=A task waiting on an answer`])
      assert.equal(await page.locator(`${k} [role=combobox], ${k} input`).count(), 0)
      await ui.run([go(ctx, `?task=${waiting.id}`), `wait ${KEY} >> text=Needs attention`])
      assert.deepEqual(await sections(page, KEY), ["Status"])
    })
  })
  test("the Details tab has the title and the description, with the rest beside them", async () => {
    const task = ctx.tasks["Finished work to look over"]
    await u(ctx, task, { description: "What was asked for." })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx, `?task=${task.id}`), `wait ${KEY}`, "click Details", `wait ${DETAILS} >> text=What was asked for.`])
      assert.deepEqual([await page.locator(KEY.slice(4)).count(), await sections(page, DETAILS)], [0, ["Title", "Description"]])
      const side = "css=aside:has(h3:text-is('Status'))"
      const beside = await sections(page, side)
      assert.deepEqual(beside.slice(0, 1), ["Status"])
      for (const title of ["Labels", "Depends on", "Preview", "Pull request", "Worktree", "Agent"]) assert.ok(beside.includes(title), `${title} in ${beside}`)
      await ui.run([`wait ${side} >> text=Delete task`])
      await page.locator(`${side.slice(4)} section:has(h3:text-is('Status')) button`, { hasText: "Needs attention" }).click()
      await h.eventually(async () => assert.equal((await getTask(ctx, task.id)).status, "needs_attention"))
      assert.ok(await page.locator("main textarea").isVisible())
    })
  })
  test("a task not started opens on its details, and an edit there is kept as the panel expands", () =>
    ctx.open(async (ui) => {
      const task = ctx.tasks["Edit this task's title and description"]
      await ui.run([go(ctx, `?task=${task.id}&side`), `wait ${DETAILS}`])
      assert.deepEqual((await sections(ui.page, DETAILS)).slice(0, 3), ["Status", "Title", "Description"])
      await ui.run(["click Edit description", "press Control+a", "type A draft to keep", "click Expand into a dialog"])
      await ui.run(["wait css=aside:has(h3:text-is('Status'))"])
      assert.deepEqual(
        [await sections(ui.page, DETAILS), await ui.page.locator(`${DETAILS.slice(4)} textarea`).inputValue()],
        [["Title", "Description"], "A draft to keep"],
      )
      await ui.run([go(ctx, `?task=${task.id}`), `wait ${DETAILS} >> text=Description`])
      assert.equal(await ui.page.locator(KEY.slice(4)).count(), 0)
    }))
})

describe("move back menu", () => {
  const ctx = h.withBoard({ seed: "demo" })
  const [DONE, TODO, ARCHIVED] = ["Merged and closed", "Try dragging this card to another column", "Shipped last week"]
  const movedTo = (title, status) =>
    h.eventually(async () => {
      const t = (await ctx.byTitle())[title]
      assert.deepEqual([t.status, t.resolution], [status, null])
    })
  test("a done task moves back to To do or Backlog from its right-click menu", () =>
    ctx.open(async (ui) => {
      await ui.run([go(ctx), `wait ${DONE}`, `rclick ${DONE}`, "click role=menuitem[name='Move to']"])
      const labels = await ui.page.locator("[role=menu] [role^=menuitem]").allTextContents()
      for (const l of ["Backlog", "To do", "In progress", "Won't fix"])
        assert.ok(
          labels.some((t) => t.includes(l)),
          `${l} in ${labels}`,
        )
      await ui.run([mClick("Backlog"), "gone [role=menu]"])
      await movedTo(DONE, "backlog")
      await ui.run(["click List view", "click css=#archived-tasks button", `wait ${ARCHIVED}`, `rclick ${ARCHIVED}`])
      await ui.run(["click role=menuitem[name='Move to']", mClick("To do")])
      await movedTo(ARCHIVED, "todo")
    }))
  test("the right-click menu and its submenu stay on a short desktop window", () =>
    ctx.open({ size: "1280x600" }, async (ui) => {
      await ui.run([go(ctx), `wait ${TODO}`, `rclick ${TODO}`, "wait [role=menu]"])
      await reachable(ui.page.locator("[role=menu]").first(), /Delete/)
      await ui.run(["click role=menuitem[name='Move to']"])
      await reachable(ui.page.locator("[role=menu] [role=menu]"), /Won't fix/)
    }))
  test("the arrow keys go into and out of the menu's submenus", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx), `wait ${TODO}`, `rclick ${TODO}`, "wait [role=menu]"])
      const focused = () => page.evaluate(() => document.activeElement?.textContent)
      assert.equal(await focused(), "Move to")
      await page.keyboard.press("ArrowRight")
      assert.match(await focused(), /To do/)
      await page.keyboard.press("ArrowLeft")
      assert.deepEqual([await focused(), await page.locator("[role=menu]").count()], ["Move to", 1])
      await page.keyboard.press("ArrowDown")
      await page.keyboard.press("ArrowDown")
      assert.equal(await focused(), "Remind me")
      await page.keyboard.press("Enter")
      assert.equal(await focused(), "In 1 hour")
      await ui.run(["press Escape", "gone [role=menu]"])
    }))
})

describe("agent-backed task actions", () => {
  const ctx = h.withBoard({ args: ["--fake-claude"], seed: "agent" })
  describe("details status start", () => {
    test("In progress from a task's Details starts its agent", async () => {
      const task = await ctx.task({ title: "Start me", description: "Say hello." })
      await ctx.open(async (ui) => {
        await ui.run([go(ctx, `?task=${task.id}`)])
        await ui.page.locator("section:has(h3:text-is('Status')) button", { hasText: "In progress" }).click()
        await ui.run(["click Thread", "wait Fake reply to:"])
      })
      await h.eventually(async () => assert.equal((await getTask(ctx, task.id)).status, "in_review"))
      assert.ok(logged(ctx, "Say hello."), "the agent was started with the task")
    })
    test("a fresh task dropped into In progress on the board starts its agent", async () => {
      await ctx.task({ title: "Drop me", description: "Say hi from the drop." })
      await ctx.open(async (ui) => {
        await ui.run([go(ctx), "wait Drop me"])
        await ui.page.locator("[data-task]", { hasText: "Drop me" }).dragTo(h.column(ui.page, "In progress"))
        await h.eventually(() => assert.ok(logged(ctx, "Say hi from the drop."), "the agent was started with the task"))
      })
    })
    test("Kanban status -> In progress from the thread sidebar starts a fresh task's agent", async () => {
      const task = await ctx.task({ title: "Sidebar start me", description: "Say hi from the sidebar." })
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([go(ctx), "wait Sidebar start me"])
        await page.getByRole("button", { name: /^Threads/ }).click()
        await page.getByRole("complementary", { name: "Thread inbox" }).getByText("Sidebar start me").click({ button: "right" })
        await page.locator("[role=menu]").getByText("Kanban status").hover()
        await page.locator("[role=menu]").getByText("In progress").click()
        await h.eventually(() => assert.ok(logged(ctx, "Say hi from the sidebar."), "the agent was started with the task"))
      })
      await h.eventually(async () => assert.equal((await getTask(ctx, task.id)).status, "in_review"))
    })
  })
  describe("worktree setup", () => {
    test("a folder that isn't ready for worktrees shows its setup thread until it is", async () => {
      const [notes, dir] = await emptyProject(ctx, "Notes", "NOTE")
      await ctx.open(async (ui) => {
        const { page } = ui
        await page.clock.install()
        await ui.run([`goto /p/${notes.id}`, "wait isn't a git repository yet", "wait Start setup thread", "gone Search tasks"])
        await ui.run(["type Call the branch trunk", "press Control+Enter", "gone Start setup thread", "wait Call the branch trunk"])
        const p = await ctx.rpc("projects.get", { id: notes.id })
        assert.ok(p.setup_task_id)
        const t = await getTask(ctx, p.setup_task_id)
        assert.deepEqual([t.project_id, t.use_worktree], [notes.id, false])
        h.git(dir, "init", "-q", "-b", "main")
        await page.clock.runFor(3000)
        await ui.run(["wait is a git repository with no commits yet", "wait Call the branch trunk"])
        h.gitCommit(dir, "first", ["--allow-empty"])
        await page.clock.runFor(3000)
        await ui.run(["gone Use without worktrees", "wait Search tasks", `wait NOTE-${t.number}`])
      })
      assert.equal((await ctx.rpc("projects.setupThread", { id: notes.id })).id, (await ctx.rpc("projects.get", { id: notes.id })).setup_task_id)
    })
    test("a project can be used without worktrees instead", async () => {
      const [plain] = await emptyProject(ctx, "Plain", "PLN")
      await ctx.open((ui) => ui.run([`goto /p/${plain.id}`, "click Use without worktrees", "gone Start setup thread", "wait Search tasks"]))
      const p = await ctx.rpc("projects.get", { id: plain.id })
      assert.deepEqual([p.use_worktrees, p.setup_task_id ?? null, await ctx.tasksOf(plain)], [false, null, []])
    })
  })
})

describe("task panel, editing and actions", () => {
  const ctx = h.withBoard()
  describe("task panel", () => {
    let task
    beforeAll(async () => {
      task = await ctx.task({ title: "A task in the panel" })
    })
    for (const [size, width] of [
      ["1900x1000", 830],
      ["900x700", 480],
    ]) {
      test(`the panel and its close button are within a ${size} window on first load`, () =>
        ctx.open({ size }, async (ui) => {
          await ui.run([go(ctx, `?task=${task.id}&side`), "wait css=h1:has-text('A task in the panel')"])
          const box = await ui.page.evaluate(() => {
            const close = document.querySelector("[title='Close (Esc)']").getBoundingClientRect()
            const panel = document.querySelector("[title='Close (Esc)']").closest(".animate-slide-in-right").getBoundingClientRect()
            return { viewport: innerWidth, scroll: document.documentElement.scrollWidth, panel: [panel.left, panel.right], close: [close.left, close.right] }
          })
          assert.deepEqual([box.scroll, box.panel[1], box.panel[1] - box.panel[0]], [box.viewport, box.viewport, width])
          assert.ok(box.close[0] >= box.panel[0] && box.close[1] <= box.viewport, JSON.stringify(box))
        }))
    }
    test("a task opens in a dialog over the board, which collapses into the side panel and back", () =>
      ctx.open(async (ui) => {
        const { page } = ui
        const panelOf = () =>
          page.evaluate(() => {
            const close = document.querySelector("[title='Close (Esc)']")
            return close.closest(".animate-slide-in-right") ? "side" : close.closest(".fixed.inset-3") ? "dialog" : "neither"
          })
        await ui.run([go(ctx), `click css=[data-task='${task.id}']`, "wait css=h1:has-text('A task in the panel')"])
        assert.deepEqual([new URL(page.url()).search, await panelOf()], [`?task=${task.id}`, "dialog"])
        await ui.run(["click Collapse into the side panel", "wait role=button[name='Expand into a dialog']"])
        assert.deepEqual([new URL(page.url()).search, await panelOf()], [`?task=${task.id}&side`, "side"])
        await ui.run(["click Expand into a dialog", "wait role=button[name='Collapse into the side panel']", "press Escape", "gone Close (Esc)"])
        assert.equal(new URL(page.url()).search, "")
      }))
  })
  describe("title rename", () => {
    const DBL = "dblclick css=h1[title='Double-click to rename']"
    test("a title that changes while it's being renamed keeps the draft", async () => {
      const task = await ctx.task({ title: "Old name" })
      await ctx.open(async (ui) => {
        const input = ui.page.locator("header input:not([aria-label='Search tasks'])")
        await ui.run([go(ctx, `?task=${task.id}`), DBL, "press Control+a", "type My preferred title"])
        await u(ctx, task, { title: "Refresh result", title_pinned: false })
        await ui.run(["wait Refresh result"])
        assert.equal(await input.inputValue(), "My preferred title")
        await ui.run(["press Enter"])
        assert.deepEqual(await savedTitle(ctx, task, "Refresh result"), ["My preferred title", true])
        await u(ctx, task, { title: "Another refresh", title_pinned: false })
        await ui.run(["wait css=h1:has-text('Another refresh')", DBL])
        assert.equal(await input.inputValue(), "Another refresh")
      })
    })
    test("a rename doesn't follow the panel to another task", async () => {
      const [a, b] = [await ctx.task({ title: "First task" }), await ctx.task({ title: "Second task" })]
      await ctx.open(async (ui) => {
        await ui.run([go(ctx, `?task=${a.id}&side`), "wait css=h1:has-text('First task')", `click css=[data-task='${b.id}']`])
        await ui.run(["wait css=h1:has-text('Second task')", DBL, "press Control+a", "type Draft for second task"])
        await ui.page.goBack()
        await ui.run(["wait css=h1:has-text('First task')"])
        assert.equal(await ui.page.locator("header input:not([aria-label='Search tasks'])").count(), 0)
        await ui.run(["press Enter"])
        await ui.page.locator(cardSel(a)).getByText("First task").waitFor()
        assert.deepEqual(await Promise.all([a, b].map(async (t) => (await getTask(ctx, t.id)).title)), ["First task", "Second task"])
      })
    })
    test("Set title… in a card's menu renames the task", async () => {
      const task = await ctx.task({ title: "Named by its prompt" })
      await ctx.open(async (ui) => {
        await ui.run([go(ctx), "rclick Named by its prompt", mClick("Set title…"), "wait [role=dialog]"])
        assert.equal(await ui.page.locator("[role=dialog] input[aria-label=Title]").inputValue(), "Named by its prompt")
        await ui.run(["press Control+a", "type Named from the menu", "press Enter", "gone [role=dialog]", "wait Named from the menu"])
        assert.deepEqual(await savedTitle(ctx, task, "Named by its prompt"), ["Named from the menu", true])
      })
    })
    test("the details' Title section renames and unpins the title", async () => {
      const task = await ctx.task({ title: "Before the details" })
      await ctx.open(async (ui) => {
        const section = "css=section:has(h3:text-is('Title'))"
        await ui.run([go(ctx, `?task=${task.id}`), "click Edit title", "press Control+a", "type Renamed in the details"])
        await ui.run(["press Escape", `gone ${section} >> input`, "click Edit title"])
        assert.equal(await ui.page.locator(`${section.slice(4)} input`).inputValue(), "Before the details")
        await ui.run(["press Control+a", "type Renamed in the details", "press Enter", `wait ${section} >> text=Set by hand`])
        assert.deepEqual(await savedTitle(ctx, task, "Before the details"), ["Renamed in the details", true])
        await ui.run([`click ${section} >> text=Unpin`, `gone ${section} >> text=Set by hand`])
        await h.eventually(async () => assert.equal((await getTask(ctx, task.id)).title_pinned, false))
      })
    })
  })
  describe("delete task", () => {
    test("a deletion that fails says so and keeps the dialog open", async () => {
      const task = await ctx.task({ title: "Stays put" })
      await ctx.open(async (ui) => {
        await h.routeRpc(ui.page, (r) =>
          r.tag === "tasks.delete" ? h.failure({ _tag: "Conflict", reason: "merging", detail: "the task is being merged" }) : undefined,
        )
        await ui.run([go(ctx, `?task=${task.id}`), "click Delete task", "wait This stops any running agent"])
        await ui.page.getByRole("button", { name: /^Delete$/ }).click()
        await ui.run(["wait the task is being merged"])
        assert.ok(await ui.page.getByRole("button", { name: /^Delete$/ }).isVisible(), "the dialog stays open")
        assert.equal((await getTask(ctx, task.id)).title, "Stays put")
      })
    })
    test("a card's menu deletes the task, closing the panel that showed it", async () => {
      const [kept, gone, open] = [
        await ctx.task({ title: "Kept open" }),
        await ctx.task({ title: "Deleted from its card" }),
        await ctx.task({ title: "Deleted while open" }),
      ]
      await ctx.open(async (ui) => {
        await ui.run([go(ctx, `?task=${kept.id}&side`), `wait ${cardSel(gone)}`, `rclick ${cardSel(gone)}`, "click role=menuitemradio[name='Delete…']"])
        await ui.run(["wait This stops any running agent", "click role=dialog >> role=button[name='Delete']", "gone role=dialog", `gone ${cardSel(gone)}`])
        assert.match(new URL(ui.page.url()).search, new RegExp(`task=${kept.id}`), "the panel on another task stays open")
        await ui.run([go(ctx, `?task=${open.id}&side`), `wait ${cardSel(open)}`, `rclick ${cardSel(open)}`, "click role=menuitemradio[name='Delete…']"])
        await ui.run(["click role=dialog >> role=button[name='Delete']", `gone ${cardSel(open)}`])
        assert.equal(new URL(ui.page.url()).pathname, `/p/${ctx.project.id}`)
        assert.doesNotMatch(new URL(ui.page.url()).search, /task=/, "its panel closed")
        await assert.rejects(getTask(ctx, gone.id))
      })
    })
  })
  describe("complete menu", () => {
    test("a failed complete from the card menu shows the error and puts the card back", async () => {
      const TITLE = "Try dragging this card to another column"
      await ctx.task({ title: TITLE, status: "todo" })
      await ctx.open(async (ui) => {
        let failing = true
        await h.routeRpc(ui.page, (r) => (r.tag === "tasks.update" && failing ? h.failure({ _tag: "Invalid", field: "status", reason: "nope" }) : undefined))
        await ui.run([go(ctx), `wait ${TITLE}`])
        const before = await columnOf(ui.page, TITLE)
        assert.ok(before)
        await ui.run([`rclick ${TITLE}`, "click role=menuitem[name='Move to']", mClick("Won't fix"), "wait nope", "gone [role=menu]"])
        await h.eventually(async () => assert.equal(await columnOf(ui.page, TITLE), before))
        assert.equal((await ctx.byTitle())[TITLE].status, "todo")
        failing = false
        await ui.run([`rclick ${TITLE}`, "click role=menuitem[name='Move to']", mClick("Not done"), "gone [role=menu]", "gone nope"])
        await h.eventually(async () => assert.deepEqual([(await ctx.byTitle())[TITLE].status, (await ctx.byTitle())[TITLE].resolution], ["done", "not_done"]))
      })
    })
  })
  describe("task refs", () => {
    test("a task key in markdown opens its task in a dialog over the board", async () => {
      const target = await ctx.task({ title: "The one referred to" })
      const key = `${ctx.project.key}-${target.number}`
      const task = await ctx.task({ title: "Refers to another", description: `See ${key}, not ${ctx.project.key}-9999 or \`${key}\`.` })
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([go(ctx, `?task=${task.id}`), "wait See"])
        const links = page.locator(".prose-chat a")
        await links.first().waitFor()
        assert.deepEqual(await links.allTextContents(), [key], "only the key of a task there is is a link")
        await links.first().click()
        await page.waitForURL((url) => url.searchParams.get("modal") === target.id)
        const url = new URL(page.url())
        assert.deepEqual([url.pathname, url.searchParams.get("task")], [`/p/${ctx.project.id}`, task.id])
        await ui.run(["wait css=[data-task-modal] >> text=The one referred to", "press Escape", "gone css=[data-task-modal]", "wait Refers to another"])
        assert.equal(new URL(page.url()).searchParams.get("task"), task.id)
      })
    })
  })
  describe("select", () => {
    test("the highlight stays on its option when the options change under it", async () => {
      const project = await ctx.projectOf("Select", "SEL")
      const [first, , waiting] = [
        await ctx.task({ title: "Older task" }, project),
        await ctx.task({ title: "Newer task" }, project),
        await ctx.task({ title: "Waiting task" }, project),
      ]
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([`goto /p/${project.id}?task=${waiting.id}`, "click Add a task it depends on…"])
        const options = page.getByRole("listbox").getByRole("option")
        assert.equal(await options.count(), 3)
        await page.keyboard.press("ArrowDown")
        await page.keyboard.press("ArrowDown")
        const combobox = page.getByRole("combobox").filter({ hasText: "Add a task it depends on…" })
        const highlighted = () => combobox.getAttribute("aria-activedescendant").then((id) => page.locator(`[id="${id}"]`).innerText())
        assert.match(await highlighted(), /Older task$/)
        await ctx.task({ title: "Brand new task" }, project)
        await h.eventually(async () => assert.equal(await options.count(), 4))
        assert.match(await highlighted(), /Older task$/)
        await page.keyboard.press("Enter")
        await h.eventually(async () => assert.deepEqual((await getTask(ctx, waiting.id)).depends_on, [first.id]))
      })
    })
  })
  describe("confirm errors", () => {
    test("a task's text field keeps what's typed while the task changes, and follows it once left", async () => {
      const task = await ctx.task({ title: "Fields" })
      await ctx.open(async (ui) => {
        const { page } = ui
        const preview = page.locator("input[placeholder^='https://… (where to try']")
        const changed = async (title, url) => {
          await u(ctx, task, { title, preview_url: url })
          await page.locator("header h1", { hasText: title }).waitFor()
        }
        await ui.run([go(ctx, `?task=${task.id}`), "wait css=input[placeholder^='https://… (where to try']"])
        await preview.click()
        await page.keyboard.type("https://typed.example")
        await changed("Fields changed", "https://agent.example")
        assert.equal(await preview.inputValue(), "https://typed.example")
        await page.keyboard.press("Enter")
        await h.eventually(async () => assert.equal(await previewOf(ctx, task), "https://typed.example", "what was typed is saved"))
        await preview.click()
        await changed("Fields changed again", "https://agent2.example")
        await page.keyboard.press("Enter")
        await h.eventually(async () => assert.equal(await preview.inputValue(), "https://agent2.example"))
        assert.equal(await previewOf(ctx, task), "https://agent2.example")
        await u(ctx, task, { title: "Fields left" })
        await page.locator("header h1", { hasText: "Fields left" }).waitFor()
        assert.equal(await previewOf(ctx, task), "https://agent2.example")
      })
    })
    test("a refused model change says so", async () => {
      const task = await ctx.task({ title: "Model" })
      await ctx.open(async (ui) => {
        const { page } = ui
        await h.routeRpc(page, (r) =>
          r.tag === "tasks.update" && r.payload?.id === task.id ? h.failure({ _tag: "Invalid", field: "", reason: "disk full" }) : undefined,
        )
        await ui.run([go(ctx, `?task=${task.id}`), "click thread"])
        const model = page.locator('[role=combobox][title="Model"]')
        await h.pick(model, "opus")
        await ui.run(["wait Couldn't change the model: disk full"])
        assert.equal(await h.pickedValue(model), "", "it shows the saved model again")
        await h.pick(model, { label: "Specific model…" })
        await page.keyboard.type("claude-opus-5-5")
        await page.keyboard.press("Enter")
        await ui.run(["wait Couldn't change the model: disk full"])
        assert.equal(await h.pickedValue(model), "", "it shows the saved model again")
      })
    })
  })
})

describe("move task to project", () => {
  let other
  const ctx = h.withBoard({
    setup: async (c) => {
      other = await c.projectOf("Shop", "SHOP")
    },
  })
  test("Move to project… in a card's menu, deleting the original", async () => {
    const task = await ctx.task({ title: "Moved from the menu", description: "The prompt that goes along.", labels: ["plan"], status: "backlog" })
    await ctx.open(async (ui) => {
      await ui.run([go(ctx), "click Backlog", "rclick Moved from the menu", mClick("Move to project…"), "wait [role=dialog] >> text=Shop"])
      await ui.run(["click [role=dialog] >> text=Delete original", "gone [role=dialog]", "wait The prompt that goes along."])
    })
    const moved = await waitIn(ctx.server, other, "Moved from the menu")
    assert.deepEqual([moved.description, moved.status, moved.labels], ["The prompt that goes along.", "backlog", ["plan"]])
    await h.eventually(async () => assert.ok(!(await ctx.tasksOf()).some((t) => t.id === task.id)))
  })
  test("Move to project… in the details, keeping the original", async () => {
    const task = await ctx.task({ title: "Copied from the details", description: "Kept in both." })
    await ctx.open(async (ui) => {
      await ui.run([go(ctx, `?task=${task.id}`), "click Details", "click Move to project…"])
      await ui.run(["click [role=dialog] >> text=Keep original", "gone [role=dialog]"])
    })
    const copy = await waitIn(ctx.server, other, "Copied from the details")
    assert.deepEqual([copy.description, copy.status, (await getTask(ctx, task.id)).title], ["Kept in both.", "todo", "Copied from the details"])
  })
  test("Move to project… to another host copies the prompt's files", async () => {
    const laptop = h.startServer()
    try {
      const away = await h.makeProject(laptop, await h.makeProfile(laptop, "Laptop"), "Away", "AWAY")
      await h.linkHost(ctx.server, laptop)
      const file = await ctx.rpc("attachments.upload", { name: "notes.txt", data: Buffer.from("hello from the hub").toString("base64") })
      await ctx.task({ title: "Moved with a file", description: `Read the notes.\n\nAttached files:\n- ${file.path}` })
      await ctx.open(async (ui) => {
        await ui.run([go(ctx), "rclick Moved with a file", mClick("Move to project…"), "click [role=dialog] >> role=combobox"])
        await ui.run(["click role=option >> text=Away", "click [role=dialog] >> text=Keep original", "gone [role=dialog]"])
      })
      const moved = await waitIn(laptop, away, "Moved with a file")
      const [text, list] = moved.description.split("\n\nAttached files:\n- ")
      assert.equal(text, "Read the notes.")
      assert.ok(list.startsWith(laptop.dataDir), `the copy is the laptop's: ${list}`)
      const [copyId, name] = list.split("/").slice(-2)
      const copy = await laptop.rpc("attachments.get", { id: copyId, name })
      assert.equal(Buffer.from(copy.data, "base64").toString(), "hello from the hub")
    } finally {
      laptop.stop()
    }
  })
})
