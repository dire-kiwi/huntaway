import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProject, makeTask, seedBoard, startServer, withBrowser } from "./harness.mjs"

// HE-163: each project has an assistant of its own, opened from a quiet icon beside the project in the sidebar (and on
// its board's header): the profile assistant's kind of thread, made the first time it's opened, apart from the profile's.

let server, profile, project, other
beforeAll(async () => {
  server = startServer()
  ;({ profile, project } = await seedBoard(server, [{ title: "Fix the login" }]))
  other = await makeProject(server, profile, "Api", "API")
})
afterAll(() => server?.stop())

const assistantOf = (p) => server.rpc("assistant.get", { profile_id: profile.id, project_id: p.id })

test("the icon beside a project opens its own assistant, apart from the profile's", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /p/" + project.id, "wait Fix the login"])
    const icon = page.getByRole("button", { name: "Demo's assistant", exact: true })
    // Quiet: hidden until the row is hovered, and says what it opens.
    assert.equal(await icon.evaluate((b) => getComputedStyle(b).opacity), "0")
    assert.match(await icon.getAttribute("title"), /^Demo's assistant: a lasting conversation about this project/)
    await icon.locator("xpath=..").hover()
    await eventually(async () => assert.equal(await icon.evaluate((b) => getComputedStyle(b).opacity), "1"))
    await icon.click()
    await page.waitForURL(new RegExp(`/p/${project.id}/assistant$`))
    await ui.run(["wait Message your assistant", "wait Demo assistant"])

    // Opening it made it: an assistant in no project, for Demo, with a workspace of its own.
    const made = await assistantOf(project)
    assert.deepEqual([made.task_type, made.project_id, made.assistant_project_id, made.work_dir], ["assistant", null, project.id, `assistants/${made.id}`])
    await ui.run([`wait ${made.key}`])
    // Its memory, but not the profile's brief or routines; no changes or review.
    assert.equal(await page.getByRole("button", { name: "memory", exact: true }).count(), 1)
    for (const name of ["brief", "routines", "changes", "review"]) assert.equal(await page.getByRole("button", { name, exact: true }).count(), 0, name)
    // Shown open in the sidebar, while the project's own row isn't.
    assert.equal(await icon.getAttribute("aria-current"), "true")
    await ui.run(["click memory", "wait About you"])

    // The other project's, and the profile's own, are others.
    await ui.run([`goto /p/${other.id}/assistant`, "wait Message your assistant", "wait Api assistant"])
    const api = await assistantOf(other)
    const own = await server.rpc("assistant.get", { profile_id: profile.id })
    assert.equal(new Set([made.id, api.id, own.id]).size, 3)
    assert.equal(own.assistant_project_id ?? null, null)
    await ui.run(["goto /assistant/Default", "wait Message your assistant", `wait ${own.key}`, "click brief"])

    // Its own task page moves to the project's assistant page; the crumb goes back to the project's board.
    await ui.run([`goto /t/${made.id}`, "wait Message your assistant"])
    await page.waitForURL(new RegExp(`/p/${project.id}/assistant$`))
    await page.getByTitle("Demo's own assistant: back to its board").click()
    await page.waitForURL(new RegExp(`/p/${project.id}$`))
    // The board's header opens it too.
    await page
      .locator("header")
      .getByTitle(/^Demo's assistant/)
      .click()
    await page.waitForURL(new RegExp(`/p/${project.id}/assistant$`))
  })
})

test("the project's assistant isn't on its board, nor counted with its tasks", async () => {
  const made = await assistantOf(project)
  await makeTask(server, project, { title: "Second task" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${project.id}`, "wait Second task"])
    assert.equal(await page.getByText(made.key, { exact: true }).count(), 0)
    assert.equal(await page.getByText("Demo assistant", { exact: true }).count(), 0)
  })
})
