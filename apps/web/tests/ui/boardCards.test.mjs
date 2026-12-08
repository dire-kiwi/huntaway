// The board's cards, rows and graph as someone with a keyboard, a wheel or a hovering pointer uses them (HE-141): Tab
// and Enter open a task, a plain wheel moves a board that doesn't fit sideways, the Asana mark is a link, and the badges
// say what they mean and keep time.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { changeTasks, eventually, makeProfile, makeProject, makeTask, seedBoard, startServer, tabTo, withBrowser } from "./harness.mjs"

let server, project, tasks
beforeAll(async () => {
  server = startServer()
  ;({ project, tasks } = await seedBoard(server, [
    { title: "Label the gates", status: "todo" },
    { title: "Count the sheep", status: "in_review" },
  ]))
})
afterAll(() => server?.stop())

const card = (page, task) => page.locator(`[data-task="${task.id}"]`)
const opened = (page, task) => page.waitForURL((u) => u.searchParams.get("task") === task.id)

test("Tab stops at cards, rows and the graph's tasks, and Enter opens them", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    for (const [view, press] of [
      ["Board view", "Enter"],
      ["List view", "Space"],
      ["Graph view", "Enter"],
    ]) {
      await ui.run([`goto /p/${project.id}`, `click role=button[name='${view}']`])
      await tabTo(page, card(page, tasks[1]))
      await page.keyboard.press(press)
      await opened(page, tasks[1])
    }
    await ui.run([`goto /p/${project.id}`, "click role=button[name='Board view']", "wait Label the gates"])
  })
})

test("a plain wheel moves a board that doesn't fit sideways, once the list under the pointer is at its end", async () => {
  const wide = await makeProject(server, await makeProfile(server, "Wide"), "Wide", "WID")
  for (let i = 1; i <= 12; i++) await makeTask(server, wide, { title: `Fence post ${i}`, status: "todo" })
  for (const status of ["in_progress", "needs_attention", "in_review"]) await makeTask(server, wide, { title: `One ${status}`, status })
  await withBrowser(server, { size: "1000x600" }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${wide.id}`, "wait Fence post 1"])
    const todo = page.locator("section[data-status=todo]")
    const left = async () => (await todo.boundingBox()).x
    const top = async () => (await page.locator("[data-task]", { hasText: /Fence post 1(?!\d)/ }).boundingBox()).y
    const [x, y] = [await left(), await top()]
    const box = await todo.boundingBox()
    await page.mouse.move(box.x + 100, box.y + 200)
    // The list scrolls first, and the board stays.
    await page.mouse.wheel(0, 100)
    await eventually(async () => assert.ok(Math.abs((await top()) - (y - 100)) < 2, "the list scrolled"))
    assert.equal(await left(), x)
    // Until it's at its end, and then the board moves.
    const last = page.locator("[data-task]", { hasText: "Fence post 12" })
    await eventually(async () => {
      await page.mouse.wheel(0, 60)
      assert.ok((await left()) < x - 50, "the board moved sideways")
    })
    const end = await last.boundingBox()
    assert.ok(end.y + end.height <= box.y + box.height, "the list is at its end")
    // Over a column with nothing to scroll, straight away, and back to where it was.
    const other = await page.locator("section[data-status=in_progress]").boundingBox()
    await page.mouse.move(other.x + 100, other.y + 300)
    await page.mouse.wheel(0, -5000)
    await eventually(async () => assert.equal(await left(), x))
  })
})

test("the Asana mark is a link, and the badges say what they mean and keep time", async () => {
  const yard = await makeProject(server, await makeProfile(server, "Yard"), "Yard", "YAR")
  const url = "https://app.asana.com/0/1/1001"
  const linked = await makeTask(server, yard, {
    title: "Paint the shed",
    status: "todo",
    external_links: [{ provider: "asana", id: "1001", url, title: "Shed colours" }],
  })
  const limited = await makeTask(server, yard, { title: "Sweep the yard", status: "in_progress" })
  const working = await makeTask(server, yard, { title: "Mend the pump", status: "in_progress" })
  const lead = await makeTask(server, yard, { title: "Lay the pipe", status: "todo" })
  const member = await makeTask(server, yard, { title: "Dig the trench", status: "todo" })
  const now = Date.now()
  const changes = {
    [limited.id]: { status: "in_progress", waiting: true, running: false, limit_reset_at: new Date(now + 2 * 3600_000 + 30 * 60_000).toISOString() },
    [working.id]: {
      status: "in_progress",
      running: true,
      run_started_at: new Date(now - 5000).toISOString(),
      model_fallback: { from: "claude-opus-4-8", to: "claude-sonnet-5", reason: "refusal", at: new Date(now).toISOString() },
    },
    [lead.id]: { status: "in_review", lead_id: null },
    [member.id]: { status: "ready_for_merge", merging: true, lead_id: lead.id },
  }
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await changeTasks(page, (t) => changes[t.id])
    await ui.run([`goto /p/${yard.id}`, "wait Paint the shed"])
    const mark = card(page, linked).getByTitle("Asana: Shed colours")
    assert.equal(await mark.getAttribute("href"), url)
    assert.equal(await mark.getAttribute("target"), "_blank")

    const limit = card(page, limited).getByTitle(/^Waiting for its config's usage limit to reset \(.+\); its agent carries on then$/)
    assert.match(await limit.textContent(), /2h (29|30|31)m/)
    await card(page, working)
      .getByTitle(/safeguards flagged this session \(.+\), so .+ answers it instead of .+\.$/)
      .waitFor()
    // An agent at work counts its seconds.
    const worked = card(page, working)
      .getByTitle(/^Working since /)
      .last()
    const first = await worked.textContent()
    assert.match(first, /\d+s/)
    await eventually(async () => assert.notEqual(await worked.textContent(), first))

    await ui.run(["click role=button[name=/^Ready for merge/]"])
    await card(page, member)
      .getByTitle(/^Waits for the rest of its set: YAR-4 \(In review\)\. Once every open task of the set is in Ready for merge/)
      .waitFor()
  })
})
