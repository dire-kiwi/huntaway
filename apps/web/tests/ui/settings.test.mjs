import assert from "node:assert/strict"
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { describe, test } from "vite-plus/test"
import {
  eventually,
  failure,
  git,
  gitCommit,
  gitRepo,
  linkHost,
  makeProfile,
  pick,
  pickedValue,
  repoDir,
  routeRpc,
  startServer,
  success,
  withBoard,
  withBrowser,
  withHubAndHost,
} from "./harness.mjs"

const showingPrompt = (page, text, shown = true) =>
  page.waitForFunction(([t, s]) => document.querySelector("pre[aria-label='System prompt']")?.textContent.includes(t) === s, [text, shown])
const writeSkill = (dir, name, description) => {
  mkdirSync(join(dir, "skills", name), { recursive: true })
  writeFileSync(join(dir, "skills", name, "SKILL.md"), `---\nname: ${name}\ndescription: ${description}\n---\n\nBody\n`)
}
const card = (name) => `css=div.rounded-xl:has(> div:text-is('${name}'))`
const editConfig = (name) => ["goto /settings/configs", `wait ${name}`, `click ${card(name)} >> role=button[name='Edit']`, "wait Edit config"]
const tabOf = (page, name) => page.getByRole("tab", { name: new RegExp(`^${name}`) })

