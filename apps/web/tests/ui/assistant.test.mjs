import assert from "node:assert/strict"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { describe, test } from "vite-plus/test"
import { eventually, gate, linkHost, makeProfile, pick, pickedValue, routeRpc, withBoard, withHubAndHost } from "./harness.mjs"

const editorValue = (page) => page.getByRole("textbox", { name: "Edit MEMORY.md" }).inputValue()
const waitValue = (page, value) => page.waitForFunction((v) => document.querySelector("textarea[aria-label='Edit MEMORY.md']")?.value === v, value)
const waitSaved = (page) => page.waitForFunction(() => !document.querySelector("[title='Not saved']"))
const appendMem = async (page, text) => {
  await page.getByRole("textbox", { name: "Edit MEMORY.md" }).click()
  await page.keyboard.press("Control+End")
  await page.keyboard.type(text)
}
const openMemory = async (ui, expected, waitAbout = false) => {
  await ui.run(["goto /assistant/Default", "wait Message your assistant", "click memory", ...(waitAbout ? ["wait About you"] : []), "click MEMORY.md"])
  await waitValue(ui.page, expected)
}
const assistants = async (server, profile) =>
  (await server.rpc("tasks.list", { filter: { _tag: "ByProfile", profile_id: profile.id, include_assistant: true } })).filter(
    (t) => t.task_type === "assistant",
  )
const routine = (name, expr) => ({ name, trigger: { kind: "cron", expr }, action: { kind: "message_assistant", message: "Anything new?" } })
const setAssistantHost = (server, profile, assistant_host) => server.rpc("profiles.update", { id: profile.id, patch: { assistant_host } })
const openAssistant = ["goto /profile/Default", "click css=nav[aria-label=Assistant] >> text=Assistant", "wait Message your assistant"]
const openRules = ["goto /assistant/Default", "wait Message your assistant", "click Details", "click role=button[name='Rules']"]

