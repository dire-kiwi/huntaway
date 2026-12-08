import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, gate, makeProject, makeTask, pick, routeRpc, seedBoard, startServer, withBrowser } from "./harness.mjs"

// The profile's assistant (6.7; the old assistant.test.mjs): its page, its Memory tab, and its approval rules and action
// log. The old checks called `/profiles/{id}/assistant…` and routed `POST /assistant/memory/file`; these call the
// `assistant.*` and `approvalRules.*` RPCs and hold `assistant.writeMemoryFile` on the page's websocket (`routeRpc`).

let server, profile
beforeAll(async () => {
  server = startServer()
  ;({ profile } = await seedBoard(server))
})
afterAll(() => server?.stop())

const memory = () => server.rpc("assistant.memory", { profile_id: profile.id })
const readFile = async (path) => (await server.rpc("assistant.memoryFile", { profile_id: profile.id, path })).content
const writeFile = (path, content) => server.rpc("assistant.writeMemoryFile", { profile_id: profile.id, path, content, force: true })
const editorValue = (page) => page.getByRole("textbox", { name: "Edit MEMORY.md" }).inputValue()
const waitValue = (page, value) => page.waitForFunction((v) => document.querySelector("textarea[aria-label='Edit MEMORY.md']")?.value === v, value)

// HA-119: each profile has an assistant, which the sidebar opens full width and which is off the board.
test("the sidebar opens the profile's assistant, which stays off the board", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([
      "goto /profile/Default",
      "wait Drop a task here to start its agent",
      "click css=nav[aria-label=Assistant] >> text=Assistant",
      "wait Message your assistant",
    ])
    assert.equal(new URL(page.url()).pathname, "/assistant/Default")
    // Opening it made it, as A-1 in no project, with a folder of its own.
    const assistant = await server.rpc("assistant.get", { profile_id: profile.id })
    assert.deepEqual([assistant.task_type, assistant.number, assistant.project_id, assistant.work_dir], ["assistant", 1, null, `assistants/${assistant.id}`])
    await ui.run(["wait A-1"])
    // A chat, not a task: no Start, no changes or review, no status to move it to.
    for (const name of [/^start$/i, /^(changes|review)$/i]) assert.equal(await page.getByRole("button", { name }).count(), 0, String(name))
    assert.equal(await page.getByText("Pull request", { exact: true }).count(), 0)

    // Not on the profile's board, or in its counts.
    await ui.run(["goto /profile/Default", "wait Drop a task here to start its agent"])
    assert.equal(await page.getByText("A-1", { exact: true }).count(), 0)

    // Its own page, loaded afresh, moves to the assistant's page.
    await ui.run([`goto /t/${assistant.id}`, "wait Message your assistant"])
    await page.waitForURL(/\/assistant\/Default$/)
  })
})

