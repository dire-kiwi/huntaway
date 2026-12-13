import assert from "node:assert/strict"
import { describe, test } from "vite-plus/test"
import { DEMO_TASKS, makeProfile, makeProject, withBoard } from "./harness.mjs"

const demoRow = "css=aside >> role=button[name=/^DEM Demo/]"
const at = (path) => `assert location.pathname + location.search === ${JSON.stringify(path)}`
const row = (name) => `css=aside >> role=button[name=/^[A-Z]{3} ${name}$/]`
const menu = (item) => `click [role=menu] >> text=${item}`
const rows = (page) =>
  page.locator("aside").evaluate((aside) => {
    const names = []
    const walker = aside.ownerDocument.createTreeWalker(aside, NodeFilter.SHOW_TEXT)
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node.textContent.trim()
      if (["alpha", "Beta", "Demo", "Gamma", "Middle", "zeta", "Favorites", "Projects"].includes(text)) names.push(text)
    }
    return names
  })

describe("profile sidebar", () => {
  const ctx = withBoard({
    setup: async (c) => {
      c.testProfile = await makeProfile(c.server, "test")
      c.testProject = await makeProject(c.server, c.testProfile, "Test", "TES")
    },
  })

  const testRow = "css=aside >> role=button[name=/^TES Test/]"
  const cur = "document.querySelector('aside [aria-current]')?.textContent"
  const defNav = "css=aside >> role=button[name=/^D Default/]"
  const testNav = "css=aside >> role=button[name=/^t test/]"
  test("lists the active profile's projects and the pinned ones", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /", `wait ${demoRow}`, `gone ${testRow}`, `assert ${cur}.startsWith('DDefault')`])
      assert.match(await page.locator("aside").innerText(), /PROJECTS · Default/i)
      await run([`click ${testNav}`, `wait ${testRow}`, `gone ${demoRow}`, "goto /settings", `wait ${testRow}`])
      await run(["goto /", `wait ${testRow}`, "assert location.pathname === '/profile/test'"])
      await run([`rclick ${testRow}`, menu("Pin to every profile"), `click ${defNav}`, `wait ${demoRow}`, `wait ${testRow}`])
      await run([`click ${testRow}`, "wait css=header >> text=Test", `assert ${cur}.startsWith('DDefault')`])
      await run(["goto /", `wait ${testRow}`, "assert location.pathname === '/profile/Default'"])
      await run([`rclick ${testRow}`, menu("Unpin"), `gone ${testRow}`, `click ${testNav}`, `wait ${testRow}`])
      await run([`goto /p/${ctx.project.id}`, `wait ${demoRow}`, `gone ${testRow}`, `assert ${cur}.startsWith('DDefault')`])
    }))
  test("opening a group the profile only has group tasks in keeps the profile", async () => {
    await ctx.rpc("projects.update", { id: ctx.project.id, patch: { group_name: "Shared" } })
    await ctx.rpc("projects.update", { id: ctx.testProject.id, patch: { group_name: "Shared" } })
    const task = await ctx.rpc("tasks.create", { task: { profile_id: ctx.testProfile.id, group: "Shared", description: "Plan across Shared", status: "todo" } })
    await ctx.rpc("projects.update", { id: ctx.testProject.id, patch: { group_name: null } })
    await ctx.open(async ({ run }) => {
      const shared = "css=aside >> role=button[name=/^Shared$/]"
      await run(["goto /profile/test", `wait ${testRow}`, `click ${shared}`, "wait css=header >> text=Shared", "sleep 300"])
      await run([`assert ${cur}.startsWith('ttest')`, `wait ${shared}`, `gone ${demoRow}`])
      await run([`goto /t/${task.id}`, "wait css=header >> text=Shared", "sleep 300", `assert ${cur}.startsWith('ttest')`, `wait ${shared}`])
      await run(["goto /", `wait ${testRow}`, "assert location.pathname === '/profile/test'"])
    })
  })
  test("keeps a pinned favorite's group for its own profile's group tasks", async () => {
    await ctx.rpc("projects.update", { id: ctx.project.id, patch: { group_name: "PinnedGroup" } })
    await ctx.rpc("tasks.create", { task: { profile_id: ctx.profile.id, group: "PinnedGroup", title: "Plan across PinnedGroup", status: "needs_attention" } })
    await ctx.open(async ({ page, run }) => {
      const group = "css=aside >> role=button[name=/^PinnedGroup/]"
      await run(["goto /profile/Default", `wait ${demoRow}`, `rclick ${demoRow}`, menu("Pin to every profile")])
      await run([`click ${testNav}`, `wait ${testRow}`, `wait ${demoRow}`, `wait ${group}`])
      await run([`rclick ${demoRow}`, menu("Add to favorites"), "wait [aria-label=Favorites]", `wait ${group}`])
      assert.equal((await page.locator(group).innerText()).replace(/\s+/g, " ").trim(), "PinnedGroup 1")
      await run([`click ${group}`, "wait Plan across PinnedGroup"])
    })
  })
  test("switching profiles goes back to the page each was last on", async () => {
    await ctx.rpc("projects.update", { id: ctx.project.id, patch: { group_name: null } })
    await ctx.open(async ({ run }) => {
      const pD = `/p/${ctx.project.id}`
      const pT = `/p/${ctx.testProject.id}`
      const curD = "wait css=aside [aria-current] >> text=/^D\\s*Default/"
      const curT = "wait css=aside [aria-current] >> text=/^t\\s*test/"
      await run([`goto ${pD}`, "wait css=header >> text=Demo", `click ${testNav}`, at("/profile/test"), `wait ${testRow}`])
      await run([`click ${testRow}`, "wait css=header >> text=Test", `click ${defNav}`, at(pD), `wait ${demoRow}`])
      await run(["goto /settings", "wait css=header >> text=Settings", "press p", at(pT), "wait css=header >> text=Test"])
      await run(["press P", at(pD), "wait css=header >> text=Demo", "goto /settings", "wait css=header >> text=Settings"])
      await run([`click ${defNav}`, at("/profile/Default"), `click ${demoRow}`, "wait css=header >> text=Demo", `click ${defNav}`, at("/profile/Default")])
      await run(["goto /guide", `click ${testNav}`, at(pT)])
      await run([`click ${defNav}`, at("/profile/Default"), `rclick ${demoRow}`, menu("Pin to every profile"), `click ${demoRow}`])
      await run(["wait css=header >> text=Demo", `click ${testNav}`, at(pT), `click ${demoRow}`, "wait css=header >> text=Demo"])
      await run([`click ${defNav}`, at(pD), curD, "press p", at(pD), curT, "goto /guide", `click ${defNav}`, at(pD)])
      await run([`click ${testNav}`, at(pD), curT, `rclick ${demoRow}`, menu("Unpin"), curD, "goto /settings", `click ${testNav}`])
      await run([at("/profile/test"), curT, `wait ${testRow}`, `gone ${demoRow}`])
    })
  })
})

