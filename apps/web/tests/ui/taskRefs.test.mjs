// Ports the old taskRefs check (HA-307, HA-326): a task's key in markdown opens that task in a dialog over the board.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { makeTask, seedBoard, seedThread, startServer, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
})
afterAll(() => server?.stop())

// HA-307: a task's key in markdown (an agent's message, a description) opens that task; since HA-326 in a dialog over the
// page, which leaves the side panel's task as it was.
test("a task key in markdown opens its task in a dialog over the board", async () => {
  const { project } = board
  const target = await makeTask(server, project, { title: "The one referred to" })
  const key = `${project.key}-${target.number}`
  const task = await makeTask(server, project, { title: "Refers to another", description: `See ${key}, not ${project.key}-9999 or \`${key}\`.` })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${project.id}?task=${task.id}`, "wait See"])
    const links = page.locator(".prose-chat a")
    await links.first().waitFor()
    assert.deepEqual(await links.allTextContents(), [key], "only the key of a task there is is a link")
    await links.first().click()
    await page.waitForURL((u) => u.searchParams.get("modal") === target.id)
    const url = new URL(page.url())
    assert.equal(url.pathname, `/p/${project.id}`, "it opens over the same board")
    assert.equal(url.searchParams.get("task"), task.id, "with the side panel's task still open")
    await ui.run(["wait css=[data-task-modal] >> text=The one referred to"])
    // Escape closes the dialog only.
    await ui.run(["press Escape", "gone css=[data-task-modal]", "wait Refers to another"])
    assert.equal(new URL(page.url()).searchParams.get("task"), task.id)
  })
})

// The same in what the agent writes in its thread (HE-141: the GPUI page drew the key as a link that did nothing).
test("a task key in the agent's message opens its task, and says its title", async () => {
  const { project } = board
  const target = await makeTask(server, project, { title: "The one named in a message" })
  const key = `${project.key}-${target.number}`
  const task = await makeTask(server, project, { title: "Its thread names another", status: "in_review" })
  seedThread(server, task, [{ id: "legacy:101:0", type: "assistant_message", text: `It waits for ${key}, as noted[^1].\n\n[^1]: The note.` }])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${project.id}?task=${task.id}`, "wait It waits for"])
    const link = page.locator(".prose-chat a", { hasText: key }).first()
    assert.equal(await link.getAttribute("href"), `/t/${target.id}`)
    assert.equal(await link.getAttribute("title"), "The one named in a message")
    assert.equal(await page.locator(".prose-chat a", { hasText: /^1$/ }).first().getAttribute("href"), "#user-content-fn-1")
    // With Ctrl held it opens in a tab of its own, the page as it was.
    const [tab] = await Promise.all([page.context().waitForEvent("page"), link.click({ modifiers: ["Control"] })])
    await tab.waitForURL((u) => u.href.includes(target.id))
    await tab.close()
    assert.equal(new URL(page.url()).searchParams.get("modal"), null)
    await link.click()
    await page.waitForURL((u) => u.searchParams.get("modal") === target.id)
    await ui.run(["wait css=[data-task-modal] >> text=The one named in a message"])
  })
})
