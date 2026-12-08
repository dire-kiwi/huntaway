// What a task's agent left going, over its composer (HA-405): its background commands and the servers its processes
// listen on, each with what can be done with it. Forward port (HE-81, HE-154) shares a server with the host's tailcat
// (--fake-tailcat's, which shares nothing), then the desktop app forwards it (its bridge, a stand-in) or the banner says
// what to run. No agent runs: the commands are put in the server's database as a run leaves them, and the server is a
// process of the check's own with the task's id in its environment, as what an agent starts has.
import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import { once } from "node:events"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, seedBoard, startServer, withBrowser } from "./harness.mjs"

/** What `--fake-tailcat`'s prints. */
const ADDRESS = "tcFake-share_0001"
const at = "2026-11-01T09:00:00.000Z"
let server, board, commands, site, dev, port

/** `task`'s `columns` in the server's database, which has no RPC for them. */
const write = (task, columns) => {
  const db = new DatabaseSync(join(server.dataDir, "board.db"))
  try {
    db.exec("PRAGMA busy_timeout = 5000")
    for (const [name, value] of Object.entries(columns)) db.prepare(`UPDATE tasks SET ${name} = ? WHERE id = ?`).run(value, task.id)
  } finally {
    db.close()
  }
}

beforeAll(async () => {
  server = startServer("--fake-tailcat")
  board = await seedBoard(server, [{ title: "Run things" }, { title: "Serve the site" }])
  ;[commands, site] = board.tasks
  dev = spawn(process.execPath, ["-e", `const s = require("http").createServer().listen(0, "127.0.0.1", () => console.log(s.address().port))`, "the-site"], {
    detached: true,
    env: { PATH: process.env.PATH, HUNTAWAY_TASK_ID: site.id },
    stdio: ["ignore", "pipe", "inherit"],
  })
  port = Number(String((await once(dev.stdout, "data"))[0]))
  // The host looks for a task's servers while it lists one, and then lists what it finds.
  write(site, { servers: JSON.stringify([{ port, address: "127.0.0.1", pid: dev.pid, pgid: dev.pid, command: "a server", since: at, detached: false }]) })
  await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: site.id })).servers[0]?.detached, true))
})
afterAll(() => {
  server?.stop()
  if (dev && dev.exitCode === null && dev.signalCode === null) dev.kill("SIGKILL")
})

/** The task's thread (a task no agent has worked on opens on its details). */
const openTask = async (ui, task) => {
  await ui.run([`goto /p/${board.project.id}?task=${task.id}`, `wait [title="Collapse into the side panel"]`])
  await ui.page.getByRole("button", { name: /^thread$/i }).click()
}
const banner = (ui) => ui.page.locator("[data-background-banner]")
const row = (ui) => banner(ui).locator(`[data-server-port="${port}"]`)
const forwarded = (ui) => banner(ui).locator(`[data-server-forward="${port}"]`)

test("a task's background commands say what they are and how long they've run, and a stop that fails says why", async () => {
  const tasks = [
    { id: "b1", kind: "shell", description: "The dev server", command: "npm run dev", since: at, waited: false },
    { id: "b2", kind: "shell", description: null, command: "npm test", since: null, waited: true },
    { id: "b3", kind: "subagent", description: "Looks for it", command: null, since: null, waited: false },
  ]
  write(commands, { background_work: JSON.stringify({ run_id: "run-1", idle: true, tasks }), running: 1 })
  await withBrowser(server, {}, async (ui) => {
    await openTask(ui, commands)
    await banner(ui).getByText("The agent has ended its turn: this goes on in the background, and your messages reach it at once.").waitFor()
    const text = async (id) => (await banner(ui).locator(`[data-background-item="${id}"]`).innerText()).replace(/\s+/g, " ")
    assert.match(await text("b1"), /Background: The dev server · running \d+d \d+h/)
    assert.match(await text("b2"), /Waiting on: npm test/)
    assert.doesNotMatch(await text("b2"), /running/)
    // A subagent has the Subagents section.
    assert.equal(await banner(ui).locator('[data-background-item="b3"]').count(), 0)
    await banner(ui).locator('[data-background-item="b1"]').getByRole("button", { name: "Stop" }).click()
    await banner(ui).getByText("Couldn't stop it:").waitFor()
  })
})