describe("profile assistant", () => {
  const ctx = withBoard()
  const memory = () => ctx.rpc("assistant.memory", { profile_id: ctx.profile.id })
  const readFile = async (path) => (await ctx.rpc("assistant.memoryFile", { profile_id: ctx.profile.id, path })).content
  const writeFile = (path, content) => ctx.rpc("assistant.writeMemoryFile", { profile_id: ctx.profile.id, path, content, force: true })
  const expectMem = (expected) => eventually(async () => assert.equal(await readFile("MEMORY.md"), expected))
  const seedTracked = (assistant, items) => {
    const at = "2026-11-01T09:00:00.000Z"
    const db = new DatabaseSync(join(ctx.server.dataDir, "board.db"))
    try {
      db.exec("PRAGMA busy_timeout = 5000")
      const tracked = items.map((i) => ({ note: null, url: null, task_id: null, task_key: null, status: "working", created_at: at, updated_at: at, ...i }))
      db.prepare("UPDATE tasks SET tracked = ? WHERE id = ?").run(JSON.stringify(tracked), assistant.id)
    } finally {
      db.close()
    }
  }

  test("the sidebar opens the profile's assistant, which stays off the board", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /profile/Default", "wait Drop a task here to start its agent", ...openAssistant.slice(1)])
      assert.equal(new URL(page.url()).pathname, "/assistant/Default")
      const assistant = await ctx.rpc("assistant.get", { profile_id: ctx.profile.id })
      assert.deepEqual([assistant.task_type, assistant.number, assistant.project_id, assistant.work_dir], ["assistant", 1, null, `assistants/${assistant.id}`])
      await ui.run(["wait A-1"])
      for (const name of [/^start$/i, /^(changes|review)$/i]) assert.equal(await page.getByRole("button", { name }).count(), 0, String(name))
      assert.equal(await page.getByText("Pull request", { exact: true }).count(), 0)
      await ui.run(["goto /profile/Default", "wait Drop a task here to start its agent"])
      assert.equal(await page.getByText("A-1", { exact: true }).count(), 0)
      await ui.run([`goto /t/${assistant.id}`, "wait Message your assistant"])
      await page.waitForURL(/\/assistant\/Default$/)
    })
  })

  test("the Memory tab edits the assistant's files and shows their history", async () => {
    await writeFile("MEMORY.md", "# Memory\n- The cat is called Mog\n")
    await ctx.open(async (ui) => {
      const { page } = ui
      await openMemory(ui, "# Memory\n- The cat is called Mog\n", true)
      await ui.run(["wait 33 / 8,000 characters"])
      await appendMem(page, "- Likes walks")
      await ui.run(["click USER.md", "wait About the user", "click thread", "wait Message your assistant", "click memory", "click MEMORY.md"])
      await page.waitForFunction(() => document.querySelector("textarea[aria-label='Edit MEMORY.md']")?.value.includes("Likes walks"))
      await page.getByRole("button", { name: "History" }).focus()
      await page.keyboard.press("Control+s")
      await waitSaved(page)
      await ui.run(["click History", "wait You"])
      await expectMem("# Memory\n- The cat is called Mog\n- Likes walks")
      await page.getByRole("textbox", { name: "Edit MEMORY.md" }).click()
      await page.keyboard.type(" a lot")
      await writeFile("MEMORY.md", "the assistant's\n")
      await ui.run(["click Save", "wait since you opened it", "click Load its version", "gone since you opened it"])
      await waitValue(page, "the assistant's\n")
      await ui.run(["click Start the assistant's memory", "wait Restore this version", "click Restore this version", "wait Lasting facts"])
      await eventually(async () => assert.match(await readFile("MEMORY.md"), /^# Memory\n\n<!-- Lasting facts/))
    })
  })

  test("a draft saves as soon as its file is opened again", async () => {
    await writeFile("MEMORY.md", "# Memory\n")
    await ctx.open(async (ui) => {
      const { page } = ui
      await openMemory(ui, "# Memory\n")
      await appendMem(page, "- kept")
      await ui.run(["click USER.md", "wait About the user"])
      await page.evaluate(() => {
        const list = [...document.querySelectorAll("aside button")].find((b) => b.textContent.includes("MEMORY.md"))
        new MutationObserver((_, observer) => {
          if (!document.querySelector("textarea[aria-label='Edit MEMORY.md']")) return
          observer.disconnect()
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }))
        }).observe(document.body, { childList: true, subtree: true })
        list.click()
      })
      await waitSaved(page)
      await expectMem("# Memory\n- kept")
    })
  })

  test("an edit made while the Memory tab saves stays", async () => {
    await writeFile("MEMORY.md", "# Memory\n")
    const { today } = await memory()
    await ctx.open(async (ui) => {
      const { page } = ui
      const saves = gate()
      let holding = true
      const calls = await routeRpc(page, (r) => (r.tag === "assistant.writeMemoryFile" && holding ? saves.hold() : undefined))
      await openMemory(ui, "# Memory\n")
      await appendMem(page, "- first")
      await page.keyboard.press("Control+s")
      await eventually(() => assert.equal(saves.held(), 1))
      await ui.run(["click USER.md", "wait About the user", "click MEMORY.md"])
      await waitValue(page, "# Memory\n- first")
      await appendMem(page, " and second")
      holding = false
      const before = calls.length
      saves.release()
      await eventually(() => assert.ok(calls.slice(before).some((c) => c.tag === "assistant.memory")))
      await ui.run(["click History", "wait You"])
      assert.equal(await readFile("MEMORY.md"), "# Memory\n- first")
      await eventually(async () => assert.equal(await editorValue(page), "# Memory\n- first and second"))
      assert.equal(await page.getByRole("button", { name: "Save", exact: true }).isEnabled(), true)
      await page.keyboard.press("Control+s")
      await waitSaved(page)
      await expectMem("# Memory\n- first and second")
      await ui.run([`click ${today.slice("memory/".length)}`, "wait isn't there yet"])
      const writes = calls.filter((c) => c.tag === "assistant.writeMemoryFile").length
      await page.keyboard.press("Control+s")
      await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r())))
      assert.equal(calls.filter((c) => c.tag === "assistant.writeMemoryFile").length, writes)
      assert.equal(
        (await memory()).files.some((f) => f.path === today),
        false,
      )
    })
  })

  test("the assistant's rules can be changed, and a draft isn't saved until it's saved", async () => {
    const rules = () => ctx.rpc("approvalRules.get", { profile_id: ctx.profile.id })
    await ctx.open(async (ui) => {
      await ui.run([...openRules, "wait 7 allow", "wait 15 ask", "wait 7 never", "wait (the defaults, for Google)"])
      await ui.run(["click Edit rules", "wait Approval rules", "click Ask before the assistant creates a task on the board"])
      await ui.run(["click css=[aria-label='A tool name to try the rules on']", "type mcp__huntaway__create_task", "wait (mcp__huntaway__create_task)"])
      await ui.run(["click Cancel", "gone Approval rules"])
      assert.equal((await rules()).is_default, true)
      await ui.run(["click Edit rules", "wait Approval rules", "click Ask before the assistant creates a task on the board"])
      await ui.run(["click Save rules", "gone Approval rules", "wait 16 ask"])
      const saved = await rules()
      assert.deepEqual([saved.is_default, saved.rules.at(-1)], [false, { tool: "mcp__huntaway__create_task", decision: "ask" }])
      ui.page.once("dialog", (d) => d.accept())
      await ui.run(["click Edit rules", "wait Approval rules", "click Defaults", "gone Approval rules", "wait (the defaults, for Google)"])
      assert.equal((await rules()).is_default, true)
      await ui.run(["click actions", "wait Nothing yet"])
    })
  })

  test("the rules dialog won't save two rules for one tool, and what it saves decides as it showed", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([...openRules, "click Edit rules", "wait Approval rules"])
      const rows = await page.locator("[aria-label='Rules'] input").count()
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
      await ui.run([`click Remove rule ${rows + 1}`, "gone has more than one rule", "wait never (bash)", "click Save rules", "gone Approval rules"])
      const bashRules = (await ctx.rpc("approvalRules.get", { profile_id: ctx.profile.id })).rules.filter((r) => r.tool.toLowerCase() === "bash")
      assert.deepEqual(bashRules, [{ tool: "bash", decision: "never" }])
      await ctx.rpc("approvalRules.set", { profile_id: ctx.profile.id, update: { reset: true } })
    })
  })

  test("the assistant's tracked work opens the tasks it follows in a dialog", async () => {
    const assistant = await ctx.rpc("assistant.get", { profile_id: ctx.profile.id })
    const shelf = await ctx.projectOf("Shelf", "SHE")
    const shelved = await ctx.task({ title: "A task on the shelf" }, shelf)
    await ctx.rpc("projects.update", { id: shelf.id, patch: { archived: true } })
    const followed = await ctx.task({ title: "A followed task" }, await ctx.projectOf("Live", "LIV"))
    seedTracked(assistant, [
      { id: "a", title: "Following the live one", task_id: followed.id, task_key: followed.key },
      { id: "b", title: "Following the archived one", task_id: shelved.id, task_key: shelved.key },
    ])
    await ctx.open(async (ui) => {
      const dialog = ui.page.getByRole("dialog", { name: "Task" })
      for (const [item, task] of [
        ["Following the live one", followed],
        ["Following the archived one", shelved],
      ]) {
        await ui.run(["goto /assistant/Default", `wait ${item}`, `click ${item}`])
        await dialog.getByText(task.title, { exact: true }).first().waitFor()
        assert.deepEqual([new URL(ui.page.url()).searchParams.get("modal"), new URL(ui.page.url()).pathname], [task.id, "/assistant/Default"])
      }
    })
  })
})

