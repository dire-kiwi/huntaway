// What a board asks before a task goes to Done (ConfirmDone.tsx, ConfirmTodos.tsx), by each way there: dropped in the
// column, a section of the list or a cell of a pen's row, and the menus of a card, a row, a node of the graph and a
// phone's card. The work that isn't merged is real: a commit in the task's worktree. The same questions from a task's
// details are taskDetails' and worktreeDetails' checks, and from the assistant's suggestions suggestionsCard's.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { writeFileSync } from "node:fs"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeTask, seedBoard, startServer, tasksByTitle, untilOnScreen, updateTask, withBrowser } from "./harness.mjs"

const WORK = "Header with work to merge"
const BESIDE = "Already done"
const TARGET = "Checkout rework"
const UNMERGED = "Move to Done without merging?"

let server, board, work, target
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server, [{ title: BESIDE, status: "done" }])
  work = await withWork(WORK)
  target = await makeTask(server, board.project, { title: TARGET, status: "todo" })
  await makeTask(server, board.project, { title: "Cart totals", status: "todo", merges_into: target.id })
  const pen = await server.rpc("pens.create", { pen: { profile_id: board.profile.id, name: "Today" } })
  await updateTask(server, work, { pen_id: pen.id })
})
afterAll(() => server?.stop())

/** A task in review with a commit in its worktree that isn't merged. */
async function withWork(title, fields = {}) {
  const t = await makeTask(server, board.project, { title, status: "in_review", ...fields })
  await server.rpc("git.setupWorktree", { id: t.id })
  const { worktree_path: tree } = await server.rpc("tasks.get", { id: t.id })
  const git = (...args) => execFileSync("git", ["-C", tree, "-c", "user.name=t", "-c", "user.email=t@t", ...args])
  writeFileSync(join(tree, "header.css"), `/* ${title} */\n`)
  git("add", "header.css")
  git("commit", "-q", "-m", title)
  return t
}

const get = (t) => server.rpc("tasks.get", { id: t.id })
const card = (page, title) => page.locator("[data-task]", { hasText: title }).first()
const dialog = (page, name) => page.getByRole("dialog", { name })
/** Says no to the question `name`, which leaves `t` where it was. */
async function refuse(page, name, t) {
  const { status } = await get(t)
  await dialog(page, name).getByRole("button", { name: "Cancel" }).click()
  await dialog(page, name).waitFor({ state: "detached" })
  assert.equal((await get(t)).status, status)
}
const fromMenu = (title, as) => [`rclick ${title}`, "click role=menuitem[name='Move to']", `click [role=menu] >> text=${as}`]

test("a card dropped on Done, or completed from its menu, asks about work that isn't merged", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, `wait ${WORK}`])
    await card(page, WORK).dragTo(card(page, BESIDE))
    await dialog(page, UNMERGED).waitFor()
    // The repository's branch is git's default: `master` or `main`.
    const base = execFileSync("git", ["-C", board.project.repo_path, "branch", "--show-current"]).toString().trim()
    const asked = await dialog(page, UNMERGED).textContent()
    const expected = `DEM-2 ${WORK} has work that isn't merged into ${base}. Moving it to Done doesn't merge it`
    assert.ok(asked.includes(expected), asked)
    await refuse(page, UNMERGED, work)
    // Escape is a no too.
    await ui.run([...fromMenu(WORK, "Done"), `wait ${UNMERGED}`, "press Escape", `gone ${UNMERGED}`, `wait css=section[data-status=in_review] >> text=${WORK}`])
    assert.equal((await get(work)).status, "in_review")

    // Nothing merges into it: closed without being merged, it isn't asked about. Nor is another resolution once it's done.
    const closed = await withWork("Dropped for good")
    await ui.run(["wait Dropped for good", ...fromMenu("Dropped for good", "Won't fix")])
    await eventually(async () => assert.equal((await get(closed)).resolution, "wont_fix"))
    await ui.run(fromMenu("Dropped for good", "Not done"))
    await eventually(async () => assert.equal((await get(closed)).resolution, "not_done"))
    assert.equal(await page.getByRole("dialog").count(), 0)

    // A yes moves it.
    const dropped = await withWork("Goes as it is")
    await ui.run(["wait Goes as it is"])
    await card(page, "Goes as it is").dragTo(card(page, BESIDE))
    await dialog(page, UNMERGED).getByRole("button", { name: "Move to Done" }).click()
    await eventually(async () => assert.deepEqual([(await get(dropped)).status, (await get(dropped)).resolution], ["done", "done"]))
    const completed = await withWork("Goes from its menu")
    await ui.run(["wait Goes from its menu", ...fromMenu("Goes from its menu", "Done"), `wait ${UNMERGED}`, "press Control+Enter", `gone ${UNMERGED}`])
    await eventually(async () => assert.equal((await get(completed)).status, "done"))
  })
})

