import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, makeProject, routeRpc, seedBoard, startServer, success, withBrowser } from "./harness.mjs"

let server, project
beforeAll(async () => {
  server = startServer()
  ;({ project } = await seedBoard(server))
})
afterAll(() => server?.stop())

// HA-25: the project settings are in tabs down the side. Changes on one tab are kept while another is open, the tabs
// with any are marked, and Save changes saves them all, from any tab. (Saved from Automations, as the old check did: a
// tab that saves as it goes, whose own content is 6.5's, so the check waits for its heading.)
test("unsaved changes are kept across the tabs and saved together", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const tab = (name) => page.getByRole("tab", { name: new RegExp(`^${name}`) })
    const panel = page.getByRole("tabpanel")
    // An unknown tab is the first one.
    await ui.run([`goto /p/${project.id}/settings/nope`, "wait Danger zone"])
    assert.equal(await tab("General").getAttribute("aria-selected"), "true")

    await panel.getByLabel("Name").fill("Renamed")
    await tab("Worktrees").click()
    await page.waitForURL(/\/settings\/worktrees$/)
    // Exactly, as its ? is "Help: Base branch".
    await panel.getByLabel("Base branch", { exact: true }).fill("trunk")
    await ui.run(["wait Unsaved changes in General, Worktrees"])
    assert.equal(await tab("General").getByLabel("Unsaved changes").count(), 1)
    assert.equal(await tab("Agents").getByLabel("Unsaved changes").count(), 0)

    await tab("General").click()
    assert.equal(await panel.getByLabel("Name").inputValue(), "Renamed")

    // Saved from a tab that saves as it goes.
    await tab("Automations").click()
    await ui.run(["wait css=h2:text-is('Automations')", "click Save changes", "gone Save changes"])
    const saved = await server.rpc("projects.get", { id: project.id })
    assert.equal(saved.name, "Renamed")
    assert.equal(saved.base_branch, "trunk")

    // A change put back as it was isn't one, and Discard drops the others.
    await page.reload()
    await ui.run(["wait css=h2:text-is('Automations')"])
    await tab("Worktrees").click()
    await panel.getByLabel("Base branch", { exact: true }).fill("dev")
    await panel.getByLabel("Base branch", { exact: true }).fill("trunk")
    await tab("General").click()
    await panel.getByLabel("Key").fill("RNM")
    await ui.run(["wait Unsaved changes in General"])
    assert.equal(await tab("Worktrees").getByLabel("Unsaved changes").count(), 0)
    await ui.run(["click Discard", "gone Unsaved changes"])
    assert.equal(await panel.getByLabel("Key").inputValue(), project.key)
  })
})

const TABS = { general: /^General/, worktrees: /^Worktrees/, prompts: /^Prompts/, scripts: /^Status scripts/, review: /^Review/ }
/** The fields that follow the project: where each is, and what an outside change puts in it. */
const FOLLOWING = [
  { name: "a field", tab: "general", label: "Group", patch: (v) => ({ group_name: v }), of: (p) => p.group_name },
  { name: "a script", tab: "worktrees", label: "Setup script", patch: (v) => ({ setup_script: v }), of: (p) => p.setup_script },
  { name: "a prompt", tab: "prompts", label: "Start prompt", patch: (v) => ({ start_prompt: v }), of: (p) => p.start_prompt },
  { name: "a column's script", tab: "scripts", label: "Done", patch: (v) => ({ status_scripts: { done: v } }), of: (p) => p.status_scripts.done },
  {
    name: "a reviewer's instructions",
    tab: "review",
    label: "What it looks for",
    patch: (v) => ({ reviewers: [{ claude_config_id: null, model: null, effort: null, prompt: v }] }),
    of: (p) => p.reviewers[0].prompt,
    open: "click Instructions and skills",
  },
]

// HE-141: on the GPUI page an outside change that a field showed became an edit of it: the next one was kept out, and
// Save put the older one back.
test.each(FOLLOWING)("$name follows the project until it's typed in, and again once that's saved or discarded", async ({ tab, label, patch, of, open }) => {
  const outside = (v) => server.rpc("projects.update", { id: project.id, patch: patch(v) })
  const saved = async () => of(await server.rpc("projects.get", { id: project.id }))
  await outside("zero")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    // (React's Group, which suggests the groups there are, is a combobox.)
    const panel = page.getByRole("tabpanel")
    const text = (name) => panel.getByRole("textbox", { name, exact: true }).or(panel.getByRole("combobox", { name, exact: true }))
    const field = text(label)
    const unsaved = page.getByText(/^Unsaved changes in/)
    const shows = (v) => eventually(async () => assert.equal(await field.inputValue(), v))
    const type = async (more) => {
      await field.click()
      await page.keyboard.press("Control+End")
      await page.keyboard.type(more)
    }
    await ui.run([`goto /p/${project.id}/settings/${tab}`, ...(open ? [open] : [])])
    await shows("zero")
    for (const v of ["one", "two"]) {
      await outside(v)
      await shows(v)
      assert.equal(await unsaved.count(), 0)
    }
    await type(" +mine")
    // Typed in, it keeps what's typed.
    await unsaved.waitFor()
    await ui.run(["click Save changes", "gone Unsaved changes"])
    await eventually(async () => assert.equal(await saved(), "two +mine"))
    await outside("three")
    await shows("three")
    assert.equal(await unsaved.count(), 0)

    // Discarded, it shows the project's again, and saving something else doesn't write it.
    await type(" dropped")
    await unsaved.waitFor()
    await ui.run(["click Discard", "gone Unsaved changes"])
    await shows("three")
    await outside("four")
    await shows("four")
    await page.getByRole("tab", { name: /^Worktrees/ }).click()
    await text("Teardown script").fill(`teardown of ${tab}`)
    await outside("five")
    await ui.run(["click Save changes", "gone Unsaved changes"])
    await eventually(async () => assert.equal((await server.rpc("projects.get", { id: project.id })).teardown_script, `teardown of ${tab}`))
    assert.equal(await saved(), "five")
    await page.getByRole("tab", { name: TABS[tab] }).click()
    if (open && !(await field.isVisible())) await ui.run([open])
    await shows("five")

    // Changed elsewhere to just what's typed, there's nothing to save; what's typed stays through the change after that.
    await type("!")
    await unsaved.waitFor()
    await outside("five!")
    await unsaved.waitFor({ state: "hidden" })
    await outside("six")
    await unsaved.waitFor()
    await shows("five!")
    await ui.run(["click Discard", "gone Unsaved changes"])
    await shows("six")
  })
})