describe("assistant host", () => {
  const ctx = withHubAndHost({
    link: false,
    setup: async (c) => {
      c.mine = await makeProfile(c.hub)
      c.theirs = await makeProfile(c.host)
    },
  })
  const resetHosts = async () => {
    const homeId = (await ctx.hub.rpc("hub.hosts.list")).find((h) => h.name === "homeserver")?.id ?? (await linkHost(ctx.hub, ctx.host, "homeserver"))
    await Promise.all([setAssistantHost(ctx.host, ctx.theirs, null), setAssistantHost(ctx.hub, ctx.mine, null)])
    return homeId
  }

  test("the sidebar opens the assistant on the profile's assistant host, whatever that host's profile says", async () => {
    const [homeId, hubId] = [await linkHost(ctx.hub, ctx.host, "homeserver"), await linkHost(ctx.host, ctx.hub, "desktop")]
    await Promise.all([setAssistantHost(ctx.hub, ctx.mine, homeId), setAssistantHost(ctx.host, ctx.theirs, hubId)])
    await ctx.open(async (ui) => {
      await ui.run([...openAssistant, "wait Working on"])
      assert.deepEqual([(await assistants(ctx.host, ctx.theirs)).length, (await assistants(ctx.hub, ctx.mine)).length], [1, 0])
      await ui.run(["goto /settings/assistant", "wait Default's assistant"])
      assert.match(await ui.page.getByRole("group", { name: "Default's assistant" }).innerText(), /Default · on homeserver/)
    })
  })

  test("the routines left on the board's host are listed under the assistant host's, and can be deleted there", async () => {
    const homeId = await resetHosts()
    await ctx.hub.rpc("automations.create", { profile_id: ctx.mine.id, automation: routine("Old inbox", "0 8 * * mon-fri") })
    await setAssistantHost(ctx.hub, ctx.mine, homeId)
    await ctx.host.rpc("automations.create", { profile_id: ctx.theirs.id, automation: routine("New inbox", "0 9 * * *") })
    const hubName = (await ctx.hub.rpc("host.info")).host_name
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([...openAssistant, "click routines", "wait css=[data-testid=routine] >> text=New inbox"])
      await ui.run(["wait css=[data-testid=routine-left-behind] >> text=Old inbox"])
      const box = page.getByTestId("routines-left-behind")
      const msg = new RegExp(`This routine stays on ${hubName}, where your assistant ran before, and doesn't run while it's on homeserver`)
      assert.match(await box.innerText(), msg)
      assert.deepEqual([await box.getByText("New inbox").count(), await page.getByTestId("routine").filter({ hasText: "Old inbox" }).count()], [0, 0])
      await box.getByTitle(`Delete it on ${hubName}`).click()
      await ui.run(["wait Its run history goes with it", "click role=button[name='Delete routine']", "gone css=[data-testid=routines-left-behind]"])
      await ui.run(["wait css=[data-testid=routine] >> text=New inbox"])
    })
    assert.deepEqual((await ctx.hub.rpc("automations.list", { profile_id: ctx.mine.id })).automations, [])
    const names = (await ctx.host.rpc("automations.list", { profile_id: ctx.theirs.id })).automations.map((a) => a.name)
    assert.deepEqual(names, ["New inbox"])
  })

  test("the assistant's page moves it to the host picked in its dropdown", async () => {
    const homeId = await resetHosts()
    const assistantHost = async () => (await ctx.hub.rpc("profiles.list")).find((p) => p.id === ctx.mine.id)?.assistant_host ?? null
    await ctx.open(async (ui) => {
      await ui.run(openAssistant)
      const where = ui.page.getByRole("combobox", { name: "Where Default's assistant runs" })
      assert.equal(await pickedValue(where), "")
      await pick(where, homeId)
      await eventually(async () =>
        assert.deepEqual([await assistantHost(), (await assistants(ctx.host, ctx.theirs)).length, await pickedValue(where)], [homeId, 1, homeId]),
      )
      await ui.run(["wait Message your assistant"])
      await pick(where, "")
      await eventually(async () => assert.deepEqual([await assistantHost(), await pickedValue(where)], [null, ""]))
    })
  })
})

