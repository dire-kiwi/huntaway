// What a task's message box gets from its host: the boards `@` offers (HA-303) and the skills `/` and `$` list (IA-146,
// 6.4), from the old messageBox check.
// Under the text: the models and efforts of the thread's agent, the model Claude Code fell back to, dictation, and the
// files attached.
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { makeProject, makeTask, pick, pickedValue, routeRpc, seedBoard, startServer, success, withBrowser } from "./harness.mjs"

let server, board, notes
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
  const other = async (name, access, key, title) => {
    const profile = await server.rpc("profiles.create", { profile: { name, agent_access: access } })
    const project = await makeProject(server, profile, `${name} project`, key)
    await makeTask(server, project, { title, status: "todo" })
  }
  // work lets Default's agents in; secret doesn't.
  await other("work", ["Default"], "WRK", "Deploy previews")
  await other("secret", [], "SEC", "Deploy secrets")
  notes = await makeTask(server, board.project, { title: "Release notes", status: "in_review" })
})
afterAll(() => server?.stop())

const listed = (page) => page.locator("role=listbox[name='Projects and tasks'] >> role=option").allInnerTexts()

// HA-303: `@` lists projects and tasks on the profile's own board and those that let its agents in, and picking one puts
// its key in (qualified with its profile when it's another's).
test("@ in the message box offers the boards that let the profile's agents in, and picks a key", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const value = () => page.locator("textarea").inputValue()
    await ui.run([`goto /t/${notes.id}`, "click thread", "click css=textarea", "type See @deplo", "wait role=option[name=/Deploy previews/]"])
    const options = await listed(page)
    assert.ok(!options.some((o) => o.includes("secrets")), `secret's board isn't offered: ${options}`)
    assert.equal(await page.getByRole("option", { name: /Deploy previews/ }).getAttribute("title"), "Deploy previews (work project)")
    await ui.run(["press Enter"])
    assert.equal(await value(), "See work:WRK-1 ")
    await ui.run(["type and @release", "wait role=option[name=/Release notes/]", "press Tab"])
    const key = `${board.project.key}-${notes.number}`
    assert.equal(await value(), `See work:WRK-1 and ${key} `)
    // HA-400: both are listed under the text, and say what their keys are for.
    const chips = page.locator("[aria-label=Mentions]")
    await chips.getByTitle(`Release notes (${board.project.name}): its agent reads the key ${key}, and can look the task up on the board`).waitFor()
    assert.equal((await chips.innerText()).replaceAll(/\s+/g, " ").trim(), `Mentions work:WRK-1 Deploy previews ${key} Release notes`)
  })
})

// HE-141: the GPUI page's field is the browser's, which takes GPUI's text once it has drawn what was typed.
test("what's typed faster than the page draws, or composed by an input method, stays as it is", async () => {
  const task = await makeTask(server, board.project, { title: "Typed fast", status: "in_review" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const box = page.locator("textarea")
    await ui.run([`goto /t/${task.id}`, "click thread", "click css=textarea"])
    // One to four letters in each frame, and between a frame and the next: the text is always all of them.
    const wrong = await page.evaluate(async () => {
      const field = document.querySelector("textarea")
      const lost = []
      let typed = ""
      for (let i = 0; i < 120; i++) {
        for (let n = 0; n <= i % 4; n++) {
          const letter = "abcdefghij klmnop"[(i + n) % 17]
          document.execCommand("insertText", false, letter)
          typed += letter
          if (field.value !== typed) lost.push([i, field.value.length, typed.length])
        }
        await new Promise((done) => (i % 3 ? requestAnimationFrame(done) : setTimeout(done)))
        if (field.value !== typed) lost.push([i, field.value.length, typed.length])
      }
      return lost
    })
    assert.deepEqual(wrong, [])
    await box.press("Control+a")
    await page.keyboard.press("Backspace")
    await page.waitForFunction(() => document.querySelector("textarea").value === "")

    const ime = await page.context().newCDPSession(page)
    const frames = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))))
    await page.keyboard.type("a ")
    for (const text of ["n", "に", "にh", "にほ", "にほん"]) {
      await ime.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length })
      await frames()
      assert.equal(await box.inputValue(), `a ${text}`)
    }
    await ime.send("Input.insertText", { text: "日本" })
    await page.keyboard.type(" b")
    await frames()
    assert.equal(await box.inputValue(), "a 日本 b")
  })
})