describe("board and project settings", () => {
  const ctx = withBoard({
    setup: async (c) => {
      c.editProject = await c.projectOf("Editable", "EDT")
    },
  })
  test("the settings' tabs are in groups, with help behind a ? in the tabs and the profile's form", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings", "wait css=h2:text-is('Hosts')"])
      const order = await page
        .getByRole("tablist", { name: "Settings" })
        .evaluate((el) => [...el.children].map((c) => (c.getAttribute("role") === "tab" ? c.textContent : "|")).join(","))
      assert.equal(
        order,
        "Hosts,Profiles,Archived projects,|,Plugins,Assistant,|,Notifications,Keyboard shortcuts,Voice input,|,Server,Network access,Experiments",
      )
      assert.equal(await page.getByRole("tooltip").count(), 0)
      await run(["click Help: Hosts", "wait role=tooltip >> text=Each host keeps its own projects", "press Escape", "gone role=tooltip"])
      await run(["click Help: Hosts", "wait role=tooltip", "click role=tab[name='Experiments']", "wait css=h2:text-is('Experiments')", "gone role=tooltip"])
      await run(["hover Help: Fold finished turns", "wait role=tooltip >> text=Worked for 2m 10s"])
      await run(["goto /settings/profiles", "wait css=h2:text-is('Profiles')", "click Edit", "wait css=[role=dialog] h3:text-is('Review and merging')"])
      for (const group of ["Agents", "GitHub and Asana", "Access"]) await run([`wait css=[role=dialog] h3:text-is('${group}')`])
      await run(["click Help: Clone folder", "wait role=tooltip >> text=clones repositories", "press Escape", "gone role=tooltip"])
      assert.equal(await page.locator("[role=dialog]").count(), 1)
      await run(["press Escape", "gone css=[role=dialog]"])
    }))
  test("a refused profile delete shows its error in the dialog, and a double-click deletes once", async () => {
    await ctx.rpc("profiles.create", { profile: { name: "Spare" } })
    await ctx.open(async ({ page, run }) => {
      let refuse = true
      const calls = await routeRpc(page, (req) =>
        req.tag !== "profiles.delete"
          ? undefined
          : refuse
            ? failure({ _tag: "Conflict", reason: "agent_running", detail: "Spare has agents running" })
            : new Promise((resolve) => setTimeout(() => resolve(undefined), 400)),
      )
      const deletes = () => calls.filter((c) => c.tag === "profiles.delete").length
      await run(["goto /settings/profiles", "wait css=h2:text-is('Profiles')"])
      await page.locator("section:has(h2:text-is('Profiles')) .rounded-xl:has(> div:text-is('Spare')) button[title='Delete']").click()
      await run([
        "wait css=[role=dialog] >> text=Delete profile Spare",
        "click css=[role=dialog] button:has-text('Delete profile')",
        "wait Spare has agents running",
      ])
      assert.equal(await page.locator("[role=dialog]").count(), 1)
      refuse = false
      const before = deletes()
      await page.locator("[role=dialog] button:has-text('Delete profile')").dblclick()
      await run(["gone css=[role=dialog]"])
      await eventually(async () => assert.ok(!(await ctx.rpc("profiles.list")).some((p) => p.name === "Spare")))
      assert.equal(deletes() - before, 1)
    })
  })
  test("a shortcut takes the key picked for it in the settings", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/shortcuts", "wait Keyboard shortcuts", "click [aria-label^='Go to the search field (Board)']", "wait Press a key…", "press n"])
      await run(["gone Press a key…", "wait [aria-label='Go to the search field (Board): n. Change']"])
      await page.reload()
      await run(["wait [aria-label='Go to the search field (Board): n. Change']", `goto /p/${ctx.project.id}`, "wait Search tasks", "press /"])
      const search = page.getByPlaceholder(/Search tasks/)
      assert.equal(await search.evaluate((el) => el === document.activeElement), false)
      await run(["press n"])
      await eventually(async () => assert.equal(await search.evaluate((el) => el === document.activeElement), true))
    }))
  test("a fresh board asks for its first profile", async () => {
    const fresh = startServer("--fake-claude")
    try {
      await withBrowser(fresh, {}, async ({ run }) => {
        await run(["goto /", "wait Welcome to Huntaway", "click css=input[placeholder='work / personal']", "type Work", "click Create profile"])
        await run(["gone Welcome to Huntaway", "wait role=button[name=/Work/]"])
      })
      const [profile] = await fresh.rpc("profiles.list")
      const configs = await fresh.rpc("configs.list")
      assert.ok(profile.name === "Work" && profile.claude_config_ids.length === 1 && configs.some((c) => c.id === profile.claude_config_ids[0]))
    } finally {
      fresh.stop()
    }
  })
  test("unsaved changes are kept across the tabs and saved together", () =>
    ctx.open(async ({ page, run }) => {
      const panel = page.getByRole("tabpanel")
      await run([`goto /p/${ctx.editProject.id}/settings/nope`, "wait Danger zone"])
      assert.equal(await tabOf(page, "General").getAttribute("aria-selected"), "true")
      await panel.getByLabel("Name").fill("Renamed")
      await tabOf(page, "Worktrees").click()
      await page.waitForURL(/\/settings\/worktrees$/)
      await panel.getByLabel("Base branch", { exact: true }).fill("trunk")
      await run(["wait Unsaved changes in General, Worktrees"])
      assert.deepEqual(
        [await tabOf(page, "General").getByLabel("Unsaved changes").count(), await tabOf(page, "Agents").getByLabel("Unsaved changes").count()],
        [1, 0],
      )
      await tabOf(page, "General").click()
      assert.equal(await panel.getByLabel("Name").inputValue(), "Renamed")
      await tabOf(page, "Automations").click()
      await run(["wait css=h2:text-is('Automations')", "click Save changes", "gone Save changes"])
      const saved = await ctx.rpc("projects.get", { id: ctx.editProject.id })
      assert.deepEqual([saved.name, saved.base_branch], ["Renamed", "trunk"])
      await page.reload()
      await run(["wait css=h2:text-is('Automations')"])
      await tabOf(page, "Worktrees").click()
      await panel.getByLabel("Base branch", { exact: true }).fill("dev")
      await panel.getByLabel("Base branch", { exact: true }).fill("trunk")
      await tabOf(page, "General").click()
      await panel.getByLabel("Key").fill("RNM")
      await run(["wait Unsaved changes in General"])
      assert.equal(await tabOf(page, "Worktrees").getByLabel("Unsaved changes").count(), 0)
      await run(["click Discard", "gone Unsaved changes"])
      assert.equal(await panel.getByLabel("Key").inputValue(), ctx.editProject.key)
    }))
  test("the global settings are in tabs, the open one in the URL", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/nope", "wait role=tab[name=/^Hosts/]"])
      assert.equal(await tabOf(page, "Hosts").getAttribute("aria-selected"), "true")
      assert.equal(await page.getByText("Keyboard shortcuts", { exact: true }).count(), 1)
      await tabOf(page, "Keyboard shortcuts").click()
      await page.waitForURL(/\/settings\/shortcuts$/)
      await run(["wait css=h2:text-is('Keyboard shortcuts')"])
      await page.reload()
      await run(["wait css=h2:text-is('Keyboard shortcuts')"])
      assert.equal(await tabOf(page, "Keyboard shortcuts").getAttribute("aria-selected"), "true")
    }))
  test("the settings show the tabs that have something to show", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings", "wait role=tab[name=/^Archived projects/]"])
      for (const hidden of ["Agent configs", "Skills and MCP"]) assert.equal(await page.getByRole("tab", { name: hidden }).count(), 0, hidden)
      assert.equal(await page.getByRole("tab", { name: "Assistant" }).count(), 1)
    }))
  test("a setting's help shows from its ?, and its label still focuses the field", () =>
    ctx.open(async ({ page, run }) => {
      const help = page.getByRole("tooltip")
      await run([`goto /p/${ctx.project.id}/settings/worktrees`, "wait Setup script"])
      assert.equal(await help.count(), 0)
      await run(["hover Help: Folders to link", "wait role=tooltip >> text=Git-ignored folders", "hover text=New worktrees", "gone role=tooltip"])
      await run(["click Help: Setup script", "hover text=New worktrees", "wait role=tooltip >> text=Runs with bash", "press Escape", "gone role=tooltip"])
      await run(["click Help: Setup script", "wait role=tooltip", "click Help: Setup script", "gone role=tooltip"])
      await run(["click Help: Base branch", "wait role=tooltip", "click text=Worktrees folder", "gone role=tooltip"])
      await run(["size 700x800", "click Help: Folders to link", "wait role=tooltip"])
      const box = await help.boundingBox()
      assert.ok(box.x >= 0 && box.x + box.width <= 700)
      await run(["press Escape", "click text=Base branch"])
      assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("placeholder")), "current HEAD")
    }))
  test("the Pull requests tab saves its settings", async () => {
    await ctx.rpc("projects.update", { id: ctx.project.id, patch: { pull_requests: true, done_when_merged: false } })
    await ctx.open(async ({ run }) => {
      await run([`goto /p/${ctx.project.id}/settings/pull-requests`, "wait Merging", "click role=switch[name='Open a pull request for each task']"])
      await run(["click role=switch[name='Move a task to Done when its pull request is merged on GitHub']"])
      await run(["wait Unsaved changes in Pull requests", "click Save changes", "wait Saved"])
      await eventually(async () => {
        const p = await ctx.rpc("projects.get", { id: ctx.project.id })
        assert.deepEqual([p.pull_requests, p.done_when_merged], [false, true])
      })
    })
  })
  test("fast clicks on skill switches all reach the server", async () => {
    const names = ["alpha", "beta", "gamma"]
    await ctx.rpc("agentTools.updateProject", { project_id: ctx.project.id, patch: { disabled_skills: names } })
    await ctx.open(async ({ page, run }) => {
      await routeRpc(page, (r) => (r.tag === "agentTools.updateProject" ? new Promise((resolve) => setTimeout(() => resolve(undefined), 400)) : undefined))
      await run([`goto /p/${ctx.project.id}/settings/tools`, "click Skills from Claude configs"])
      for (const name of names) await page.getByRole("switch", { name, exact: true }).click()
      await eventually(async () => assert.deepEqual((await ctx.rpc("agentTools.project", { project_id: ctx.project.id })).disabled_skills, []), 5000)
      await run(["wait none seen yet", `goto /p/${ctx.project.id}/settings/tools`, "wait none seen yet"])
    })
  })
  test("the preview follows the permission mode a new thread inherits", async () => {
    const codex = await ctx.rpc("configs.create", { config: { name: "Codex", config_dir: `${ctx.server.dataDir}/codex`, agent: "codex" } })
    const shop = await ctx.rpc("projects.create", {
      project: { profile_id: ctx.profile.id, name: "Shop", repo_path: repoDir(ctx.server, "shop"), key: "SHOP" },
    })
    await ctx.rpc("projects.update", { id: shop.id, patch: { claude_config_ids: [codex.id] } })
    const PLAN_NOTE = "You are in plan mode"
    await ctx.rpc("host.updateSettings", { patch: { default_permission_mode: "plan" } })
    try {
      await ctx.open(async ({ page, run }) => {
        await run([`goto /p/${shop.id}/settings/prompts`, "wait SHOP-1"])
        assert.equal(await pickedValue(page.getByRole("combobox", { name: "Agent" })), "codex")
        await showingPrompt(page, PLAN_NOTE)
        const toggle = page.getByRole("switch", { name: "Plan mode" })
        assert.equal(await toggle.getAttribute("aria-checked"), "true")
        await toggle.click()
        await showingPrompt(page, PLAN_NOTE, false)
        assert.equal(await toggle.getAttribute("aria-checked"), "false")
        await toggle.click()
        await showingPrompt(page, PLAN_NOTE)
        assert.match(await page.locator("pre[aria-label='System prompt']").textContent(), /worktree at .*1-task-title on branch `ia\/shop-1-task-title`/)
      })
    } finally {
      await ctx.rpc("host.updateSettings", { patch: { default_permission_mode: null } })
    }
    await ctx.open(async ({ page, run }) => {
      await run([`goto /p/${shop.id}/settings/prompts`, "wait SHOP-1"])
      await showingPrompt(page, PLAN_NOTE, false)
      assert.equal(await page.getByRole("switch", { name: "Plan mode" }).getAttribute("aria-checked"), "false")
    })
  })
  test("edits a project's several summarizers, and keeps each one's text when another is removed", async () => {
    const none = { claude_config_id: null, model: null, effort: null }
    await ctx.rpc("projects.update", {
      id: ctx.project.id,
      patch: {
        summarizers: [
          { ...none, name: "One", skills: ["tldr", "changelog"] },
          { ...none, name: "Two", skills: ["review"] },
        ],
      },
    })
    await ctx.open(async ({ page, run }) => {
      const names = page.locator('input[placeholder="Name"]')
      const skills = page.locator('input[placeholder^="Skills to use"]')
      await run([`goto /p/${ctx.project.id}/settings/review`, "wait Add summarizer"])
      assert.deepEqual(await names.evaluateAll((els) => els.map((e) => e.value)), ["One", "Two"])
      await run(["click Add summarizer"])
      await names.nth(2).fill("Three")
      await skills.nth(2).pressSequentially("a, ")
      assert.equal(await skills.nth(2).inputValue(), "a, ")
      await page.locator('button[title="Remove this reviewer"]').first().click()
      assert.deepEqual(await names.evaluateAll((els) => els.map((e) => e.value)), ["Two", "Three"])
      assert.deepEqual(await skills.evaluateAll((els) => els.map((e) => e.value)), ["review", "a, "])
      await run(["click Save changes"])
      const saved = await eventually(async () => {
        const p = await ctx.rpc("projects.get", { id: ctx.project.id })
        assert.equal(p.summarizers[1]?.name, "Three")
        return p.summarizers.map((s) => [s.name, s.skills])
      })
      assert.deepEqual(saved, [
        ["Two", ["review"]],
        ["Three", ["a"]],
      ])
    })
  })
})

