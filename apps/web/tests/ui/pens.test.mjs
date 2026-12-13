import assert from "node:assert/strict"
import { describe, test } from "vite-plus/test"
import { DEMO_TASKS, eventually, failure, routeRpc, updateTask, withBoard } from "./harness.mjs"

const DRAG = "Try dragging this card to another column"
const WAITING = "A task waiting on an answer"
const REVIEW = "Finished work to look over"
const IDEA = "An idea for later"
const EDIT = "Edit this task's title and description"
const DEF = "goto /profile/Default"
const tab = (n) => `role=tab[name=/^${n}/]`
const label = (n) => `[data-pen-label="${n}"]`
const lane = (n) => `[data-pen-lane="${n}"]`
const row = (n) => `section[aria-label="The ${n} pen"]`
const mClick = (t) => `click [role=menu] >> text=${t}`
const selectedTab = (page) => page.evaluate(() => document.querySelector("[role=tab][aria-selected=true]")?.textContent ?? "")
const pensOf = (ctx) => ctx.rpc("pens.list", { profile_id: ctx.profile.id })
const makePen = (ctx, name) => ctx.rpc("pens.create", { pen: { profile_id: ctx.profile.id, name } })
const byId = (a, b) => a.localeCompare(b)
const createPen = (ui, n) => ui.run([DEF, "wait Pens thread", "click New pen", `type ${n}`, "press Enter", "gone Create pen", `wait ${tab(n)}`])

const dropCard = (page, title, target) =>
  page.evaluate(
    ([t, sel]) => {
      const card = [...document.querySelectorAll("[data-task]")].find((e) => e.textContent.includes(t))
      const el =
        typeof sel === "string" ? document.querySelector(sel) : [...document.querySelectorAll("[role=tab]")].find((e) => e.textContent.startsWith(sel.tab))
      const dataTransfer = new DataTransfer()
      dataTransfer.setData("text/task-id", card.dataset.task)
      for (const type of ["dragover", "drop"]) el.dispatchEvent(new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }))
    },
    [title, target],
  )

const boxOf = (page, id) =>
  page.evaluate((t) => {
    const { left, top, right, bottom } = document.querySelector(`[data-task="${t}"]`).getBoundingClientRect()
    return { left, top, right, bottom }
  }, id)

const ctrlRClick = async (page, id) => {
  await page.keyboard.down("Control")
  await page.click(`[data-task="${id}"]`, { button: "right" })
  await page.keyboard.up("Control")
}

