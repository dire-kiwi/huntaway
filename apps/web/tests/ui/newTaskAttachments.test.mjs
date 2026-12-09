// HE-54: files attached in the new task dialog, pasted, dropped or picked, are uploaded to the host it goes on and listed
// in its description; its draft keeps them.
import assert from "node:assert/strict"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { dropFiles, eventually, makeTask, seedBoard, startServer, withBrowser } from "./harness.mjs"

let server, project, dir, files
beforeAll(async () => {
  dir = mkdtempSync(join(tmpdir(), "ia-drop-"))
  files = ["one.txt", "two.txt"].map((name) => join(dir, name))
  for (const f of files) writeFileSync(f, f)
  server = startServer()
  ;({ project } = await seedBoard(server))
})
afterAll(() => {
  server?.stop()
  if (dir) rmSync(dir, { recursive: true, force: true })
})

const tasks = () => server.rpc("tasks.list", { filter: { _tag: "ByProject", project_id: project.id } })

/** Pastes a small PNG into the description, as a screenshot comes: "image.png". */
const pasteImage = (page) =>
  page.evaluate(async () => {
    const canvas = document.createElement("canvas")
    canvas.width = 4
    canvas.height = 3
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"))
    const data = new DataTransfer()
    data.items.add(new File([blob], "image.png", { type: "image/png" }))
    const area = document.querySelector("textarea[aria-label=Description]")
    area.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }))
  })

test("an image pasted into a new task's description is attached to the task", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${project.id}`, "click New task", "wait New task in Demo", "type Look at this"])
    await pasteImage(page)
    await ui.run(["wait img[alt^=pasted-]"])
    // Kept in the draft: closed and opened again, it's still there.
    await ui.run(["press Escape", "gone New task in Demo", "click New task", "wait img[alt^=pasted-]", "press Control+Enter", "gone New task in Demo"])
    const task = await eventually(async () => {
      const made = (await tasks()).find((t) => t.description.startsWith("Look at this"))
      assert.ok(made)
      return made
    })
    assert.match(task.description, /^Look at this\n\nAttached files:\n- \S+\/pasted-[\d-]+\.png$/)
  })
})

test("files dropped on a new task and on a message box are each attached once", async () => {
  const task = await makeTask(server, project, { title: "Dropped on", status: "todo" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const uploads = []
    page.on("websocket", (ws) => ws.on("framesent", (f) => uploads.push(...(String(f.payload).match(/"attachments\.upload"/g) ?? []))))
    // A file's chip downloads it once it's uploaded.
    const attached = () => page.locator("[title^='Download ']").evaluateAll((els) => els.map((e) => e.title).toSorted())
    const both = ["Download one.txt", "Download two.txt"]

    await ui.run([`goto /p/${project.id}`, "click New task", "wait New task in Demo", "type Dropped here"])
    await dropFiles(page, page.locator("textarea[aria-label=Description]"), files)
    await eventually(async () => assert.deepEqual(await attached(), both))
    await ui.run(["press Control+Enter", "gone New task in Demo"])
    const made = await eventually(async () => {
      const found = (await tasks()).find((t) => t.description.startsWith("Dropped here"))
      assert.ok(found)
      return found
    })
    // In whichever order their uploads ended.
    const listed = made.description.split("\n").slice(3)
    assert.deepEqual(listed.map((l) => l.replace(/^- .*\//, "")).toSorted(), ["one.txt", "two.txt"])
    assert.equal(uploads.length, 2, "each file uploaded once")

    await ui.run([`goto /t/${task.id}`, "click thread", "wait No agent has worked on this yet"])
    await dropFiles(page, page.locator("textarea").last(), files)
    await eventually(async () => assert.deepEqual(await attached(), both))
  })
})
