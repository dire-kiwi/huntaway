import assert from "node:assert/strict"
import { writeFileSync } from "node:fs"
import { join } from "node:path"
import { beforeAll, describe, test } from "vite-plus/test"
import { column, DEMO_TASKS, eventually, git, gitCommit, makeProfile, makeProject, makeTask, titles, updateTask, withBoard } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

const byId = (x, y) => x.localeCompare(y)
const go = (p, q = "") => `goto /p/${p.id}${q}`
const u = (ctx, t, patch) => updateTask(ctx.server, t, patch)
const getTask = (ctx, id) => ctx.rpc("tasks.get", { id })
const cardBy = (page, title) => page.locator("[data-task]", { hasText: title })
const filt = (s) => `click css=[role=menuitemcheckbox] >> text=${s}`
const alsoIn = (page) => page.getByRole("group", { name: "Also in" })

const seedProject = async (ctx, name, tasks = [], key) => {
  const project = await ctx.projectOf(name, key)
  const made = []
  for (const t of tasks) made.push(await ctx.task(t, project))
  return { project, tasks: made }
}
const widths = (page) =>
  page.evaluate(() =>
    Object.fromEntries([...document.querySelectorAll("section[data-status]")].map((e) => [e.dataset.status, e.getBoundingClientRect().width])),
  )
const at = async (loc, y) => {
  const b = await loc.boundingBox()
  return [b.x + 30, y === undefined ? b.y + b.height / 2 : b.y + y]
}
const viaLabel = async (page, source, label, target, dy) => {
  const [[x, y], [lx, ly]] = [await at(source), await at(label)]
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 10, y + 10, { steps: 3 })
  await page.mouse.move(lx, ly, { steps: 8 })
  await target().waitFor()
  const [tx, ty] = await at(target(), dy)
  await page.mouse.move(lx, ty, { steps: 8 })
  await page.mouse.move(tx, ty, { steps: 8 })
  await page.mouse.up()
}
const hoverOpen = async (label, el) => {
  await label.hover()
  await el.waitFor()
}
const unhover = async (page, el) => {
  await page.mouse.move(5, 600)
  await el.waitFor({ state: "hidden" })
}
const dragTop = (from, to) => from.dragTo(to, { targetPosition: { x: 30, y: 4 } })
const waitStatus = (ctx, id, s) => eventually(async () => assert.equal((await getTask(ctx, id)).status, s), 10_000)
const waitBefore = (ctx, firstId, secondId) =>
  eventually(async () => {
    const [a, b] = [await getTask(ctx, firstId), await getTask(ctx, secondId)]
    assert.equal(a.status, "ready_for_merge")
    assert.ok(a.position < b.position, JSON.stringify([b.position, a.position]))
  }, 10_000)
const todoCards = (page) => page.locator('section[data-status="todo"] [data-task]').evaluateAll((cards) => cards.map((c) => c.dataset.task))
const dragOnto = async (page, which, onto) => {
  const fire = (types) =>
    page.evaluate(
      ([from, to, events]) => {
        const cards = [...document.querySelectorAll('section[data-status="todo"] [data-task]')]
        const [src, target, dt] = [cards[from], cards[to], new DataTransfer()]
        dt.setData("text/task-id", src.dataset.task)
        const r = target.getBoundingClientRect()
        for (const type of events)
          (type === "dragstart" || type === "dragend" ? src : target).dispatchEvent(
            new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt, clientX: r.left + 10, clientY: r.top + 4 }),
          )
      },
      [which, onto, types],
    )
  for (const [ev, ms] of [
    [["dragstart", "dragenter", "dragover"], 150],
    [["dragover"], 150],
    [["drop", "dragend"], 600],
  ]) {
    await fire(ev)
    await page.waitForTimeout(ms)
  }
}
const ctrlRClick = async (page, id) => {
  await page.keyboard.down("Control")
  await page.click(`[data-task="${id}"]`, { button: "right" })
  await page.keyboard.up("Control")
}
const bar = (page, profile) =>
  page.evaluate((name) => {
    const row = [...document.querySelectorAll("nav[aria-label=Profiles] button")].find((b) => b.textContent.includes(name))
    return Object.fromEntries([...(row?.querySelectorAll("[data-status]") ?? [])].map((s) => [s.dataset.status, Number(s.textContent)]))
  }, profile)

const DRAG = "Try dragging this card to another column"
const EDIT = "Edit this task's title and description"
const REVIEW = "Finished work to look over"
const PLAN = "Plan a dark mode for the demo site"
const DIAGRAM = "How a task moves across the board"
const ARTIFACT = "A release notes card"