// HA-406: the board's own settings are in tabs down the side too, the open one in the URL. (The Hosts panel is M7's:
// the check waits for its tab rather than its Add host.)
test("the global settings are in tabs, the open one in the URL", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const tab = (name) => page.getByRole("tab", { name: new RegExp(`^${name}`) })
    // An unknown tab is the first one.
    await ui.run(["goto /settings/nope", "wait role=tab[name=/^Hosts/]"])
    assert.equal(await tab("Hosts").getAttribute("aria-selected"), "true")
    assert.equal(await page.getByText("Keyboard shortcuts", { exact: true }).count(), 1, "only its tab, not its panel")

    await tab("Keyboard shortcuts").click()
    await page.waitForURL(/\/settings\/shortcuts$/)
    await ui.run(["wait css=h2:text-is('Keyboard shortcuts')"])
    await page.reload()
    await ui.run(["wait css=h2:text-is('Keyboard shortcuts')"])
    assert.equal(await tab("Keyboard shortcuts").getAttribute("aria-selected"), "true")
  })
})

// The old Settings: a tab whose panel would show nothing has none. On a server whose agents are off, its host keeps no
// agent configs and has no skills to set; a board with a profile has archived projects.
test("the settings show the tabs that have something to show", async () => {
  await withBrowser(server, {}, async (ui) => {
    await ui.run(["goto /settings", "wait role=tab[name=/^Archived projects/]"])
    for (const hidden of ["Agent configs", "Skills and MCP"]) assert.equal(await ui.page.getByRole("tab", { name: hidden }).count(), 0, hidden)
    assert.equal(await ui.page.getByRole("tab", { name: "Assistant" }).count(), 1)
  })
})

/** What became of a task's worktree, as `projects.removeMergedWorktrees` answers. */
const result = (number, title, removed, detail) => ({ task_id: `t${number}`, number, title, removed, detail })
test("Remove merged worktrees says which it kept, and why", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    let answer = []
    await routeRpc(page, (r) => (r.tag === "projects.removeMergedWorktrees" ? success(answer) : undefined))
    await ui.run([`goto /p/${project.id}/settings/worktrees`, "click css=button:has-text('Remove merged worktrees')", "wait No done tasks have worktrees."])
    answer = [result(1, "Landed", true, "its work is merged"), result(2, "Half done", false, "2 uncommitted files")]
    await ui.run(["click css=button:has-text('Remove merged worktrees')", "wait Removed 1, kept 1."])
    const { key } = await server.rpc("projects.get", { id: project.id })
    await ui.run([`wait ${key}-1`, "wait Landed", "wait removed, its work is merged", `wait ${key}-2`, "wait Half done", "wait kept: 2 uncommitted files"])
    assert.equal(await page.getByText("kept: 2 uncommitted files").getAttribute("title"), "2 uncommitted files")
  })
})

test("deleting a project goes home", async () => {
  const gone = await makeProject(server, await server.rpc("profiles.list").then((l) => l[0]), "Gone", "GONE")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    let refuse = true
    await routeRpc(page, (r) =>
      r.tag === "projects.delete" && refuse ? failure({ _tag: "Conflict", reason: "agent_running", detail: "Gone has agents running" }) : undefined,
    )
    await ui.run([`goto /p/${gone.id}/settings`, "click css=button:has-text('Delete project')", "wait css=[role=dialog] >> text=This deletes the project"])
    const confirm = page.getByRole("dialog").getByRole("button", { name: "Delete project" })
    await confirm.click()
    await ui.run(["wait Gone has agents running"])
    assert.equal(new URL(page.url()).pathname, `/p/${gone.id}/settings`)
    refuse = false
    await confirm.click()
    await ui.run(["gone css=[role=dialog]", "gone Project not found."])
    // Home is the profile's board.
    await page.waitForURL((u) => u.pathname === "/profile/Default")
  })
})