describe("pens and pen threads", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  test("tasks move into pens, which show as the profile board's tabs", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await createPen(ui, "Today")
      assert.match(await selectedTab(page), /^Today/)
      await ui.run(["click New task", "type Made on the Today tab", "press Control+Enter", "gone Create task"])
      const today = (await pensOf(ctx)).find((p) => p.name === "Today")
      await eventually(async () =>
        assert.ok(Object.values(await ctx.byTitle()).some((t) => t.description?.includes("Made on the Today tab") && t.pen_id === today.id)),
      )
      await ui.run([`click ${tab("All")}`, `rclick ${DRAG}`, "click role=menuitem[name='Pen']", mClick("Today"), "gone [role=menu]"])
      await eventually(async () => assert.equal((await ctx.byTitle())[DRAG].pen_id, today.id))
      await dropCard(page, WAITING, { tab: "Today" })
      await eventually(async () => assert.equal((await ctx.byTitle())[WAITING].pen_id, today.id))
      await ui.run([`click ${tab("Today")}`, `wait ${DRAG}`, `wait ${WAITING}`, `gone ${EDIT}`])
      assert.match(await selectedTab(page), /^Today\s*3$/)
      await ui.run([DEF, `wait ${DRAG}`, `gone ${EDIT}`])
      assert.match(await selectedTab(page), /^Today/)
      await ui.run([`rclick ${tab("Today")}`, mClick("Mark inactive"), "wait 1 inactive", `gone ${tab("Today")}`, `wait ${EDIT}`])
      assert.match(await selectedTab(page), /^All/)
      const penNow = async () => (await pensOf(ctx)).find((p) => p.id === today.id)
      await eventually(async () => assert.equal((await penNow()).active, false))
      await ui.run(["click 1 inactive", mClick("Today"), `wait ${tab("Today")}`, "gone 1 inactive"])
      assert.match(await selectedTab(page), /^Today/)
      await ui.run([`rclick ${tab("Today")}`, "wait [role=menu] >> text=Mark inactive", "press Escape", "gone [role=menu]"])
      await eventually(async () => assert.equal((await penNow()).active, true))
      await ui.run([`rclick ${DRAG}`, "click role=menuitem[name='Pen']", mClick("Out of Today"), "gone [role=menu]", `gone ${DRAG}`])
      await eventually(async () => assert.equal((await ctx.byTitle())[DRAG].pen_id, null))
    }))
  test("the pens thread opens beside the board", () =>
    ctx.open(async (ui) => {
      await ui.run([DEF, "click Pens thread", "wait This thread keeps your pens"])
      const url = new URL(ui.page.url())
      const thread = await ctx.rpc("pens.thread", { profile_id: ctx.profile.id })
      assert.deepEqual([url.pathname, url.searchParams.get("task")], ["/profile/Default", thread.id])
      await ui.run([`wait S-${thread.number}`, "gone role=button[name=/^Start$/]"])
      assert.equal(await ui.page.locator(`[data-task="${thread.id}"]`).count(), 0)
    }))
  test("a pen's own thread opens from its tab", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await createPen(ui, "Launch")
      await ui.run(["click Launch thread", "wait This is the pen's own thread"])
      const pen = (await pensOf(ctx)).find((p) => p.name === "Launch")
      assert.ok(pen.thread_id, "the pen has its thread")
      const thread = await ctx.rpc("tasks.get", { id: pen.thread_id })
      assert.deepEqual([thread.title, new URL(page.url()).searchParams.get("task")], ["Pen: Launch", pen.thread_id])
      await ui.run([`wait S-${thread.number}`, "gone role=button[name=/^Start$/]"])
      assert.equal(await page.locator(`[data-task="${pen.thread_id}"]`).count(), 0)
      await ui.run([DEF, `wait ${tab("Launch")}`, `rclick ${tab("Launch")}`, mClick("Open its thread"), "wait This is the pen's own thread"])
      assert.equal(new URL(page.url()).searchParams.get("task"), pen.thread_id)
      await ctx.rpc("pens.update", { id: pen.id, patch: { name: "Liftoff" } })
      await ui.run([`wait ${tab("Liftoff")}`, "wait Pen: Liftoff"])
      await ui.run([DEF, `rclick ${tab("Liftoff")}`, mClick("Delete…"), "wait Its own thread is deleted with it", "click Delete pen", `gone ${tab("Liftoff")}`])
      await eventually(() =>
        ctx.rpc("tasks.get", { id: pen.thread_id }).then(
          () => assert.fail("the thread outlived its pen"),
          (e) => assert.equal(e.tag, "NotFound"),
        ),
      )
    }))
  test("a task made on a pen's tab that can't go in the pen says so", () =>
    ctx.open(async (ui) => {
      await routeRpc(ui.page, (r) =>
        r.tag === "tasks.update" && (r.payload.patch.pen !== undefined || r.payload.patch.pen_id !== undefined)
          ? failure({ _tag: "Invalid", field: "pen", reason: "the pen couldn't be saved" })
          : undefined,
      )
      await createPen(ui, "Failing")
      await ui.run(["click New task", "type Made on the Failing tab", "press Control+Enter", "gone Create task", "wait the pen couldn't be saved"])
    }))
})

