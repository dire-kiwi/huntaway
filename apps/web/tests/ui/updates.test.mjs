import assert from "node:assert/strict"
import { describe, test } from "vite-plus/test"
import { eventually, linkHost, makeProfile, startServer, success, withBoard, withHubAndHost } from "./harness.mjs"
import { fakeAdmin, release as releaseOf, routeSockets, serverStatus } from "./servers.mjs"

const PACKAGE = "https://github.com/dire-kiwi/huntaway/releases/download/v0.2.0/huntaway-0.2.0-linux-x64.pacman"
const phase = (p, error = null, log = "") => ({ phase: p, log, error })
const shellPkg = (sha256 = null) => ({ version: "0.1.0", install: "pacman", path: null, outdated: true, package: { name: "p", url: PACKAGE, size: 1, sha256 } })
const baseRel = {
  exe: "/home/me/.local/share/huntaway/app/0.1.0/huntaway",
  shell: { version: "0.1.0", install: "pacman", path: null, outdated: false, package: null },
  bundled_server: "/opt/Huntaway/resources/huntaway",
}
const release = (over) => releaseOf({ ...baseRel, ...over })
const staged030 = () => {
  const latest = { ...release().latest, version: "0.3.0", url: "https://github.com/dire-kiwi/huntaway/releases/tag/v0.3.0" }
  return release({ running: "0.2.0", staged: "0.3.0", latest, previous: "0.1.0", rollback_to: "0.1.0" })
}
const after020 = () => release({ running: "0.2.0", staged: null, latest: { ...release().latest, newer: false } })
const restartEvents =
  (push, seq = 1_000_000) =>
  (p, error = null) =>
    push({ type: "restart", phase: p, error, seq: ++seq })
const closeBtn = (dialog) => dialog.getByRole("button", { name: "Close", exact: true })
const clickDlg = (dialog, name, exact = false) => dialog.getByRole("button", { name, exact }).click()
const remoteStatus = (boot_id, restart, extra) => serverStatus({ boot_id, running_agents: 0, restart, ...extra })
const updateBtns = (root) => root.locator("button", { hasText: "Update to" }).count()

