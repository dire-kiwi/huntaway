// HE-141: what the board says over every page (App.tsx): the bar for a request that failed with nobody to catch it
// (layout/UnhandledErrors.tsx), "New version · Reload" once the host serves another build of the UI than the page runs
// (settings/Server.tsx's `ReloadButton`, uiVersion.ts), and a rehearsal's strip (layout/RehearsalBanner.tsx).
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, gate, goWithin, seedBoard, startServer, withBrowser } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

let server, project
beforeAll(async () => {
  server = startServer()
  ;({ project } = await seedBoard(server, [{ title: "First task" }]))
})
afterAll(() => server?.stop())

const board = () => [`goto /p/${project.id}`, "wait First task"]

test("a failure nobody caught is said at the bottom of the window until it's dismissed", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(board())
    // A call's promise rejects with its tagged error.
    const reject = (reason) => page.evaluate((r) => void Promise.reject(r), reason)
    const bar = page.getByRole("alert")
    await reject({ _tag: "Unavailable" })
    await bar.filter({ hasText: "The request failed (Unavailable)" }).waitFor()
    assert.equal(await bar.count(), 1)
    await reject({ _tag: "RpcClientError", message: "socket closed" })
    await bar.filter({ hasText: "Couldn't reach the server" }).waitFor()
    await reject({ _tag: "Conflict", message: "It has changed since" })
    await bar.filter({ hasText: "It has changed since" }).waitFor()
    // At the bottom, in the middle.
    const { width, height } = page.viewportSize()
    const box = await bar.boundingBox()
    assert.ok(Math.abs(box.x + box.width / 2 - width / 2) <= 1 && Math.abs(box.y + box.height - (height - 16)) <= 1, JSON.stringify(box))
    await bar.getByRole("button", { name: "Dismiss" }).click()
    await bar.waitFor({ state: "detached" })
  })
})

test("a host that serves a new build offers a reload", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    // What the host serves at `/` when the page asks (not what the browser loads): the same page with another build's
    // names, once there is one.
    let deployed = false
    let asked = 0
    await page.route(
      (url) => url.pathname === "/",
      async (route) => {
        if (route.request().isNavigationRequest()) return route.continue()
        const response = await route.fetch()
        const html = await response.text()
        asked++
        const next = html.replace(/(\/assets\/index-)[^"]*(\.js")/, "$1next$2").replace(/(name="huntaway-build" content=")[^"]*/, "$1next")
        assert.notEqual(next, html)
        return route.fulfill({ response, body: deployed ? next : html })
      },
    )
    const lookedAtAgain = () =>
      page.evaluate(() => {
        window.dispatchEvent(new Event("focus"))
        document.dispatchEvent(new Event("visibilitychange", { bubbles: true }))
      })
    await ui.run(board())
    await eventually(() => assert.ok(asked > 0))
    const before = asked
    await lookedAtAgain()
    await eventually(() => assert.ok(asked > before))
    const reload = page.getByRole("button", { name: "New version · Reload" })
    assert.equal(await reload.count(), 0)
    deployed = true
    await lookedAtAgain()
    await reload.waitFor()
    assert.equal(await reload.getAttribute("title"), "The server has a newer version of the board than this page is running")
    deployed = false
    await Promise.all([page.waitForEvent("load"), reload.click()])
    await ui.run(["wait First task"])
    assert.equal(await reload.count(), 0)
    // The page as loaded again asks too: answered before its context goes.
    await page.unrouteAll({ behavior: "wait" })
  })
})

test("a read-only rehearsal says so above the page", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    let rehearsal = { from: "/home/me/.local/share/old-board", imported_at: "2026-03-02T10:20:30.000Z" }
    await routeSockets(page, {
      rewrite: (tag, value) => (tag === "host.info" ? { ...value, read_only: true, ...(rehearsal && { rehearsal }) } : value),
    })
    await ui.run(board())
    const strip = page.getByRole("status").filter({ hasText: "A read-only rehearsal" })
    const said = async () => (await strip.textContent()).replaceAll(" ", " ")
    await strip.waitFor()
    const when = await page.evaluate((at) => new Date(at).toLocaleString(), rehearsal.imported_at)
    const then = "it shows the board as it would be after the switch, and changes nothing."
    assert.equal(await said(), `A read-only rehearsal of ${rehearsal.from}, imported ${when.replaceAll(" ", " ")}: ${then}`)
    assert.equal((await strip.boundingBox()).y, 0)
    rehearsal = null
    await page.reload()
    await strip.waitFor()
    assert.equal(await said(), `A read-only rehearsal of an imported board: ${then}`)
  })
})

test("the board's own workflow that couldn't take its place says why", async () => {
  await withBrowser(server, {}, async (ui) => {
    await routeSockets(ui.page, {
      handle: (r) => (r.tag === "projects.update" ? failure({ _tag: "Conflict", reason: "agent_running", detail: "Its tasks are running" }) : undefined),
    })
    await ui.run([
      `goto /p/${project.id}/settings/workflows`,
      `click role=button[name="Board's default"]`,
      "click Create workflow",
      "gone [role=dialog]",
      "wait Its tasks are running",
    ])
    assert.equal((await server.rpc("workflows.list", { project_id: project.id })).length, 1)
  })
})

// On the GPUI page the project stayed on the board's steps.
test("the board's own workflow takes its place with its editor closed meanwhile", async () => {
  for (const w of await server.rpc("workflows.list", { project_id: project.id })) await server.rpc("workflows.delete", { id: w.id })
  await withBrowser(server, {}, async (ui) => {
    const creates = gate()
    await routeSockets(ui.page, { handle: (r) => (r.tag === "workflows.create" ? creates.hold() : undefined) })
    await ui.run([`goto /p/${project.id}/settings/workflows`, `click role=button[name="Board's default"]`, "click Create workflow"])
    await eventually(() => assert.equal(creates.held(), 1))
    await goWithin(ui.page, `/p/${project.id}`)
    await ui.run(["gone [role=dialog]", "wait First task"])
    creates.release()
    await eventually(async () => assert.equal((await server.rpc("projects.get", { id: project.id })).use_workflows, true))
  })
})
