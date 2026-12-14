import assert from "node:assert/strict"
import { describe, test } from "vite-plus/test"
import {
  DEMO_TASKS,
  eventually,
  failure,
  gate,
  routeRpc,
  seedBoard,
  seedThread,
  startServer,
  success,
  threadScroller,
  updateTask,
  withBoard,
  withBrowser,
} from "./harness.mjs"

const PHONE = { size: "390x844", touch: true }
const dialogs = (page) => page.locator("[role=dialog]").count()
const frames = (page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
const composerOf = (page) => page.locator("textarea[placeholder='Add extra instructions, or press Enter to start']")
const draftsOf = (page, id) => page.evaluate((taskId) => Object.keys(localStorage).filter((k) => k.includes(taskId)).length, id)
const longThread = (task, n = 80) => [
  { id: "legacy:1", type: "user_message", text: "Talk for a while." },
  ...Array.from({ length: n }, (_, i) => ({ id: `legacy:${i + 2}:0`, type: "assistant_message", text: `Line ${i + 1} of ${task.id.slice(0, 4)}.` })),
]
const inView = (page, name) =>
  page
    .getByRole("dialog")
    .getByRole("button", { name })
    .evaluate((b) => {
      const r = b.getBoundingClientRect()
      return r.top >= 0 && r.bottom <= window.innerHeight
    })

function cardOnScreen(text) {
  const el = [...document.querySelectorAll("[data-task]")].find((e) => e.textContent.includes(text))
  if (!el) return false
  const r = el.getBoundingClientRect()
  if (!(r.width > 0 && r.left >= 0 && r.right <= innerWidth && r.top < innerHeight)) return false
  const col = el.closest("[role=tabpanel]")
  return !col || Math.abs(col.getBoundingClientRect().left - col.parentElement.getBoundingClientRect().left) < 1
}
const onScreen = (page, text) => page.evaluate(cardOnScreen, text)
const untilOnScreen = (page, text) => page.waitForFunction(cardOnScreen, text, { timeout: 5000 })
const tabSel = (name) => `role=tab[name=/^${name}/][selected=true]`
const btn = (page, name) => page.getByRole("button", { name, exact: true })

async function reachable(page, item) {
  await item.scrollIntoViewIfNeeded()
  const [menu, r] = await Promise.all([page.getByRole("menu").boundingBox(), item.boundingBox()])
  assert.ok(menu.y >= 0 && menu.y + menu.height <= 844)
  assert.ok(r.y >= menu.y && r.y + r.height <= menu.y + menu.height + 1)
}

async function seedDemoTasks(ctx, project = ctx.project) {
  const tasks = []
  for (const t of DEMO_TASKS) tasks.push(await ctx.task(t, project))
  return tasks
}

async function switchTask(page, run, task, openThread = true) {
  await page.locator(`[data-task="${task.id}"]`).click()
  await page.locator("header").getByText(task.title).first().waitFor()
  if (openThread) await run(["click thread"])
}

async function toAndBack({ page, run }, task, other) {
  await switchTask(page, run, other)
  assert.equal(await composerOf(page).inputValue(), "")
  await switchTask(page, run, task)
}

describe("narrow layout", () => {
  const TODO = "Edit this task's title and description"
  const OTHER_TODO = "Try dragging this card to another column"
  const ATTENTION = "A task waiting on an answer"
  const REVIEW = "Finished work to look over"
  const ARCHIVED = "Shipped last week"

  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: "agent",
    setup: async (c) => {
      c.tasks = await seedDemoTasks(c)
      const old = await c.task({ title: ARCHIVED, status: "done" })
      await updateTask(c.server, old, { done_at: new Date(Date.now() - 3 * 24 * 3600_000).toISOString() })
    },
  })

  const openCol = async ({ page, run }, col, card, extra = []) => {
    await run([`goto /p/${ctx.project.id}`, `click role=tab[name=/^${col}/]`])
    if (card) await untilOnScreen(page, card)
    if (extra.length) await run(extra)
  }
  test("on a phone the sidebar is a drawer", () =>
    ctx.open(PHONE, async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "wait role=tablist[name='Columns']"])
      assert.equal(await btn(page, "Settings").isVisible(), false)
      await run(["click Menu", "wait role=button[name='Settings's]"])
      await page.mouse.click(370, 400)
      await run([
        "gone role=button[name='Settings's]",
        "click Menu",
        "wait role=button[name='Settings's]",
        "press Escape",
        "gone role=button[name='Settings's]",
      ])
      await run(["click Menu", "click role=button[name='Settings's]", "wait role=heading[name='Settings']", "gone role=button[name='Analytics']"])
      assert.equal(new URL(page.url()).pathname, "/settings")
      await run(["click Menu", "click role=button[name='Analytics']", "wait role=heading[name='Analytics']"])
    }))
  test("on a phone the board shows one column at a time", () =>
    ctx.open(PHONE, async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "wait role=tablist[name='Columns']"])
      assert.match(await page.getByRole("tab", { selected: true }).textContent(), /^\W*Needs attention1$/)
      await untilOnScreen(page, ATTENTION)
      assert.equal(await onScreen(page, TODO), false)
      await run(["click role=tab[name=/^To do/]"])
      await untilOnScreen(page, TODO)
      assert.equal(await onScreen(page, ATTENTION), false)
      await page.evaluate(() => {
        const el = document.querySelector("[role=tabpanel]").parentElement
        el.scrollTo({ left: el.scrollLeft + el.clientWidth, behavior: "instant" })
      })
      await run([`wait ${tabSel("In progress")}`, `goto /p/${ctx.project.id}`, `wait ${tabSel("In progress")}`])
      await untilOnScreen(page, "Something being worked on")
      await run(["goto /profile/Default", `wait ${tabSel("Needs attention")}`, "click role=tab[name=/^Backlog/]"])
      await run([`wait ${tabSel("Backlog")}`, `goto /p/${ctx.project.id}`, `wait ${tabSel("In progress")}`])
    }))
  test("on a phone a card's menu moves it to another column", () =>
    ctx.open(PHONE, async (ui) => {
      const { page, run } = ui
      const todo = ctx.tasks.find((t) => t.title === TODO)
      await openCol(ui, "To do", TODO, [`click [aria-label="Move ${TODO} to…"]`, "wait role=menu"])
      assert.ok((await page.getByRole("menu").textContent()).startsWith(`Move ${ctx.project.key}-${todo.number} to`))
      const box = await page.getByRole("menu").boundingBox()
      assert.ok(box.x >= 0 && box.x + box.width <= 390)
      await run(["click role=menuitemradio[name='In review']", "gone role=menu", "wait role=tab[name=/^In review\\s*3$/]"])
      assert.equal((await ctx.byTitle())[TODO].status, "in_review")
      await run(["click role=tab[name=/^In review/]"])
      await untilOnScreen(page, TODO)
      await untilOnScreen(page, REVIEW)
    }))
  test("on a phone a column picked above the board is the one shown, however slowly the board scrolls to it", () =>
    ctx.open(PHONE, async (ui) => {
      const { page, run } = ui
      await openCol(ui, "Needs attention", ATTENTION)
      await page.evaluate(() => {
        const el = document.querySelector("[role=tabpanel]").parentElement
        const scrollTo = el.scrollTo.bind(el)
        el.scrollTo = (o) => (o?.behavior === "smooth" ? setTimeout(() => (scrollTo(o), (window.slowScrolled = true)), 1000) : scrollTo(o))
      })
      await run(["click role=tab[name=/^In review/]"])
      await untilOnScreen(page, REVIEW)
      await page.waitForFunction(() => window.slowScrolled === true)
      await frames(page)
      assert.ok(await onScreen(page, REVIEW))
      assert.equal(await page.getByRole("tab", { selected: true }).textContent(), await page.getByRole("tab", { name: /^In review/ }).textContent())
    }))
  test("on a phone a task opens full screen with a back button", () =>
    ctx.open(PHONE, async (ui) => {
      const { page, run } = ui
      await openCol(ui, "Needs attention", ATTENTION, [`click ${ATTENTION}`, "wait role=button[name='Back']"])
      assert.ok(new URL(page.url()).searchParams.get("task"))
      assert.equal(Math.round((await page.locator("main").first().boundingBox()).width), 390)
      assert.equal(await page.getByTitle("Expand").count(), 0)
      await run(["click Add extra instructions", "type first line", "press Enter", "type second line"])
      assert.equal(await page.locator("textarea").inputValue(), "first line\nsecond line")
      assert.equal(await page.locator("button[title^='Send']").getAttribute("title"), "Send")
      await run(["click role=button[name='Back']", "gone role=button[name='Back']", "wait role=tablist[name='Columns']"])
      assert.equal(new URL(page.url()).searchParams.get("task"), null)
    }))
  test("on a phone a task's Start button is on screen", () =>
    ctx.open(PHONE, async (ui) => {
      await openCol(ui, "To do", OTHER_TODO, [`click ${OTHER_TODO}`, "wait role=button[name='Back']"])
      const start = await btn(ui.page, "Start").boundingBox()
      const tabs = await btn(ui.page, "details").boundingBox()
      assert.ok(start && start.x >= 0 && start.x + start.width <= 390 && start.y < 48 && tabs.x + tabs.width <= 390)
    }))
  test("on a phone a card's menu brings an archived task back into Done", () =>
    ctx.open(PHONE, async ({ page, run }) => {
      await run([
        `goto /p/${ctx.project.id}`,
        "click role=tab[name=/^Done/]",
        "click 1 archived",
        `wait ${ARCHIVED}`,
        `click [aria-label="Move ${ARCHIVED} to…"]`,
      ])
      const done = page.getByRole("menuitemradio", { name: /^\W*Done$/ })
      assert.equal(await done.getAttribute("aria-checked"), "false")
      await done.click()
      await run(["gone role=menu", "wait Tasks done for two days move here"])
      const task = (await ctx.byTitle())[ARCHIVED]
      assert.ok(task.status === "done" && Date.now() - Date.parse(task.done_at) < 60_000)
    }))
  test("on a phone the new task dialog fits the screen", () =>
    ctx.open(PHONE, async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "click role=button[name='New task']", "wait Create task"])
      const box = await page.getByRole("dialog").boundingBox()
      assert.ok(box.x >= 0 && box.x + box.width <= 390)
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390)
    }))
  test("the desktop layout is as it was", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, `wait ${TODO}`])
      assert.ok((await btn(page, "Settings").isVisible()) && (await onScreen(page, TODO)) && (await onScreen(page, ATTENTION)))
      assert.equal(await btn(page, "Menu").count(), 0)
      assert.equal(await page.getByRole("tablist", { name: "Columns" }).count(), 0)
      assert.equal(await page.locator(`[aria-label="Move ${TODO} to…"]`).isVisible(), false)
      await run([`click ${ATTENTION}`, "wait role=button[name='Collapse into the side panel']"])
      assert.equal(await btn(page, "Back").count(), 0)
      assert.equal(await page.locator("button[title^='Send']").getAttribute("title"), "Send (Enter)")
    }))
  test("a tablet has menu buttons on its cards, and a task view wide enough to use", () =>
    ctx.open({ size: "820x1180", touch: true }, async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, `wait ${TODO}`])
      assert.equal(await page.getByRole("tablist", { name: "Columns" }).count(), 0)
      assert.ok(await page.locator(`[aria-label="Move ${TODO} to…"]`).isVisible())
      await run([`click ${ATTENTION}`, "wait role=button[name='Collapse into the side panel']"])
      assert.ok((await page.locator("main").first().boundingBox()).width >= 470)
    }))
  test("on a phone a card's menu reaches every item with a submenu open in place", () =>
    ctx.open(PHONE, async (ui) => {
      const { page, run } = ui
      await openCol(ui, "To do", OTHER_TODO, [
        `click [aria-label="Move ${OTHER_TODO} to…"]`,
        "wait role=menu",
        "click role=menuitem[name='Remind me']",
        "wait At…",
      ])
      const menu = page.getByRole("menu")
      await reachable(page, menu.getByRole("menuitemradio", { name: "At…" }))
      await reachable(page, menu.getByRole("menuitemradio", { name: "Delete…" }))
      await run(["click role=menuitem[name='Pen']", "gone At…", "wait New pen…"])
      await reachable(page, menu.getByRole("menuitemradio", { name: "New pen…" }))
      await reachable(page, menu.getByRole("menuitemradio", { name: "Delete…" }))
      await run(["press Escape", "gone role=menu"])
    }))
})