describe("pen labels", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  test("cards in pens have their pen's label, in its colour", async () => {
    const ts = await ctx.byTitle()
    const [today, billing] = [await makePen(ctx, "Today"), await makePen(ctx, "Billing")]
    assert.notEqual(today.color, billing.color)
    await updateTask(ctx.server, ts[DRAG], { pen_id: today.id })
    await updateTask(ctx.server, ts[WAITING], { pen_id: billing.id })
    await ctx.open(async (ui) => {
      const { page } = ui
      const colorOf = (name) => page.locator(label(name)).evaluate((e) => getComputedStyle(e).color)
      await ui.run([`goto /p/${ctx.project.id}`, `wait ${label("Today")}`, `wait ${label("Billing")}`, `wait ${EDIT}`])
      assert.deepEqual([await page.locator("[data-pen-label]").count(), await page.locator("[data-task]", { hasText: EDIT }).count()], [2, 1])
      const above = await page.evaluate(
        ([l, title]) => {
          const lab = document.querySelector(l).getBoundingClientRect()
          const c = [...document.querySelectorAll("[data-task]")].find((e) => e.textContent.includes(title)).getBoundingClientRect()
          return { gap: c.top - lab.bottom, height: lab.height }
        },
        [label("Today"), DRAG],
      )
      assert.ok(above.gap >= 0 && above.gap < 2 && above.height <= 18, JSON.stringify(above))
      const blue = await colorOf("Today")
      assert.notEqual(blue, await colorOf("Billing"))
      await ui.run([DEF, `wait ${tab("Today")}`, `wait ${label("Today")}`, `click ${tab("All")}`, `rclick ${tab("Today")}`])
      await ui.run([mClick("Colour…"), mClick("Teal"), "gone [role=menu]"])
      await eventually(async () => assert.equal((await pensOf(ctx)).find((p) => p.id === today.id).color, "teal"))
      await eventually(async () => assert.notEqual(await colorOf("Today"), blue))
      await ui.run([`click ${tab("Today")}`, `wait ${DRAG}`, `gone ${WAITING}`])
      assert.equal(await page.locator("[data-pen-label]").count(), 0)
      await ui.run([`goto /p/${ctx.project.id}`, `click ${label("Billing")}`, `wait ${tab("Billing")}`, `wait ${WAITING}`, `gone ${DRAG}`])
      assert.equal(new URL(page.url()).pathname, "/profile/Default")
      assert.match(await selectedTab(page), /^Billing/)
      await ui.run([`click ${tab("All")}`, `click ${label("Today")}`, `gone ${WAITING}`, `wait ${DRAG}`])
      assert.match(await selectedTab(page), /^Today/)
    })
  })
})

describe("pen views", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  test("the Active and Inactive views show a row for each pen", async () => {
    const ts = await ctx.byTitle()
    const [today, billing, parked] = [await makePen(ctx, "Today"), await makePen(ctx, "Billing"), await makePen(ctx, "Parked")]
    await ctx.rpc("pens.update", { id: parked.id, patch: { active: false } })
    for (const [title, p] of [
      [DRAG, today],
      [WAITING, billing],
      [REVIEW, billing],
      [IDEA, parked],
    ])
      await updateTask(ctx.server, ts[title], { pen_id: p.id })
    await ctx.open(async (ui) => {
      const { page } = ui
      const lanes = () => page.locator("[data-pen-lane]").evaluateAll((es) => es.map((e) => e.dataset.penLane))
      const cardsIn = (name) => page.locator(`${row(name)} [data-task]`).evaluateAll((es) => es.map((e) => e.textContent))
      await ui.run([DEF, `click ${tab("Active")}`, `wait ${lane("Today")}`, `wait ${DRAG}`, `gone ${EDIT}`])
      assert.match(await page.locator(tab("Active")).textContent(), /^Active\s*3$/)
      assert.match(await page.locator(tab("Inactive")).textContent(), /^Inactive\s*1$/)
      assert.deepEqual(await lanes(), ["Today", "Billing"])
      assert.match(await page.locator(lane("Billing")).textContent(), /Billing\s*2/)
      assert.deepEqual([(await cardsIn("Today")).length, (await cardsIn("Billing")).length, await page.locator("[data-pen-label]").count()], [1, 2, 0])
      await dropCard(page, WAITING, `${row("Today")} [data-status=in_review]`)
      await eventually(async () => assert.deepEqual([(await ctx.byTitle())[WAITING].pen_id, (await ctx.byTitle())[WAITING].status], [today.id, "in_review"]))
      await eventually(async () => assert.equal((await cardsIn("Today")).length, 2))
      await ui.run(["click New task in the Billing pen", "type Made in the Billing row", "press Control+Enter", "gone Create task"])
      await eventually(async () =>
        assert.ok(Object.values(await ctx.byTitle()).some((t) => t.description?.includes("Made in the Billing row") && t.pen_id === billing.id)),
      )
      await eventually(async () => assert.equal((await cardsIn("Billing")).length, 2))
      await ui.run([`click ${lane("Today")} >> role=button[expanded=true]`, `gone ${DRAG}`, `wait ${REVIEW}`])
      assert.match(await page.locator(lane("Today")).textContent(), /Today\s*2/)
      await ui.run([DEF, `wait ${lane("Today")}`, `wait ${REVIEW}`, `gone ${DRAG}`])
      assert.equal(await page.locator(`${lane("Today")} [aria-expanded]`).getAttribute("aria-expanded"), "false")
      await ui.run(["click List view", `wait ${lane("Billing")}`, `wait ${REVIEW}`, `gone ${DRAG}`])
      await ui.run([`click ${lane("Today")} >> role=button[expanded=false]`, `wait ${DRAG}`, "click Board view", `wait ${lane("Today")}`, `wait ${DRAG}`])
      await ui.run([`click ${tab("Inactive")}`, `wait ${lane("Parked")}`, `gone ${lane("Today")}`])
      assert.deepEqual(await lanes(), ["Parked"])
      assert.match(await page.locator(lane("Parked")).textContent(), /Parked\s*1/)
      await ui.run([`click ${tab("All")}`, `wait ${EDIT}`, `wait ${DRAG}`, `gone ${lane("Today")}`])
    })
  })
})