describe("board", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  describe("basics and auth", () => {
    test("the board shows the project's tasks by column, and New task makes one", () =>
      ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([go(ctx.project), "wait Something being worked on"])
        await column(page, "In progress").getByText("Something being worked on").waitFor()
        await column(page, "Needs attention").getByText("A task waiting on an answer").waitFor()
        await column(page, "In review").getByText(REVIEW).waitFor()
        await ui.run(["click New task", "type Write the release notes", "press Control+Enter", "gone Reads as", "wait Write the release notes"])
        await column(page, "To do").getByText("Write the release notes").waitFor()
        const made = (await ctx.byTitle())["Write the release notes"]
        assert.deepEqual([made.status, made.key], ["todo", `DEM-${made.number}`])
      }))
    test("home opens the profile's board", () =>
      ctx.open(async (ui) => {
        await ui.run(["goto /", "wait Something being worked on"])
        await ui.page.waitForURL((url) => url.pathname === "/profile/Default")
      }))
    test("without a token the token screen asks for one, and the board shows once it's given", () =>
      ctx.open({ token: "" }, async (ui) => {
        await ui.run(["goto /", "wait Access token required", "click css=input[type=password]", `type ${ctx.server.token}`, "click Connect"])
        await ui.run(["wait Something being worked on", "gone Access token required"])
      }))
    test("a ?token= in the URL signs in and is taken off it", () =>
      ctx.open({ token: "" }, async (ui) => {
        await ui.run([go(ctx.project, `?token=${ctx.server.token}`), "wait Something being worked on"])
        await eventually(() => assert.equal(new URL(ui.page.url()).search, ""))
        assert.equal(await ui.page.evaluate(() => localStorage.getItem("ia.token")), ctx.server.token)
      }))
  })
  describe("backlog column", () => {
    let project
    beforeAll(async () => {
      ;({ project } = await seedProject(ctx, "Backlog", DEMO_TASKS))
    })
    const PARKED = "An idea for later"
    test("the kanban board's Backlog column collapses, opens and takes drops", () =>
      ctx.open(async (ui) => {
        await ui.run([go(project), "wait Show the backlog (1)", `gone ${PARKED}`])
        await cardBy(ui.page, EDIT).dragTo(ui.page.getByTitle(/Show the backlog/))
        await ui.run(["wait Show the backlog (2)", `gone ${EDIT}`])
        await eventually(async () => assert.equal((await ctx.byTitle(project))[EDIT].status, "backlog"))
        await ui.run(["click Show the backlog", `wait ${PARKED}`, `wait ${EDIT}`, go(project), `wait ${PARKED}`])
        await ui.run(["click Collapse the backlog", `gone ${PARKED}`, go(project), "wait Show the backlog", `gone ${PARKED}`])
      }))
    test("a profile's board with no projects has a Backlog column that takes drops", async () => {
      const lab = await makeProfile(ctx.server, "lab")
      await ctx.rpc("tasks.create", { task: { profile_id: lab.id, title: "Old question", status: "in_review" } })
      const status = async () =>
        (await ctx.rpc("tasks.list", { filter: { _tag: "Projectless", profile_id: lab.id } })).find((t) => t.title === "Old question")?.status
      await ctx.open(async (ui) => {
        await ui.run(["goto /profile/lab", "wait Old question", "wait css=section[data-status=backlog] >> text=0"])
        await cardBy(ui.page, "Old question").dragTo(ui.page.locator("section[data-status=backlog]"))
        await ui.run(["wait Show the backlog (1)", "gone Old question"])
        await eventually(async () => assert.equal(await status(), "backlog"))
        await ui.run(["click Show the backlog", "wait Old question", "click Collapse the backlog", "gone Old question"])
      })
    })
    test("the backlog is first and starts collapsed in the board and list views", () =>
      ctx.open(async (ui) => {
        const first = () => ui.page.evaluate(() => document.querySelector("section")?.textContent)
        await ui.run([go(project), "wait Show the backlog"])
        assert.match(await first(), /^\d*Backlog$/)
        await ui.run(["click List view", "wait css=section h2", `gone ${PARKED}`])
        assert.match(await first(), /^Backlog\d+/)
        await ui.run(["click css=section >> text=Backlog", `wait ${PARKED}`, "click Board view", "wait Collapse the backlog", `wait ${PARKED}`])
        await ui.run(["click Collapse the backlog", `gone ${PARKED}`])
      }))
    test("empty To do, Backlog and Needs attention columns collapse to strips", async () => {
      const quiet = await makeProject(ctx.server, await makeProfile(ctx.server, "quiet"), "Quiet", "QUI")
      await makeTask(ctx.server, quiet, { title: "Being looked at", status: "in_review" })
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([go(quiet), "wait Being looked at", "wait To do is empty. New task in To do"])
        const before = await widths(page)
        for (const s of ["todo", "backlog", "needs_attention"]) assert.ok(before[s] < 60, `${s} is a strip`)
        for (const s of ["in_progress", "in_review", "done"]) assert.ok(before[s] > 200, `${s} is a column`)
        await ui.run(["click To do is empty. New task in To do", "wait Create task", "press Escape", "gone Create task"])
        await cardBy(page, "Being looked at").dragTo(page.locator("section[data-status=needs_attention]"))
        await eventually(async () => assert.equal((await ctx.byTitle(quiet))["Being looked at"].status, "needs_attention"))
        await eventually(async () => assert.ok((await widths(page)).needs_attention > 200))
        assert.ok((await widths(page)).in_review > 200, "In review stays a column while empty")
      })
    })
  })
  describe("board views", () => {
    let project, tasks
    beforeAll(async () => {
      ;({ project, tasks } = await seedProject(ctx, "Views", DEMO_TASKS))
    })
    test("the graph view shows the board's tasks, and the view picked stays", async () => {
      const [first, second] = [tasks.find((t) => t.title === DRAG), tasks.find((t) => t.title === EDIT)]
      await u(ctx, second, { depends_on: [first.id] })
      await ctx.open(async (ui) => {
        await ui.run([go(project), "wait Merged and closed", "click Graph view", "wait Not linked to other tasks", `wait ${REVIEW}`])
        await ui.page.waitForFunction(() => document.querySelectorAll("path[marker-end='url(#arrow-depends)']").length === 1)
        await ui.run([go(project), "wait Not linked to other tasks", "click Board view", "wait Merged and closed"])
      })
    })
    for (const view of ["live", "timeline"]) {
      test(`saved ${view} view falls back to Board`, () =>
        ctx.open(async (ui) => {
          await ui.page.addInitScript((saved) => localStorage.setItem("ia.boardView", saved), view)
          await ui.run([go(project), "wait Merged and closed"])
          assert.deepEqual([await ui.page.getByTitle(/^Live view/).count(), await ui.page.getByTitle(/^Timeline view/).count()], [0, 0])
          await ui.run(["click List view", "wait Merged and closed", "click Board view", "wait Merged and closed"])
        }))
    }
  })
  describe("board bins", () => {
    let project
    beforeAll(async () => {
      project = await ctx.projectOf("Mill", "MILL")
    })
    const makeWork = async (title) => {
      const t = await ctx.task({ title, use_worktree: true }, project)
      const { worktree_path: wt } = await ctx.rpc("git.setupWorktree", { id: t.id })
      writeFileSync(join(wt, `${t.number}.txt`), title)
      git(wt, "add", ".")
      gitCommit(wt, title)
      return t
    }
    for (const fullBrowser of [false, true]) {
      const n = fullBrowser ? " (full)" : ""
      test(`Ready for merge is a label that takes dropped tasks and shows the queue${n}`, async () => {
        const [a, b, c] = [await makeWork(`Grind the flour${n}`), await makeWork(`Sift the flour${n}`), await makeWork(`Bag the flour${n}`)]
        await ctx.open({ fullBrowser }, async (ui) => {
          const { page } = ui
          const label = page.locator("button[data-status=ready_for_merge]")
          const queue = page.locator("section[aria-label='The merge queue']")
          const card = (id) => page.locator(`[data-task="${id}"]`)
          const qCard = (id) => queue.locator(`[data-task="${id}"]`)
          await ui.run([go(project), `wait Grind the flour${n}`])
          assert.equal(await page.locator("section[data-status=ready_for_merge]").count(), 0)
          assert.match(await label.innerText(), /Ready for merge\s*0/)
          await card(a.id).dragTo(label)
          await eventually(async () => {
            const t = await getTask(ctx, a.id)
            assert.ok(t.status === "ready_for_merge" || t.merging, JSON.stringify({ status: t.status, merging: t.merging }))
          }, 10_000)
          await unhover(page, queue)
          await card(b.id).dragTo(label)
          await waitStatus(ctx, b.id, "ready_for_merge")
          await page.mouse.move(5, 600)
          await hoverOpen(label, queue)
          assert.equal(await qCard(b.id).count(), 1)
          await unhover(page, queue)
          await card(b.id).waitFor({ state: "hidden" })
          await hoverOpen(label, queue)
          await label.click()
          await page.mouse.move(5, 600)
          await queue.waitFor()
          await card(c.id).dragTo(queue)
          await waitStatus(ctx, c.id, "ready_for_merge")
          await qCard(c.id).waitFor()
          await dragTop(qCard(c.id), qCard(b.id))
          await waitBefore(ctx, c.id, b.id)
          await queue.waitFor()
          await qCard(c.id).dragTo(page.locator("section[data-status=in_review]"))
          await waitStatus(ctx, c.id, "in_review")
          await queue.waitFor()
          assert.equal(await qCard(c.id).count(), 0)
          await page.keyboard.press("Escape")
          await queue.waitFor({ state: "hidden" })
          await page.mouse.move(5, 600)
          await hoverOpen(label, queue)
          const top = await queue.locator("[data-task]").first().getAttribute("data-task")
          await unhover(page, queue)
          await viaLabel(page, card(c.id), label, () => qCard(top), 4)
          await waitBefore(ctx, c.id, top)
          await unhover(page, queue)
          await hoverOpen(label, queue)
          const ids = await queue.locator("[data-task]").evaluateAll((els) => els.map((e) => e.dataset.task))
          assert.ok(ids.length >= 2, JSON.stringify(ids))
          const [head, last] = [ids[0], ids.at(-1)]
          await dragTop(qCard(last), qCard(head))
          await waitBefore(ctx, last, head)
        })
        for (const t of [a, b, c]) await u(ctx, t, { status: "done", resolution: "wont_fix" })
      })
    }
    for (const fullBrowser of [false, true]) {
      const n = fullBrowser ? " (full)" : ""
      test(`Reminders keeps tasks waiting on a reminder out of their columns${n}`, async () => {
        const plain = async (title, patch) => {
          const t = await ctx.task({ title }, project)
          return patch ? u(ctx, t, patch) : t
        }
        const [other, waiting, due, free] = [
          await plain(`Mill the corn${n}`),
          await plain(`Ring the miller${n}`, { remind_at: new Date(Date.now() + 3 * 86400_000).toISOString() }),
          await plain(`Pay the miller${n}`, { remind_at: new Date(Date.now() - 60_000).toISOString() }),
          await plain(`Oil the wheel${n}`),
        ]
        await ctx.open({ fullBrowser }, async (ui) => {
          const { page } = ui
          const label = page.locator("button[data-bin=reminders]")
          const bin = page.locator("section[aria-label=Reminders]")
          const todo = page.locator("section[data-status=todo]")
          await ui.run([go(project), `wait Oil the wheel${n}`])
          assert.deepEqual([await todo.locator(`[data-task="${waiting.id}"]`).count(), await todo.locator(`[data-task="${due.id}"]`).count()], [0, 1])
          assert.match(await label.innerText(), /Reminders\s*2/)
          await hoverOpen(label, bin)
          assert.deepEqual(await bin.locator("[data-task]").evaluateAll((els) => els.map((e) => e.dataset.task)), [due.id, waiting.id])
          await unhover(page, bin)
          await todo.locator(`[data-task="${free.id}"]`).dragTo(label)
          await ui.run(["click Remind me tomorrow at 9:00"])
          await eventually(async () => assert.ok((await getTask(ctx, free.id)).remind_at))
          await todo.locator(`[data-task="${free.id}"]`).waitFor({ state: "detached" })
          await viaLabel(page, todo.locator(`[data-task="${other.id}"]`), label, () => bin, 30)
          await ui.run(["wait Remind me tomorrow at 9:00", "press Escape", "gone Remind me tomorrow at 9:00"])
          await unhover(page, bin)
          await label.click()
          await bin.locator(`[data-task="${waiting.id}"]`).dragTo(page.locator("section[data-status=in_progress]"))
          await eventually(async () => {
            const t = await getTask(ctx, waiting.id)
            assert.deepEqual([t.status, t.remind_at], ["in_progress", null])
          })
          await page.locator(`section[data-status=in_progress] [data-task="${waiting.id}"]`).waitFor()
        })
        for (const t of [due, free]) await u(ctx, t, { remind_at: null })
      })
    }
  })
  describe("live updates", () => {
    let project
    beforeAll(async () => {
      ;({ project } = await seedProject(ctx, "Live", DEMO_TASKS))
    })
    test("a task made, changed or deleted elsewhere shows on the board without a reload", () =>
      ctx.open(async (ui) => {
        await ui.run([go(project), "wait Something being worked on"])
        const made = await ctx.task({ title: "Made by a script", status: "in_review" }, project)
        await column(ui.page, "In review").getByText("Made by a script").waitFor()
        await u(ctx, made, { title: "Renamed by a script", status: "needs_attention" })
        await column(ui.page, "Needs attention").getByText("Renamed by a script").waitFor()
        await ctx.rpc("tasks.delete", { id: made.id })
        await ui.run(["gone Renamed by a script"])
      }))
    test("a second tab sees a task moved and created in the first", () =>
      ctx.open(async (ui) => {
        const { page, context } = ui
        const other = await context.newPage()
        await other.goto(`${ctx.server.url}/p/${project.id}`)
        await other.getByText(DRAG).waitFor()
        await ui.run([go(project), `wait ${DRAG}`])
        await cardBy(page, "Try dragging this card").dragTo(column(page, "In progress"))
        await column(other, "In progress").getByText(DRAG).waitFor()
        await eventually(async () => assert.equal((await ctx.byTitle(project))[DRAG].status, "in_progress"))
        await other.getByRole("button", { name: "New task" }).first().click()
        await other.keyboard.type("Made in the other tab")
        await other.keyboard.press("Control+Enter")
        await column(page, "To do").getByText("Made in the other tab").waitFor()
        await other.close()
      }))
  })
  describe("summary bar", () => {
    test("a task's summary is folded at the bottom of its thread, not in a tab", async () => {
      const seeded = await seedProject(ctx, "SumBar", [{ title: "Summarised task", status: "in_review" }])
      const [project, task, atTime] = [seeded.project, seeded.tasks[0], new Date().toISOString()]
      const rev0 = { thread_id: "none", state: "passed", head: "abc1234", summary: null, fixes: 0, extra_rounds: 0 }
      const sum0 = { thread_id: "none", label: "", state: "done", head: "abc1234", updated_at: atTime }
      const extra = {
        review: { ...rev0, issues: [], reviewers: [], updated_at: atTime },
        summaries: [{ ...sum0, text: "## The login form\n\nIt now **checks** the email address before sending it." }],
      }
      const dress = (t) => (t.title !== "Summarised task" ? t : { ...t, ...extra })
      await ctx.open(async (ui) => {
        await routeSockets(ui.page, {
          rewrite: (tag, v) =>
            tag !== "board.watch" ? v : v.type === "snapshot" ? { ...v, tasks: v.tasks.map(dress) } : v.type === "task" ? { ...v, task: dress(v.task) } : v,
        })
        await ui.run([go(project, `?task=${task.id}`), "wait [data-summary-bar=folded]", "wait [data-thread]"])
        const summaryBar = ui.page.locator("[data-summary-bar]")
        assert.match(await summaryBar.innerText(), /Summary of the changes\s+· The login form/)
        assert.equal(await ui.page.getByRole("button", { name: "Summary", exact: true }).count(), 0)
        await ui.run(["click Show the summary of the changes", "wait [data-summary-bar=open]", "wait Summarise again"])
        assert.match(await summaryBar.innerText(), /It now checks the email address before sending it\./)
        await ui.run(["click Fold the summary", "wait [data-summary-bar=folded]", "gone Summarise again"])
      })
    })
  })
  describe("self drop", () => {
    test("a card dropped on itself stays where it is", async () => {
      const { project } = await seedProject(ctx, "SelfDrop", [
        { title: "First card", status: "todo" },
        { title: "Second card", status: "todo" },
        { title: "Third card" },
      ])
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.run([go(project), "wait Third card"])
        const before = await todoCards(page)
        assert.equal(before.length, 3)
        const saved = await ctx.byTitle(project)
        await dragOnto(page, 1, 1)
        assert.deepEqual(await todoCards(page), before, "the order after a self-drop")
        const after = await ctx.byTitle(project)
        for (const [title, t] of Object.entries(saved)) assert.equal(after[title].updated_at, t.updated_at, `${title} is unchanged`)
        await dragOnto(page, 1, 0)
        assert.deepEqual(await todoCards(page), [before[1], before[0], before[2]])
        const order = Object.values(await ctx.byTitle(project))
          .filter((t) => t.status === "todo")
          .toSorted((a, b) => a.position - b.position)
          .map((t) => t.id)
        assert.deepEqual(order, [before[1], before[0], before[2]], "a real move is saved")
      })
    })
  })
  describe("archived tasks", () => {
    test("tasks done for two days are archived, in the list view only", async () => {
      const [OLD, RECENT] = ["Shipped last week", "Merged and closed"]
      const { project } = await seedProject(ctx, "Archived", DEMO_TASKS)
      const old = await ctx.task({ title: OLD, status: "done" }, project)
      await u(ctx, old, { done_at: new Date(Date.now() - 3 * 24 * 3600_000).toISOString() })
      await ctx.open(async (ui) => {
        await ui.run([go(project), `wait ${RECENT}`, "wait 1 archived", `gone ${OLD}`, "click 1 archived", `wait ${OLD}`, "click List view"])
        await ui.run(["click css=#archived-tasks button", `gone ${OLD}`, go(project), "wait css=#archived-tasks", `gone ${OLD}`])
        await ui.run(["click css=#archived-tasks button", `wait ${OLD}`, go(project), `wait ${OLD}`])
        assert.match(await ui.page.locator("#archived-tasks").textContent(), /^Archived1/)
        await cardBy(ui.page, OLD).dragTo(cardBy(ui.page, RECENT))
        await ui.page.waitForFunction(() => (document.querySelector("#archived-tasks")?.textContent ?? "").startsWith("Archived0"))
        const done = await eventually(async () => {
          const t = (await ctx.byTitle(project))[OLD]
          assert.ok(Date.now() - Date.parse(t.done_at) < 60_000, t.done_at)
          return t
        })
        assert.equal(done.status, "done")
        await ui.run(["click Board view", `wait ${OLD}`, "gone 1 archived"])
      })
    })
  })
  describe("graph picks", () => {
    let project, sp, a, b
    beforeAll(async () => {
      project = await ctx.projectOf("GraphPicks")
      sp = await ctx.task({ title: "Checkout rework", status: "todo" }, project)
      a = await ctx.task({ title: "Child alpha", status: "todo", merges_into: sp.id }, project)
      b = await ctx.task({ title: "Child beta", status: "todo", merges_into: sp.id }, project)
    })
    test("the graph's linked tasks can be picked and put in a pen", () =>
      ctx.open(async (ui) => {
        const penIds = async (name) => {
          const pen = (await ctx.rpc("pens.list", { profile_id: ctx.profile.id })).find((p) => p.name === name)
          const ids = []
          for (const t of [sp, a, b]) if (pen && (await getTask(ctx, t.id)).pen_id === pen.id) ids.push(t.id)
          return ids.toSorted(byId)
        }
        await ui.run([go(project), "wait Checkout rework", "click Graph view", "wait Child alpha", "wait Child beta"])
        await ctrlRClick(ui.page, b.id)
        await ui.run(["wait 1 task picked"])
        await ctrlRClick(ui.page, a.id)
        await ctrlRClick(ui.page, sp.id)
        await ui.run(["wait 3 tasks picked"])
        await ui.page.click("[data-selection-bar] >> text=Pen")
        await ui.run(["click New pen… (3 picked)", "type Checkout", "press Enter", "gone Create pen", "gone 3 tasks picked"])
        await eventually(async () => assert.deepEqual(await penIds("Checkout"), [sp.id, a.id, b.id].toSorted(byId)))
      }))
    test("the graph's linked tasks follow the status filter", async () => {
      await u(ctx, a, { status: "done" })
      await u(ctx, sp, { status: "in_review" })
      await ctx.open(async (ui) => {
        await ui.run([go(project), "wait Checkout rework", "click Graph view", "wait Child alpha", "wait Child beta"])
        const only = (id) =>
          ui.page.waitForFunction((want) => document.querySelectorAll("[data-task]").length === 1 && !!document.querySelector(`[data-task="${want}"]`), id)
        const toggle = (status) => ui.run(["click Filter", filt(status), "press Escape"])
        await toggle("Done")
        await only(a.id)
        await toggle("Done")
        await toggle("In review")
        await only(sp.id)
      })
    })
  })
})

