// Interactive replies (HE-77): an agent's `<a2ui>` block is drawn in the thread with the board's controls, a click goes
// back to the agent as the user's message, and the agent's update of the surface replaces the earlier copy. The fake
// agent answers "fake-a2ui" with a form (surface "fake-form"), "fake-a2ui-modal" with a Modal (surface "fake-modal"),
// and a click with that surface updated.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, seedAgentBoard, seedThread, startServer, UI, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
})
afterAll(() => server?.stop())

test("an interactive reply is drawn, a click reaches the agent, and its update replaces the surface", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "A2UI: form", status: "in_review" } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait No agent has worked on this yet"])
    await ui.run(["click css=textarea", "type Show me a form fake-a2ui", "press Enter"])

    // The form, in the board's controls, with the Markdown around it; the Express source isn't shown.
    const form = page.locator("[data-a2ui-surface='fake-form']")
    await form.getByText("Name the task").waitFor()
    await page.getByText("Pick one.").waitFor()
    assert.equal(await page.getByText('surface("fake-form")').count(), 0)
    const title = form.getByRole("textbox", { name: "Title" })
    assert.equal(await title.inputValue(), "A title")

    await title.fill("Ship it")
    await form.getByRole("button", { name: "Save" }).click()

    // The click is the user's message, shown as the click; what it sent is behind it.
    const clicked = page.locator("[data-a2ui-action='fake-form']")
    await clicked.getByText("Clicked “Save”").waitFor()
    await clicked.getByRole("button").click()
    await clicked.getByText("title: Ship it").waitFor()

    // The agent's update draws in its reply, and the first copy says so.
    await page.getByText('Got {"name":"save","context":{"title":"Ship it"}}').waitFor()
    await page.getByText("Interactive reply updated below").waitFor()
    assert.equal(await page.locator("[data-a2ui-surface='fake-form']").count(), 1)

    // A click joined with typed text in one message (as messages queued while a run is busy are): both show, and the
    // fence doesn't.
    const joined = 'Clicked “Skip”\n\n```a2ui-action\n{"surfaceId":"fake-form","name":"skip","sourceComponentId":"x","context":{}}\n```\n\nalso rename it'
    await server.rpc("tasks.send", { id: task.id, text: joined })
    await page.locator("[data-a2ui-action='fake-form']", { hasText: "Clicked “Skip”" }).waitFor()
    // While the run from the click before is still going, the message waits in the composer's queue as it was typed
    // (the fence too) until the agent takes it: once it has, it's in the thread alone.
    await eventually(async () => assert.equal(await page.getByText("also rename it").count(), 1), 15000)
    assert.equal(await page.getByText('"sourceComponentId":"x"').count(), 0)
    await ui.run([`shot ${process.env.TMPDIR ?? "/tmp"}/a2ui-form.png`])
  })
})

test("a Modal's trigger only opens it, and its fields and button work (HE-77 review)", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "A2UI: modal", status: "in_review" } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait No agent has worked on this yet"])
    await ui.run(["click css=textarea", "type Show me a dialog fake-a2ui-modal", "press Enter"])

    const surface = page.locator("[data-a2ui-surface='fake-modal']")
    await surface.getByRole("button", { name: "Details" }).click()
    const dialog = page.getByRole("dialog")
    await dialog.locator("[data-a2ui-modal]").waitFor()
    // Opening sent nothing: the surface isn't locked and no click is in the thread.
    assert.equal(await page.locator("[data-a2ui-action]").count(), 0)
    assert.equal(await surface.locator("[inert]").count(), 0)

    await dialog.getByRole("textbox", { name: "Note" }).fill("Looks good")
    await dialog.getByRole("button", { name: "Save note" }).click()
    // The click went, the dialog closed with the surface's lock, and the agent's update came.
    await page.locator("[data-a2ui-action='fake-modal']").getByText("Clicked “Save note”").waitFor()
    assert.equal(await page.getByRole("dialog").count(), 0)
    await page.getByText('Got {"name":"note","context":{"note":"Looks good"}}').waitFor()
  })
})

// HE-141: the GPUI page gave the functions' values back unformatted, and its date fields had nothing to pick from.
test("numbers, money and dates are formatted, and a date field's day can be typed or picked", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "A2UI: a booking", status: "in_review" } })
  const block = [
    'surface("booking")',
    "$/cost = 1234.5",
    '$/day = "2026-03-14T00:00:00Z"',
    '$/at = "2026-03-14T09:30:00Z"',
    "n = Text(formatNumber($/cost, decimals=2))",
    'c = Text(formatCurrency($/cost, "EUR"))',
    "d = Text(formatDate($/day, \"EEEE, d MMMM yyyy\"))",
    'h = Text(formatDate($/at, "h:mm a"))',
    's = Text(formatString("At ${/at} for ${/cost}"))',
    'day = DateTimeInput($/day, label="Day", min="2026-03-05T00:00:00Z")',
    'at = DateTimeInput($/at, enableTime=true, label="Start")',
    "root = Column([n, c, d, h, s, day, at])",
  ]
  seedThread(server, task, [{ id: "legacy:101:0", type: "assistant_message", text: `Here:\n\n<a2ui>\n${block.join("\n")}\n</a2ui>` }])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`])
    const surface = page.locator("[data-a2ui-surface='booking']")
    const says = (text) => surface.getByText(text, { exact: true }).waitFor()
    await says("1,234.50")
    await says("€1,234.50")
    await says("Saturday, 14 March 2026")
    await says("9:30 AM")
    await says("At 2026-03-14T09:30:00Z for 1234.5")
    const [day, at] = [surface.getByLabel("Day", { exact: true }), surface.getByLabel("Start", { exact: true })]
    assert.equal(await day.inputValue(), "2026-03-14")
    assert.equal(await at.inputValue(), "2026-03-14T09:30")
    await day.fill("2026-03-20")
    await says("Friday, 20 March 2026")
    await at.fill("2026-03-20T16:05")
    await says("4:05 PM")
    // React's is the browser's own picker, which the page can't see.
    if (UI !== "gpui") return
    const button = (name) => page.getByRole("button", { name, exact: true })
    await button("Show date picker").click()
    await page.getByText("March 2026", { exact: true }).waitFor()
    assert.equal(await button("2026-03-20").getAttribute("aria-pressed"), "true")
    assert.ok(await button("2026-03-04").isDisabled(), "before its min")
    await button("Next month").click()
    await button("2026-04-02").click()
    await says("Thursday, 2 April 2026")
    assert.equal(await day.inputValue(), "2026-04-02")
    assert.equal(await page.getByText("April 2026", { exact: true }).count(), 0)
    await button("Show local date and time picker").click()
    await button("hour 18").click()
    await button("minute 10").click()
    await button("2026-03-21").click()
    await says("6:10 PM")
    await ui.run([`shot ${process.env.TMPDIR ?? "/tmp"}/a2ui-when.png`, "press Escape"])
    await page.getByText("March 2026", { exact: true }).waitFor({ state: "detached" })
    assert.equal(await at.inputValue(), "2026-03-21T18:10")
  })
})