describe("lasso selection to pens", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  const penIds = async (name) => {
    const pen = (await pensOf(ctx)).find((p) => p.name === name)
    return pen
      ? (await ctx.tasksOf())
          .filter((t) => t.pen_id === pen.id)
          .map((t) => t.id)
          .toSorted(byId)
      : []
  }
  const untilPen = (name, ids) => eventually(async () => assert.deepEqual(await penIds(name), ids))
  test("the lasso picks tasks, and its bar and their menus put them in a pen", async () => {
    const ts = await ctx.byTitle()
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}`, "wait Merged and closed"])
      const cardIds = await page.evaluate(() => [...document.querySelectorAll("[data-task]")].map((c) => c.dataset.task))
      assert.ok(cardIds.length >= 4)
      const first = cardIds[0]
      const [second, third] = [ts[REVIEW].id, ts["Plan a dark mode for the demo site"].id]
      assert.ok(![second, third].includes(first))
      const [a, b] = [await boxOf(page, second), await boxOf(page, third)]
      const [l, r, t, bt] = [Math.min(a.left, b.left) - 6, Math.max(a.right, b.right) + 6, Math.min(a.top, b.top) - 6, Math.max(a.bottom, b.bottom) + 6]
      await page.keyboard.down("Control")
      await page.mouse.move(l, t)
      await page.mouse.down({ button: "right" })
      for (const [x, y] of [
        [r, t],
        [r, bt],
        [l, bt],
        [l, t + 4],
      ])
        await page.mouse.move(x, y, { steps: 6 })
      await page.waitForSelector("[data-lasso]")
      await page.mouse.up({ button: "right" })
      await page.keyboard.up("Control")
      await ui.run(["wait 2 tasks picked"])
      assert.deepEqual([await page.locator("[data-lasso]").count(), await page.locator("[role=menuitemradio]").count()], [0, 0])
      const pickedIds = await page.evaluate(() => [...document.querySelectorAll("[data-selected=true]")].map((c) => c.dataset.task))
      assert.deepEqual(pickedIds.toSorted(byId), [second, third].toSorted(byId))
      await page.click(`[data-task="${second}"]`, { button: "right" })
      await ui.run(["click role=menuitem[name='Pen']", "wait New pen… (2 picked)", "press Escape", "gone New pen… (2 picked)"])
      await page.click("[data-selection-bar] >> text=Pen")
      await ui.run(["click New pen… (2 picked)", "type Parked", "press Enter", "gone Create pen", "gone 2 tasks picked"])
      await untilPen("Parked", [second, third].toSorted(byId))
      await ctrlRClick(page, first)
      await ui.run(["wait 1 task picked"])
      await ctrlRClick(page, second)
      await ui.run(["wait 2 tasks picked"])
      await ctrlRClick(page, first)
      await ui.run(["wait 1 task picked", "press Escape", "gone 1 task picked"])
      await ctrlRClick(page, first)
      await page.click("[data-selection-bar] >> text=Pen")
      await ui.run([mClick("Pen: Parked"), "gone 1 task picked"])
      await untilPen("Parked", [first, second, third].toSorted(byId))
    })
  })
})