// HA-121: the assistant's Memory tab edits its files, keeps an unsaved edit while another file or tab is open, saves with
// Ctrl+S wherever the focus is, won't overwrite what the assistant wrote meanwhile, and shows each file's history.
test("the Memory tab edits the assistant's files and shows their history", async () => {
  await writeFile("MEMORY.md", "# Memory\n- The cat is called Mog\n")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const editor = page.getByRole("textbox", { name: "Edit MEMORY.md" })
    await ui.run(["goto /assistant/Default", "wait Message your assistant", "click memory", "wait About you", "click MEMORY.md"])
    await waitValue(page, "# Memory\n- The cat is called Mog\n")
    // Every memory file shows how much of it a run is told.
    await ui.run(["wait 33 / 8,000 characters"])
    await editor.click()
    await page.keyboard.press("Control+End")
    await page.keyboard.type("- Likes walks")
    // An edit outlasts opening another file, and the thread.
    await ui.run(["click USER.md", "wait About the user", "click thread", "wait Message your assistant", "click memory", "click MEMORY.md"])
    await page.waitForFunction(() => document.querySelector("textarea[aria-label='Edit MEMORY.md']")?.value.includes("Likes walks"))
    // Saved with Ctrl+S, though the focus isn't in the editor.
    await page.getByRole("button", { name: "History" }).focus()
    await page.keyboard.press("Control+s")
    // (The history has a commit of yours already, from the write above: wait for the save itself.)
    await page.waitForFunction(() => !document.querySelector("[title='Not saved']"))
    await ui.run(["click History", "wait You"])
    await eventually(async () => assert.equal(await readFile("MEMORY.md"), "# Memory\n- The cat is called Mog\n- Likes walks"))

    // The assistant writes it meanwhile: a save is refused until you pick whose to keep.
    await editor.click()
    await page.keyboard.type(" a lot")
    await writeFile("MEMORY.md", "the assistant's\n")
    await ui.run(["click Save", "wait since you opened it", "click Load its version", "gone since you opened it"])
    await waitValue(page, "the assistant's\n")

    // An older version, restored (the history is still open).
    await ui.run(["click Start the assistant's memory", "wait Restore this version", "click Restore this version", "wait Lasting facts"])
    // (Its diff says "Lasting facts" too: wait for the restore itself, which commits the assistant's edit first.)
    await eventually(async () => assert.match(await readFile("MEMORY.md"), /^# Memory\n\n<!-- Lasting facts/))
  })
})

// HA-240: Ctrl+S saves a draft as soon as its file is opened again, before the editor's effects have run.
test("a draft saves as soon as its file is opened again", async () => {
  await writeFile("MEMORY.md", "# Memory\n")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /assistant/Default", "wait Message your assistant", "click memory", "click MEMORY.md"])
    await waitValue(page, "# Memory\n")
    await page.getByRole("textbox", { name: "Edit MEMORY.md" }).click()
    await page.keyboard.press("Control+End")
    await page.keyboard.type("- kept")
    await ui.run(["click USER.md", "wait About the user"])
    // Ctrl+S the moment the new editor is in the page, in the same task as its first render.
    await page.evaluate(() => {
      const list = [...document.querySelectorAll("aside button")].find((b) => b.textContent.includes("MEMORY.md"))
      new MutationObserver((_, observer) => {
        if (!document.querySelector("textarea[aria-label='Edit MEMORY.md']")) return
        observer.disconnect()
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }))
      }).observe(document.body, { childList: true, subtree: true })
      list.click()
    })
    await page.waitForFunction(() => !document.querySelector("[title='Not saved']"))
    await eventually(async () => assert.equal(await readFile("MEMORY.md"), "# Memory\n- kept"))
  })
})

// HA-121 review: what's typed while a save is on its way isn't lost when it's saved, even in the editor of the file opened
// again meanwhile, and Ctrl+S on a file you haven't changed (a daily log not written yet, say) saves nothing.
test("an edit made while the Memory tab saves stays", async () => {
  await writeFile("MEMORY.md", "# Memory\n")
  const { today } = await memory()
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    // The save is held until more has been typed.
    const saves = gate()
    let holding = true
    const calls = await routeRpc(page, (request) => (request.tag === "assistant.writeMemoryFile" && holding ? saves.hold() : undefined))
    await ui.run(["goto /assistant/Default", "wait Message your assistant", "click memory", "click MEMORY.md"])
    await waitValue(page, "# Memory\n")
    await page.getByRole("textbox", { name: "Edit MEMORY.md" }).click()
    await page.keyboard.press("Control+End")
    await page.keyboard.type("- first")
    await page.keyboard.press("Control+s")
    await eventually(() => assert.equal(saves.held(), 1))
    // Another file is opened and this one again while it saves (a new editor), and more typed there.
    await ui.run(["click USER.md", "wait About the user", "click MEMORY.md"])
    await waitValue(page, "# Memory\n- first")
    await page.getByRole("textbox", { name: "Edit MEMORY.md" }).click()
    await page.keyboard.press("Control+End")
    await page.keyboard.type(" and second")
    // The save goes on, and the list is read again after it.
    holding = false
    const before = calls.length
    saves.release()
    await eventually(() => assert.ok(calls.slice(before).some((c) => c.tag === "assistant.memory")))
    await ui.run(["click History", "wait You"])
    assert.equal(await readFile("MEMORY.md"), "# Memory\n- first")
    // The editor still has what came after it, unsaved.
    await eventually(async () => assert.equal(await editorValue(page), "# Memory\n- first and second"))
    assert.equal(await page.getByRole("button", { name: "Save", exact: true }).isEnabled(), true)
    await page.keyboard.press("Control+s")
    await page.waitForFunction(() => !document.querySelector("[title='Not saved']"))
    await eventually(async () => assert.equal(await readFile("MEMORY.md"), "# Memory\n- first and second"))

    // Today's log isn't written by a Ctrl+S on its empty editor: no write is sent.
    await ui.run([`click ${today.slice("memory/".length)}`, "wait isn't there yet"])
    const writes = calls.filter((c) => c.tag === "assistant.writeMemoryFile").length
    await page.keyboard.press("Control+s")
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r())))
    assert.equal(calls.filter((c) => c.tag === "assistant.writeMemoryFile").length, writes)
    assert.ok(!(await memory()).files.some((f) => f.path === today))
  })
})

