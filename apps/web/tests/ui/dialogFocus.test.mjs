// HE-141: what has the keyboard in a dialog, as a browser's page has it (New subject's dialog). A press on a button takes
// the focus from the field that had it, and Space, Enter and Tab go on from the button; a press on nothing takes it
// from the field too. The dialog's keys still work after each: Escape closes an open list, then the dialog; Ctrl+Enter
// sends it.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProject, seedAgentBoard, startServer, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  for (const [name, key] of [
    ["Notes", "NTS"],
    ["Shop", "SHP"],
  ])
    await makeProject(server, board.profile, name, key)
})
afterAll(() => server?.stop())

/** Waits until the button `c` is pressed, or isn't. */
const pressed = (c, yes) => eventually(async () => assert.equal(await c.getAttribute("aria-pressed"), String(yes)))

test("a press in a dialog takes the focus from its field, and the dialog's keys still work", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const dialog = page.getByRole("dialog", { name: "New subject" })
    const name = dialog.getByRole("textbox", { name: "Name" })
    const focused = (yes) => eventually(async () => assert.equal(await name.evaluate((el) => el === document.activeElement), yes))
    const chip = (text) => dialog.getByRole("button", { name: text })

    await ui.run(["goto /profile/Default/learn", "click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    await focused(true)

    // A button: the keys go on from it, and nothing is typed in the field.
    await chip("NTS Notes").click()
    await pressed(chip("NTS Notes"), true)
    await focused(false)
    await page.keyboard.press("Space")
    await pressed(chip("NTS Notes"), false)
    await page.keyboard.press("Enter")
    await pressed(chip("NTS Notes"), true)
    await page.keyboard.press("Tab")
    await page.keyboard.press("Space")
    await pressed(chip("SHP Shop"), true)
    assert.equal(await name.inputValue(), "")

    // Nothing: the dialog's title.
    await name.click()
    await focused(true)
    await page.keyboard.type("Pumps")
    await dialog.getByText("New subject", { exact: true }).click()
    await focused(false)
    await page.keyboard.type("x")
    assert.equal(await name.inputValue(), "Pumps")

    // A list opened from the field: Escape closes the list, then the dialog.
    await name.click()
    await dialog.getByRole("combobox", { name: "Thread's effort" }).click()
    await page.getByRole("option").first().waitFor()
    await focused(false)
    await page.keyboard.press("Escape")
    await eventually(async () => assert.equal(await page.getByRole("option").count(), 0))
    assert.equal(await dialog.count(), 1)
    await chip("SHP Shop").click()
    await page.keyboard.press("Escape")
    await dialog.waitFor({ state: "detached" })

    // Ctrl+Enter sends it from a button pressed, which it doesn't press.
    await ui.run(["click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    await name.fill("Turbopumps")
    await chip("SHP Shop").click()
    await pressed(chip("SHP Shop"), true)
    await page.keyboard.press("Control+Enter")
    await page.waitForURL(/\/learn\/[^/]+$/)
    const { subject } = await server.rpc("learning.subject", { id: page.url().split("/").at(-1) })
    assert.equal(subject.name, "Turbopumps")
    assert.equal(subject.projects.length, 1)
  })
})
