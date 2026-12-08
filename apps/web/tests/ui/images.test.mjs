// HE-148: the images a project's tasks generated. The gallery (from the board's header) shows them all with their tasks,
// and attaches, takes off and removes one; the task shows those attached to it; its thread shows the image in place of
// the call that generated it.
import assert from "node:assert/strict"
import fs from "node:fs"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, makeProject, routeRpc, seedBoard, seedThread, startServer, UI, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
})
afterAll(() => server?.stop())

// One red pixel.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="

/** An image `task` generated, as the server keeps one (only an agent's call makes them): its attachment and its row. */
async function generated(task, title, attached) {
  const kept = await server.rpc("attachments.upload", { name: `${title}.png`, data: PNG })
  const db = new DatabaseSync(join(server.dataDir, "board.db"))
  try {
    db.exec("PRAGMA busy_timeout = 5000")
    db.prepare(
      "INSERT INTO project_images (id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at) VALUES (?, ?, ?, ?, ?, ?, NULL, ?, 70, ?)",
    ).run(kept.id, task.project_id, task.id, attached ? 1 : 0, title, `A drawing of a ${title}`, kept.name, "2026-11-01T09:00:00.000Z")
  } finally {
    db.close()
  }
  return kept
}

test("the gallery, the task and its thread show what a task generated", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "Draw the farm", status: "in_review" } })
  const barn = await generated(task, "Barn", true)
  const snowBarn = await generated(task, "Snowy barn", true)
  await generated(task, "Gate", false)
  seedThread(server, task, [
    {
      id: "toolu_image",
      type: "tool_call",
      name: "generate_image",
      kind: "mcp",
      server: "images",
      input: { title: "Barn", prompt: "A drawing of a Barn" },
      status: "completed",
      result: { content: `[image]\nImage ${barn.id} is in the project's gallery.\n(Kept as ${barn.path}.)` },
      created_at: "2026-11-01T09:00:01.000Z",
    },
    {
      id: "toolu_edit",
      type: "tool_call",
      name: "edit_image",
      kind: "mcp",
      server: "images",
      input: { id: barn.id, title: "Snowy barn", prompt: "Add falling snow" },
      status: "completed",
      result: { content: `[image]\nImage ${snowBarn.id} is in the project's gallery.\n(Kept as ${snowBarn.path}.)` },
      created_at: "2026-11-01T09:00:02.000Z",
    },
    { id: "legacy:2:0", type: "assistant_message", text: "Drawn.", created_at: "2026-11-01T09:00:03.000Z" },
  ])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, "wait Draw the farm"])
    await page.getByRole("button", { name: "Generated images" }).click()
    const gallery = page.getByRole("list", { name: "Images" })
    await gallery.locator("img").nth(2).waitFor()
    assert.equal(new URL(page.url()).pathname, `/p/${board.project.id}/images`)
    assert.equal(await gallery.getByRole("listitem").count(), 3)

    // At full size, with what it was asked for.
    await gallery.getByRole("button", { name: "Open Barn" }).click()
    await page.getByText("A drawing of a Barn").waitFor()
    await page.keyboard.press("Escape")
    await page.getByText("A drawing of a Barn").waitFor({ state: "detached" })

    // Attached from the gallery: on the task, and said so here without a reload.
    await gallery.getByRole("button", { name: `Attach it to ${task.key}` }).click()
    await eventually(async () => assert.equal(await gallery.getByRole("button", { name: `Take it off ${task.key}` }).count(), 3))
    assert.equal((await server.rpc("images.ofTask", { task_id: task.id })).length, 3)

    await page.getByRole("button", { name: "Remove Gate" }).click()
    await page.getByRole("button", { name: "Remove", exact: true }).last().click()
    await eventually(async () => assert.equal(await gallery.getByRole("listitem").count(), 2))

    // The task: its thread has the generated and edited images in place of their calls, and its details what's attached.
    await ui.run([`goto /t/${task.id}`, "wait Drawn."])
    await page.locator("[data-generated-image] img").nth(1).waitFor()
    assert.equal(await page.locator("[data-generated-image]").count(), 2)
    await page.locator("[data-task-images] img").first().waitFor()
    assert.equal(await page.locator("[data-task-images]").first().locator("button").count(), 2)
  })
})