describe("board query", () => {
  const ctx = withBoard({
    tasks: [...DEMO_TASKS, { title: DIAGRAM, status: "in_review", labels: ["diagram"] }, { title: ARTIFACT, status: "in_review", labels: ["artifact"] }],
  })
  test("the search lists the board's tasks it finds, and opens one in the board's panel", () =>
    ctx.open(async (ui) => {
      await ui.run([go(ctx.project), "wait Something being worked on", "press /", "type dark mode", "wait Tasks found"])
      const hits = await ui.page.getByRole("listbox", { name: "Tasks found" }).getByRole("option").allTextContents()
      assert.equal(hits.length, 1)
      assert.match(hits[0], /DEM-\d+Plan a dark mode for the demo siteIn review/)
      await ui.run(["wait Something being worked on", "gone of 10 tasks", "press Enter", "gone Tasks found"])
      const plan = (await ctx.byTitle())[PLAN]
      await ui.page.waitForURL((url) => url.pathname === `/p/${ctx.project.id}` && url.searchParams.get("task") === plan.id)
    }))
  test("filters leave out columns and cards, and come off one by one", () =>
    ctx.open(async (ui) => {
      await ui.run([go(ctx.project), "wait Something being worked on", "click Filter", filt("In review"), filt("Plan"), filt("Diagram"), "press Escape"])
      await ui.run(["gone Has a reminder", "wait 2 of 10 tasks", "gone Something being worked on", "gone Show the backlog"])
      await ui.run([`gone ${ARTIFACT}`, "wait Plan a dark mode"])
      assert.deepEqual([await titles(ui.page, "In review"), await ui.page.locator("section").count()], [[PLAN, DIAGRAM], 1])
      await ui.page.locator("span:has(> button[title='Remove this filter'])", { hasText: "In review" }).getByTitle("Remove this filter").click()
      await ui.run(["wait 2 of 10 tasks", "wait Backlog is empty. New task in Backlog", "gone Something being worked on"])
      await ui.run(["click Clear all", "wait Something being worked on", "gone of 10 tasks"])
    }))
  test("a task dropped under a filtered column goes after its last card shown", async () => {
    const drag = (await ctx.byTitle())[DRAG]
    await u(ctx, drag, { labels: ["plan"] })
    await ctx.open(async (ui) => {
      await ui.run([go(ctx.project), "wait Something being worked on", "click Filter", filt("Diagram"), filt("Plan"), "press Escape"])
      await ui.run(["gone Has a reminder", `gone ${ARTIFACT}`])
      const review = column(ui.page, "In review")
      await cardBy(ui.page, "Try dragging this card").dragTo(review, { targetPosition: { x: 100, y: 600 } })
      await review.locator("[data-task]", { hasText: "Try dragging this card" }).waitFor()
      await ui.run(["click Clear all", `wait ${ARTIFACT}`])
      assert.deepEqual(await titles(ui.page, "In review"), [REVIEW, PLAN, DIAGRAM, DRAG, ARTIFACT])
      await eventually(async () => assert.equal((await ctx.byTitle())[DRAG].status, "in_review"))
    })
    await u(ctx, drag, { labels: [], status: "todo" })
  })
  test("a sort orders the columns, and a drop then only changes the column", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx.project), "wait Something being worked on", "click Sort", "click Title", "wait css=button[title^='Sorted by title']"])
      const sorted = [ARTIFACT, REVIEW, DIAGRAM, PLAN]
      assert.deepEqual(await titles(page, "In review"), sorted)
      const before = await ctx.byTitle()
      await cardBy(page, "Plan a dark mode").dragTo(cardBy(page, ARTIFACT))
      await page.waitForTimeout(300)
      assert.deepEqual(await titles(page, "In review"), sorted)
      const after = await ctx.byTitle()
      for (const title of sorted) assert.equal(after[title].position, before[title].position, title)
      await cardBy(page, ARTIFACT).dragTo(cardBy(page, "Edit this task's title"))
      await column(page, "To do").locator("[data-task]", { hasText: ARTIFACT }).waitFor()
      assert.deepEqual(await titles(page, "To do"), [ARTIFACT, EDIT, DRAG])
      const moved = await eventually(async () => {
        const t = await ctx.byTitle()
        assert.equal(t[ARTIFACT].status, "todo")
        return t
      })
      assert.ok(moved[ARTIFACT].position > moved[EDIT].position)
      await ui.run([go(ctx.project), "wait css=button[title^='Sorted by title']", "click Sort", "click Manual", "wait css=button[title^='Sort the board']"])
      assert.deepEqual(await titles(page, "To do"), [EDIT, DRAG, ARTIFACT])
    }))
  test("the search lists 20 tasks at most, and a tap opens one on a phone", async () => {
    const made = []
    for (let i = 0; i < 23; i++) made.push(await ctx.task({ title: `Bulk search task ${i}`, status: "backlog" }))
    await ctx.open({ size: "390x844", touch: true }, async (ui) => {
      await ui.run([go(ctx.project), "click Search tasks", "type bulk search", "wait 3 more"])
      assert.equal(await ui.page.getByRole("option").count(), 20)
      await ui.page.getByRole("option", { name: /Bulk search task 7\b/ }).tap()
      const t = made.find((m) => m.title === "Bulk search task 7")
      await ui.page.waitForURL((url) => url.searchParams.get("task") === t.id)
    })
    for (const t of made) await ctx.rpc("tasks.delete", { id: t.id })
  })
})

