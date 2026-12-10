import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { column, DEMO_TASKS, eventually, makeProfile, makeProject, seedBoard, startServer, tasksByTitle, withBrowser } from "./harness.mjs"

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

test("threads view stays strictly per profile and remembers each profile's open thread", async () => {
  const workProfile = await makeProfile(server, "work")
  const workProject = await makeProject(server, workProfile, "WorkApp", "WRK")
  const workTask = await server.rpc("tasks.create", {
    task: { project_id: workProject.id, title: "Work profile thread", status: "needs_attention" },
  })
  const workSecond = await server.rpc("tasks.create", {
    task: { project_id: workProject.id, title: "Second work thread", status: "in_review" },
  })

  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /", "wait Something being worked on"])

    // Pin the work project in Kanban mode to verify it does not bleed work tasks into Default's Threads inbox.
    await page.evaluate((key) => localStorage.setItem("ia.pinnedProjects", JSON.stringify([key])), `${workProject.host_id ?? "local"}:${workProject.id}`)
    await page.reload()
    await ui.run(["wait Something being worked on"])

    // Switch to Threads view on Default: only Default's threads appear, never work's.
    await page.getByRole("button", { name: /^Threads/ }).click()
    const sidebar = page.getByRole("complementary", { name: "Thread inbox" })
    await sidebar.getByText("Finished work to look over").waitFor()
    assert.equal(await sidebar.getByText("Work profile thread").count(), 0)

    // Pick a specific thread in Default.
    await sidebar.getByText("Finished work to look over").click()
    await page.getByRole("heading", { name: "Finished work to look over" }).waitFor()

    // Switch to the work profile in Threads view: sidebar and main pane switch to work's threads only.
    await sidebar.getByRole("tab", { name: /^w work/i }).click()
    await sidebar.getByText("Work profile thread").waitFor()
    await sidebar.getByText("Second work thread").waitFor()
    assert.equal(await sidebar.getByText("Finished work to look over").count(), 0)
    await page.waitForURL((u) => u.pathname === `/t/${workTask.id}`)

    // Settle the open work thread: advances to the second work thread and updates work's unsettled count.
    await page.getByRole("button", { name: "Settle", exact: true }).click()
    await page.waitForURL((u) => u.pathname === `/t/${workSecond.id}`)

    // Switch back to Default: returns straight to the thread we had open in Default.
    await sidebar.getByRole("tab", { name: /^D Default/i }).click()
    await page.getByRole("heading", { name: "Finished work to look over" }).waitFor()
    assert.equal(await sidebar.getByText("Second work thread").count(), 0)
  })
})

test("deleting the open thread from its Details tab in threads mode advances cleanly without Task not found", async () => {
  const soloProfile = await makeProfile(server, "solo")
  const soloProject = await makeProject(server, soloProfile, "SoloApp", "SOL")
  const first = await server.rpc("tasks.create", {
    task: { project_id: soloProject.id, title: "Delete me from details", status: "needs_attention" },
  })
  const second = await server.rpc("tasks.create", {
    task: { project_id: soloProject.id, title: "Next thread after details delete", status: "in_review" },
  })

  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /profile/solo`, "wait Delete me from details"])

    // Switch to Threads view: top thread ("Delete me from details") opens automatically.
    await page.getByRole("button", { name: /^Threads/ }).click()
    await page.waitForURL((u) => u.pathname === `/t/${first.id}`)
    await page.getByRole("heading", { name: "Delete me from details" }).waitFor()

    // Delete the open thread from its own Details tab: advances straight to the second thread.
    await page.getByRole("button", { name: "details", exact: true }).click()
    await page.getByRole("button", { name: "Delete task" }).click()
    await page.getByRole("button", { name: "Delete", exact: true }).click()
    await page.waitForURL((u) => u.pathname === `/t/${second.id}`)
    await page.getByRole("heading", { name: "Next thread after details delete" }).waitFor()
    assert.equal(await page.getByText("Task not found.").count(), 0)

    // Delete the last remaining active thread from Details: lands cleanly on Inbox zero (no bounce back).
    await page.getByRole("button", { name: "details", exact: true }).click()
    await page.getByRole("button", { name: "Delete task" }).click()
    await page.getByRole("button", { name: "Delete", exact: true }).click()
    await page.waitForURL((u) => u.pathname === "/profile/solo")
    await page.getByRole("heading", { name: "No active threads" }).waitFor()
    assert.equal(await page.getByText("Task not found.").count(), 0)
  })
})
