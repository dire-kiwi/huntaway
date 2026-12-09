// The page's own keys (Settings, Keyboard shortcuts) are the page's only while no dialog is open (`forPage`): pressed in
// one, they went to another page, and the dialog went with what was typed in it.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { makeProfile, seedAgentBoard, startServer, withBrowser } from "./harness.mjs"

let server
beforeAll(async () => {
  server = startServer("--fake-claude")
  await seedAgentBoard(server)
  // A second profile, for p and P to go to.
  await makeProfile(server, "other")
})
afterAll(() => server?.stop())

test("the page's keys do nothing while a dialog is open", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /settings/profiles", "wait css=h2:text-is('Profiles')", "click Add profile", "wait css=[role=dialog]"])
    // Not in a field of it: its title clicked.
    await page.locator("[role=dialog] h2, [role=dialog] h3").first().click()
    assert.equal(await page.evaluate(() => document.activeElement?.matches("input, textarea")), false)
    const url = page.url()
    for (const key of ["a", "p", "Shift+P", "/"]) await page.keyboard.press(key)
    await ui.run(["sleep 300", "wait css=[role=dialog]"])
    assert.equal(page.url(), url)
    // Out of the dialog, they're the page's again.
    await ui.run(["press Escape", "gone css=[role=dialog]", "press p"])
    await ui.run(["sleep 300"])
    assert.notEqual(page.url(), url)
  })
})
