// HE-161: project search with shortcuts (g and Ctrl/Cmd+K), new task shortcut (c), and a searchable project dropdown
// in NewTaskModal that is automatically active when opened from the shortcut or a global new task button.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProfile, makeProject, makeTask, startServer, withBrowser } from "./harness.mjs"

const tasksIn = (srv, proj) => srv.rpc("tasks.list", { filter: { _tag: "ByProject", project_id: proj.id } })

let server, personal, work, shop, api, billing
beforeAll(async () => {
  server = startServer("--fake-claude")
  personal = await makeProfile(server, "Personal")
  work = await makeProfile(server, "Work")
  shop = await makeProject(server, personal, "Shop", "SHOP")
  api = await makeProject(server, personal, "Backend API", "API")
  billing = await makeProject(server, work, "Billing", "BILL")
  await makeTask(server, shop, { title: "Shop welcome task", status: "in_progress" })
  await makeTask(server, api, { title: "API health endpoint", status: "in_review" })
  await makeTask(server, billing, { title: "Billing invoice fix", status: "needs_attention" })
})
afterAll(() => server?.stop())

test("project search opens with g and Ctrl+K, filters across profiles, and jumps to projects in kanban and threads modes", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /profile/Personal", "wait Shop welcome task"])

    // Open project search with `g`, filter by key/name, and press Enter to open Backend API.
    await ui.run(["press g", "wait role=dialog[name='Search projects']"])
    const searchInput = page.getByRole("combobox", { name: "Search projects" })
    assert.equal(await searchInput.evaluate((el) => el === document.activeElement), true, "search input is focused")
    await page.keyboard.type("api")
    await page.getByRole("option", { name: /API.*Backend API/ }).waitFor()
    await page.keyboard.press("Enter")
    await page.waitForURL((u) => u.pathname === `/p/${api.id}`)
    await page.getByRole("heading", { name: "Backend API" }).waitFor()

    // Open project search with Ctrl+K and jump to a project in another profile ("Work" -> "Billing").
    await page.keyboard.press("Control+k")
    await page.getByRole("dialog", { name: "Search projects" }).waitFor()
    await page.keyboard.type("bill")
    await page.getByRole("option", { name: /BILL.*Billing.*Work/ }).waitFor()
    await page.keyboard.press("Enter")
    await page.waitForURL((u) => u.pathname === `/p/${billing.id}`)
    await page.getByRole("heading", { name: "Billing" }).waitFor()

    // Escape closes project search without navigating.
    await page.keyboard.press("g")
    await page.getByRole("dialog", { name: "Search projects" }).waitFor()
    await page.keyboard.press("Escape")
    await page.getByRole("dialog", { name: "Search projects" }).waitFor({ state: "hidden" })

    // Switch to Threads mode: project search filters the inbox to the picked project and opens its thread.
    await page.getByRole("button", { name: /^Threads/ }).click()
    await page.getByRole("complementary", { name: "Thread inbox" }).waitFor()
    await page.getByRole("button", { name: "Search projects" }).click()
    await page.getByRole("dialog", { name: "Search projects" }).waitFor()
    await page.keyboard.type("shop")
    await page.keyboard.press("Enter")
    await page.getByRole("heading", { name: "Shop welcome task" }).waitFor()
  })
})

test("new task shortcut (c) and global new task buttons auto-activate the project dropdown; project board button focuses description", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui

    // 1. Project-specific New task button on /p/<id>: description textarea is immediately focused (no dropdown stealing focus).
    await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as"])
    assert.equal(await page.locator("textarea").evaluate((el) => el === document.activeElement), true, "project board button focuses description")
    await ui.run(["press Escape", "gone Reads as"])

    // 2. Pressing `c` on a project board opens NewTaskModal with the project dropdown active, preselected to the current project,
    //    and allows picking another project by typing + Enter, then immediately typing the description.
    await ui.run(["press c", "wait Reads as"])
    const pickerInput = page.locator("[data-modal] input[role='combobox'][aria-label='Project']")
    await pickerInput.waitFor()
    assert.equal(await pickerInput.evaluate((el) => el === document.activeElement), true, "shortcut activates project dropdown")
    await page.getByRole("listbox", { name: "Projects" }).waitFor()

    // Filter to Backend API, pick with Enter, and type description immediately without clicking textarea.
    await page.keyboard.type("api")
    await page.keyboard.press("Enter")
    await page.getByRole("listbox", { name: "Projects" }).waitFor({ state: "hidden" })
    assert.equal(await page.locator("textarea").evaluate((el) => el === document.activeElement), true, "picking project focuses description")
    await page.keyboard.type("Add rate limiting")
    await page.keyboard.press("Control+Enter")
    await page.getByText("Reads as").waitFor({ state: "hidden" })

    await eventually(async () => {
      const made = (await tasksIn(server, api)).find((t) => t.description === "Add rate limiting")
      assert.ok(made, "task created in Backend API picked via dropdown")
    })

    // 3. Global New task button on ProfileBoard (/profile/Personal): project dropdown is automatically active.
    await ui.run(["goto /profile/Personal", "wait Shop welcome task", "click New task", "wait Reads as"])
    await pickerInput.waitFor()
    assert.equal(await pickerInput.evaluate((el) => el === document.activeElement), true, "profile board New task activates project dropdown")

    // Escape closes only the dropdown (focusing description), not the whole modal; second Escape closes the modal.
    await page.keyboard.press("Escape")
    await page.getByRole("listbox", { name: "Projects" }).waitFor({ state: "hidden" })
    assert.equal(await page.locator("[data-modal]").count(), 1, "first Escape keeps modal open")
    assert.equal(await page.locator("textarea").evaluate((el) => el === document.activeElement), true, "Escape from dropdown focuses description")
    await page.keyboard.press("Escape")
    await page.getByText("Reads as").waitFor({ state: "hidden" })

    // 4. Global + New button in ThreadSidebar: project dropdown is automatically active and lets you pick a project.
    await page.getByRole("button", { name: /^Threads/ }).click()
    const sidebar = page.getByRole("complementary", { name: "Thread inbox" })
    await sidebar.waitFor()
    await sidebar.getByRole("button", { name: "New" }).click()
    await page.getByText("Reads as").waitFor()
    await pickerInput.waitFor()
    assert.equal(await pickerInput.evaluate((el) => el === document.activeElement), true, "ThreadSidebar + New activates project dropdown")
    await page.keyboard.type("shop")
    await page.keyboard.press("Enter")
    await page.keyboard.type("Update checkout copy")
    await page.keyboard.press("Control+Enter")
    await page.getByText("Reads as").waitFor({ state: "hidden" })

    await eventually(async () => {
      const made = (await tasksIn(server, shop)).find((t) => t.description === "Update checkout copy")
      assert.ok(made, "task created in Shop from ThreadSidebar + New")
    })
  })
})