// HE-141: on the GPUI page, Save stayed off for a file whose save was answered with the tab left.
test("a memory file's save is settled with the Memory tab left meanwhile", async () => {
  await writeFile("MEMORY.md", "# Memory\n")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const saves = gate()
    let holding = true
    await routeRpc(page, (r) => (r.tag === "assistant.writeMemoryFile" && holding ? saves.hold() : undefined))
    const openFile = ["click memory", "click MEMORY.md"]
    await ui.run(["goto /assistant/Default", "wait Message your assistant", ...openFile])
    await waitValue(page, "# Memory\n")
    const field = page.getByRole("textbox", { name: "Edit MEMORY.md" })
    await field.press("Control+End")
    await page.keyboard.type("- first")
    await page.keyboard.press("Control+s")
    await eventually(() => assert.equal(saves.held(), 1))
    await ui.run(["click thread", "wait Message your assistant"])
    holding = false
    saves.release()
    await eventually(async () => assert.equal(await readFile("MEMORY.md"), "# Memory\n- first"))
    await ui.run(openFile)
    await waitValue(page, "# Memory\n- first")
    await field.press("Control+End")
    await page.keyboard.type(", second")
    await page.getByRole("button", { name: "Save", exact: true }).click()
    await eventually(async () => assert.equal(await readFile("MEMORY.md"), "# Memory\n- first, second"))
  })
})

// HA-123: the assistant's approval rules are edited in its Details tab (HE-31; collapsed until opened, HA-326), and its
// Actions tab lists what they asked about.
test("the assistant's rules can be changed, and a draft isn't saved until it's saved", async () => {
  const rules = () => server.rpc("approvalRules.get", { profile_id: profile.id })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([
      "goto /assistant/Default",
      "wait Message your assistant",
      "click Details",
      "click role=button[name='Rules']",
      "wait 7 allow",
      "wait 15 ask",
      "wait 7 never",
      "wait (the defaults, for Google)",
    ])
    await ui.run(["click Edit rules", "wait Approval rules", "click Ask before the assistant creates a task on the board"])
    // Trying a tool name says which rule decides it.
    await ui.run(["click css=[aria-label='A tool name to try the rules on']", "type mcp__huntaway__create_task", "wait (mcp__huntaway__create_task)"])
    // Cancelled, nothing changes.
    await ui.run(["click Cancel", "gone Approval rules"])
    assert.equal((await rules()).is_default, true)
    await ui.run([
      "click Edit rules",
      "wait Approval rules",
      "click Ask before the assistant creates a task on the board",
      "click Save rules",
      "gone Approval rules",
      "wait 16 ask",
    ])
    const saved = await rules()
    assert.equal(saved.is_default, false)
    assert.deepEqual(saved.rules.at(-1), { tool: "mcp__huntaway__create_task", decision: "ask" })
    // Back to the defaults, from the dialog.
    page.once("dialog", (d) => d.accept())
    await ui.run(["click Edit rules", "wait Approval rules", "click Defaults", "gone Approval rules", "wait (the defaults, for Google)"])
    assert.equal((await rules()).is_default, true)
    await ui.run(["click actions", "wait Nothing yet"])
  })
})