test("an image at full size over its task downloads, and closes without the task", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "Draw a fence", status: "in_review" } })
  await generated(task, "Fence", true)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const note = page.getByText("A drawing of a Fence", { exact: true })
    const taskOpen = () => assert.ok(new URL(page.url()).searchParams.has("task"), "the task stays open")
    // In the dialog, then in the panel beside the board, whose Images are in its Details tab.
    for (const side of ["", "&side"]) {
      await ui.run([`goto /p/${board.project.id}?task=${task.id}${side}`, "wait Draw a fence"])
      if (side) await page.getByRole("button", { name: /^details$/i }).click()
      const open = page.locator("[data-task-images]").first().getByRole("button", { name: "Open Fence" })
      await page.locator("[data-task-images] img").first().waitFor()
      await open.click()
      const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Fence.png · Download" }).click()])
      assert.equal(file.suggestedFilename(), "Fence.png")
      assert.equal(fs.readFileSync(await file.path(), "base64"), PNG)
      await note.waitFor()
      await page.keyboard.press("Escape")
      await note.waitFor({ state: "detached" })
      taskOpen()
      // A press beside it.
      await open.click()
      await note.waitFor()
      await page.mouse.click(30, 450)
      await note.waitFor({ state: "detached" })
      taskOpen()
    }

    // A picture pasted into the composer opens the same way, and one picked with its Attach button is there beside it.
    const field = page.getByPlaceholder("Add extra instructions, or press Enter to start")
    await field.click()
    await field.pressSequentially("Like this")
    await field.evaluate((area, png) => {
      const data = new DataTransfer()
      data.items.add(new File([Uint8Array.from(atob(png), (c) => c.codePointAt(0))], "sketch.png", { type: "image/png" }))
      area.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }))
    }, PNG)
    await page.locator('img[alt="sketch.png"]').click()
    const link = page.getByRole("link", { name: "sketch.png · Download" })
    await link.waitFor()
    await page.keyboard.press("Escape")
    await link.waitFor({ state: "detached" })
    taskOpen()
    const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("button", { name: /^Attach files/ }).click()])
    await chooser.setFiles({ name: "gate.png", mimeType: "image/png", buffer: Buffer.from(PNG, "base64") })
    await page.locator('img[alt="gate.png"]').waitFor()
    assert.equal(await page.locator('img[alt="sketch.png"]').count(), 1)
  })
})

test("an image that couldn't be read is read again when it's next shown", async () => {
  const project = await makeProject(server, board.profile, "Orchard", "ORC")
  const task = await server.rpc("tasks.create", { task: { project_id: project.id, title: "Draw a tree", status: "in_review" } })
  const tree = await generated(task, "Tree", true)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    let fails = true
    await routeRpc(page, (r) =>
      r.tag === "attachments.get" && r.payload.id === tree.id && fails ? failure({ _tag: "NotFound", entity: "attachment", id: tree.id }) : undefined,
    )
    if (UI === "react") await page.clock.install()
    const openGallery = () => page.getByRole("button", { name: "Generated images" }).click()
    await ui.run([`goto /p/${project.id}`, "wait Draw a tree"])
    await openGallery()
    await page.getByTitle("Tree (unavailable)").waitFor()
    fails = false
    await ui.run(["click Orchard", "wait Draw a tree", "gone [title='Tree (unavailable)']"])
    // React's page keeps the failure for a minute after it's last shown.
    if (UI === "react") await page.clock.runFor("02:00")
    await openGallery()
    await page.getByRole("list", { name: "Images" }).locator("img[alt='Tree']").waitFor()
  })
})

test("a project with no images says how to get one", async () => {
  const other = await makeProject(server, board.profile, "Empty", "EMP")
  await withBrowser(server, {}, (ui) => ui.run([`goto /p/${other.id}/images`, "wait No images yet"]))
})
