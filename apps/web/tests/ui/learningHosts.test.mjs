// HE-133: a profile's Learn page on a board of several hosts asks only the hosts that have Learning. One that hasn't it
// (switched off there, or a build older than Learning, which hasn't `learning.subjects` at all) was asked too, and its
// failure ("Unknown request tag: learning.subjects") was shown under a "No subjects yet" for each host that answered.
// Now: one "No subjects yet", a line naming the host left out, no Learn link beside its projects, its project's Learn
// page saying why; and its subjects in the same list once it has Learning.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProfile, makeProject, seedBoard, startServer, withBrowser } from "./harness.mjs"

let hub, laptop, theirs
beforeAll(async () => {
  hub = startServer("--no-agents")
  laptop = startServer("--no-agents")
  await seedBoard(hub)
  const profile = await makeProfile(laptop, "Default")
  theirs = { profile, project: await makeProject(laptop, profile, "Roadbook", "RB") }
  // The laptop keeps its own settings, so the hub's switch doesn't reach it: it has no Learning, as an older build hasn't.
  await laptop.rpc("host.updateSettings", { patch: { settings_sync: false } })
  await hub.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
})
afterAll(() => {
  hub?.stop()
  laptop?.stop()
})

test("a profile's Learn page leaves out a host without Learning, and lists its subjects once it has it", async () => {
  const { id } = await hub.rpc("hub.hosts.add", { url: laptop.url, token: laptop.token })
  let name
  await eventually(async () => {
    const host = (await hub.rpc("hub.hosts.list")).find((h) => h.id === id && h.connected)
    assert.ok(host, "laptop didn't connect")
    name = host.name
  }, 15_000)
  assert.deepEqual((await laptop.rpc("host.settings")).experiments ?? [], [])
  await withBrowser(hub, {}, async (ui) => {
    const { page } = ui
    // The laptop's project is on the board, with no Learn link beside it; the hub's has one.
    await ui.run(["goto /", "wait Roadbook", "wait Demo"])
    await page.getByRole("button", { name: "Learn Demo" }).waitFor({ state: "attached" })
    assert.equal(await page.getByRole("button", { name: "Learn Roadbook" }).count(), 0)

    await ui.run(["goto /profile/Default/learn", "wait No subjects yet"])
    const without = page.getByTestId("hosts-without")
    await without.waitFor()
    assert.match(await without.innerText(), new RegExp(`subjects on ${name}, which hasn't Learning`))
    assert.equal(await page.getByText("No subjects yet").count(), 1)
    assert.equal(await page.getByText(/Unknown request tag|Learning is an experiment/).count(), 0)

    // New subject offers only the hub: no project (HE-135, on the hub alone, so its host isn't named), or the hub's project.
    await page.getByRole("button", { name: "New subject" }).first().click()
    await page.getByRole("dialog").getByText("Name").waitFor()
    await page.getByRole("combobox", { name: "Project" }).click()
    assert.deepEqual(await page.getByRole("option").allInnerTexts(), ["No project", "Demo"])
    await page.keyboard.press("Escape")
    await page.keyboard.press("Escape")

    // The laptop's project's own Learn page says why, and offers no New subject.
    await ui.run([`goto /p/${theirs.project.id}/learn`, `wait Roadbook is on ${name}, which hasn't Learning`])
    assert.equal(await page.getByRole("button", { name: "New subject" }).count(), 0)

    // With Learning on the laptop too, its subjects are in the profile's list beside the hub's (none yet): one list.
    await laptop.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
    await laptop.rpc("learning.create", { subject: { project_id: theirs.project.id, name: "Roadbook: the language", scope: "" } })
    await ui.run(["goto /profile/Default/learn", "wait Roadbook: the language"])
    await without.waitFor({ state: "detached" })
    assert.equal(await page.getByText("No subjects yet").count(), 0)
    assert.equal(await page.getByRole("list", { name: "Subjects" }).count(), 1)
  })
})