describe("favorite projects", () => {
  const ctx = withBoard({
    setup: async (c) => {
      await Promise.all([c.projectOf("zeta", "ZET"), c.projectOf("Beta", "BET"), c.projectOf("alpha", "ALP")])
      const gamma = await c.projectOf("Gamma", "GAM")
      await c.rpc("projects.update", { id: gamma.id, patch: { group_name: "Middle" } })
      const omega = await c.projectOf("Omega", "OME")
      await c.rpc("projects.update", { id: omega.id, patch: { group_name: "Solo" } })
      c.solo = await c.rpc("tasks.create", { task: { profile_id: c.profile.id, group: "Solo", title: "Plan across Solo", status: "needs_attention" } })
    },
  })
  test("lists projects alphabetically, with favorites in a section of their own", () =>
    ctx.open(async ({ page, run }) => {
      const alphaOrder = ["Projects", "alpha", "Beta", "Demo", "Middle", "Gamma", "zeta"]
      const favOrder = ["Favorites", "Gamma", "zeta", "Projects", "alpha", "Beta", "Demo"]
      await run(["goto /", `wait ${row("zeta")}`])
      assert.deepEqual(await rows(page), alphaOrder)
      await run([`rclick ${row("zeta")}`, menu("Add to favorites"), "wait [aria-label=Favorites]"])
      await run([`rclick ${row("Gamma")}`, menu("Add to favorites")])
      assert.deepEqual(await rows(page), favOrder)
      await run(["goto /", `wait ${row("zeta")}`])
      assert.deepEqual(await rows(page), favOrder)
      await run([`rclick ${row("zeta")}`, menu("Hide from sidebar"), "wait 1 hidden"])
      assert.deepEqual(await rows(page), ["Favorites", "Gamma", "Projects", "alpha", "Beta", "Demo"])
      await run(["click 1 hidden", `rclick ${row("zeta")}`, menu("Show in sidebar"), "gone 1 hidden"])
      assert.deepEqual(await rows(page), favOrder)
      await run([`rclick ${row("Gamma")}`, menu("Remove from favorites")])
      await run([`rclick ${row("zeta")}`, menu("Remove from favorites"), "gone [aria-label=Favorites]"])
      assert.deepEqual(await rows(page), alphaOrder)
    }))
  test("keeps a group with group tasks once its only project is a favorite", () =>
    ctx.open(async ({ page, run }) => {
      const group = "css=aside >> role=button[name=/^Solo/]"
      await run(["goto /", `wait ${row("Omega")}`, `rclick ${row("Omega")}`, menu("Add to favorites"), "wait [aria-label=Favorites]"])
      assert.equal((await page.locator(group).innerText()).replace(/\s+/g, " ").trim(), "Solo 1")
      assert.equal(await page.locator("css=aside >> role=button[name=/Expand Solo|Collapse Solo/]").count(), 0)
      await run([`click ${group}`, `wait ${ctx.solo.title}`])
      assert.match(new URL(page.url()).pathname, /\/Solo$/)
    }))
})