// IA-146: typing `/` lists the agent's skills, as the host finds them.
test("the / menu lists a skill saved in the project, and picks it", async () => {
  const content = "---\nname: release-notes\ndescription: Write the release notes.\n---\n\nWrite them.\n"
  await server.rpc("agentTools.addSkill", { project_id: board.project.id, skill: { content } })
  const task = await makeTask(server, board.project, { title: "Notes", status: "in_review" })
  await withBrowser(server, {}, async (ui) => {
    await ui.run([`goto /t/${task.id}`, "click thread", "click css=textarea", "type /rel", "wait Write the release notes.", "press Enter"])
    assert.equal(await ui.page.locator("textarea").inputValue(), "/release-notes ")
  })
})

// IA-146 review: `$` is Codex's: the host says which agent a task's config is. The test server can't run Codex, so the
// task's skills are the board's.
test("$ lists a Codex task's skills", async () => {
  const codex = await server.rpc("configs.create", { config: { name: "Codex", config_dir: "", agent: "codex" } })
  await server.rpc("profiles.update", { id: board.profile.id, patch: { claude_config_ids: [codex.id] } })
  const task = await makeTask(server, board.project, { title: "Codex notes", status: "in_review", claude_config_id: codex.id })
  await withBrowser(server, {}, async (ui) => {
    await ui.run([`goto /t/${task.id}`, "click thread", "click css=textarea", "type $rel", "wait $release-notes", "press Enter"])
    assert.equal(await ui.page.locator("textarea").inputValue(), "$release-notes ")
  })
})

const optionsOf = async (page, combobox) => {
  await combobox.click()
  const list = page.locator(`[role=listbox][id="${await combobox.getAttribute("aria-controls")}"]`)
  const texts = await list.getByRole("option").allInnerTexts()
  await page.keyboard.press("Escape")
  return texts.map((t) => t.trim())
}

/** A model as `configs.models` lists it. */
const agentModel = (id, name, is_default, efforts) => ({ id, name, description: null, is_default, efforts, default_effort: null })

test("the model and effort offered are the ones the thread's Codex or ACP config lists", async () => {
  const make = (config) => server.rpc("configs.create", { config: { config_dir: "", ...config } })
  const codex = await make({ name: "Codex lists", agent: "codex" })
  const acp = await make({ name: "Gemini", agent: "acp" })
  const models = {
    [codex.id]: [
      agentModel("gpt-6.1-sol", "GPT-6.1 Sol", true, ["low", "high", "ultra"]),
      agentModel("gpt-6.1-luna", "GPT-6.1 Luna", false, ["minimal", "low"]),
    ],
    [acp.id]: [agentModel("gemini-3-pro", "Gemini 3 Pro", true, []), agentModel("gemini-3-flash", "Gemini 3 Flash", false, [])],
  }
  await server.rpc("profiles.update", { id: board.profile.id, patch: { claude_config_ids: [codex.id, acp.id] } })
  const task = await makeTask(server, board.project, { title: "On Codex", status: "in_review", claude_config_id: codex.id })
  const other = await makeTask(server, board.project, { title: "On Gemini", status: "in_review", claude_config_id: acp.id })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await routeRpc(page, (r) => (r.tag === "configs.models" ? success(models[r.payload.id]) : undefined))
    const model = page.locator('[role=combobox][title="Model"]')
    const effort = page.locator('[role=combobox][title="Effort"]')
    await ui.run([`goto /t/${task.id}`, "click thread", "wait Default model (gpt-6.1-sol)"])
    assert.deepEqual(await optionsOf(page, model), ["Default model (gpt-6.1-sol)", "GPT-6.1 Sol", "GPT-6.1 Luna", "Specific model…"])
    assert.deepEqual(await optionsOf(page, effort), ["Default effort", "low effort", "high effort", "ultra effort"])
    // The efforts are the picked model's.
    await pick(model, "gpt-6.1-luna")
    await page.waitForFunction(() => document.querySelector('[role=combobox][title="Model"]')?.getAttribute("data-value") === "gpt-6.1-luna")
    assert.deepEqual(await optionsOf(page, effort), ["Default effort", "minimal effort", "low effort"])
    assert.equal((await server.rpc("tasks.get", { id: task.id })).model, "gpt-6.1-luna")
    await pick(model, { label: "Specific model…" })
    await ui.run(["wait [placeholder='model id, e.g. gpt-6.1-sol']"])

    await ui.run([`goto /t/${other.id}`, "click thread", "wait Default model (gemini-3-pro)"])
    assert.equal(await pickedValue(model), "")
    assert.deepEqual(await optionsOf(page, model), ["Default model (gemini-3-pro)", "Gemini 3 Pro", "Gemini 3 Flash", "Specific model…"])
  })
})

