// A task's worktree in its details: what it starts from (API 96), set until its branch exists and then only shown, the
// files attached to its description, tearing the worktree down, and deleting the task with its branch. The worktrees are
// real ones, in the server's data folder; no agent runs.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeTask, seedBoard, startServer, updateTask, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
  git("branch", "next")
})
afterAll(() => server?.stop())

const git = (...args) => execFileSync("git", ["-C", board.project.repo_path, ...args], { encoding: "utf8" })
const get = (t) => server.rpc("tasks.get", { id: t.id })
const open = (t) => [`goto /p/${board.project.id}?task=${t.id}`, "wait css=aside:has(h3:text-is('Worktree'))"]
const worktree = (page) => page.locator("section:has(h3:text-is('Worktree'))")
/** The rows of the Worktree section, by their label. */
const row = (page, label) => worktree(page).locator(`div:has(> span:text-is("${label}"))`).last()

test("what a task starts from is set in its details until its branch exists", async () => {
  const other = await makeTask(server, board.project, { title: "The one before" })
  const task = await makeTask(server, board.project, { title: "Starts elsewhere" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(open(task))
    const field = worktree(page).locator("input")
    assert.match(await field.getAttribute("placeholder"), /^\S.*, or a task, branch, #PR or commit$/)
    assert.equal(await field.inputValue(), "")
    assert.match(await row(page, "State").textContent(), /not created \(created on first run\)/)

    // Another task's key, saved with Enter, which stacks it on that; a value set elsewhere shows.
    await field.fill(` DEM-${other.number} `)
    await field.press("Enter")
    await eventually(async () => assert.deepEqual((await get(task)).start_from, { type: "task", task_id: other.id }))
    await eventually(async () => assert.equal(await field.inputValue(), `DEM-${other.number}`))
    await ui.run(["wait css=aside section:has(h3:text-is('Lands after')) >> text=The one before"])
    await updateTask(server, task, { start_from: "#12" })
    await eventually(async () => assert.equal(await field.inputValue(), "#12"))

    // One it can't start from says why, and stays in the field to put right.
    await field.fill(`DEM-${task.number}`)
    await page.locator("h3:text-is('Worktree')").click()
    await ui.run(["wait Couldn't change where it starts from:"])
    assert.equal(await field.inputValue(), `DEM-${task.number}`)
    assert.equal((await get(task)).start_from.type, "pull_request")
    // Left blank, it's the base branch again, and the error goes.
    await field.fill("")
    await field.press("Enter")
    await ui.run(["gone Couldn't change where it starts from:"])
    await eventually(async () => assert.equal((await get(task)).start_from, null))

    // Once it has a branch, what it started from is only shown.
    await field.fill("next")
    await field.press("Enter")
    await eventually(async () => assert.deepEqual((await get(task)).start_from, { type: "branch", branch: "next" }))
    await worktree(page).getByRole("button", { name: "Set up" }).click()
    await worktree(page).getByRole("button", { name: "Tear down…" }).waitFor()
    assert.equal(await worktree(page).locator("input").count(), 0)
    assert.equal(await row(page, "Started from").textContent(), "Started fromnext")
    const { branch, worktree_path } = await get(task)
    assert.match(await row(page, "Branch").textContent(), new RegExp(`${branch}$`))
    assert.match(await row(page, "Path").textContent(), new RegExp(`${worktree_path}$`))
  })
})

test("a worktree is torn down with what its dialog asks, and a task deleted with its branch", async () => {
  const task = await makeTask(server, board.project, { title: "Torn down" })
  const gone = await makeTask(server, board.project, { title: "Deleted with its branch" })
  const into = await makeTask(server, board.project, { title: "Merges into it", merges_into: gone.id })
  for (const t of [task, gone]) await server.rpc("git.setupWorktree", { id: t.id })
  const { branch } = await get(task)
  const { branch: deleted } = await get(gone)
  execFileSync("touch", [`${(await get(task)).worktree_path}/uncommitted`])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([...open(task), "click Tear down…", `wait role=dialog >> text=${branch}`])
    const dialog = page.getByRole("dialog", { name: "Tear down worktree" })
    // Work that isn't committed keeps it, until that's to be thrown away.
    await dialog.getByRole("button", { name: "Tear down" }).click()
    await eventually(async () => assert.match(await dialog.textContent(), /uncommitted|untracked|modified/))
    assert.equal((await get(task)).worktree_state, "ready")
    await dialog.getByRole("switch", { name: "Discard uncommitted changes" }).click()
    await dialog.getByRole("button", { name: "Tear down" }).click()
    await dialog.waitFor({ state: "detached" })
    // The call's answer closes the dialog; the new state comes with the board's event, just after.
    await eventually(async () => assert.match(await row(page, "State").textContent(), /removed \(set up again on the next run\)/))
    assert.match(git("branch", "--list", branch), new RegExp(branch))

    // Deleting a task says what waits for it, and takes its branch if that's asked for.
    await ui.run([...open(gone), "click Delete task", `wait DEM-${into.number} merges into it: its merge waits`])
    await page.getByRole("switch", { name: `Also delete branch ${deleted}` }).click()
    await page.getByRole("dialog", { name: "Delete task" }).getByRole("button", { name: "Delete" }).click()
    await ui.run(["gone role=dialog"])
    await assert.rejects(get(gone))
    await eventually(() => assert.equal(git("branch", "--list", deleted), ""))
  })
})

test("a description's attached files are shown rather than listed", async () => {
  const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
  const image = await server.rpc("attachments.upload", { name: "shot.png", data: png })
  const notes = await server.rpc("attachments.upload", { name: "notes.txt", data: Buffer.from("Some notes").toString("base64") })
  const task = await makeTask(server, board.project, {
    title: "With files",
    description: ["See these.", "", "Attached files:", `- ${image.path}`, `- ${notes.path}`].join("\n"),
  })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([...open(task), "wait css=[data-details] >> text=See these."])
    const details = page.locator("[data-details]")
    await details.getByRole("button", { name: "shot.png" }).click()
    await ui.run(["wait shot.png · Download", "press Escape", "gone shot.png · Download"])
    const [download] = await Promise.all([page.waitForEvent("download"), details.locator("[title='Download notes.txt']").click()])
    assert.equal(download.suggestedFilename(), "notes.txt")
    assert.doesNotMatch(await details.textContent(), /Attached files/)
  })
})