describe("profile board", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  test("a profile's board has its tasks from every project, and its bar leaves out empty columns", async () => {
    const site = await makeProject(ctx.server, await makeProfile(ctx.server, "work"), "Site", "SITE")
    await makeTask(ctx.server, site, { title: "Ship the site", status: "ready_for_merge" })
    await ctx.open(async (ui) => {
      await ui.run(["goto /inbox", `wait ${REVIEW}`])
      assert.deepEqual([new URL(ui.page.url()).pathname, await ui.page.getByText("Ship the site").count()], ["/profile/Default", 0])
      assert.deepEqual(await bar(ui.page, "Default"), { in_progress: 1, needs_attention: 1, in_review: 2 })
      assert.deepEqual(await bar(ui.page, "work"), { ready_for_merge: 1 })
      await ui.run(["click css=nav[aria-label=Profiles] >> text=work", `gone ${REVIEW}`, "click button[data-status=ready_for_merge]", "wait Ship the site"])
      assert.equal(new URL(ui.page.url()).pathname, "/profile/work")
    })
  })
  test("a profile with no projects on a host that can't run agents shows all its columns", async () => {
    const lab = await makeProfile(ctx.server, "lab")
    await ctx.rpc("tasks.create", { task: { profile_id: lab.id, title: "Old question", status: "in_review" } })
    await ctx.rpc("tasks.create", { task: { profile_id: lab.id, title: "Old chat", status: "done" } })
    await ctx.open(async (ui) => {
      await ui.run(["goto /profile/lab", "wait Old question", "wait Old chat"])
      assert.deepEqual(await bar(ui.page, "lab"), { in_review: 1 })
      assert.equal(await ui.page.locator("role=button[name=/New task/]").count(), 0)
    })
  })
})