test("a task's server opens, and Forward port says what to run in a browser", async () => {
  await withBrowser(server, {}, async (ui) => {
    await openTask(ui, site)
    const text = (await row(ui).innerText()).replace(/\s+/g, " ")
    assert.match(text, new RegExp(`localhost:${port} · outlives its run · .*node`))
    const open = row(ui).getByRole("link", { name: "Open" })
    assert.equal((await open.getAttribute("href")).replace(/\/$/, ""), `http://localhost:${port}`)
    const forward = row(ui).getByRole("button", { name: "Forward port" })
    assert.equal(
      await forward.getAttribute("title"),
      `Share this server with tailcat, so that it's localhost:${port} on this computer too, wherever the board's host is`,
    )
    await forward.click()
    await forwarded(ui).getByText(`tailcat forward ${ADDRESS} ${port}`).waitFor()
    await forwarded(ui).getByText(`then open localhost:${port} there. The address is a key to the server: keep it to yourself.`).waitFor()
    await row(ui).getByText("Shared with tailcat").waitFor()
    await forwarded(ui).getByRole("button", { name: "Copy" }).click()
    await forwarded(ui).getByRole("button", { name: "Copied" }).waitFor()
  })
})

/** The desktop app's bridge: `forwardPort` answers `answer` and keeps what it was asked; its board's server is here if `here`. */
const desktop = ({ answer, here }) => {
  if (window !== window.top) return
  window.asked = []
  const pane = { attach() {}, send() {}, detach() {}, onEvent() {}, onDetached() {} }
  window.huntawayDesktop = {
    forwardPort: async (...args) => {
      window.asked.push(args)
      return answer
    },
    ...(here ? { paneDebugger: pane } : {}),
  }
}

test("the desktop app forwards the port itself and opens it, or says why it can't", async () => {
  const { host_id } = await (await fetch(`${server.url}/api/health`)).json()
  const local = `${server.url}/icon.svg?forwarded`
  await withBrowser(server, {}, async (ui) => {
    await ui.context.addInitScript(desktop, { answer: { url: local }, here: false })
    await openTask(ui, site)
    const [popup] = await Promise.all([ui.context.waitForEvent("page"), row(ui).getByRole("button", { name: "Forward port" }).click()])
    await eventually(() => assert.equal(popup.url(), local))
    await popup.close()
    assert.deepEqual(await ui.page.evaluate(() => window.asked), [[ADDRESS, port, host_id]])
    await forwarded(ui).getByText("Forwarded here with tailcat:").waitFor()
    assert.equal(await forwarded(ui).getByRole("link", { name: local }).getAttribute("href"), local)
  })
  await withBrowser(server, {}, async (ui) => {
    await ui.context.addInitScript(desktop, { answer: { error: "tailcat isn't installed on this computer" }, here: false })
    await openTask(ui, site)
    await row(ui).getByRole("button", { name: "Forward port" }).click()
    await forwarded(ui).getByText("tailcat isn't installed on this computer").waitFor()
    await forwarded(ui).getByText(`tailcat forward ${ADDRESS} ${port}`).waitFor()
  })
})

test("in the desktop app on the task's own host there's nothing to forward, and Stop ends the server", async () => {
  await withBrowser(server, {}, async (ui) => {
    await ui.context.addInitScript(desktop, { answer: {}, here: true })
    await openTask(ui, site)
    await row(ui).getByRole("link", { name: "Open" }).waitFor()
    await eventually(async () => assert.equal(await row(ui).getByRole("button", { name: "Forward port" }).count(), 0))
    const ended = once(dev, "exit")
    await row(ui).getByRole("button", { name: "Stop" }).click()
    await ended
    await banner(ui).waitFor({ state: "detached" })
  })
})
