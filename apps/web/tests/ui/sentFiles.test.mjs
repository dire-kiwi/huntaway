// The files attached to a message (Attachments.tsx's AttachmentList) wherever it is: being written, steering or waiting
// for the running agent, in the thread, and taken back to edit. A picture is a thumbnail that opens it at full size,
// another file a chip that downloads it, one the host no longer has says so; the list the agent reads isn't shown.
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeTask, seedAgentBoard, startServer, withBrowser } from "./harness.mjs"

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
const shot = { name: "shot.png", mimeType: "image/png", buffer: Buffer.from(PNG, "base64") }
const notes = { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("Some notes") }

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
})
afterAll(() => server?.stop())

const upload = (f) => server.rpc("attachments.upload", { name: f.name, data: f.buffer.toString("base64") })
/** `text` with the files listed after it, as the composer sends them. */
const listing = (text, files) => [text, "", "Attached files:", ...files.map((f) => `- ${f.path}`)].join("\n")
/** In `scope`, the picture opens at full size and the file downloads. */
async function works(ui, scope) {
  const { page } = ui
  await scope.getByRole("button", { name: shot.name, exact: true }).click()
  await ui.run([`wait ${shot.name} · Download`, "press Escape", `gone ${shot.name} · Download`])
  const [download] = await Promise.all([page.waitForEvent("download"), scope.locator(`[title='Download ${notes.name}']`).click()])
  assert.equal(download.suggestedFilename(), notes.name)
  assert.equal(readFileSync(await download.path(), "utf8"), "Some notes")
}

test("a message's files show as it's written and in the thread", async () => {
  const task = await makeTask(server, board.project, { title: "With files", status: "todo" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /t/${task.id}`, "click thread", "wait No agent has worked on this yet"])
    const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("button", { name: /^Attach files/ }).click()])
    await chooser.setFiles([shot, notes])
    await page.locator(`[title='Download ${notes.name}']`).waitFor()
    await works(ui, page)
    await ui.run(["click css=textarea", "type See these", "press Enter", "wait css=[data-thread] >> text=See these", "wait Fake reply to:", "gone Working…"])
    // They left the box with the message.
    assert.equal(await page.locator(`[aria-label='Remove ${notes.name}']`).count(), 0)
    const thread = page.locator("[data-thread]")
    await works(ui, thread)
    // A page that didn't send them reads them from the host.
    await ui.run([`goto /t/${task.id}`, "wait css=[data-thread] >> text=See these"])
    await works(ui, thread)
  })
})

test("a message with files and no text, and one whose files are gone", async () => {
  const task = await makeTask(server, board.project, { title: "Only files", status: "todo" })
  const file = await upload(notes)
  const gone = (name) => ({ path: file.path.replace(file.id, "0".repeat(file.id.length)).replace(notes.name, name) })
  await server.rpc("tasks.send", { id: task.id, text: listing("", [await upload(shot), file]).trimStart() })
  await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false))
  await server.rpc("tasks.send", { id: task.id, text: listing("Lost", [gone("lost.png"), gone("lost.txt")]) })
  await withBrowser(server, { allowErrors: [/./] }, async (ui) => {
    const thread = ui.page.locator("[data-thread]")
    await ui.run([`goto /t/${task.id}`, "wait css=[data-thread] >> text=Lost", "wait lost.png (unavailable)", "wait lost.txt (unavailable)"])
    await works(ui, thread)
  })
})

test("the files of a message waiting for the agent, and once it's taken back to edit", async () => {
  const task = await makeTask(server, board.project, { title: "Queued files", status: "todo" })
  await server.rpc("tasks.send", { id: task.id, text: "Take your time fake-until-interrupted" })
  await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, true))
  await server.rpc("tasks.send", { id: task.id, queue: true, text: listing("And then these", [await upload(shot), await upload(notes)]) })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /t/${task.id}`, "wait And then these"])
    assert.equal(await page.getByText("Attached files:").count(), 0)
    await works(ui, page)
    await page.getByRole("button", { name: /Unqueue/ }).click()
    await eventually(async () => assert.equal(await page.locator("textarea").inputValue(), "And then these"))
    assert.equal((await server.rpc("tasks.get", { id: task.id })).queued_message ?? null, null)
    await page.getByRole("button", { name: /Unqueue/ }).waitFor({ state: "detached" })
    await works(ui, page)
    await page.locator(`[title='Download ${notes.name}']`).hover()
    await page.locator(`[aria-label='Remove ${notes.name}']`).click()
    await page.locator(`[title='Download ${notes.name}']`).waitFor({ state: "detached" })
    await page.getByRole("button", { name: shot.name, exact: true }).waitFor()
    await page.locator("header button", { hasText: "Stop" }).click()
    await ui.run(["gone Working…"])
  })
})