describe("agent configs, proxy, and skill sources", () => {
  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: "none",
    setup: async (c) => {
      const repo = gitRepo(`${c.server.dataDir}/shop`)
      mkdirSync(`${c.server.dataDir}/claude`, { recursive: true })
      c.claude = await c.rpc("configs.create", { config: { name: "Claude", config_dir: `${c.server.dataDir}/claude` } })
      c.profile = await c.rpc("profiles.create", { profile: { name: "Default", claude_config_ids: [c.claude.id] } })
      c.project = await c.rpc("projects.create", { project: { profile_id: c.profile.id, name: "Shop", repo_path: repo, key: "SHOP" } })
      c.pool = await c.rpc("configs.create", {
        config: { name: "Pool", config_dir: `${c.server.dataDir}/pool`, api_url: "http://10.9.8.7:8317", api_key: "sk-secret", management_key: "mk-secret" },
      })
      c.skillRepo = mkdtempSync(join(c.server.dataDir, "skill-source-"))
      git(c.skillRepo, "init", "-q", "-b", "main")
      writeSkill(c.skillRepo, "alpha", "The first skill")
      writeSkill(c.skillRepo, "beta", "The second skill")
      git(c.skillRepo, "add", "-A")
      gitCommit(c.skillRepo, "init")
    },
  })

  const configBy = async (pred) => (await ctx.rpc("configs.list")).find(pred)
  const proxyFields = async (id = ctx.pool.id) => {
    const c = await configBy((x) => x.id === id)
    return [c.api_url, c.has_api_key, c.has_management_key, c.api_key]
  }
  const tools = async () => {
    const t = await ctx.rpc("agentTools.get")
    return { ...t, skills: t.skills.filter((s) => !s.builtin) }
  }
  test("an ACP config is added with its command, and taking the command away runs the default", async () => {
    let calls = []
    await ctx.open(async ({ page, run }) => {
      calls = await routeRpc(page)
      await run(["goto /settings/configs", "wait Agent configs", "click role=button[name='Add config']", "wait Add config on"])
      await run(["click [placeholder='work / personal']", "type Gemini"])
      assert.equal(await page.locator("[placeholder='agy acp']").count(), 0)
      await run(["click ACP agent (Antigravity)", "wait role=button[name='Help: Command']", "click [placeholder='agy acp']", "type gemini --experimental-acp"])
      await run(["click css=div.space-y-3 >> role=button[name='Add config']", "gone Add config on"])
      await run([`wait ${card("Gemini")} >> text=gemini --experimental-acp`, `wait ${card("Gemini")} >> text=ACP`])
      assert.equal(await page.locator(card("Gemini")).getByText("Show usage").count(), 0)
    })
    const made = calls.find((c) => c.tag === "configs.create")?.payload.config
    assert.deepEqual([made?.agent, made?.command, made?.config_dir], ["acp", "gemini --experimental-acp", ""])
    const c = await configBy((x) => x.name === "Gemini")
    assert.deepEqual([c.agent, c.command, c.config_dir, c.api_url], ["acp", "gemini --experimental-acp", "", null])
    await ctx.open(async ({ run }) => {
      await run([...editConfig("Gemini"), "click [placeholder='agy acp']", "press Control+a", "press Backspace", "click Save", "gone Edit config"])
      await run([`wait ${card("Gemini")} >> text=agy acp`, `wait ${card("Gemini")} >> text=Show usage`])
    })
    assert.equal((await configBy((x) => x.name === "Gemini")).command, null)
  })
  test("an ACP config offers the models it lists, and says when they couldn't be listed", async () => {
    const MODELS = [
      { id: "gemini-3-pro", name: "Gemini 3 Pro", description: null, is_default: true, efforts: [], default_effort: null },
      { id: "gemini-3-flash", name: "Gemini 3 Flash", description: null, is_default: false, efforts: [], default_effort: null },
    ]
    const gemini = await ctx.rpc("configs.create", { config: { name: "Antigravity", config_dir: "", agent: "acp" } })
    await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { claude_config_ids: [ctx.claude.id, gemini.id] } })
    const isModels = (r) => r.tag === "configs.models" && r.payload.id === gemini.id
    await ctx.open(async ({ page, run }) => {
      await routeRpc(page, (r) => (isModels(r) ? success(MODELS) : undefined))
      await run([
        `goto /p/${ctx.project.id}`,
        "click New task",
        "type Listed !gemini-3",
        "wait Gemini 3 Pro · Antigravity",
        "wait Gemini 3 Flash · Antigravity",
      ])
      await run(["press Control+a", "press Backspace", "type Aliases !op", "wait Opus · Claude"])
      assert.equal(await page.getByText("Opus · Antigravity").count(), 0)
    })
    await ctx.open(async ({ page, run }) => {
      await routeRpc(page, (r) => (isModels(r) ? failure({ _tag: "Unavailable", what: "acp", reason: "sign in by running agy once" }) : undefined))
      await run([`goto /p/${ctx.project.id}`, "click New task", "type Signed out !gemini-3-pro"])
      await run(["wait Couldn't load Antigravity's models (sign in by running agy once)"])
    })
  })
  test("the proxy's keys aren't shown, and saving without them keeps them", async () => {
    await ctx.open(async ({ page, run }) => {
      await run([...editConfig("Pool"), "wait Proxy API key"])
      assert.equal(await page.inputValue("[placeholder='Saved; type a new one to replace it'] >> nth=0"), "")
      assert.equal(await page.locator("[placeholder='Saved; type a new one to replace it']").count(), 2)
      await run(["click Save", "gone Proxy API key"])
    })
    assert.deepEqual(await proxyFields(), ["http://10.9.8.7:8317", true, true, undefined])
  })
  test("taking the proxy's URL away clears its keys", async () => {
    await ctx.open(async ({ run }) => {
      await run([...editConfig("Pool"), "wait Proxy API key", "click [placeholder='http://192.168.1.10:8317']"])
      await run(["press Control+a", "press Backspace", "gone Proxy API key", "click Save", "gone Edit config"])
    })
    assert.deepEqual((await proxyFields()).slice(0, 3), [null, false, false])
  })
  test("a proxy set in settings.json takes the management key alone", async () => {
    const dir = `${ctx.server.dataDir}/personal`
    mkdirSync(dir, { recursive: true })
    writeFileSync(`${dir}/settings.json`, JSON.stringify({ env: { ANTHROPIC_BASE_URL: "http://10.9.8.6:8317", ANTHROPIC_AUTH_TOKEN: "sk" } }))
    const personal = await ctx.rpc("configs.create", { config: { name: "Personal", config_dir: dir } })
    assert.equal(personal.settings_api_url, "http://10.9.8.6:8317")
    await ctx.open(async ({ run }) => {
      await run([...editConfig("Personal"), "wait http://10.9.8.6:8317", "gone Proxy API key"])
      await run(["click css=input[type=password]", "type mk-personal", "click Save", "gone Edit config"])
    })
    assert.deepEqual((await proxyFields(personal.id)).slice(0, 3), [null, false, true])
  })
  test("adds a git repository's skills, switches them on and updates and removes the source", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/tools", "click Add from git", "type /nonexistent/skills-repo", "press Control+Enter", "wait couldn't clone"])
      await page.getByRole("dialog").getByRole("textbox").first().fill(ctx.skillRepo)
      await run(["press Control+Enter", "gone Add skills from a git repository", "wait The first skill", "wait The second skill"])
      const added = await tools()
      assert.deepEqual([added.skills.map((s) => s.name), added.skill_sources.length, added.profile_switches[ctx.profile.id] ?? {}], [["alpha", "beta"], 1, {}])
      const sourceCard = page.locator("div.rounded-xl", { hasText: "All skills on by default in" })
      await sourceCard.getByRole("button", { name: ctx.profile.name, exact: true }).first().click()
      await eventually(async () => assert.equal(Object.values((await tools()).profile_switches[ctx.profile.id]).filter(Boolean).length, 2))
      assert.equal(await sourceCard.getByRole("button", { name: "Edit" }).count(), 0)
      const view = await ctx.rpc("agentTools.project", { project_id: ctx.project.id })
      assert.deepEqual(
        view.global_skills.filter((s) => !s.builtin).map((s) => [s.name, view.profile_switches[s.id]]),
        [
          ["alpha", true],
          ["beta", true],
        ],
      )
      writeSkill(ctx.skillRepo, "gamma", "The third skill")
      git(ctx.skillRepo, "rm", "-rq", "skills/beta")
      git(ctx.skillRepo, "add", "-A")
      gitCommit(ctx.skillRepo, "change")
      await run(["goto /settings/tools", "wait The first skill", "click Update", "wait The third skill", "gone The second skill"])
      const updated = await tools()
      assert.deepEqual(
        updated.skills.map((s) => s.name),
        ["alpha", "gamma"],
      )
      const [aId, gId] = ["alpha", "gamma"].map((n) => updated.skills.find((s) => s.name === n).id)
      assert.deepEqual([updated.profile_switches[ctx.profile.id][aId], updated.profile_switches[ctx.profile.id][gId]], [true, undefined])
      await run(["click Remove the source and its skills", "click Remove source", "gone The first skill"])
      const gone = await tools()
      assert.deepEqual([gone.skills, gone.skill_sources], [[], []])
    }))
  test("adds, edits and deletes a global skill and MCP server, and switches one on for a profile", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/tools", "click New skill"])
      await page.getByRole("dialog").getByRole("textbox").fill("---\nname: house-style\ndescription: How we write\n---\n\nShort sentences.\n")
      await run(["click Add skill", "gone SKILL.md", "wait How we write", "click Add MCP server"])
      const dialog = page.getByRole("dialog")
      await dialog.getByPlaceholder("github", { exact: true }).fill("search")
      await pick(dialog.getByRole("combobox"), "http")
      await dialog.getByPlaceholder("https://mcp.example.com/mcp").fill("https://search.example/mcp")
      await run(["click Add server", "wait http · https://search.example/mcp"])
      const t = await tools()
      assert.deepEqual(t.mcp_servers.find((s) => s.name === "search").config, { type: "http", url: "https://search.example/mcp" })
      const row = page.locator("div.space-y-1\\.5", { hasText: "How we write" })
      await row.getByRole("button", { name: ctx.profile.name, exact: true }).click()
      const skillId = t.skills.find((s) => s.name === "house-style").id
      await eventually(async () => assert.equal((await tools()).profile_switches[ctx.profile.id][skillId], true))
      await run(["click New skill"])
      await page.getByRole("dialog").getByRole("textbox").fill("---\nname: house-style\ndescription: Again\n---\n")
      await run(["click Add skill", "wait already one named house-style", "press Escape"])
      await row.getByTitle("Delete").click()
      await run(["click Delete skill", "gone How we write"])
      assert.deepEqual(
        (await tools()).skills.map((s) => s.name),
        [],
      )
    }))
})