test("the list, a pen's row and the graph ask the same", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, `wait ${WORK}`, "click List view", `wait ${WORK}`])
    await card(page, WORK).dragTo(card(page, BESIDE))
    await dialog(page, UNMERGED).waitFor()
    await refuse(page, UNMERGED, work)
    await ui.run([...fromMenu(WORK, "Done"), `wait ${UNMERGED}`])
    await refuse(page, UNMERGED, work)
    await ui.run(["click Graph view", `wait ${WORK}`, ...fromMenu(WORK, "Done"), `wait ${UNMERGED}`])
    await refuse(page, UNMERGED, work)
    await ui.run(["click Board view", "goto /profile/Default", "click css=[role=tab]:has-text('Active')", "wait css=[data-pen-lane=Today]", `wait ${WORK}`])
    await card(page, WORK).dragTo(page.locator("section[aria-label='The Today pen'] [data-status=done]"))
    await dialog(page, UNMERGED).waitFor()
    await refuse(page, UNMERGED, work)
  })
})

test("on a phone, a card's Move menu asks too", async () => {
  await withBrowser(server, { size: "390x844", touch: true }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, "click role=tab[name=/In review/]"])
    // Its column slides in: the menu's button is pressed where it stops.
    await untilOnScreen(page, WORK)
    await ui.run([`click [aria-label="Move ${WORK} to…"]`, "click role=menuitemradio[name='Done']", `wait ${UNMERGED}`])
    await refuse(page, UNMERGED, work)
  })
})

test("closing a task others merge into or land after asks where they go", async () => {
  const under = await makeTask(server, board.project, { title: "The level under", status: "todo" })
  await makeTask(server, board.project, { title: "The level over", status: "todo", start_from: `DEM-${under.number}` })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, `wait ${TARGET}`, ...fromMenu(TARGET, "Won't fix"), "wait Complete as won't fix?"])
    assert.match(await dialog(page, "Complete as won't fix?").textContent(), /is closed without being merged\..*DEM-4 merges into it: its merge waits/)
    await refuse(page, "Complete as won't fix?", target)
    await ui.run([...fromMenu(TARGET, "Not done"), "wait Complete as not done?", 'click role=button[name="Complete as not done"]'])
    await eventually(async () => assert.equal((await get(target)).resolution, "not_done"))
  })
})

test("an unfinished todo list is asked about first, then the work", async () => {
  const demo = startServer("--demo")
  try {
    const [profile] = await demo.rpc("profiles.list")
    const project = (await demo.rpc("projects.list", { profile_id: profile.id })).find((p) => p.name === "Demo")
    const title = "Something being worked on"
    const { [title]: t } = await tasksByTitle(demo, project)
    const status = async () => (await demo.rpc("tasks.get", { id: t.id })).status
    await withBrowser(demo, {}, async (ui) => {
      const { page } = ui
      const todos = dialog(page, "The todo list isn't complete")
      await ui.run([`goto /p/${project.id}`, `wait ${title}`, ...fromMenu(title, "Done")])
      await todos.waitFor()
      assert.match(
        await todos.textContent(),
        /stays In progress until its agent's todo list is complete\. These 5 items aren't done:.*You can move it to Done anyway\./,
      )
      await todos.getByRole("button", { name: "Cancel" }).click()
      await todos.waitFor({ state: "detached" })
      assert.equal(await status(), "in_progress")
      await ui.run(fromMenu(title, "Done"))
      await todos.getByRole("button", { name: "Move anyway" }).click()
      await eventually(async () => assert.equal(await status(), "done"))
    })
  } finally {
    demo.stop()
  }
})