// HA-123 review: two rules for one tool aren't saved with one of them dropped; the dialog says so, and what's saved
// decides as its Try a tool showed.
test("the rules dialog won't save two rules for one tool, and what it saves decides as it showed", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([
      "goto /assistant/Default",
      "wait Message your assistant",
      "click Details",
      "click role=button[name='Rules']",
      "click Edit rules",
      "wait Approval rules",
    ])
    const rows = await page.locator("[aria-label='Rules'] input").count()
    // Bash: allow, then bash: never beneath it.
    for (const [tool, decision] of [
      ["Bash", "allow"],
      ["bash", "never"],
    ]) {
      await ui.run(["click Add a rule"])
      const n = await page.locator("[aria-label='Rules'] input").count()
      await page.getByRole("textbox", { name: `Rule ${n}'s tool` }).fill(tool)
      await pick(page.getByRole("combobox", { name: `Rule ${n}'s decision` }), decision)
    }
    assert.equal(await page.locator("[aria-label='Rules'] input").count(), rows + 2)
    await ui.run(["click css=[aria-label='A tool name to try the rules on']", "type Bash", "wait never (bash)", "wait has more than one rule"])
    assert.equal(await page.getByRole("button", { name: "Save rules" }).isDisabled(), true)
    assert.equal(await page.locator("[aria-label='Rules'] input[aria-invalid='true']").count(), 2)
    // The allow goes: saved, it's never, as shown.
    await ui.run([`click Remove rule ${rows + 1}`, "gone has more than one rule", "wait never (bash)", "click Save rules", "gone Approval rules"])
    const saved = await server.rpc("approvalRules.get", { profile_id: profile.id })
    assert.deepEqual(
      saved.rules.filter((r) => r.tool.toLowerCase() === "bash"),
      [{ tool: "bash", decision: "never" }],
    )
    // Put back for the other tests.
    await server.rpc("approvalRules.set", { profile_id: profile.id, update: { reset: true } })
  })
})

/**
 * Puts `items` on assistant `assistant`'s tracked list in the server's database, as `track_work` leaves them (the board
 * has no RPC that adds to it, and no agent runs here). The page reads it with the board's snapshot when it opens.
 */
const seedTracked = (assistant, items) => {
  const at = "2026-11-01T09:00:00.000Z"
  const db = new DatabaseSync(join(server.dataDir, "board.db"))
  try {
    db.exec("PRAGMA busy_timeout = 5000")
    const tracked = items.map((i) => ({ note: null, url: null, task_id: null, task_key: null, status: "working", created_at: at, updated_at: at, ...i }))
    db.prepare("UPDATE tasks SET tracked = ? WHERE id = ?").run(JSON.stringify(tracked), assistant.id)
  } finally {
    db.close()
  }
}

// HE-19: an item that follows a task opens the task in a dialog over the assistant's page, the board's tasks or not (one
// in an archived project isn't on the board, and the dialog looks it up).
test("the assistant's tracked work opens the tasks it follows in a dialog", async () => {
  const assistant = await server.rpc("assistant.get", { profile_id: profile.id })
  const shelf = await makeProject(server, profile, "Shelf", "SHE")
  const shelved = await makeTask(server, shelf, { title: "A task on the shelf" })
  await server.rpc("projects.update", { id: shelf.id, patch: { archived: true } })
  const live = await makeProject(server, profile, "Live", "LIV")
  const followed = await makeTask(server, live, { title: "A followed task" })
  seedTracked(assistant, [
    { id: "a", title: "Following the live one", task_id: followed.id, task_key: followed.key },
    { id: "b", title: "Following the archived one", task_id: shelved.id, task_key: shelved.key },
  ])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const dialog = page.getByRole("dialog", { name: "Task" })
    for (const [item, task] of [
      ["Following the live one", followed],
      ["Following the archived one", shelved],
    ]) {
      await ui.run(["goto /assistant/Default", `wait ${item}`, `click ${item}`])
      await dialog.getByText(task.title, { exact: true }).first().waitFor()
      assert.equal(new URL(page.url()).searchParams.get("modal"), task.id)
      assert.equal(new URL(page.url()).pathname, "/assistant/Default")
    }
  })
})

