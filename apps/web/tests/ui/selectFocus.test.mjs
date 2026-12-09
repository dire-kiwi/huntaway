// After a pick in the page's own select (ui/Select.tsx), the keyboard is on the select, as a native one's is: Tab and
// Shift+Tab go on from it. The GPUI page left the document's focus on <body>, so Shift+Tab went to the page's last
// button (a message box's Send, a plan card's Stop) and Enter pressed it.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { makeTask, pick, seedBoard, startServer, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedBoard(server)
})
afterAll(() => server?.stop())

/** What has the document's focus once the page has drawn: its role and name, as a person reading the page would hear. */
const focused = (page) =>
  page.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            const a = document.activeElement
            done(
              a === document.body ? "body" : `${a.getAttribute("role") ?? a.tagName.toLowerCase()}: ${(a.getAttribute("aria-label") ?? a.textContent).trim()}`,
            )
          }),
        ),
      ),
  )

/** Presses `key` and says what has the focus then. */
const after = async (page, key) => {
  await page.keyboard.press(key)
  return focused(page)
}

test("Tab and Shift+Tab go on from the message box's model select after a pick", async () => {
  const task = await makeTask(server, board.project, { title: "Picks a model", status: "todo" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /t/${task.id}`, "click thread", "wait No agent has worked on this yet", "click css=textarea", "type half written, not ready to send"])
    const model = page
      .getByRole("combobox")
      .filter({ hasText: /Default model/ })
      .first()
    await pick(model, { index: 1 })
    const picked = await focused(page)
    assert.match(picked, /^combobox: /, "the select keeps the keyboard")
    // The permission mode's menu button, before it.
    assert.equal(await after(page, "Shift+Tab"), "button: Ask")
    assert.equal(await after(page, "Tab"), picked)
    assert.match(await after(page, "Tab"), /^combobox: .*effort/i, "Tab goes to the one after it")
    // Nothing was sent.
    assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false)
  })
})

test("Shift+Tab after a pick in a plan card's mode goes to Approve", async () => {
  const task = await makeTask(server, board.project, { title: "Plans" })
  await server.rpc("tasks.send", { id: task.id, text: "Please fake-ask-plan" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Plan ready for approval"])
    const mode = page.getByLabel("Mode to continue in")
    await pick(mode, "acceptEdits")
    assert.match(await focused(page), /^combobox: Mode to continue in/)
    assert.equal(await after(page, "Shift+Tab"), "button: Approve")
    assert.match(await after(page, "Tab"), /^combobox: Mode to continue in/)
  })
})
