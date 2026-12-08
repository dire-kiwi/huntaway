import assert from "node:assert/strict"
import { createServer } from "node:http"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, pick, seedBoard, startServer, withBrowser } from "./harness.mjs"

// A profile's form (settings/hosts/ProfileForm.tsx): the reviewers and summarizers its projects use, its Asana account,
// its tint, and a new agent config made from it.

const TOKEN = "good-token"
// A fake Asana API for the test server ($HUNTAWAY_ASANA_URL), taking only TOKEN.
const asana = createServer((req, res) => {
  const ok = req.headers.authorization === `Bearer ${TOKEN}`
  const body = ok ? { data: { gid: "9", name: "Ivy", email: "ivy@example.com", workspaces: [{ gid: "100" }] } } : { errors: [{ message: "Not Authorized" }] }
  res.writeHead(ok ? 200 : 401, { "content-type": "application/json" }).end(JSON.stringify(body))
})

let server, profile
beforeAll(async () => {
  await new Promise((resolve) => asana.listen(0, "127.0.0.1", resolve))
  process.env["HUNTAWAY_ASANA_URL"] = `http://127.0.0.1:${asana.address().port}`
  server = startServer()
  ;({ profile } = await seedBoard(server))
  // A config of the profile's own, in a folder of the server's.
  const config = await server.rpc("configs.create", { config: { name: "First", config_dir: join(server.dataDir, "claude-first") } })
  await server.rpc("profiles.update", { id: profile.id, patch: { claude_config_ids: [config.id] } })
})
afterAll(() => {
  server?.stop()
  asana.close()
})

const saved = async () => (await server.rpc("profiles.list")).find((p) => p.id === profile.id)
const open = ["goto /settings/profiles", "wait css=h2:text-is('Profiles')", "click Edit", "wait css=[role=dialog] h3:text-is('Review and merging')"]

test("a profile's reviewers and summarizers are edited in its form", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const dialog = page.locator("[role=dialog]")
    await ui.run(open)
    // One of each to start with, the task's config with its defaults.
    const configs = dialog.locator('[title="Agent config"]')
    await eventually(async () => assert.equal(await configs.count(), 2))
    await dialog.getByText("Add reviewer").click()
    await eventually(async () => assert.equal(await configs.count(), 3))
    await pick(dialog.locator('[title="Model"]').nth(0), "opus")
    await pick(dialog.locator('[title="Effort"]').nth(1), "high")
    // Its own skills, from its options.
    await dialog.getByText("Instructions and skills").first().click()
    await dialog.locator('input[aria-label="Skills it uses"]').fill("security-review, /audit")
    // The summarizer's name and prompt.
    await dialog.locator('input[placeholder="Name"]').fill("Short")
    await dialog.getByText("Add a prompt").click()
    await dialog.locator('textarea[placeholder^="How to write the summary"]').fill("Two lines.")
    await dialog.getByRole("button", { name: "Save", exact: true }).click()
    await ui.run(["gone css=[role=dialog]"])
    const p = await saved()
    const none = { claude_config_id: null, model: null, effort: null }
    assert.deepEqual(p.reviewers, [
      { ...none, model: "opus", skills: ["security-review", "audit"] },
      { ...none, effort: "high" },
    ])
    assert.deepEqual(p.summarizers, [{ ...none, name: "Short", prompt: "Two lines." }])

    // Opened again it has them, and a reviewer taken off goes.
    await ui.run(["click Edit", "wait css=[role=dialog] h3:text-is('Review and merging')"])
    assert.equal(await dialog.locator('input[placeholder="Name"]').inputValue(), "Short")
    await dialog.locator('button[title="Remove this reviewer"]').first().click()
    await dialog.getByRole("button", { name: "Save", exact: true }).click()
    await ui.run(["gone css=[role=dialog]"])
    assert.deepEqual((await saved()).reviewers, [{ ...none, effort: "high" }])
  })
})

test("a profile is connected to Asana and disconnected in its form", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const dialog = page.locator("[role=dialog]")
    await ui.run([...open, "wait Not connected."])
    await dialog.getByRole("button", { name: "Connect…" }).click()
    const token = dialog.locator('input[placeholder="Asana personal access token"]')
    await token.fill("bad")
    await dialog.getByRole("button", { name: "Connect", exact: true }).click()
    await ui.run(["wait didn't accept"])
    await token.fill(TOKEN)
    // Enter connects, and doesn't save the form.
    await token.press("Enter")
    await ui.run(["wait Connected as Ivy"])
    assert.equal(await dialog.count(), 1)
    assert.ok((await saved()).asana_user?.startsWith("Ivy"))
    await dialog.locator('button[title="Disconnect from Asana"]').click()
    await ui.run(["wait Not connected."])
    assert.equal((await saved()).asana_user, null)
  })
})

test("the board shows a tint while it's picked, and keeps the one saved", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const dialog = page.locator("[role=dialog]")
    const colour = dialog.getByLabel("Tint colour")
    const accent = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--color-accent").trim())
    const shows = (is, message) => eventually(async () => assert.equal((await accent()) === "#7c7cf8", !is, message))
    await ui.run([...open, "wait Stock theme"])
    await shows(false, "the stock theme")
    await colour.fill("#22c55e")
    await ui.run(["wait text=#22c55e"])
    await shows(true, "the colour picked")
    // Given up: the profile's own again.
    await dialog.getByRole("button", { name: "Cancel" }).click()
    await shows(false, "the stock theme again")
    assert.equal((await saved()).tint, null)

    await ui.run(["click Edit", "wait Stock theme"])
    await colour.fill("#22c55e")
    await dialog.getByRole("button", { name: "Save", exact: true }).click()
    await ui.run(["gone css=[role=dialog]"])
    await eventually(async () => assert.equal((await saved()).tint, "#22c55e"))
    await shows(true, "the tint saved")
    // The browser keeps it, for the board's next opening.
    assert.equal(await page.evaluate(() => localStorage.getItem("ia.tint")), "#22c55e")

    await ui.run(["click Edit", "wait text=#22c55e", "click Reset to stock theme", "wait Stock theme"])
    await shows(false, "the stock theme while it's picked")
    await dialog.getByRole("button", { name: "Save", exact: true }).click()
    await ui.run(["gone css=[role=dialog]"])
    await eventually(async () => assert.equal((await saved()).tint, null))
    await shows(false, "the stock theme saved")
  })
})

test("New config… makes an agent config and picks it", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([...open, "click New config…", "wait Add config on"])
    const add = page.locator("[role=dialog]").last()
    await add.locator('input[placeholder="work / personal"]').fill("Second")
    await add.locator("label:has-text('Config directory') input").fill(join(server.dataDir, "claude-second"))
    await add.getByRole("button", { name: "Add config" }).click()
    await eventually(async () => assert.equal(await page.locator("[role=dialog]").count(), 1))
    await page.locator("[role=dialog]").getByRole("button", { name: "Save", exact: true }).click()
    await ui.run(["gone css=[role=dialog]"])
    const made = (await server.rpc("configs.list")).find((c) => c.name === "Second")
    assert.deepEqual((await saved()).claude_config_ids.slice(-1), [made.id])
  })
})
