import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdirSync } from "node:fs"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import { eventually, gate, gitRepo, linkHost, makeProfile, makeProject, makeTask, routeRpc, startServer, withBoard } from "./harness.mjs"

const val = "document.querySelector('textarea').value"
const assertFocused = async (loc) => assert.equal(await loc.evaluate((el) => el === document.activeElement), true)
const draftOf = (page, id) => page.evaluate((k) => JSON.parse(localStorage.getItem(k) ?? "null"), `ia.newTask.draft.${id}`)
const byDesc = async (ctx, desc, project = ctx.project) => (await ctx.tasksOf(project)).find((t) => t.description === desc)
const attachFile = (page) =>
  page.locator("[data-modal] input[type=file]").setInputFiles({ name: "saved.txt", mimeType: "text/plain", buffer: Buffer.from("notes") })
const profileBoard = (start) => [
  "goto /profile/Default",
  `eval localStorage.setItem('ia.newTask.project', '${start.id}')`,
  "goto /profile/Default",
  "wait css=[title='Configure remote']:not(:has-text('offline'))",
  "wait Faraway",
  "wait Shopfront",
]
const pickerOf = (page) => page.locator("[data-modal] input[role='combobox'][aria-label='Project']")
const pickProject = async (page, query) => {
  await page.locator("[data-modal] button[role='combobox'][aria-label='Project']").click()
  await page.keyboard.type(query)
  await page.keyboard.press("Enter")
}
const pasteImage = (page) =>
  page.evaluate(async () => {
    const canvas = Object.assign(document.createElement("canvas"), { width: 4, height: 3 })
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"))
    const data = new DataTransfer()
    data.items.add(new File([blob], "image.png", { type: "image/png" }))
    document
      .querySelector("textarea[aria-label=Description]")
      .dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }))
  })