describe("host updates", () => {
  const ctx = withHubAndHost({ setup: (c) => makeProfile(c.hub) })

  async function mockHosts(page, { local = {}, checkout, linked, mapHosts, remote, onPush }) {
    const calls = { updates: 0, pushed: [] }
    await routeSockets(page, {
      rewrite: (tag, value, via) => {
        if (via !== "rpc") return value
        if (tag === "host.info") return { ...value, ...local }
        if (tag === "hub.hosts.watch") return mapHosts ? value.map(mapHosts) : value.map((h) => (h.id === ctx.hostId ? { ...h, ...linked() } : h))
        return value
      },
      handle: (r, via) => {
        if (r.tag === "hub.hosts.pushUpdate") {
          calls.updates++
          calls.pushed.push(r.payload.id)
          onPush?.(r.payload)
          return success({ ok: true })
        }
        if (r.tag !== "admin.status") return undefined
        if (via === "relay") {
          const out = remote(calls)
          return out?._tag ? out : success(out)
        }
        return checkout === undefined ? undefined : success(serverStatus({ source_dir: "/src", running_commit: local.commit ?? null, ...checkout }))
      },
    })
    return calls
  }

  test("a host's Update ends when it restarts, and offers the hub's checkout", async () => {
    const [running, checkout, remote] = ["c", "b", "a"].map((c) => c.repeat(40))
    await ctx.open(async (ui) => {
      let polls = 0
      const calls = await mockHosts(ui.page, {
        local: { commit: running },
        checkout: { source_commit: checkout },
        linked: () => ({ commit: remote, updates_from: "checkout" }),
        remote: ({ updates }) => {
          if (updates) polls++
          return remoteStatus(polls > 2 ? "b2" : "b1", updates && polls <= 2 ? phase("building_server") : null, { source_dir: "/src", running_commit: remote })
        },
      })
      await ui.run(["goto /settings/hosts", "click Update to bbbbbbb", "wait building server", "wait Update to bbbbbbb", "gone building server"])
      assert.equal(calls.updates, 1)
    })
  })

  test("a release host is offered the hub's version; a newer one, and a checkout host without a commit, aren't", async () => {
    const own = (await ctx.hub.rpc("host.info")).version
    await ctx.open(async (ui) => {
      const { page } = ui
      let [linked, boot] = [{ version: "0.0.9", commit: null, updates_from: "releases" }, "b1"]
      const calls = await mockHosts(page, {
        checkout: {},
        linked: () => linked,
        remote: ({ updates }) => remoteStatus(boot, updates ? phase("downloading") : null),
      })
      await ui.run(["goto /settings/hosts", `wait Update to v${own}`])
      assert.match(await page.locator("button", { hasText: `Update to v${own}` }).getAttribute("title"), /downloads this release/)
      await ui.run([`click Update to v${own}`, "wait downloading"])
      assert.equal(calls.updates, 1)
      ;[linked, boot] = [{ ...linked, version: own }, "b2"]
      await ui.run(["gone downloading"])
      for (const [next, pat] of [
        [linked, own],
        [{ version: "99.0.0", commit: null, updates_from: "releases" }, "99\\.0\\.0"],
        [{ version: "0.0.9", commit: null, updates_from: "checkout" }, "0\\.0\\.9"],
      ]) {
        linked = next
        await page.reload()
        await ui.run([`wait [data-host="${ctx.hostId}"] >> text=/^v${pat}/`])
        assert.equal(await updateBtns(page), 0)
      }
    })
  })

  test("a release host's Update ends when it comes back on the hub's version, its status unread before", async () => {
    const own = (await ctx.hub.rpc("host.info")).version
    const row = `[data-host="${ctx.hostId}"]`
    await ctx.open(async (ui) => {
      let linked = { version: "0.0.9", commit: null, updates_from: "releases" }
      const calls = await mockHosts(ui.page, {
        linked: () => linked,
        remote: ({ updates }) => (updates ? remoteStatus("b2", phase("downloading")) : { _tag: "Failure", cause: [{ _tag: "Die", defect: "gone" }] }),
      })
      await ui.run(["goto /settings/hosts", `click Update to v${own}`, `wait ${row} >> text=downloading`])
      assert.equal(calls.updates, 1)
      linked = { ...linked, version: own }
      await ctx.hub.rpc("hub.hosts.update", { id: ctx.hostId, name: "back" })
      await ui.run([`wait ${row} >> text=/^v${own.replaceAll(".", "\\.")}/`, `gone ${row} >> text=downloading`])
      assert.equal(await updateBtns(ui.page.locator(row)), 0)
    })
  })

  test("a host that needs an update is sent it, and is done once it's back on the hub's commit", async () => {
    const [running, remote] = ["c", "a"].map((c) => c.repeat(40))
    const row = `[data-host="${ctx.hostId}"]`
    await ctx.open(async (ui) => {
      let linked = { commit: remote, updates_from: "checkout", status: "needs_update", connected: false, protocol: 9999 }
      const calls = await mockHosts(ui.page, {
        local: { commit: running },
        checkout: { source_dir: null },
        linked: () => linked,
        remote: () => remoteStatus("b1", phase("building_server")),
      })
      await ui.run(["goto /settings/hosts", `wait ${row} >> text=Needs an update`, `click ${row} >> text=Update to ccccccc`])
      await eventually(() => assert.equal(calls.updates, 1), 3000)
      await ui.run([`wait ${row} >> text=starting`])
      linked = { commit: running, updates_from: "checkout" }
      await ctx.hub.rpc("hub.hosts.update", { id: ctx.hostId, name: "back again" })
      await ui.run([`wait ${row} >> text=/ccccccc/`, `gone ${row} >> text=starting`, `gone ${row} >> text=building server`])
      assert.equal(await updateBtns(ui.page.locator(row)), 0)
    })
  })

  test("Update on one host updates every host that differs", async () => {
    const [running, remote] = ["c", "a"].map((c) => c.repeat(40))
    const [third, fourth] = [startServer(), startServer()]
    try {
      const [differs, same] = await Promise.all([linkHost(ctx.hub, third), linkHost(ctx.hub, fourth)])
      const [row, diffRow] = [`[data-host="${ctx.hostId}"]`, `[data-host="${differs}"]`]
      await ctx.open(async (ui) => {
        let [boot, building] = ["b1", false]
        const { pushed } = await mockHosts(ui.page, {
          local: { commit: running },
          checkout: { source_dir: null },
          onPush: () => (building = true),
          mapHosts: (h) =>
            h.id === ctx.hostId || h.id === differs
              ? { ...h, commit: remote, updates_from: "checkout" }
              : h.id === same
                ? { ...h, commit: running, updates_from: "checkout" }
                : h,
          remote: () => remoteStatus(boot, building ? phase("building_server") : null, { source_dir: "/src", running_commit: remote }),
        })
        await ui.run(["goto /settings/hosts", `wait ${row} >> text=Update to ccccccc · all 2 hosts`])
        assert.equal(await updateBtns(ui.page.locator(`[data-host="${same}"]`)), 0)
        await ui.run([`click ${row} >> text=Update to ccccccc`, `wait ${row} >> text=building server`, `wait ${diffRow} >> text=building server`])
        assert.deepEqual([new Set(pushed), pushed.length], [new Set([ctx.hostId, differs]), 2])
        ;[boot, building] = ["b2", false]
        await ui.run([`wait ${row} >> text=Update to ccccccc · all 2 hosts`, `wait ${diffRow} >> text=Update to ccccccc`])
        await ui.run([`click ${row} >> text=Configure`, "click Update to ccccccc · all 2 hosts", "wait building server"])
        await eventually(() => assert.equal(pushed.length, 4))
        ;[boot, building] = ["b3", false]
        await ui.run(["click Update to ccccccc · all 2 hosts", "wait building server"])
        await eventually(() => assert.deepEqual([pushed.filter((p) => p === ctx.hostId).length, pushed.filter((p) => p === differs).length], [3, 3]))
        assert.equal(await ui.page.locator(`[data-host="${same}"]`, { hasText: "building server" }).count(), 0)
      })
    } finally {
      third.stop()
      fourth.stop()
    }
  })
})