test("an item of the assistant's tracked work has a menu: its task, its link, and taking it off the list", async () => {
  const assistant = await server.rpc("assistant.get", { profile_id: profile.id })
  const project = await makeProject(server, profile, "Menu", "MEN")
  const followed = await makeTask(server, project, { title: "Followed from a menu" })
  seedTracked(assistant, [
    { id: "a", title: "Both of them", task_id: followed.id, task_key: followed.key, url: "https://example.com/issue/1" },
    { id: "b", title: "Neither", status: "waiting_user" },
  ])
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const list = page.getByRole("group", { name: "Tracked work" })
    const items = page.locator("[role=menu] [role^=menuitem]")
    const menuOf = async (title) => {
      await list.getByText(title, { exact: true }).click({ button: "right" })
      await items.first().waitFor()
      return (await items.allInnerTexts()).map((t) => t.trim())
    }
    await ui.run(["goto /assistant/Default", "wait Both of them", "wait 1 waiting on you"])
    assert.deepEqual(await list.locator("[data-status]").evaluateAll((els) => els.map((e) => e.getAttribute("data-status"))), ["working", "waiting_user"])
    assert.deepEqual(await menuOf("Both of them"), [`Open ${followed.key}`, "Open link", "Remove from the list"])
    await items.getByText(`Open ${followed.key}`, { exact: true }).click()
    await page.getByRole("dialog", { name: "Task" }).getByText(followed.title, { exact: true }).first().waitFor()
    assert.equal(new URL(page.url()).searchParams.get("modal"), followed.id)
    await ui.run(["press Escape", "gone role=dialog[name='Task']"])
    assert.deepEqual(await menuOf("Neither"), ["Remove from the list"])
    await items.getByText("Remove from the list", { exact: true }).click()
    await ui.run(["gone Neither", "wait Both of them"])
    const left = (await server.rpc("tasks.get", { id: assistant.id })).tracked
    assert.deepEqual(
      left.map((i) => i.id),
      ["a"],
    )
  })
})

// HE-141: the GPUI page said under the file open now why the save of the one before had failed.
test("a memory file's failed save isn't said of the file opened since", async () => {
  await writeFile("MEMORY.md", "# Memory\n")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const saves = gate()
    await routeRpc(page, (r) => (r.tag === "assistant.writeMemoryFile" ? saves.hold() : undefined))
    await ui.run(["goto /assistant/Default", "wait Message your assistant", "click memory", "click MEMORY.md"])
    await waitValue(page, "# Memory\n")
    await page.getByRole("textbox", { name: "Edit MEMORY.md" }).press("Control+End")
    await page.keyboard.type("- refused")
    await page.keyboard.press("Control+s")
    await eventually(() => assert.equal(saves.held(), 1))
    await ui.run(["click USER.md", "wait About the user"])
    const refused = failure({ _tag: "Invalid", field: "content", reason: "that file was refused" })
    saves.release(refused)
    // What is read after it comes after it.
    await ui.run(["click History", "wait Start the assistant's memory"])
    assert.equal(await page.getByText("that file was refused").count(), 0)
    // With its own file open, it is said.
    await ui.run(["click MEMORY.md"])
    await waitValue(page, "# Memory\n- refused")
    await page.getByRole("textbox", { name: "Edit MEMORY.md" }).press("Control+s")
    await eventually(() => assert.equal(saves.held(), 1))
    saves.release(refused)
    await ui.run(["wait that file was refused"])
  })
})