describe("ui polish", () => {
  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: "agent",
    setup: async (c) => {
      c.tasks = await seedDemoTasks(c)
    },
  })
  const byTitle = (prefix) => ctx.tasks.find((t) => t.title.startsWith(prefix))
  test("a click on a dialog's backdrop closes it only when nothing typed would be lost", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "wait Try dragging this card", "click New task", "wait [role=dialog]"])
      const field = await page.locator("[role=dialog] textarea").first().boundingBox()
      await page.mouse.move(field.x + 10, field.y + 10)
      await page.mouse.down()
      await page.mouse.move(20, 500, { steps: 5 })
      await page.mouse.up()
      await frames(page)
      assert.equal(await dialogs(page), 1)
      await page.locator("[role=dialog] textarea").first().click()
      await page.keyboard.type("Half a title")
      await page.mouse.click(20, 500)
      await frames(page)
      assert.equal(await dialogs(page), 1)
      await page.locator("[role=dialog] textarea").first().click()
      for (let i = 0; i < "Half a title".length; i++) await page.keyboard.press("Backspace")
      await page.mouse.click(20, 500)
      await run(["gone [role=dialog]"])
    }))
  test("toggles are switches to screen readers", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "click New task", "wait [role=dialog]"])
      const sw = page.locator("[role=dialog] [role=switch]").first()
      const was = await sw.getAttribute("aria-checked")
      assert.ok(was === "true" || was === "false")
      await sw.click()
      assert.equal(await sw.getAttribute("aria-checked"), was === "true" ? "false" : "true")
    }))
  test("a board that doesn't hand out its token isn't asked for it again once known", () =>
    ctx.open(async ({ page, run }) => {
      const calls = await routeRpc(page)
      const asked = () => calls.filter((c) => c.tag === "public.openToken").length
      await run([`goto /p/${ctx.project.id}`, "wait Try dragging this card"])
      await page.waitForFunction(() => localStorage.getItem("ia.openBoard") === "0")
      assert.equal(asked(), 1)
      await run([`goto /p/${ctx.project.id}`, "wait Try dragging this card"])
      assert.equal(asked(), 1)
    }))
  test("a phone's task header keeps Start on screen", () =>
    ctx.open(PHONE, async ({ page, run }) => {
      const todo = byTitle("Try dragging this card")
      await run([`goto /p/${ctx.project.id}?task=${todo.id}`, "wait role=button[name='Back']"])
      const start = await btn(page, "Start").boundingBox()
      assert.ok(start && start.x >= 0 && start.x + start.width <= 390)
    }))
  test("another task's thread opens at its latest message, not where the last one was scrolled to", () => {
    const a = byTitle("A task waiting on an answer")
    const b = byTitle("Finished work to look over")
    seedThread(ctx.server, a, longThread(a))
    seedThread(ctx.server, b, longThread(b))
    return ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}?task=${a.id}`, `wait Line 80 of ${a.id.slice(0, 4)}.`])
      await threadScroller(page).evaluate((el) => (el.scrollTop = 0))
      await eventually(async () => assert.equal(await threadScroller(page).evaluate((el) => el.scrollTop), 0))
      await page.evaluate((id) => (history.pushState(null, "", `${location.pathname}?task=${id}`), dispatchEvent(new PopStateEvent("popstate"))), b.id)
      await run([`wait Line 80 of ${b.id.slice(0, 4)}.`])
      await eventually(async () => assert.ok((await threadScroller(page).evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)) < 80))
    })
  })
})

describe("modal overflow and ui state", () => {
  const ctx = withBoard({
    tasks: DEMO_TASKS,
    setup: async (c) => {
      c.stateProject = await c.projectOf("State", "STA")
    },
  })
  const newTask = (title, fields = {}) => ctx.task({ title, status: "todo", ...fields }, ctx.stateProject)
  async function holdSends(page, task) {
    const sends = gate()
    const calls = await routeRpc(page, (r) => (r.tag === "tasks.send" ? sends.hold() : undefined))
    const release = async () => (await eventually(() => assert.ok(sends.held() > 0)), sends.release(success(await ctx.rpc("tasks.get", { id: task.id }))))
    return { sends, calls, release, composer: composerOf(page) }
  }
  test("a dialog taller than the window keeps its buttons in view", () =>
    ctx.open(async ({ page, run }) => {
      await run(["size 1200x450", `goto /p/${ctx.project.id}`, "click New task", "wait [role=dialog]"])
      assert.ok(await inView(page, /^Create task/))
      await run(["click Cancel", "gone [role=dialog]", "size 1200x600"])
      await run([`goto /p/${ctx.project.id}/settings/automations`, "click New automation", "wait Add automation"])
      const body = page.getByRole("dialog").locator(".overflow-y-auto").first()
      assert.ok((await body.evaluate((el) => el.scrollHeight > el.clientHeight)) && (await inView(page, "Add automation")))
      await body.evaluate((el) => (el.scrollTop = el.scrollHeight))
      assert.ok(await inView(page, "Add automation"))
      await run(["click Weekly dependency update", "type Nightly check", "click Update dependencies ({{date}})"])
      await run(["type Check the nightly build", "click Add automation", "gone [role=dialog]", "wait Nightly check"])
      await eventually(async () => assert.match(JSON.stringify(await ctx.rpc("automations.list", { project_id: ctx.project.id })), /"name":"Nightly check"/))
    }))
  test("the new task editor's completion list isn't clipped by the dialog", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}`, "click New task", "wait [role=dialog]"])
      await page.keyboard.type("one\ntwo\nthree\nfour\nfive\nsix\nseven\n#")
      await run(["wait [role=listbox]"])
      const shown = () =>
        page.getByRole("listbox").evaluate((l) => {
          const last = [...l.querySelectorAll("[role=option]")].at(-1)
          const r = last.getBoundingClientRect()
          const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
          return {
            inWindow: r.top >= 0 && r.bottom <= window.innerHeight,
            onTop: !!hit && last.contains(hit),
            count: l.querySelectorAll("[role=option]").length,
          }
        })
      const s = await shown()
      assert.ok(s.count > 1 && s.inWindow && s.onTop, JSON.stringify(s))
      await run(["size 1200x480"])
      await eventually(async () => assert.ok((await shown()).inWindow && (await shown()).onTop))
      await page.keyboard.press("ArrowUp")
      const lit = await page.getByRole("listbox").evaluate((l) => {
        const o = l.querySelector("[aria-selected=true]")
        const [r, lr] = [o.getBoundingClientRect(), l.getBoundingClientRect()]
        return o === [...l.querySelectorAll("[role=option]")].at(-1) && r.top >= lr.top && r.bottom <= lr.bottom + 1
      })
      assert.ok(lit)
    }))
  test("the composer keeps its draft across tabs, cards and a reload, and what's typed while sending", async () => {
    const [task, other] = await Promise.all([newTask("Draft: one"), newTask("Draft: two")])
    await ctx.open(async (ui) => {
      const { page, run } = ui
      const { sends, calls, release, composer } = await holdSends(page, task)
      await run([`goto /p/${ctx.stateProject.id}?task=${task.id}&side`, "click thread", "wait No agent has worked on this yet"])
      await composer.fill("A draft for the agent")
      await run(["click changes", "gone No agent has worked on this yet", "click thread"])
      assert.equal(await composer.inputValue(), "A draft for the agent")
      await toAndBack(ui, task, other)
      assert.equal(await composer.inputValue(), "A draft for the agent")
      await page.reload()
      await run(["click thread"])
      assert.equal(await composer.inputValue(), "A draft for the agent")
      await composer.focus()
      await page.keyboard.press("Control+End")
      await page.keyboard.press("Enter")
      await eventually(() => assert.equal(sends.held(), 1))
      await page.keyboard.type(" and more")
      await release()
      await eventually(async () => assert.equal(await composer.inputValue(), "and more"))
      assert.deepEqual(
        calls.filter((c) => c.tag === "tasks.send").map((c) => c.payload),
        [{ id: task.id, text: "A draft for the agent" }],
      )
    })
  })
  test("a message sent while its composer is gone doesn't come back as a draft", async () => {
    const [task, other] = await Promise.all([newTask("Send: one"), newTask("Send: two")])
    await ctx.open(async ({ page, run }) => {
      const { calls, release, composer } = await holdSends(page, task)
      await run([`goto /p/${ctx.stateProject.id}?task=${task.id}&side`, "click thread"])
      await composer.fill("Send this once")
      await composer.press("Enter")
      await switchTask(page, run, other, false)
      await release()
      await switchTask(page, run, task)
      assert.equal(await composer.inputValue(), "")
      await composer.fill("Send this once too")
      await composer.press("Enter")
      await run(["click changes", "click thread"])
      assert.ok((await composer.inputValue()) === "Send this once too" && (await page.getByTitle("Send (Enter)").isDisabled()))
      await composer.press("Enter")
      await release()
      await eventually(async () => assert.equal(await composer.inputValue(), ""))
      assert.equal(calls.filter((c) => c.tag === "tasks.send").length, 2)
      assert.equal(await draftsOf(page, task.id), 0)
    })
  })
  test("a draft the browser can't store stays usable, and its send still goes", async () => {
    const [task, other] = await Promise.all([newTask("Full: one"), newTask("Full: two")])
    await ctx.open(async (ui) => {
      const { page, run } = ui
      const calls = await routeRpc(page, async (r) => (r.tag === "tasks.send" ? success(await ctx.rpc("tasks.get", { id: task.id })) : undefined))
      const composer = composerOf(page)
      const notice = page.getByText("This browser couldn't save the draft")
      await run([`goto /p/${ctx.stateProject.id}?task=${task.id}&side`, "click thread"])
      await composer.fill("Short")
      const stored = () => page.evaluate((id) => Object.entries(localStorage).find(([k]) => k.includes(id))?.[1] ?? null, task.id)
      await eventually(async () => assert.ok((await stored())?.includes("Short")))
      await page.evaluate(() => {
        const setItem = Reflect.get(Storage.prototype, "setItem")
        Storage.prototype.setItem = function (k, v) {
          if (k.startsWith("ia.composer.draft.")) throw new DOMException("The quota has been exceeded.", "QuotaExceededError")
          return Reflect.apply(setItem, this, [k, v])
        }
      })
      await composer.focus()
      await page.keyboard.press("Control+End")
      await page.keyboard.type(", and then a much longer draft")
      await notice.waitFor()
      assert.ok((await composer.isVisible()) && (await composer.inputValue()) === "Short, and then a much longer draft")
      await toAndBack(ui, task, other)
      assert.equal(await composer.inputValue(), "Short, and then a much longer draft")
      await composer.press("Enter")
      await eventually(async () => assert.equal(await composer.inputValue(), ""))
      assert.deepEqual(
        calls.filter((c) => c.tag === "tasks.send").map((c) => c.payload.text),
        ["Short, and then a much longer draft"],
      )
      await notice.waitFor({ state: "detached" })
      assert.equal(await stored(), null)
      assert.equal(await page.locator(".text-red-400").count(), 0)
    })
  })
  test("an edit of the description survives a change to it, and a failed save says so", async () => {
    const task = await newTask("Describe me", { description: "Old text", status: "in_review" })
    await ctx.open(async ({ page, run }) => {
      let failing = false
      await routeRpc(page, (r) => (r.tag === "tasks.update" && failing ? failure({ _tag: "Invalid", field: "description", reason: "disk full" }) : undefined))
      await run([`goto /p/${ctx.stateProject.id}?task=${task.id}`, "click details", "wait Old text", "click Edit description"])
      const field = page.locator("section:has(h3:text-is('Description')) textarea")
      await field.fill("My new text")
      await ctx.rpc("tasks.update", { id: task.id, patch: { description: "Changed elsewhere" } })
      await run(["wait It was changed while you were editing it"])
      assert.equal(await field.inputValue(), "My new text")
      failing = true
      await page.getByRole("button", { name: /^Save/ }).click()
      await run(["wait Couldn't save the description: description: disk full"])
      assert.equal(await field.inputValue(), "My new text")
    })
  })
  test("a Stop that fails says so", async () => {
    process.env.HUNTAWAY_FAKE_CLAUDE_SLEEP = "30"
    const running = startServer("--fake-claude")
    try {
      const { project } = await seedBoard(running)
      const task = await running.rpc("tasks.create", { task: { project_id: project.id, title: "Stop me", status: "in_review" } })
      await running.rpc("tasks.send", { id: task.id, text: "Take your time." })
      await withBrowser(running, {}, async ({ page, run }) => {
        await routeRpc(page, (r) => (r.tag === "tasks.stop" ? failure({ _tag: "NotFound", what: "run", id: task.id }) : undefined))
        await run([`goto /p/${project.id}?task=${task.id}`, "wait css=header button:has-text('Stop')"])
        await page.locator("header button", { hasText: "Stop" }).click()
        await run(["wait Couldn't stop the agent: No run"])
        await page.locator("header [title='Dismiss']").click()
        await run(["gone Couldn't stop the agent"])
        await page.locator("button:has(svg.lucide-square)").last().click()
        await run(["wait Couldn't stop the agent: No run"])
      })
    } finally {
      delete process.env.HUNTAWAY_FAKE_CLAUDE_SLEEP
      running.stop()
    }
  })
})
