// A task's view as a whole (task/TaskView.tsx): the side panel keeps what's being written when the board is clicked, Back
// on a task that is a page of its own, a phone's second row of the header, when a task counts as seen in In review (HE-65),
// a message sent from another tab (HA-334), and the terminal tools a tab has open across a reload.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeTask, routeRpc, seedAgentBoard, startServer, success, updateTask, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
  await server.rpc("host.updateSettings", { patch: { experiments: ["draft_cards", "learning"] } })
})
afterAll(() => server?.stop())

/** A click on the board, beside the side panel and off its cards. */
const clickBoard = (page) => page.mouse.click(320, 760)

test("a click on the board closes the side panel, but not with a message or a mail being written in it", async () => {
  const idle = await makeTask(server, board.project, { title: "Nothing written" })
  const mail = await makeTask(server, board.project, { title: "Mail Kim" })
  await server.rpc("tasks.send", { id: mail.id, text: "Tell Kim. fake-ask-mail" })
  await withBrowser(server, { size: "1500x850" }, async (ui) => {
    const { page } = ui
    const open = () => new URL(page.url()).searchParams.get("task")
    await ui.run([`goto /p/${board.project.id}?task=${idle.id}&side`, "wait css=h1:has-text('Nothing written')"])
    await clickBoard(page)
    await ui.run(["gone Close (Esc)"])
    assert.equal(open(), null)

    await ui.run([`goto /p/${board.project.id}?task=${idle.id}&side`, "click thread", "click css=textarea", "type Half a thought"])
    await clickBoard(page)
    // What the click would have closed is there to close by its button.
    await ui.run(["wait Close (Esc)"])
    assert.equal(open(), idle.id)
    assert.equal(await page.locator("textarea").inputValue(), "Half a thought")

    await ui.run([`goto /p/${board.project.id}?task=${mail.id}&side`, "click thread", "wait Claude wants to send a mail", "click Edit"])
    await page.getByLabel("Body").fill("Paid on Monday.")
    await clickBoard(page)
    await ui.run(["wait Send as edited"])
    assert.equal(open(), mail.id)
    assert.equal(await page.getByLabel("Body").inputValue(), "Paid on Monday.")
    await ui.run(["click Discard", "wait discarded"])
  })
})

test("Back on a task that is a page of its own goes to where it is, or back", async () => {
  const subject = await server.rpc("learning.create", { subject: { project_id: board.project.id, name: "The runtime", scope: "the runtime" } })
  const routine = await server.rpc("automations.create", {
    profile_id: board.profile.id,
    automation: { name: "Inbox", trigger: { kind: "cron", expr: "0 8 * * mon-fri" }, action: { kind: "message_assistant", message: "Anything new?" } },
  })
  const run = await server.rpc("automations.run", { id: routine.id })
  assert.equal(run.status, "ok", JSON.stringify(run))
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const at = (path) => page.waitForURL((u) => u.pathname === path)
    const back = "click role=button[name='Back']"
    // A routine's thread is in no project: back to the page before it.
    await ui.run(["goto /settings/voice", `goto /t/${run.task_id}`, "wait Anything new?", 'wait [title^="A routine\'s run"]', back])
    await at("/settings/voice")
    await ui.run([
      `goto /p/${board.project.id}/learn/${subject.id}`,
      "wait Remove subject",
      `wait [title="A learning subject's thread: back to the project's Learn page"]`,
      back,
    ])
    await at(`/p/${board.project.id}/learn`)
  })
})

test("on a phone the header's second row scrolls sideways to its last button", async () => {
  await server.rpc("host.updateSettings", { patch: { terminal_tools: [{ id: "lg", name: "lazygit", command: "lazygit" }] } })
  const task = await makeTask(server, board.project, { title: "On a phone" })
  await withBrowser(server, { size: "390x844", touch: true }, async (ui) => {
    const { page } = ui
    const last = page.locator(`[title="The task's browser, beside the thread"]`)
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait role=button[name='Back']"])
    const before = await last.boundingBox()
    assert.ok(before.x + before.width > 390, `off the screen at first: ${JSON.stringify(before)}`)
    const cdp = await ui.context.newCDPSession(page)
    const y = before.y + before.height / 2
    const touch = (type, x) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: x === null ? [] : [{ x, y }] })
    // A finger across the row, right to left.
    await touch("touchStart", 360)
    for (let x = 340; x >= 20; x -= 20) await touch("touchMove", x)
    await touch("touchEnd", null)
    await eventually(async () => {
      const b = await last.boundingBox()
      assert.ok(b.x >= 0 && b.x + b.width <= 390, `on the screen: ${JSON.stringify(b)}`)
    })
  })
  await server.rpc("host.updateSettings", { patch: { terminal_tools: [] } })
})

