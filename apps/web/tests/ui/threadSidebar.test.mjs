import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { column, DEMO_TASKS, eventually, seedBoard, startServer, tasksByTitle, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server, DEMO_TASKS)
})
afterAll(() => server?.stop())

// HE-160: thread-first inbox sidebar with kanban toggle and settling independent of the kanban board.
test("switches between kanban and thread-first sidebar, settles threads independently of kanban status, and persists across reload", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /", "wait Something being worked on"])

    // Switch from Kanban to Threads view using the sidebar mode toggle.
    await page.getByRole("button", { name: /^Threads/ }).click()
    await page.waitForURL((u) => u.pathname.startsWith("/t/"))

    // The thread-first inbox sidebar lists active threads with priority ordering (Needs attention first).
    const sidebar = page.getByRole("complementary", { name: "Thread inbox" })
    await sidebar.getByText("A task waiting on an answer").waitFor()
    await sidebar.getByText("Finished work to look over").waitFor()
    await sidebar.getByText("Something being worked on").waitFor()

    // The highest priority thread ("A task waiting on an answer") is open full-width in the main pane.
    await page.locator("main").waitFor()
    await page.getByRole("heading", { name: "A task waiting on an answer" }).waitFor()

    // Click another thread in the inbox sidebar to open it directly.
    await sidebar.getByText("Finished work to look over").click()
    await page.getByRole("heading", { name: "Finished work to look over" }).waitFor()

    // Settle "Finished work to look over" from the TaskView header without changing its kanban status.
    await page.getByRole("button", { name: "Settle", exact: true }).click()

    // Settling advances to another active thread and puts the settled thread under Settled.
    await eventually(async () => {
      const byTitle = await tasksByTitle(server, board.project)
      const task = byTitle["Finished work to look over"]
      assert.ok(task.settled_at, "task should have settled_at timestamp")
      assert.equal(task.status, "in_review", "settling must not alter its kanban column")
    })

    // The thread-first mode persists across reloads.
    await page.reload()
    await page.getByRole("complementary", { name: "Thread inbox" }).waitFor()
    await page.waitForURL((u) => u.pathname.startsWith("/t/"))

    // Open the Settled section and verify the settled thread is tucked there.
    await sidebar.getByRole("button", { name: /Settled/ }).click()
    await sidebar.getByText("Finished work to look over").waitFor()

    // Switch back to Kanban view: lands cleanly on the kanban board with the settled task still in In review!
    await page.getByRole("button", { name: /^Kanban/ }).click()
    await page.waitForURL((u) => u.pathname === "/profile/Default" && u.search === "")
    await column(page, "In review").getByText("Finished work to look over").waitFor()

    // Switch back to Threads, restore the settled thread, and verify search works.
    await page.getByRole("button", { name: /^Threads/ }).click()
    await sidebar.getByText("Finished work to look over").click()
    await page.getByRole("button", { name: "Unsettle", exact: true }).click()
    await eventually(async () => {
      const byTitle = await tasksByTitle(server, board.project)
      assert.equal(byTitle["Finished work to look over"].settled_at, null)
    })

    // Filter threads with the sidebar search input.
    const searchInput = sidebar.getByPlaceholder("Search threads…")
    await searchInput.fill("waiting on an answer")
    await sidebar.getByText("A task waiting on an answer").waitFor()
    await eventually(async () => {
      assert.equal(await sidebar.getByText("Something being worked on").count(), 0)
    })
    await searchInput.fill("")
    await sidebar.getByText("Something being worked on").waitFor()
  })
})

test("deleting the open thread from the sidebar navigates away, and compare view opens in threads mode", async () => {
  const fanA = await server.rpc("tasks.create", {
    task: { project_id: board.project.id, title: "Fanout option A", status: "in_review", fanout_id: "fan-threads-1" },
  })
  await server.rpc("tasks.create", {
    task: { project_id: board.project.id, title: "Fanout option B", status: "in_review", fanout_id: "fan-threads-1" },
  })
  const doomed = await server.rpc("tasks.create", {
    task: { project_id: board.project.id, title: "Thread to delete", status: "needs_attention" },
  })

  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /", "wait Something being worked on"])
    await page.getByRole("button", { name: /^Threads/ }).click()

    const sidebar = page.getByRole("complementary", { name: "Thread inbox" })

    // Open Compare view from the thread's Details tab in threads mode.
    await sidebar.getByText("Fanout option A").click()
    await page.getByRole("heading", { name: "Fanout option A" }).waitFor()
    await page.getByRole("button", { name: "details", exact: true }).click()
    await page.getByRole("button", { name: /Compare all 2/ }).click()
    await page.locator("[data-compare]").waitFor()
    await page.waitForURL((u) => u.pathname === `/t/${fanA.id}` && u.search === "?compare")
    await page.keyboard.press("Escape")
    await page.locator("[data-compare]").waitFor({ state: "hidden" })
    await page.waitForURL((u) => u.pathname === `/t/${fanA.id}` && u.search === "")

    // Delete the currently open thread from the sidebar context menu: must move to the next thread, not "Task not found.".
    await sidebar.getByText("Thread to delete").click()
    await page.getByRole("heading", { name: "Thread to delete" }).waitFor()
    await sidebar.getByText("Thread to delete").click({ button: "right" })
    await page.locator("[role=menu]").getByText("Delete…").click()
    await page.getByRole("button", { name: "Delete", exact: true }).click()
    await page.waitForURL((u) => u.pathname !== `/t/${doomed.id}`)
    await eventually(async () => {
      assert.equal(await page.getByText("Task not found.").count(), 0)
    })
  })
})