describe("global agent tools host", () => {
  const ctx = withHubAndHost({
    hubArgs: ["--fake-claude"],
    link: false,
    setup: async (c) => {
      c.profile = await makeProfile(c.host, "Personal")
      await c.hub.rpc("host.updateSettings", { patch: { settings_sync: false } })
      c.hostId = await linkHost(c.hub, c.host, "homeserver", 15_000)
      await c.host.rpc("agentTools.addSkill", { project_id: null, skill: { content: "---\nname: home-skill\ndescription: On the home server\n---\nHi.\n" } })
    },
  })
  test("the panel starts on the host with profiles, and says so of one without", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/tools", "wait home-skill", "wait On by default in"])
      await page.locator("div.space-y-1\\.5", { hasText: "On the home server" }).getByTitle("Off by default in Personal's projects. Click to turn on.").click()
      await eventually(async () => {
        const t = await ctx.host.rpc("agentTools.get")
        assert.equal(t.profile_switches[ctx.profile.id]?.[t.skills.find((s) => s.name === "home-skill").id], true)
      })
      await pick(page.locator("#settings-tab-panel [role=combobox]"), { label: /\(this host\)$/ })
      await run(["wait has no profiles", "gone home-skill"])
    }))
  test("a host that goes offline stays shown, with its open editor", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /settings/tools", "wait home-skill", "click New skill"])
      const editor = page.locator("textarea")
      await editor.fill("---\nname: half-typed\n---\n")
      ctx.host.kill()
      await run(["wait homeserver is offline"])
      assert.equal(await editor.inputValue(), "---\nname: half-typed\n---\n")
      assert.equal(await page.locator("#settings-tab-panel [role=combobox]").innerText(), "homeserver (offline)")
      await run(["gone has no profiles"])
    }))
})

describe("plugins", () => {
  const ctx = withBoard({ seed: "demo" })
  test("a plugin's page opens from the menu and shows in its frame; an unknown page goes home", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /", "click css=nav[aria-label=Plugins] >> text=Notes"])
      await page.waitForFunction(() => /^\/notes\/[0-9a-f-]+$/.test(location.pathname))
      await page.frameLocator("iframe").getByText("No notes yet.").waitFor()
      assert.equal(await page.locator("iframe").getAttribute("sandbox"), "allow-scripts")
      await run(["goto /nosuchpage/x", "wait css=nav[aria-label=Profiles]"])
      await page.waitForFunction(() => location.pathname.startsWith("/profile/"))
      assert.equal(await page.getByText("nosuchpage").count(), 0)
    }))
})
