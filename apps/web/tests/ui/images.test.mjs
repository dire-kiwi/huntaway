// HE-148: the images a project's tasks generated. The gallery (from the board's header) shows them all with their tasks,
// and attaches, takes off and removes one; the task shows those attached to it; its thread shows the image in place of
// the call that generated it.
import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProject, pick, pickedValue, seedBoard, seedThread, startServer, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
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
    ).run(kept.id, board.project.id, task.id, attached ? 1 : 0, title, `A drawing of a ${title}`, kept.name, "2026-11-01T09:00:00.000Z")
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

test("a project with no images says how to get one", async () => {
  const other = await makeProject(server, board.profile, "Empty", "EMP")
  await withBrowser(server, {}, (ui) => ui.run([`goto /p/${other.id}/images`, "wait No images yet"]))
})

test("host settings lets the user pick the default image generator (HE-167)", async () => {
  const info = await server.rpc("host.info")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /hosts/${info.host_id}`, "wait Image generator"])
    const select = page.getByRole("combobox", { name: "Image generator" })
    assert.equal(await pickedValue(select), "")
    await pick(select, "gpt_image")
    await eventually(async () => assert.equal((await server.rpc("host.settings")).image_generator, "gpt_image"))
    await pick(select, "")
    await eventually(async () => assert.equal((await server.rpc("host.settings")).image_generator, null))
  })
})