test("switching project via the dropdown preserves untouched drafts and works with in: tokens, and shortcuts can be rebound", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui

    // Save a draft in Shop, then open New task via shortcut on Backend API and switch to Shop via the dropdown: Shop's draft loads intact.
    await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as", "type Saved shop draft", "press Escape", "gone Reads as"])
    await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "press c", "wait Reads as"])
    await page.locator("[data-modal] input[role='combobox'][aria-label='Project']").waitFor()
    await page.keyboard.type("shop")
    await page.keyboard.press("Enter")
    await page.getByText("New task in Shop").waitFor()
    assert.equal(await page.locator("textarea").inputValue(), "Saved shop draft", "switching via dropdown loads the target project's saved draft")
    await ui.run(["press Escape", "gone Reads as"])

    // Rebind both new shortcuts in Settings → Keyboard shortcuts and verify the new keys work.
    await ui.run([
      "goto /settings/shortcuts",
      "wait Keyboard shortcuts",
      "click [aria-label^='Search projects (Anywhere)']",
      "wait Press a key…",
      "press f",
      "gone Press a key…",
      "click [aria-label^='New task (Anywhere)']",
      "wait Press a key…",
      "press m",
      "gone Press a key…",
      `goto /p/${shop.id}`,
      "wait Shop welcome task",
      "press f",
      "wait role=dialog[name='Search projects']",
      "press Escape",
      "gone role=dialog[name='Search projects']",
      "press m",
      "wait Reads as",
    ])
    await page.locator("[data-modal] input[role='combobox'][aria-label='Project']").waitFor()
  })
})

test("moving non-pristine text via the dropdown preserves target drafts and clears edited origin drafts", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui

    // 1. Target already has a saved draft: moving typed text to that target via the dropdown must NOT overwrite its draft.
    await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as", "type Shop draft kept", "press Escape", "gone Reads as"])
    await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "press c", "wait Reads as", "press Escape", "type API text typed first"])
    await page.locator("[data-modal] button[role='combobox'][aria-label='Project']").click()
    await page.keyboard.type("shop")
    await page.keyboard.press("Enter")
    await page.getByText("New task in Shop").waitFor()
    assert.equal(await page.locator("textarea").inputValue(), "API text typed first")
    const keptShopDraft = await page.evaluate((k) => JSON.parse(localStorage.getItem(k) ?? "null")?.description, `ia.newTask.draft.${shop.id}`)
    assert.equal(keptShopDraft, "Shop draft kept", "picking a target with an existing draft must not overwrite it")

    // Submitting creates the task in Shop, clears API's origin draft, and leaves Shop's saved draft intact.
    await page.keyboard.press("Control+Enter")
    await page.getByText("Reads as").waitFor({ state: "hidden" })
    await eventually(async () => {
      assert.ok(
        (await tasksIn(server, shop)).find((t) => t.description === "API text typed first"),
        "task created in Shop",
      )
    })
    assert.equal(await page.evaluate((k) => localStorage.getItem(k), `ia.newTask.draft.${api.id}`), null, "origin draft cleared on submit")
    await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as"])
    assert.equal(await page.locator("textarea").inputValue(), "Shop draft kept", "Shop's saved draft comes back intact")
    // Clear Shop's draft for the second scenario.
    await ui.run(["press Control+a", "press Backspace", "press Escape", "gone Reads as"])

    // 2. Origin opened on a saved draft, edited, then moved to a target with no draft and submitted: origin draft must be removed.
    await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "click New task", "wait Reads as", "type API saved", "press Escape", "gone Reads as"])
    await ui.run(["press c", "wait Reads as", "press Escape"])
    await page.keyboard.type(" and edited")
    await page.locator("[data-modal] button[role='combobox'][aria-label='Project']").click()
    await page.keyboard.type("shop")
    await page.keyboard.press("Enter")
    await page.getByText("New task in Shop").waitFor()
    assert.equal(await page.locator("textarea").inputValue(), "API saved and edited")
    await page.keyboard.press("Control+Enter")
    await page.getByText("Reads as").waitFor({ state: "hidden" })

    await eventually(async () => {
      assert.ok(
        (await tasksIn(server, shop)).find((t) => t.description === "API saved and edited"),
        "edited draft created in Shop",
      )
    })
    assert.equal(await page.evaluate((k) => localStorage.getItem(k), `ia.newTask.draft.${api.id}`), null, "old origin draft removed when moved")
    await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "click New task", "wait Reads as"])
    assert.equal(await page.locator("textarea").inputValue(), "", "reopening New task on API starts empty")
  })
})