describe("task sets", () => {
  let shop, api, web
  const ctx = withBoard({
    seed: "none",
    setup: async (c) => {
      c.profile = await makeProfile(c.server)
      ;[shop, api, web] = [await c.projectOf("Shop", "SHOP"), await c.projectOf("Api", "API"), await c.projectOf("Web", "WEB")]
      await makeProject(c.server, await makeProfile(c.server, "Work"), "Elsewhere", "ELSE")
    },
  })
  test("Also in makes a set: its cards say 1 of 3, the lead marked, and Details lists the set", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(shop), "click New task", "wait Reads as", "type Add a status endpoint and show it."])
      await page.getByRole("switch", { name: "Also in other projects" }).click()
      assert.deepEqual(await alsoIn(page).getByRole("button").allInnerTexts(), ["API\nApi", "WEB\nWeb"])
      await alsoIn(page).getByRole("button", { name: /Api/ }).click()
      const desc = page.getByRole("textbox", { name: "Description" })
      await desc.fill("Add a status endpoint and show it. from:main ")
      await alsoIn(page).waitFor({ state: "detached" })
      await page.getByRole("switch", { name: "Also in other projects" }).waitFor({ state: "detached" })
      await desc.fill("Add a status endpoint and show it.")
      await alsoIn(page).waitFor()
      assert.equal(await alsoIn(page).locator("[aria-pressed=true]").count(), 0)
      await alsoIn(page).getByRole("button", { name: /Api/ }).click()
      await alsoIn(page).getByRole("button", { name: /Web/ }).click()
      const create = page.getByRole("button", { name: /^Create task/ })
      assert.equal(await create.isDisabled(), true)
      await page.getByRole("textbox", { name: "Set title" }).fill("Status endpoint")
      await create.click()
      await ui.run(["gone Reads as", "wait Status endpoint"])
    })
    const [[lead], [apiTask], [webTask]] = await Promise.all([shop, api, web].map((p) => ctx.tasksOf(p)))
    assert.deepEqual([lead.title, lead.lead_id, apiTask.lead_id, webTask.lead_id], ["Status endpoint", null, lead.id, lead.id])

    await ctx.open(async (ui) => {
      const { page } = ui
      const badgeOf = (t) => page.locator(`[data-task="${t.id}"] [data-set]`)
      await ui.run([go(shop), "wait Status endpoint"])
      assert.equal(await badgeOf(lead).getAttribute("data-set"), "1 of 3")
      assert.match(await badgeOf(lead).getAttribute("title"), /^The lead of a set .*: SHOP-1 \(Shop\), the lead, API-1 \(Api\), WEB-1 \(Web\)$/)
      await ui.run([go(web), "wait Status endpoint"])
      assert.equal(await badgeOf(webTask).getAttribute("data-set"), "3 of 3")
      assert.match(await badgeOf(webTask).getAttribute("title"), /^In a set /)
      await ui.run([go(web, `?task=${webTask.id}`), "click Details", "wait 3 repositories"])
      assert.deepEqual(
        (await page.locator("[data-set-task]").allInnerTexts()).map((t) => t.replace(/\s+/g, " ").trim()),
        ["SHOP-1 Shop lead To do", "API-1 Api To do", "WEB-1 Web To do"],
      )
      assert.equal(await page.locator("[data-set-task='WEB-1']").getAttribute("aria-current"), "true")
      await page.locator("[data-set-task='API-1']").click()
      await page.waitForURL((url) => url.searchParams.get("task") === apiTask.id)
      await page.locator("[data-set-task='API-1'][aria-current=true]").waitFor()
    })
  })
  test("Also in isn't offered for a scratch task, or without a worktree", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      const toggle = page.getByRole("switch", { name: "Also in other projects" })
      await ui.run([go(shop), "click New task", "wait Reads as", "type A thing to try"])
      await toggle.waitFor()
      await page.getByRole("switch", { name: "Own git worktree" }).click()
      await toggle.waitFor({ state: "detached" })
      await page.getByRole("switch", { name: "Own git worktree" }).click()
      await toggle.waitFor()
      await page.getByRole("textbox", { name: "Description" }).fill("/scratch A thing to try")
      await toggle.waitFor({ state: "detached" })
    }))
  test("a set made on a pen's tab is all in that pen", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /profile/Default", "click New pen", "type Release", "press Enter", "gone Create pen", "wait role=tab[name=/^Release/]"])
      await ui.run(["click New task", "wait Reads as", "press Escape", "type Write the release notes."])
      await page.getByRole("switch", { name: "Also in other projects" }).click()
      for (const b of await alsoIn(page).getByRole("button").all()) await b.click()
      await page.getByRole("textbox", { name: "Set title" }).fill("Release notes")
      await ui.run(["wait in the Release pen"])
      await page.getByRole("button", { name: /^Create task/ }).click()
      await ui.run(["gone Reads as"])
    })
    const pens = await ctx.rpc("pens.list", { profile_id: ctx.profile.id })
    const release = pens.find((p) => p.name === "Release")
    assert.ok(release && !pens.some((p) => p.name === "Release notes"))
    await eventually(async () => {
      const set = (await Promise.all([shop, api, web].map((p) => ctx.tasksOf(p)))).flat().filter((t) => t.title === "Release notes")
      assert.deepEqual(
        set.map((t) => t.pen_id),
        [release.id, release.id, release.id],
      )
    })
  })
})