// HE-59: what the mark of the model Claude Code fell back to says. Put in the database, as a run leaves it.
test("the model a session fell back to says why", async () => {
  const task = await makeTask(server, board.project, { title: "Flagged", status: "in_review" })
  const db = new DatabaseSync(join(server.dataDir, "board.db"))
  try {
    db.exec("PRAGMA busy_timeout = 5000")
    const fallback = { from: "claude-opus-5-5", to: "claude-opus-4-8", reason: "refusal", at: "2026-11-01T09:00:00.000Z" }
    db.prepare("UPDATE tasks SET model_fallback = ? WHERE id = ?").run(JSON.stringify(fallback), task.id)
  } finally {
    db.close()
  }
  await withBrowser(server, {}, async (ui) => {
    await ui.run([`goto /t/${task.id}`, "click thread", `wait [title^="Opus 5.5's safeguards flagged this session ("]`])
    const badge = ui.page.locator(`[title$="), so Opus 4.8 answers it instead of Opus 5.5."]`).first()
    assert.equal((await badge.textContent()).trim(), "Opus 4.8")
  })
})

const speech = (active) => success({ unsupported: null, models: [], active, downloading: null, failed: null })

// HE-89
test("the microphone goes to Settings → Voice input with no speech model, and its keys are the browser's platform's", async () => {
  const keys = async (platform) => {
    let title
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await page.addInitScript((p) => Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => p }), platform)
      await routeRpc(page, (r) => (r.tag === "speech.status" ? speech("base") : undefined))
      await ui.run([`goto /t/${notes.id}`, "click thread"])
      title = await page.getByRole("button", { name: "Dictate" }).getAttribute("title")
    })
    return title
  }
  assert.equal(await keys("MacIntel"), "Dictate (⌘⇧D, or hold it down while you speak)")
  assert.equal(await keys("Linux x86_64"), "Dictate (Ctrl+Shift+D, or hold it down while you speak)")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await routeRpc(page, (r) => (r.tag === "speech.status" ? speech(null) : undefined))
    await ui.run([`goto /t/${notes.id}`, "click thread", `click [title="Set up dictation: download a speech model in Settings → Voice input"]`])
    await page.waitForURL((u) => u.pathname === "/settings/voice")
  })
})

test("a file attached is downloaded from its chip, and taken off", async () => {
  const file = await server.rpc("attachments.upload", { name: "notes.txt", data: Buffer.from("Kept as it was.\n").toString("base64") })
  const gone = { ...file, id: "00000000-0000-4000-8000-000000000000", name: "gone.txt" }
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const key = `ia.composer.draft.${(await server.rpc("host.info")).host_id}:${notes.id}`
    await page.addInitScript(
      ([k, v]) => localStorage.getItem(k) === null && localStorage.setItem(k, v),
      [key, JSON.stringify({ text: "", files: [file, gone] })],
    )
    await ui.run([`goto /t/${notes.id}`, "click thread", `wait [title="Download notes.txt"]`, "wait gone.txt (unavailable)"])
    const [download] = await Promise.all([page.waitForEvent("download"), page.locator(`[title="Download notes.txt"]`).click()])
    assert.equal(download.suggestedFilename(), "notes.txt")
    assert.equal(readFileSync(await download.path(), "utf8"), "Kept as it was.\n")
    await page.locator(`[title="Download notes.txt"]`).hover()
    await page.getByRole("button", { name: "Remove notes.txt" }).click()
    await ui.run([`gone [title="Download notes.txt"]`, "wait gone.txt (unavailable)"])
  })
})
