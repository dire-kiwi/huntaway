import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, makeProfile, startServer, success, withBrowser } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

// Computer use on a host's page (HostDesktop.tsx, HA-273; HE-141): the server has the fake Cua Driver (`--fake-desktop`:
// nothing of this machine's desktop), so Check and the switch are the server's own; installing and removing a driver are
// answered by the test, so nothing is downloaded or removed.

let server, hostId
beforeAll(async () => {
  server = startServer("--fake-claude", "--fake-desktop")
  await makeProfile(server)
  hostId = (await server.rpc("host.info")).host_id
})
afterAll(() => server?.stop())

/** Answers everything that would install or remove a driver, so a check can't by mistake. */
const guard = (r, state) => {
  if (r.tag !== "desktop.install" && r.tag !== "desktop.uninstall") return undefined
  return state ? success(state()) : failure({ _tag: "Unavailable", what: "Cua Driver", reason: "not in a check" })
}

test("agents are let use the desktop, and Check says what the driver may do", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const { calls } = await routeSockets(page, { handle: (r) => guard(r) })
    await ui.run([
      `goto /hosts/${hostId}`,
      "wait css=h2:text-is('Computer use')",
      "wait Cua Driver from HUNTAWAY_CUA_DRIVER",
      "wait fake-cua-driver",
      "click Check",
    ])
    const section = page.locator("section:has(h2:text-is('Computer use'))")
    await section.locator("pre").waitFor()
    assert.ok((await section.locator("pre").textContent()).length > 0)
    assert.equal(calls.filter((c) => c.tag === "desktop.check").length, 1)
    const toggle = page.getByRole("switch", { name: /Let agents on this host use its desktop/ })
    assert.equal((await server.rpc("desktop.status")).enabled, false)
    assert.equal(await toggle.getAttribute("aria-checked"), "false")
    await toggle.click()
    await eventually(async () => assert.equal(await toggle.getAttribute("aria-checked"), "true"))
    assert.equal((await server.rpc("desktop.status")).enabled, true)
    await toggle.click()
    await eventually(async () => assert.equal((await server.rpc("desktop.status")).enabled, false))
    assert.equal(await section.getByRole("link", { name: "Cua Driver" }).getAttribute("href"), "https://github.com/trycua/cua")
  })
})

test("Cua Driver is installed, followed as it downloads, updated and removed", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const base = {
      enabled: false,
      platform: "linux",
      release: { version: "1.2.0", bytes: 40e6 },
      installed: null,
      install: null,
      driver: { state: "stopped", version: null, error: null, started_at: null, last_call_at: null, tools: 0, stderr: "" },
      session: "wayland",
      locked: false,
      in_use_by: null,
    }
    const job = { version: "1.2.0", received: 10e6, total: 40e6, error: null, started_at: new Date().toISOString(), finished_at: null }
    let state = base
    const { calls } = await routeSockets(page, {
      handle: (r) => (r.tag === "desktop.status" ? success(state) : guard(r, () => state)),
    })
    const sent = (tag) => calls.filter((c) => c.tag === tag).length
    await ui.run([`goto /hosts/${hostId}`, "wait Install Cua Driver 1.2.0", "gone Let agents on this host use its desktop"])
    state = { ...base, install: { ...job, phase: "downloading" } }
    await ui.run(["click Install Cua Driver 1.2.0", "wait Downloading Cua Driver 1.2.0… 10.0 MB of 40.0 MB"])
    assert.equal(sent("desktop.install"), 1)
    // While it installs it's read every second.
    state = { ...base, install: { ...job, phase: "failed", error: "the sha256 differs" } }
    await ui.run(["wait Install failed: the sha256 differs"])
    const installed = { path: "/data/cua/1.1.0/cua-driver", source: "installed", version: "1.1.0" }
    state = { ...base, installed, locked: true }
    await ui.run([
      "click Install Cua Driver 1.2.0",
      "wait Cua Driver 1.1.0",
      "wait On a Wayland session, with the screen locked. The driver starts when an agent uses the desktop.",
      "wait Update Cua Driver to 1.2.0",
      "wait On Hyprland, Cua's background input needs its experimental plugin",
    ])
    state = base
    await ui.run([
      "click role=button[name='Remove']",
      "wait Remove Cua Driver 1.1.0 from this host?",
      "click role=dialog >> role=button[name='Remove']",
      "gone role=dialog",
      "wait Install Cua Driver 1.2.0",
    ])
    assert.equal(sent("desktop.uninstall"), 1)
    state = { ...base, release: null, platform: "freebsd" }
    await ui.run([`goto /hosts/${hostId}`, "wait Cua Driver has no release for this host's platform (freebsd)."])
  })
})