describe("tokens and drafts", () => {
  let dep, shopfront
  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: false,
    setup: async (c) => {
      c.profile = await makeProfile(c.server, "Default")
      const add = (fields) => c.rpc("projects.create", { project: { profile_id: c.profile.id, ...fields } })
      c.project = await add({ name: "Shop", repo_path: gitRepo(`${c.server.dataDir}/shop`), key: "SHOP" })
      dep = await c.task({ title: "Checkout rework" })
      for (let i = 2; i <= 11; i++) await c.task({ title: `Chore ${i}` })
      shopfront = await add({ name: "Shopfront", repo_path: `${c.server.dataDir}/shopfront`, key: "SHOPF", use_worktrees: false })
      await add({ name: "Nonesuch", repo_path: `${c.server.dataDir}/nonesuch`, key: "NONE" })
    },
  })

  const onProfile = ["goto /profile/Default", "wait Checkout rework", "click New task", "wait Reads as", "press Escape"]

  test("tokens set a new task's options, and are taken out of its description", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}`, "click New task", "wait Reads as", "type /pl", "wait role=option[name=/plan/]", "press Tab"])
      await ui.run([`assert ${val} === '/plan '`, "wait New task in Shop", "type Price rules !son", "press Enter", "type ^hi", "press Tab"])
      await ui.run(["type in:XYZ #SHOP-1", "wait role=option[name=/Checkout rework/]", "press Escape", "gone role=listbox"])
      await ui.run(["assert document.querySelectorAll('[data-modal]').length === 1", "press Space", "wait after SHOP-1"])
      assert.equal(await page.evaluate(val), "/plan Price rules !sonnet ^high in:XYZ #SHOP-1 ")
      const marked = await page.$$eval("[data-modal] [aria-hidden] span[class*=bg-]", (els) => els.map((e) => [e.textContent, e.className.includes("amber")]))
      assert.deepEqual(marked, [
        ["/plan", false],
        ["!sonnet", false],
        ["^high", false],
        ["in:XYZ", true],
        ["#SHOP-1", false],
      ])
      assert.match(await page.locator("[aria-label='Reads as']").innerText(), /Task\s+Plan\s+Shop\s+Sonnet\s+high effort\s+after SHOP-1/)
      await ui.run(["click [title='Remove the model']", "gone Sonnet", `assert ${val} === '/plan Price rules ^high in:XYZ #SHOP-1'`])
      await ui.run(["press Control+Enter", "gone Reads as"])
    })
    const task = await byDesc(ctx, "Price rules in:XYZ")
    assert.ok(task)
    assert.deepEqual([task.task_type, task.labels, task.model, task.effort, task.depends_on], [null, ["plan"], null, "high", [dep.id]])
  })

  test("in: puts a task in another project, and its draft keeps the tokens", async () => {
    await ctx.open(async (ui) => {
      await ui.run([...onProfile, "type in:SHOP", "press Enter", "wait New task in Shop", "type Fix totals `in:none` /nothing"])
      await ui.run(["press Escape", "gone Reads as", "click New task", "wait New task in Shop"])
      await ui.run([`assert ${val} === 'in:SHOP Fix totals \`in:none\` /nothing'`, "press Control+Enter", "gone Reads as"])
    })
    assert.ok(await byDesc(ctx, "Fix totals `in:none` /nothing"))
  })

  test("Enter after a bare in: starts a new line, and leaves where the task goes", async () => {
    await ctx.open(async (ui) => {
      await ui.run([...onProfile, "type in:SHOP", "press Enter", "wait New task in Shop", "type Fix totals", "press Shift+Enter"])
      await ui.run(["type The errors are in:", "wait role=option[name=/Shopfront/]", "press Enter", "gone role=listbox", "type - cart.ts"])
      await ui.run([`assert ${val} === 'in:SHOP Fix totals\\nThe errors are in:\\n- cart.ts'`, "wait New task in Shop", "press Control+Enter", "gone Reads as"])
      assert.ok(await byDesc(ctx, "Fix totals\nThe errors are in:\n- cart.ts"))
      await ui.run(["click New task", "wait Reads as", "press Escape", "type Also in:", "wait role=option[name=/Shopfront/]"])
      await ui.run(["press ArrowDown", "press ArrowUp", "press Enter", "gone role=listbox", `assert /^Also in:\\S+ $/.test(${val})`])
      await ui.run(["type and in:", "wait role=listbox", "press Tab", `assert /^Also in:\\S+ and in:\\S+ $/.test(${val})`])
    })
  })

  test("a draft typed before the profile board's projects load comes back", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const held = gate()
      await routeRpc(page, (r) => (r.tag === "board.watch" ? held.hold() : undefined))
      await ui.run(["goto /profile/Default"])
      await eventually(() => assert.equal(held.held(), 1))
      assert.deepEqual([await page.getByRole("button", { name: "New task" }).count(), await page.locator("[data-modal]").count()], [0, 0])
      held.release()
      await ui.run(["click New task", "wait Reads as", "press Escape", "type in:SHOP", "press Enter", "wait New task in Shop", "type Fix rounding"])
      await ui.run(["press Escape", "gone Reads as", "click New task", "wait New task in Shop", `assert ${val} === 'in:SHOP Fix rounding'`])
      await ui.run(["press Control+Enter", "gone Reads as"])
    })
    assert.ok(await byDesc(ctx, "Fix rounding"))
  })

  test("Ctrl+Enter takes the token being typed, even when it's the start of another", async () => {
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "click New task", "wait Reads as", "type Fix checkout #SHOP-1", "wait role=option[name=/SHOP-10/]"])
      await ui.run(["press Control+Enter", "gone Reads as", ...onProfile, "type Fix totals in:SHOP", "wait role=option[name=/Shopfront/]"])
      await ui.run(["press Control+Enter", "gone Reads as"])
    })
    assert.deepEqual((await byDesc(ctx, "Fix checkout"))?.depends_on, [dep.id])
    assert.ok(await byDesc(ctx, "Fix totals"))
  })

  test("in:none is no project even with a project keyed NONE", async () => {
    await ctx.open(async (ui) => {
      await ui.run([...onProfile, "type in:non", "wait role=option[name=/Nonesuch/]"])
      assert.match(await ui.page.locator("role=option[name=/Nonesuch/]").innerText(), /^in:NONE\.\S+/)
      await ui.run(["click role=option[name=/No project/]", "wait New scratch task in Default", "type Just a question", "press Control+Enter", "gone Reads as"])
    })
    const task = (await ctx.rpc("tasks.list", { filter: { _tag: "Projectless", profile_id: ctx.profile.id } })).find((t) => t.description === "Just a question")
    assert.deepEqual([task?.project_id, task?.task_type], [null, "scratch"])
  })

  test("a draft of only tokens is kept", async () => {
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "click New task", "wait Reads as", "type /plan !sonnet", "press Space", "press Escape", "gone Reads as"])
      await ui.run(["click New task", "wait New task in Shop", `assert ${val} === '/plan !sonnet '`])
    })
  })

  test("with Add another, the next task's draft follows the task created somewhere else", async () => {
    await ctx.open(async (ui) => {
      await ui.run([...onProfile, "type in:SHOPF", "press Space", "type /plan First task", "click Add another", "press Control+Enter", "wait Created"])
      await ui.run([`assert ${val} === 'in:SHOPF /plan '`, "type Second task not yet submitted", "press Escape", "gone Reads as"])
      await ui.run(["click New task", "wait New task in Shopfront", `assert ${val} === 'in:SHOPF /plan Second task not yet submitted'`])
    })
  })

  test("a draft saved where Add another creates a task comes back rather than being written over", async () => {
    const notes = "Long Shopfront notes I was writing"
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${shopfront.id}`, "click New task", "wait Reads as", `type ${notes}`, "press Escape", "gone Reads as"])
      await ui.run([...onProfile, "type in:SHOPF", "press Space", "type First task", "click Add another", "press Control+Enter", "wait Created"])
      await ui.run([`assert ${val} === '${notes}'`, "press Escape", "gone Reads as", `goto /p/${shopfront.id}`, "click New task", "wait Reads as"])
      await ui.run([`assert ${val} === '${notes}'`])
    })
  })

  test("a repository that becomes git's after the board loads gets worktrees", async () => {
    const dir = `${ctx.server.dataDir}/later`
    mkdirSync(dir)
    const later = await ctx.rpc("projects.create", {
      project: { profile_id: ctx.profile.id, name: "Later", repo_path: dir, key: "LATER", use_worktrees: true },
    })
    assert.equal(later.is_git, false)
    await ctx.open({ timeout: 15000 }, async (ui) => {
      await ui.run([`goto /p/${later.id}`, "wait Start setup thread"])
      gitRepo(dir)
      await ui.run(["gone Start setup thread", "click New task", "wait Own git worktree", "type Plain task", "press Control+Enter", "gone Reads as"])
    })
    assert.equal((await byDesc(ctx, "Plain task", later))?.use_worktree, true)
  })

  describe("with another host", () => {
    let remote

    beforeAll(async () => {
      await ctx.rpc("projects.create", { project: { profile_id: ctx.profile.id, name: "Demo", repo_path: `${ctx.server.dataDir}/demo`, key: "DEMO" } })
      remote = startServer("--fake-claude")
      const theirs = await makeProfile(remote, "Default")
      for (const [name, key] of [
        ["Demo", "DEMO"],
        ["Remnant", "REM"],
        ["Faraway", "REMOTE"],
      ])
        await remote.rpc("projects.create", { project: { profile_id: theirs.id, name, repo_path: `${remote.dataDir}/${name.toLowerCase()}`, key } })
      await linkHost(ctx.server, remote, "remote")
    })
    afterAll(() => remote?.stop())

    test("a draft brought back by Add another keeps its files on the host its in: sends it to", async () => {
      await ctx.open({ timeout: 20000 }, async (ui) => {
        const { page } = ui
        await ui.run([...profileBoard(shopfront), "click New task", "wait New task in Shopfront", "press Escape", "type in:DEMO.re", "press Enter"])
        await ui.run(["wait New task in Demo (remote)", "type Saved remote notes"])
        await attachFile(page)
        await eventually(async () => {
          const saved = await draftOf(page, shopfront.id)
          assert.deepEqual([saved?.description, saved?.files.length], ["in:DEMO.remote Saved remote notes", 1])
        })
        await ui.run(["press Escape", "gone Reads as", ...profileBoard(ctx.project), "click New task", "wait New task in Shop", "press Escape"])
        await ui.run(["type in:SHOPF", "press Space", "type First local task", "click Add another", "press Control+Enter", "wait Created"])
        await ui.run([`assert ${val} === 'in:DEMO.remote Saved remote notes'`, "wait New task in Demo (remote)", "wait saved.txt", "wait Created SHOPF-"])
        assert.equal((await draftOf(page, shopfront.id))?.files.length, 1)
      })
    })

    test("moving the caret into and out of an in: keeps where the task goes and its files", async () => {
      await ctx.open({ timeout: 20000 }, async (ui) => {
        const { page } = ui
        await ui.run([...profileBoard(shopfront), "click New task", "wait New task in Shopfront", "press Escape", "type in:REM"])
        await ui.run(["wait role=option[name=/Faraway/]", "press Space", "wait New task in Remnant", "type Saved remote notes"])
        await attachFile(page)
        await eventually(async () => assert.equal((await draftOf(page, shopfront.id))?.files.length, 1))
        for (const [keys, list] of [
          [["Control+Home", ...Array(6).fill("ArrowRight")], "wait role=option[name=/Faraway/]"],
          [["Control+End"], "gone role=listbox"],
        ]) {
          await ui.run([
            "eval document.querySelector('textarea').focus()",
            ...keys.map((k) => `press ${k}`),
            list,
            "wait New task in Remnant",
            "wait saved.txt",
          ])
          assert.equal(await page.locator("text=New task in Shopfront").count(), 0)
          assert.equal((await draftOf(page, shopfront.id))?.files.length, 1)
        }
        await ui.run([`assert ${val} === 'in:REM Saved remote notes'`])
      })
    })
  })

  test("the harness's calls to a server work after the event loop was blocked for longer than it keeps a connection", async () => {
    await Promise.all([ctx.rpc("profiles.list"), ctx.tasksOf()])
    execFileSync("sleep", ["6.5"])
    assert.equal((await ctx.rpc("profiles.list")).length, 1)
  })
})