/** The page is `hidden` or `visible` as `state` says, as a tab behind another is. */
const showPage = (page, state) =>
  page.evaluate((s) => {
    window.testVisibility = s
    document.dispatchEvent(new Event("visibilitychange"))
  }, state)

test("a task open in In review is seen once the page is shown, and again when it's marked new again", async () => {
  const task = await makeTask(server, board.project, { title: "Look at me", status: "in_review" })
  await updateTask(server, task, { review_unread: true })
  const unread = async () => (await server.rpc("tasks.get", { id: task.id })).review_unread
  assert.equal(await unread(), true)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await page.addInitScript(() => {
      window.testVisibility = "hidden"
      Object.defineProperty(Document.prototype, "visibilityState", { configurable: true, get: () => window.testVisibility })
    })
    const calls = await routeRpc(page)
    const seen = () => calls.filter((c) => c.tag === "tasks.update" && c.payload.patch?.review_unread === false).length
    await ui.run([`goto /t/${task.id}`, "click details", "wait css=h1:has-text('Look at me')"])
    // A change after it, made and shown: the view has had the time to mark it.
    await updateTask(server, task, { title: "Look at me now" })
    await ui.run(["wait css=h1:has-text('Look at me now')"])
    assert.equal(seen(), 0)
    assert.equal(await unread(), true)
    await showPage(page, "visible")
    await eventually(async () => assert.equal(await unread(), false))
    assert.equal(seen(), 1)
    // A change after that one: shown, the page has heard the task is seen.
    await updateTask(server, task, { title: "Look at me again" })
    await ui.run(["wait css=h1:has-text('Look at me again')"])
    await updateTask(server, task, { review_unread: true })
    await eventually(() => assert.equal(seen(), 2))
    await eventually(async () => assert.equal(await unread(), false))
  })
})

test("a message sent from another tab shows the thread", async () => {
  const task = await makeTask(server, board.project, { title: "Say it from here" })
  await withBrowser(server, {}, async (ui) => {
    await ui.run([`goto /t/${task.id}`, "click changes"])
    assert.equal(await ui.page.locator("[data-thread]").count(), 0)
    await ui.run(["click css=textarea", "type Sent from the changes", "press Enter", "wait css=[data-thread] >> text=Sent from the changes"])
  })
})

test("a terminal tool left open is open after a reload, and kept alive", async () => {
  await server.rpc("host.updateSettings", { patch: { terminal_tools: [{ id: "lg", name: "lazygit", command: "lazygit" }] } })
  const task = await makeTask(server, board.project, { title: "With lazygit", status: "in_review" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const calls = await routeRpc(page, (request) => {
      if (request.tag === "terminal.status") return success({ available: true, running: true, cwd: "/test", reason: null, tool: null })
      if (request.tag === "terminal.open") return success({ ticket: "t1" })
      if (request.tag === "terminal.keepalive" || request.tag === "terminal.kill") return success(null)
      return undefined
    })
    await page.routeWebSocket(/\/api\/terminal\//, (ws) => ws.send(JSON.stringify({ type: "ready" })))
    await ui.run([`goto /t/${task.id}`, "click Open lazygit in a terminal", `wait [title="lazygit (open)"]`])
    calls.length = 0
    await page.reload()
    await ui.run([`wait [title="lazygit (open)"]`])
    await eventually(() => assert.deepEqual(calls.find((c) => c.tag === "terminal.keepalive")?.payload, { task_id: task.id, tool: "lg" }))
    const open = await page.evaluate(() => JSON.parse(sessionStorage.getItem("ia.openTools")))
    assert.deepEqual(open, [{ hostId: (await server.rpc("host.info")).host_id, taskId: task.id, toolId: "lg" }])
  })
  await server.rpc("host.updateSettings", { patch: { terminal_tools: [] } })
})
