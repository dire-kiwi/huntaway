import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, gate, goWithin, routeRpc, seedBoard, startServer, withBrowser } from "./harness.mjs"

// A project's skills and MCP servers (the old agentTools check, 6.4): its Skills and MCP tab, which 6.12's project
// settings mount (`ProjectAgentTools`). Saves are slowed by holding `agentTools.updateProject` (`routeRpc`), as the old
// check slowed `PATCH /projects/{id}/agent-tools`.

let server, project
beforeAll(async () => {
  server = startServer()
  ;({ project } = await seedBoard(server))
})
afterAll(() => server?.stop())

const disabled = async () => (await server.rpc("agentTools.project", { project_id: project.id })).disabled_skills

// IA-63: switches clicked before the previous save came back used to send a stale list, so a click was lost.
test("fast clicks on skill switches all reach the server", async () => {
  const names = ["alpha", "beta", "gamma"]
  await server.rpc("agentTools.updateProject", { project_id: project.id, patch: { disabled_skills: names } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    // Slow saves, so every click lands while an earlier one is still saving.
    await routeRpc(page, (request) =>
      request.tag === "agentTools.updateProject" ? new Promise((resolve) => setTimeout(() => resolve(undefined), 400)) : undefined,
    )
    await ui.run([`goto /p/${project.id}/settings/tools`, "click Skills from Claude configs"])
    for (const name of names) await page.getByRole("switch", { name, exact: true }).click()
    await eventually(async () => assert.deepEqual(await disabled(), []), 5000)
    // Switched back on and never seen in a run, they're no longer listed, before or after a reload.
    await ui.run(["wait none seen yet", `goto /p/${project.id}/settings/tools`, "wait none seen yet"])
  })
})

// HE-141: a switch clicked after the saves came back, while the list is still being read again after them, builds on
// the clicks, not on the read from before them (the GPUI page's sent the earlier clicks undone).
test("a click while the list is read again after a save keeps the earlier clicks", async () => {
  await server.rpc("agentTools.updateProject", { project_id: project.id, patch: { disabled_skills: ["alpha", "beta", "gamma"] } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    // The list's reads after the first are held until the end.
    const reads = gate()
    let holding = false
    await routeRpc(page, (request) => (request.tag === "agentTools.project" && holding ? reads.hold() : undefined))
    await ui.run([`goto /p/${project.id}/settings/tools`, "click Skills from Claude configs"])
    await page.getByRole("switch", { name: "gamma", exact: true }).waitFor()
    holding = true
    await page.getByRole("switch", { name: "alpha", exact: true }).click()
    await eventually(async () => assert.deepEqual(await disabled(), ["beta", "gamma"]), 5000)
    // Saved, and the list is being read again.
    await eventually(() => assert.ok(reads.held() > 0), 5000)
    await page.getByRole("switch", { name: "gamma", exact: true }).click()
    await eventually(async () => assert.deepEqual(await disabled(), ["beta"]), 5000)
    holding = false
    while (reads.held()) reads.release()
    await ui.run(["wait 0 on, 1 off"])
  })
})

// HE-141: the GPUI page forgot the switches still waiting for the save before them when Settings was left.
test("switches clicked are all saved with Settings left meanwhile", async () => {
  const names = ["alpha", "beta", "gamma"]
  await server.rpc("agentTools.updateProject", { project_id: project.id, patch: { disabled_skills: names } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const saves = gate()
    await routeRpc(page, (r) => (r.tag === "agentTools.updateProject" ? saves.hold() : undefined))
    await ui.run([`goto /p/${project.id}/settings/tools`, "click Skills from Claude configs"])
    for (const name of names) await page.getByRole("switch", { name, exact: true }).click()
    await eventually(() => assert.equal(saves.held(), 1))
    await goWithin(page, `/p/${project.id}`)
    await ui.run(["wait New task"])
    await eventually(async () => {
      saves.release()
      assert.deepEqual(await disabled(), [])
    })
  })
})