describe("release updates", () => {
  const ctx = withBoard({ seed: "none", setup: (c) => makeProfile(c.server) })

  test("a staged release is offered in the sidebar, and Update restarts onto it", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      let restarted = false
      const { calls, push } = await fakeAdmin(page, "rpc", () =>
        restarted ? { boot_id: "after-update", running_agents: 2, release: after020() } : { running_agents: 2, release: release({ shell: shellPkg() }) },
      )
      const restart = restartEvents(push)
      await ui.run(["goto /", "click v0.2.0 · Update", "wait Update Huntaway", "wait Release notes", "wait 2 agents are running"])
      await ui.run(["wait The desktop app itself has an update too"])
      const dialog = page.getByRole("dialog")
      assert.equal(await dialog.locator(".prose-chat strong").textContent(), "Faster")
      assert.equal(await dialog.getByRole("link", { name: "On GitHub" }).getAttribute("href"), "https://github.com/dire-kiwi/huntaway/releases/tag/v0.2.0")
      assert.match(await dialog.textContent(), /v0\.1\.0→v0\.2\.0/)
      await page.evaluate(() => (window.__beforeUpdate = true))
      await clickDlg(dialog, "Update & restart")
      await ui.run(["wait Starting…"])
      assert.deepEqual(calls.update, [{ version: "0.2.0" }])
      restart("installing")
      await ui.run(["wait Installing v0.2.0…"])
      restarted = true
      restart("restarting")
      await page.waitForFunction(() => !window.__beforeUpdate, null, { timeout: 10_000 })
      await ui.run(["wait Settings", "gone v0.2.0 · Update"])
    })
  })

  test("downloads and checks show in Settings → Server, not in the sidebar", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      let r = release({ staged: null, download: { version: "0.2.0", phase: "downloading", bytes: 12e6, total: 40e6, error: null } })
      const { calls } = await fakeAdmin(page, "rpc", () => ({ release: r }))
      await ui.run(["goto /settings/server", "wait Downloading v0.2.0 in the background: 12.0 MB of 40.0 MB"])
      await ui.run(["wait /home/me/.local/share/huntaway/app/0.1.0/huntaway", "wait Started by the desktop app v0.1.0 (pacman package)"])
      await ui.run(["gone No source checkout found", "gone v0.2.0 · Update"])
      r = release({
        staged: null,
        error: "GitHub's rate limit for this address ran out",
        rate_limit_reset: new Date(Date.now() + 1800_000).toISOString(),
        download: { version: "0.2.0", phase: "failed", bytes: 0, total: null, error: "sha256 mismatch" },
      })
      await ui.run(["click Check now", "wait Downloading v0.2.0 failed: sha256 mismatch. It's tried again on the next check.", "wait rate limit resets at"])
      assert.deepEqual([calls.check, await page.getByText("v0.2.0 · Update").count()], [1, 0])
      const toggle = page.getByRole("switch", { name: "Include prereleases" })
      assert.equal(await toggle.getAttribute("aria-checked"), "false")
      r = { ...r, prereleases: true }
      await toggle.click()
      await page.waitForFunction(() => document.querySelector("[role=switch][aria-checked=true]"))
      assert.deepEqual(calls.settings, [{ release_prereleases: true }])
    })
  })

  test("Roll back asks first, and the app's own update shows its command", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const r = release({
        running: "0.2.0",
        staged: null,
        latest: { ...release().latest, newer: false },
        previous: "0.1.1",
        rollback_to: "0.1.1",
        shell: shellPkg(),
      })
      const { calls } = await fakeAdmin(page, "rpc", () => ({ release: r }))
      await ui.run(["goto /settings/server", "wait The desktop app has an update", `wait sudo pacman -U ${PACKAGE}`, "click Copy the command", "wait Copied"])
      assert.equal(await page.getByRole("button", { name: "Install" }).count(), 0)
      await ui.run(["click Roll back to v0.1.1", "wait Roll back Huntaway", "wait v0.2.0 may have migrated the database"])
      const dialog = page.getByRole("dialog")
      await closeBtn(dialog).last().click()
      await ui.run(["gone Roll back Huntaway"])
      assert.equal(calls.rollback, 0)
      await ui.run(["click Roll back to v0.1.1", "wait Roll back Huntaway"])
      await clickDlg(dialog, "Roll back to v0.1.1")
      await ui.run(["wait Starting…"])
      assert.equal(calls.rollback, 1)
    })
  })

  test("the desktop app's own Install shows its progress and its failure", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await page.addInitScript(() => {
        window.__updates = []
        window.huntawayDesktop = {
          setBadgeCount() {},
          focus() {},
          shellUpdateKind: () => localStorage.getItem("test.shellKind") ?? "pacman",
          updateShell: (onProgress) =>
            new Promise((_r, reject) => {
              window.__updates.push(1)
              window.__progress = onProgress
              window.__fail = (m) => reject(new Error(m))
            }),
        }
      })
      await fakeAdmin(page, "rpc", () => ({ release: release({ shell: shellPkg("ab") }) }))
      await ui.run(["goto /settings/server", "wait The desktop app has an update", "wait which the app can install itself", "wait Or install its package with"])
      const install = page.getByRole("button", { name: "Install", exact: true })
      await install.click()
      await ui.run(["wait Looking up the latest release…"])
      assert.ok(await install.isDisabled())
      await page.evaluate(() => window.__progress({ phase: "downloading", version: "0.2.0", bytes: 50e6, total: 100e6 }))
      await ui.run(["wait Downloading v0.2.0: 50.0 MB of 100.0 MB"])
      await page.evaluate(() => window.__progress({ phase: "installing", version: "0.2.0" }))
      await ui.run(["wait Installing v0.2.0: enter your password"])
      await page.evaluate(() => window.__fail("The password prompt was cancelled, so nothing was installed. Install it with the sudo pacman command instead."))
      await ui.run(["wait The password prompt was cancelled", "gone Installing v0.2.0", `wait sudo pacman -U ${PACKAGE}`])
      assert.deepEqual([await install.isEnabled(), await page.evaluate(() => window.__updates)], [true, [1]])
      await page.evaluate(() => localStorage.setItem("test.shellKind", "appimage"))
      await ui.run(["goto /settings/server", "wait The desktop app has an update"])
      assert.equal(await page.getByRole("button", { name: /^(Install|Update app)$/ }).count(), 0)
    })
  })

  test("an earlier failed restart doesn't stand in for Update's or Roll back's confirm", async () => {
    await ctx.open(async (ui) => {
      const { calls, push } = await fakeAdmin(ui.page, "rpc", () => ({
        release: staged030(),
        restart: phase("failed", "the old failure", "Downloading 0.3.0"),
      }))
      const [restart, dialog] = [restartEvents(push), ui.page.getByRole("dialog")]
      await ui.run(["goto /settings/server", "click Update to v0.3.0", "wait Release notes", "gone the old failure", "gone Restart failed"])
      await clickDlg(dialog, "Update & restart")
      await ui.run(["wait Starting…"])
      restart("failed", "sha256 mismatch")
      await ui.run(["wait Restart failed", "wait sha256 mismatch", "wait The server is still running v0.2.0."])
      await closeBtn(dialog).last().click()
      await ui.run(["gone Update Huntaway", "click Roll back to v0.1.0", "wait Roll back Huntaway", "wait v0.2.0 may have migrated the database"])
      await ui.run(["gone sha256 mismatch", "gone Try again"])
      await clickDlg(dialog, "Roll back to v0.1.0")
      await ui.run(["wait Starting…"])
      assert.deepEqual([calls.update, calls.rollback], [[{ version: "0.3.0" }], 1])
    })
  })

  test("a restart the dialog is showing still shows its failure, and doesn't skip Roll back's confirm", async () => {
    await ctx.open(async (ui) => {
      const { calls, push } = await fakeAdmin(ui.page, "rpc", () => ({ release: staged030(), restart: phase("installing", null, "Downloading 0.3.0") }))
      const [restart, dialog] = [restartEvents(push), ui.page.getByRole("dialog")]
      await ui.run(["goto /settings/server", "click Update to v0.3.0", "wait Installing v0.3.0…"])
      restart("failed", "sha256 mismatch")
      await ui.run(["wait Restart failed", "wait sha256 mismatch", "wait The server is still running v0.2.0.", "gone Release notes"])
      await clickDlg(dialog, "Update & restart…")
      await ui.run(["wait Release notes", "gone sha256 mismatch"])
      await closeBtn(dialog).last().click()
      await ui.run(["click Roll back to v0.1.0", "wait v0.2.0 may have migrated the database"])
      restart("starting")
      await ui.run(["wait Starting…", "gone v0.2.0 may have migrated the database"])
      restart("failed", "exec failed: Permission denied")
      await ui.run(["wait exec failed: Permission denied", "gone Try again"])
      await clickDlg(dialog, "Roll back to v0.1.0…")
      await ui.run(["wait v0.2.0 may have migrated the database", "gone exec failed"])
      assert.equal(calls.rollback, 0)
      await clickDlg(dialog, "Roll back to v0.1.0", true)
      await ui.run(["wait Starting…"])
      assert.deepEqual([calls.update, calls.rollback], [[], 1])
    })
  })

  test("a restart shows its steps, says not to reload, and reloads for a server back after 2 minutes", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await page.clock.install()
      let restarted = false
      const { push } = await fakeAdmin(page, "rpc", () => (restarted ? { boot_id: "after-update", release: after020() } : { release: release() }))
      let seq = 2_000_000
      const restart = (p) => push({ type: "restart", phase: p, error: null, seq: ++seq })
      const dialog = page.getByRole("dialog")
      await ui.run(["goto /settings/server", "click Update to v0.2.0", "wait Release notes"])
      await page.evaluate(() => (window.__beforeUpdate = true))
      await clickDlg(dialog, "Update & restart")
      restart("downloading")
      push({ type: "release_download", download: { version: "0.2.0", phase: "downloading", bytes: 12e6, total: 40e6, error: null }, seq: ++seq })
      await ui.run(["wait Downloading v0.2.0…", "wait 12.0 MB of 40.0 MB"])
      assert.equal(await dialog.getByRole("progressbar").getAttribute("aria-valuenow"), "6")
      restart("installing")
      await ui.run(["wait Installing v0.2.0…", "gone 12.0 MB of 40.0 MB"])
      restart("restarting")
      await ui.run(["wait Stopping the server…", "wait don't reload or close this window"])
      assert.equal(await closeBtn(dialog).count(), 1)
      await page.clock.fastForward("02:05")
      await ui.run(["wait didn't come back within 2 minutes", "wait This dialog keeps waiting"])
      assert.equal(await closeBtn(dialog).count(), 2)
      restarted = true
      await page.clock.fastForward("00:03")
      await page.waitForFunction(() => !window.__beforeUpdate, null, { timeout: 10_000 })
    })
  })
})