describe("archive, hide, and guide", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  test("archives a project from the sidebar and unarchives it in Settings", () =>
    ctx.open(async ({ page, run }) => {
      const task = "Something being worked on"
      await run([`goto /p/${ctx.project.id}`, `wait ${demoRow}`, `rclick ${demoRow}`, menu("Archive…"), "wait Archive Demo"])
      await run(["click [data-modal] >> role=button[name='Archive project']", "gone Archive Demo", `gone ${demoRow}`])
      await page.waitForURL(/\/profile\/Default$/)
      await run(["wait No projects"])
      assert.doesNotMatch(await page.locator("body").innerText(), new RegExp(task))
      await run([`goto /p/${ctx.project.id}`, "wait Demo is archived"])
      assert.doesNotMatch(await page.locator("aside").innerText(), /Demo/)
      assert.equal(
        (await ctx.rpc("projects.list", { profile_id: ctx.profile.id })).some((p) => p.id === ctx.project.id),
        false,
      )
      await run([
        "click Unarchive it in Settings",
        "wait Archived projects",
        "click role=button[name='Unarchive']",
        "wait No archived projects",
        `wait ${demoRow}`,
      ])
      await run(["click css=nav[aria-label=Profiles] >> text=Default", `wait ${task}`])
    }))
  test("hides a project from the sidebar and shows it again", () =>
    ctx.open(async ({ page, run }) => {
      const sidebar = () => page.locator("aside").innerText()
      await run(["goto /", `wait ${demoRow}`, `rclick ${demoRow}`, menu("Hide from sidebar"), `gone ${demoRow}`, "wait 1 hidden"])
      assert.match(await sidebar(), /1 hidden\s+2\s+1\s/)
      await run(["goto /", "wait 1 hidden"])
      assert.doesNotMatch(await sidebar(), /Demo/)
      await run(["click 1 hidden", `wait ${demoRow}`, `click ${demoRow}`])
      assert.equal(new URL(page.url()).pathname, `/p/${ctx.project.id}`)
      await run([`rclick ${demoRow}`, menu("Show in sidebar"), "gone 1 hidden", `wait ${demoRow}`])
      await run(["goto /", `wait ${demoRow}`])
      assert.doesNotMatch(await sidebar(), /hidden/)
    }))
  test("the guide's pages open in the app and link to each other", () =>
    ctx.open(async ({ page, run }) => {
      await run(["goto /guide/workflows", "wait Column nodes"])
      await run(['click role=navigation[name="Guide pages"] >> text=An example', "wait Work, PR and review"])
      assert.equal(new URL(page.url()).hash, "#an-example")
      await page.waitForFunction(() => document.querySelector("main").scrollTop > 1000)
      await run(["click Asana and automations", "wait Asana tasks"])
      assert.equal(await page.evaluate(() => document.querySelector("main").scrollTop), 0)
      await page.locator('main a[href="/guide/workflows"]').first().click()
      await run(["wait Column nodes"])
      await page.goBack()
      await run(["wait Asana tasks"])
      assert.equal(new URL(page.url()).pathname, "/guide/integrations")
      await run(["goto /guide/hosts#running-a-host-as-a-service", "wait Running a host as a service"])
      await page.waitForFunction(() => document.querySelector("main").scrollTop > 300)
      await run(["goto /guide/agents", "wait docs/threads.md"])
      assert.equal(
        await page.locator('main a:text("docs/threads.md")').first().getAttribute("href"),
        "https://github.com/dire-kiwi/huntaway-legacy/blob/master/docs/threads.md",
      )
      await run(['click role=navigation[name="Guide pages"] >> text=Switching from the old server', "wait The rehearsal"])
      assert.equal(new URL(page.url()).pathname, "/guide/switching")
      await run(["goto /", "click role=button[name=/Guide/]", "wait Using the board"])
      assert.equal(new URL(page.url()).pathname, "/guide")
      await run(["goto /guide/nope", "wait has no page"])
    }))
})