describe("project assistant", () => {
  const ctx = withBoard({
    tasks: [{ title: "Fix the login" }],
    setup: async (c) => {
      c.other = await c.projectOf("Api", "API")
    },
  })
  const assistantOf = (p) => ctx.rpc("assistant.get", { profile_id: ctx.profile.id, project_id: p.id })

  test("the icon beside a project opens its own assistant, apart from the profile's", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}`, "wait Fix the login"])
      const icon = page.getByRole("button", { name: "Demo's assistant", exact: true })
      assert.equal(await icon.evaluate((b) => getComputedStyle(b).opacity), "0")
      assert.match(await icon.getAttribute("title"), /^Demo's assistant: a lasting conversation about this project/)
      await icon.locator("xpath=..").hover()
      await eventually(async () => assert.equal(await icon.evaluate((b) => getComputedStyle(b).opacity), "1"))
      await icon.click()
      await page.waitForURL(new RegExp(`/p/${ctx.project.id}/assistant$`))
      await ui.run(["wait Message your assistant", "wait Demo assistant"])
      const made = await assistantOf(ctx.project)
      assert.deepEqual(
        [made.task_type, made.project_id, made.assistant_project_id, made.work_dir],
        ["assistant", null, ctx.project.id, `assistants/${made.id}`],
      )
      await ui.run([`wait ${made.key}`])
      assert.equal(await page.getByRole("button", { name: "memory", exact: true }).count(), 1)
      for (const name of ["brief", "routines", "changes", "review"]) assert.equal(await page.getByRole("button", { name, exact: true }).count(), 0, name)
      assert.equal(await icon.getAttribute("aria-current"), "true")
      await ui.run(["click memory", "wait About you", `goto /p/${ctx.other.id}/assistant`, "wait Message your assistant", "wait Api assistant"])
      const [api, own] = await Promise.all([assistantOf(ctx.other), ctx.rpc("assistant.get", { profile_id: ctx.profile.id })])
      assert.deepEqual([new Set([made.id, api.id, own.id]).size, own.assistant_project_id ?? null], [3, null])
      await ui.run(["goto /assistant/Default", "wait Message your assistant", `wait ${own.key}`, "click brief"])
      await ui.run([`goto /t/${made.id}`, "wait Message your assistant"])
      await page.waitForURL(new RegExp(`/p/${ctx.project.id}/assistant$`))
      await page.getByTitle("Demo's own assistant: back to its board").click()
      await page.waitForURL(new RegExp(`/p/${ctx.project.id}$`))
      await page
        .locator("header")
        .getByTitle(/^Demo's assistant/)
        .click()
      await page.waitForURL(new RegExp(`/p/${ctx.project.id}/assistant$`))
    })
  })

  test("the project's assistant isn't on its board, nor counted with its tasks", async () => {
    const made = await assistantOf(ctx.project)
    await ctx.task({ title: "Second task" })
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "wait Second task"])
      assert.equal(await ui.page.getByText(made.key, { exact: true }).count(), 0)
      assert.equal(await ui.page.getByText("Demo assistant", { exact: true }).count(), 0)
    })
  })
})
