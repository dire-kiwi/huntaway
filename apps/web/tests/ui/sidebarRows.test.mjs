// The sidebar's rows (HE-141): what each says when it's hovered, and on a touch screen, the menu a long press opens on a
// project, a group, a starred task and one with a reminder, as on a task of the graph and a pen's tab.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { makeProfile, makeProject, makeTask, startServer, UI, updateTask, withBrowser } from "./harness.mjs"

let server, barn, starred, reminded
beforeAll(async () => {
  server = startServer()
  const profile = await makeProfile(server)
  await makeProfile(server, "Other")
  barn = await makeProject(server, profile, "Barn", "BAR")
  const shed = await makeProject(server, profile, "Shed", "SHE")
  await server.rpc("projects.update", { id: shed.id, patch: { group_name: "Yard" } })
  starred = await makeTask(server, barn, { title: "Oil the hinges", status: "todo" })
  await server.rpc("pens.create", { pen: { profile_id: profile.id, name: "Today" } })
  reminded = await makeTask(server, barn, { title: "Order the hay", status: "todo" })
  await updateTask(server, starred, { starred: true })
  await updateTask(server, reminded, { remind_at: "2030-05-06T07:08:00Z", reminder: "Before the rain" })
})
afterAll(() => server?.stop())

const section = (page, name) => page.getByRole("group", { name, exact: true })

test("the starred tasks and the reminders say what they are", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /profile/Default"])
    await section(page, "Starred").getByTitle("Oil the hinges", { exact: true }).waitFor()
    const row = section(page, "Reminders").getByRole("button", { name: /Order the hay/ })
    assert.match(await row.getAttribute("title"), /^Order the hay\nReminder: .*2030.*\nBefore the rain$/)
    // Their headings fold them.
    const heading = page.getByRole("button", { name: "Starred", exact: true })
    assert.equal(await heading.getAttribute("aria-expanded"), "true")
    await heading.click()
    await section(page, "Starred")
      .getByRole("button", { name: /Oil the hinges/ })
      .waitFor({ state: "detached" })
    assert.equal(await heading.getAttribute("aria-expanded"), "false")
    await heading.click()

    // A pinned project says it's in every profile's sidebar.
    await page.getByRole("button", { name: /Barn/ }).click({ button: "right" })
    await ui.run(["click Pin to every profile"])
    await page.getByTitle("Pinned to every profile's sidebar").waitFor()
  })
})

test("a long press opens the menu of a project, a group, a starred task, a reminder, a task of the graph and a pen", async () => {
  await withBrowser(server, { size: "1280x900", touch: true }, async (ui) => {
    const { page } = ui
    const cdp = await page.context().newCDPSession(page)
    const menu = page.getByRole("menu")
    const hold = async (target, item) => {
      const box = await target.boundingBox()
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2]
      // A finger held down for a second, then lifted: GPUI makes the press of it itself. A phone's browser gives the React
      // page a `contextmenu` for it, which headless Chromium doesn't make.
      await cdp.send("Input.synthesizeTapGesture", { x, y, duration: 1000, gestureSourceType: "touch" })
      if (UI === "react")
        await target.evaluate((el, at) => el.dispatchEvent(new MouseEvent("contextmenu", at)), { clientX: x, clientY: y, bubbles: true, cancelable: true })
      await menu.getByText(item).waitFor()
      await page.keyboard.press("Escape")
      await menu.waitFor({ state: "detached" })
    }
    await ui.run([`goto /p/${barn.id}`, "click role=button[name='Graph view']"])
    const url = page.url()
    await hold(page.getByRole("button", { name: /^BAR.*Barn/ }).first(), "Hide from sidebar")
    await hold(page.getByRole("button", { name: /^Yard/ }), "Rename group…")
    await hold(section(page, "Starred").getByRole("button", { name: /Oil the hinges/ }), "Set title…")
    await hold(section(page, "Reminders").getByRole("button", { name: /Order the hay/ }), "Set title…")
    await hold(page.locator(`[data-task="${starred.id}"]`), "Set title…")
    assert.equal(page.url(), url)
    await ui.run(["goto /profile/Default"])
    await hold(page.getByRole("tab", { name: /^Today/ }), "Rename…")
  })
})

// HA-298: the desktop app's bridge opens another window, on a project's board or a profile's. A browser has no such item,
// nor a menu of a profile's.
test("in the desktop app, a project and a profile open in a new window", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const menu = page.getByRole("menu")
    const item = menu.getByText("Open in new window")
    const project = page.getByRole("button", { name: /Barn/ }).first()
    const profile = page.getByRole("navigation", { name: "Profiles" }).getByRole("button", { name: /Other/ })
    await ui.run(["goto /profile/Default"])
    await profile.click({ button: "right" })
    await project.click({ button: "right" })
    await menu.getByText("Archive…").waitFor()
    assert.equal(await menu.count(), 1)
    assert.equal(await item.count(), 0)

    await page.addInitScript(() => {
      window.opened = []
      window.huntawayDesktop = { openWindow: (path) => void window.opened.push(path) }
    })
    await ui.run(["goto /profile/Default"])
    for (const row of [project, profile]) {
      await row.click({ button: "right" })
      await item.click()
      await menu.waitFor({ state: "detached" })
    }
    assert.deepEqual(await page.evaluate(() => window.opened), [`/p/${barn.id}`, "/profile/Other"])
    assert.equal(new URL(page.url()).pathname, "/profile/Default", "this window stays")
  })
})
