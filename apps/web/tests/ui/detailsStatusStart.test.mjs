// Moving a fresh task to In progress starts its agent, from its details as from a drop on the board (HA-32, HA-262),
// from the old detailsStatusStart check. Agents run with the fake claude (packages/testing/bin/fake-claude), which logs
// each call to <data dir>/fake-claude.log and answers without a model. The web app starts it only on a host whose
// `host.info` says it runs agents.
import assert from "node:assert/strict"
import { existsSync, readFileSync } from "node:fs"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { column, eventually, gate, routeRpc, seedAgentBoard, startServer, success, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
})
afterAll(() => server?.stop())

const logged = (text) => {
  const log = `${server.dataDir}/fake-claude.log`
  return existsSync(log) && readFileSync(log, "utf8").includes(text)
}

// HA-32: moving a fresh task to In progress from its Details tab only changed its column, where a drop on the board
// starts its agent too. It checks the agent starts with the task, replies, and the task moves on.
test("In progress from a task's Details starts its agent", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "Start me", description: "Say hello." } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`])
    await page.locator("section:has(h3:text-is('Status')) button", { hasText: "In progress" }).click()
    await ui.run(["click Thread", "wait Fake reply to:"])
  })
  // The fake agent's run ends at once, which moves the task on to In review.
  await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).status, "in_review"))
  assert.ok(logged("Say hello."), "the agent was started with the task")
})

// HE-141: the GPUI page dropped what follows a status change if the task was closed before its host had answered.
test("a status picked in a task's details is carried through with the task closed meanwhile", async () => {
  const make = (title) => server.rpc("tasks.create", { task: { project_id: board.project.id, title, description: `${title}: say hello.` } })
  const [done, start] = [await make("Finish me"), await make("Start me closed")]
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const held = { "tasks.unmerged": gate(), "tasks.update": gate() }
    let holding = true
    await routeRpc(page, (r) => (holding ? held[r.tag]?.hold() : undefined))
    const pickAndClose = async (task, status, waitsFor) => {
      await ui.run([`goto /p/${board.project.id}?task=${task.id}`])
      await page.locator("section:has(h3:text-is('Status')) button", { hasText: status }).click()
      await eventually(() => assert.equal(held[waitsFor].held(), 1))
      await ui.run(["press Escape", "gone role=dialog[name='Task']"])
    }
    // To Done, once its host has said that nothing's left unmerged.
    await pickAndClose(done, "Done", "tasks.unmerged")
    held["tasks.unmerged"].release(success({ unmerged: false }))
    await eventually(() => assert.equal(held["tasks.update"].held(), 1))
    held["tasks.update"].release()
    await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: done.id })).status, "done"))
    // To In progress, its agent started once it's moved.
    await pickAndClose(start, "In progress", "tasks.update")
    holding = false
    held["tasks.update"].release()
    await eventually(() => assert.ok(logged("Start me closed: say hello."), "the agent was started with the task"))
  })
})

// HA-262: the board's drop and the phone's Move go through moveTask, as Details does. It checks a fresh task dropped
// into In progress starts its agent with the task.
test("a fresh task dropped into In progress on the board starts its agent", async () => {
  await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "Drop me", description: "Say hi from the drop." } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, "wait Drop me"])
    await page.locator("[data-task]", { hasText: "Drop me" }).dragTo(column(page, "In progress"))
    await eventually(() => assert.ok(logged("Say hi from the drop."), "the agent was started with the task"))
  })
})