describe("project search and shortcuts", () => {
  let shop, api, billing
  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: false,
    setup: async (c) => {
      const personal = await makeProfile(c.server, "Personal")
      const work = await makeProfile(c.server, "Work")
      ;[shop, api, billing] = await Promise.all([
        makeProject(c.server, personal, "Shop", "SHOP"),
        makeProject(c.server, personal, "Backend API", "API"),
        makeProject(c.server, work, "Billing", "BILL"),
      ])
      await makeTask(c.server, shop, { title: "Shop welcome task", status: "in_progress" })
      await makeTask(c.server, api, { title: "API health endpoint", status: "in_review" })
      await makeTask(c.server, billing, { title: "Billing invoice fix", status: "needs_attention" })
    },
  })

  test("project search opens with g and Ctrl+K, filters across profiles, and jumps to projects in kanban and threads modes", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /profile/Personal", "wait Shop welcome task", "press g", "wait role=dialog[name='Search projects']"])
      await assertFocused(page.getByRole("combobox", { name: "Search projects" }))
      await ui.run(["type api", "wait role=option[name=/API.*Backend API/]", "press Enter"])
      await page.waitForURL((u) => u.pathname === `/p/${api.id}`)
      await page.getByRole("heading", { name: "Backend API" }).waitFor()

      await ui.run(["press Control+k", "wait role=dialog[name='Search projects']", "type bill", "wait role=option[name=/BILL.*Billing.*Work/]", "press Enter"])
      await page.waitForURL((u) => u.pathname === `/p/${billing.id}`)
      await page.getByRole("heading", { name: "Billing" }).waitFor()
      await ui.run(["press g", "wait role=dialog[name='Search projects']", "press Escape", "gone role=dialog[name='Search projects']"])

      await page.getByRole("button", { name: /^Threads/ }).click()
      await page.getByRole("complementary", { name: "Thread inbox" }).waitFor()
      await page.getByRole("button", { name: "Search projects" }).click()
      await ui.run(["wait role=dialog[name='Search projects']", "type shop", "press Enter"])
      await page.getByRole("heading", { name: "Shop welcome task" }).waitFor()
    })
  })

  test("new task shortcut (c) and global new task buttons auto-activate the project dropdown; project board button focuses description", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const picker = pickerOf(page)
      const area = page.locator("textarea")

      await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as"])
      await assertFocused(area)
      await ui.run(["press Escape", "gone Reads as", "press c", "wait Reads as"])
      await picker.waitFor()
      await assertFocused(picker)
      await page.getByRole("listbox", { name: "Projects" }).waitFor()

      await ui.run(["type api", "press Enter"])
      await page.getByRole("listbox", { name: "Projects" }).waitFor({ state: "hidden" })
      await assertFocused(area)
      await ui.run(["type Add rate limiting", "press Control+Enter", "gone Reads as"])
      await eventually(async () => assert.ok(await byDesc(ctx, "Add rate limiting", api)))

      await ui.run(["goto /profile/Personal", "wait Shop welcome task", "click New task", "wait Reads as"])
      await picker.waitFor()
      await assertFocused(picker)
      await ui.run(["press Escape"])
      await page.getByRole("listbox", { name: "Projects" }).waitFor({ state: "hidden" })
      assert.equal(await page.locator("[data-modal]").count(), 1)
      await assertFocused(area)
      await ui.run(["press Escape", "gone Reads as"])

      await page.getByRole("button", { name: /^Threads/ }).click()
      const sidebar = page.getByRole("complementary", { name: "Thread inbox" })
      await sidebar.waitFor()
      await sidebar.getByRole("button", { name: "New" }).click()
      await page.getByText("Reads as").waitFor()
      await picker.waitFor()
      await assertFocused(picker)
      await ui.run(["type shop", "press Enter", "type Update checkout copy", "press Control+Enter", "gone Reads as"])
      await eventually(async () => assert.ok(await byDesc(ctx, "Update checkout copy", shop)))
    })
  })

  test("switching project via the dropdown preserves untouched drafts and works with in: tokens, and shortcuts can be rebound", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([
        `goto /p/${shop.id}`,
        "wait Shop welcome task",
        "click New task",
        "wait Reads as",
        "type Saved shop draft",
        "press Escape",
        "gone Reads as",
      ])
      await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "press c", "wait Reads as"])
      await pickerOf(page).waitFor()
      await ui.run(["type shop", "press Enter", "wait New task in Shop"])
      assert.equal(await page.locator("textarea").inputValue(), "Saved shop draft")
      await ui.run(["press Escape", "gone Reads as", "goto /settings/shortcuts", "wait Keyboard shortcuts"])
      await ui.run(["click [aria-label^='Search projects (Anywhere)']", "wait Press a key…", "press f", "gone Press a key…"])
      await ui.run(["click [aria-label^='New task (Anywhere)']", "wait Press a key…", "press m", "gone Press a key…"])
      await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "press f", "wait role=dialog[name='Search projects']", "press Escape"])
      await ui.run(["gone role=dialog[name='Search projects']", "press m", "wait Reads as"])
      await pickerOf(page).waitFor()
    })
  })

  test("moving non-pristine text via the dropdown preserves target drafts and clears edited origin drafts", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as", "type Shop draft kept", "press Escape", "gone Reads as"])
      await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "press c", "wait Reads as", "press Escape", "type API text typed first"])
      await pickProject(page, "shop")
      await page.getByText("New task in Shop").waitFor()
      assert.equal(await page.locator("textarea").inputValue(), "API text typed first")
      assert.equal((await draftOf(page, shop.id))?.description, "Shop draft kept")

      await ui.run(["press Control+Enter", "gone Reads as"])
      await eventually(async () => assert.ok(await byDesc(ctx, "API text typed first", shop)))
      assert.equal(await draftOf(page, api.id), null)
      await ui.run([`goto /p/${shop.id}`, "wait Shop welcome task", "click New task", "wait Reads as"])
      assert.equal(await page.locator("textarea").inputValue(), "Shop draft kept")
      await ui.run(["press Control+a", "press Backspace", "press Escape", "gone Reads as"])
      await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "click New task", "wait Reads as", "type API saved", "press Escape", "gone Reads as"])
      await ui.run(["press c", "wait Reads as", "press Escape", "press Space", "type and edited"])
      await pickProject(page, "shop")
      await page.getByText("New task in Shop").waitFor()
      assert.equal(await page.locator("textarea").inputValue(), "API saved and edited")
      await ui.run(["press Control+Enter", "gone Reads as"])

      await eventually(async () => assert.ok(await byDesc(ctx, "API saved and edited", shop)))
      assert.equal(await draftOf(page, api.id), null)
      await ui.run([`goto /p/${api.id}`, "wait API health endpoint", "click New task", "wait Reads as"])
      assert.equal(await page.locator("textarea").inputValue(), "")
    })
  })
})

describe("attachments", () => {
  const ctx = withBoard()

  test("an image pasted into a new task's description is attached to the task", async () => {
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "click New task", "wait New task in Demo", "type Look at this"])
      await pasteImage(ui.page)
      await ui.run(["wait img[alt^=pasted-]", "press Escape", "gone New task in Demo", "click New task", "wait img[alt^=pasted-]"])
      await ui.run(["press Control+Enter", "gone New task in Demo"])
      const task = await eventually(async () => {
        const made = (await ctx.tasksOf()).find((t) => t.description.startsWith("Look at this"))
        assert.ok(made)
        return made
      })
      assert.match(task.description, /^Look at this\n\nAttached files:\n- \S+\/pasted-[\d-]+\.png$/)
    })
  })
})
