import assert from "node:assert/strict"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { describe, test } from "vite-plus/test"
import { eventually, makeProfile, makeProject, makeTask, routeRpc, seedBoard, success, withBoard, withHubAndHost } from "./harness.mjs"
import { fakeAdmin, release } from "./servers.mjs"

const hostRow = (id) => `[data-host="${id}"]`
const found = (o) => ({ host_id: null, version: null, protocol: 1, capabilities: null, via: "lan", linked: false, ...o })
const addByUrl = (url, token) => [
  "click Add host",
  "click By URL and token",
  "click css=input[placeholder='http://buildbox:7879']",
  "press Control+a",
  `type ${url}`,
  "click css=input[type=password]",
  `type ${token}`,
  "click role=button[name='Add host'] >> nth=-1",
]
const remoteRow = "css=aside >> role=button[name=/^REM Remote/]"

describe("linking and board across hosts", () => {
  const ctx = withHubAndHost({
    link: false,
    setup: async (c) => {
      c.hubBoard = await seedBoard(c.hub, [{ title: "A task on the hub", status: "todo" }])
      const remote = await makeProject(c.host, await makeProfile(c.host), "Remote", "REM")
      c.remoteTask = await makeTask(c.host, remote, { title: "A task on the linked host", status: "todo" })
    },
  })

  test("the Hosts page lists this host and offers to link one, by URL and token or from elsewhere", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const own = await ctx.hub.rpc("host.info")
      await ui.run(["goto /settings", `wait ${hostRow(own.host_id)}`, "wait this host", `wait v${own.version}`, "wait No other hosts found"])
      assert.equal(await page.locator("[data-host]").count(), 1)
      await ui.run([...addByUrl(ctx.host.url, "not-the-token"), "wait css=[data-modal] .text-red-400"])
      assert.match(await page.locator("[data-modal] .text-red-400").innerText(), /^token: .* refused the token$/)
      await ui.run(["press Escape", "gone By URL and token"])
      assert.equal((await ctx.hub.rpc("hub.hosts.list")).length, 1)
      await ui.run(["click Connect from elsewhere", "wait A host that can't be reached directly"])
      const re = new RegExp(new URL(ctx.hub.url).host.replace(".", "\\."))
      await eventually(async () => assert.match(await page.locator("[data-modal] input").first().inputValue(), re))
    })
  })

  test("a host linked in Settings shows its projects and tasks on the board; its task opens and moves; it stays while away; forgetting it takes it off", async () => {
    const linked = await ctx.host.rpc("host.info")
    const row = hostRow(linked.host_id)
    const hostTask = () => ctx.host.rpc("tasks.get", { id: ctx.remoteTask.id })
    await ctx.open(async (ui) => {
      await ui.run(["goto /settings/hosts", ...addByUrl(ctx.host.url, ctx.host.token), "gone By URL and token"])
      await ui.run([`wait ${row} >> text=linked by URL`, `wait ${row} >> [title=Connected]`, `wait ${remoteRow}`])
      await ui.run([`click ${row} >> role=button[name=Rename]`, "press Control+a", "type Build box", "press Enter", "wait css=aside >> text=Build box"])
      await eventually(async () => assert.equal((await ctx.hub.rpc("hub.hosts.list")).find((h) => h.id === linked.host_id)?.name, "Build box"))
      await ui.run(["goto /profile/Default", "wait A task on the hub", "wait A task on the linked host", "click A task on the linked host", "wait REM-1"])
      await ui.run(["click role=button[name='Needs attention']", "wait css=section:has(span:text-is('Needs attention')) >> text=A task on the linked host"])
      await eventually(async () => assert.equal((await hostTask()).status, "needs_attention"))
      await ctx.host.rpc("tasks.update", { id: ctx.remoteTask.id, patch: { title: "Renamed on the host" } })
      await ui.run(["wait css=[data-task] >> text=Renamed on the host"])
      ctx.host.kill()
      await ui.run(["wait css=aside >> text=/Build box · offline/", "wait css=[data-task] >> text=Renamed on the host"])
      ctx.host.restart()
      await eventually(async () => assert.ok((await ctx.hub.rpc("hub.hosts.list")).find((h) => h.id === linked.host_id)?.connected), 45000)
      await eventually(() => ui.run(["gone css=aside >> text=/Build box · offline/"]), 20000)
      await ctx.host.rpc("tasks.update", { id: ctx.remoteTask.id, patch: { title: "Back again" } })
      await ui.run(["wait css=[data-task] >> text=Back again", "goto /settings/hosts", "click role=button[name='Remove Build box']"])
      await ui.run(["click Remove from board", `gone ${row}`, `gone ${remoteRow}`, "goto /profile/Default", "wait A task on the hub", "gone Back again"])
      assert.equal((await hostTask()).title, "Back again")
      assert.equal((await ctx.hub.rpc("tasks.get", { id: ctx.hubBoard.tasks[0].id })).title, "A task on the hub")
    })
  })
})

describe("host page", () => {
  const ctx = withHubAndHost({
    hubArgs: ["--fake-claude"],
    setup: async (c) => {
      await makeProfile(c.hub)
      c.hubId = (await c.hub.rpc("host.info")).host_id
    },
  })

  test("a config's login is copied to the linked host, into a config made there", async () => {
    const [from, to] = [join(ctx.hub.dataDir, "claude-work"), join(ctx.host.dataDir, "claude-work")]
    mkdirSync(from, { recursive: true })
    writeFileSync(join(from, ".credentials.json"), '{"token":"t"}')
    writeFileSync(join(from, "settings.json"), "{}")
    await ctx.hub.rpc("configs.create", { config: { name: "work", config_dir: from } })
    await ctx.open({ timeout: 20000 }, async (ui) => {
      await ui.run([`goto /hosts/${ctx.hubId}`, "wait Agent configs on this host", "click Copy login", 'wait Copy "work" login from', `wait ${from}`])
      const dir = ui.page.locator("[data-modal] input").last()
      assert.equal(await dir.inputValue(), from)
      await dir.fill(to)
      await ui.page.locator("[data-modal]").getByRole("button", { name: "Copy login" }).click()
      await ui.run(["wait Copied .credentials.json, settings.json."])
    })
    assert.equal((await ctx.host.rpc("configs.list")).find((c) => c.name === "work")?.config_dir, to)
    assert.equal(readFileSync(join(to, ".credentials.json"), "utf8"), '{"token":"t"}')
  })

  test("the linked host's page switches its settings sync off and on again, and Remove takes it off the board", async () => {
    await ctx.open(async (ui) => {
      await ui.run([`goto /hosts/${ctx.hostId}`, "wait Settings sync", "wait A setting changed here goes to the other hosts"])
      await ui.run(["click Sync this host's settings", "wait Off: this host keeps its own settings"])
      assert.equal((await ctx.host.rpc("host.settings")).settings_sync, false)
      await ui.run(["click Sync this host's settings", "wait A setting changed here goes to the other hosts"])
      assert.equal((await ctx.host.rpc("host.settings")).settings_sync, true)
      await ui.run(["click role=button[name='Remove from board']", "wait Its projects, threads and agents stay on that host"])
      await ui.run(["click role=button[name='Remove from board'] >> nth=-1", `gone ${hostRow(ctx.hostId)}`, `wait ${hostRow(ctx.hubId)}`])
      assert.equal(new URL(ui.page.url()).pathname, "/settings/hosts")
    })
    assert.equal(
      (await ctx.hub.rpc("hub.hosts.list")).some((h) => h.id === ctx.hostId),
      false,
    )
  })
})

describe("nearby hosts", () => {
  const ctx = withBoard({ seed: "none" })

  test("a nearby host's Link opens Add host by URL with its URL filled in; linked ones aren't listed", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      let answer = {
        tailscale: true,
        hosts: [
          found({ host_id: "a", name: "buildbox", url: "http://192.168.1.20:7879", version: "0.9.0" }),
          found({ host_id: "b", name: "already-linked", url: "http://192.168.1.21:7879", linked: true }),
          found({ name: "old-laptop", url: "http://100.64.0.7:7879", via: "tailscale", protocol: null }),
          found({ host_id: "c", name: "office-nas", url: "http://100.64.0.9:7879", via: "mesh", through: "buildbox" }),
        ],
      }
      await routeRpc(page, (r) => (r.tag === "hub.hosts.discover" ? success(answer) : undefined))
      await ui.run(["goto /settings/hosts", "wait Nearby hosts", "wait buildbox", "wait old-laptop"])
      await ui.run(["wait Tailscale · http://100.64.0.7:7879", "wait Linked from buildbox · http://100.64.0.9:7879"])
      assert.equal(await page.getByText("already-linked").count(), 0)
      await ui.run(["click text=old-laptop >> xpath=../.. >> role=button[name='Link']", "wait By URL and token"])
      assert.equal(await page.inputValue("input[placeholder='http://buildbox:7879']"), "http://100.64.0.7:7879")
      assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("type")), "password")
      await ui.run(["click Cancel", "gone By URL and token", "click role=button[name='Add host']", "wait SSH target", "click By URL and token"])
      assert.equal(await page.inputValue("input[placeholder='http://buildbox:7879']"), "http://")
      await ui.run(["click Cancel", "gone By URL and token"])
      answer = { tailscale: false, hosts: [] }
      await ui.run(["click Search again", "wait No other hosts found on this network, or linked", "gone buildbox"])
    })
  })
})

describe("linked host releases", () => {
  const ctx = withHubAndHost({ setup: (c) => makeProfile(c.hub) })
  const linkedAs = (over) => (tag, value, via) =>
    via === "rpc" && tag === "hub.hosts.watch" ? value.map((h) => (h.id === ctx.hostId ? { ...h, ...over() } : h)) : value

  test("a linked host's page offers its staged release, and follows the Update", async () => {
    await ctx.open(async (ui) => {
      let s = { release: release() }
      const { calls } = await fakeAdmin(ui.page, "relay", () => s)
      await ui.run([`goto /hosts/${ctx.hostId}`, "wait Running v0.1.0", "wait /srv/huntaway/app/0.1.0/huntaway"])
      await ui.run(["wait Latest release on dire-kiwi/huntaway", "wait v0.2.0 is downloaded and checked", "gone Not running from a source checkout"])
      await ui.run(["click Update to v0.2.0", "wait Update Huntaway", "wait Release notes", "wait this page follows it until it's back"])
      await ui.run(["wait 1 agent is running"])
      const dialog = ui.page.getByRole("dialog")
      assert.match(await dialog.textContent(), /v0\.1\.0→v0\.2\.0/)
      await dialog.getByRole("button", { name: "Update & restart" }).click()
      await ui.run(["gone Update Huntaway"])
      assert.deepEqual(calls.update, [{ version: "0.2.0" }])
      s = { release: release(), restart: { phase: "installing", log: "Unpacking it", error: null } }
      await ui.run(["wait Installing the release…"])
      const latest = { ...release().latest, newer: false }
      s = { boot_id: "b2", release: release({ running: "0.2.0", staged: null, latest, previous: "0.1.0", rollback_to: "0.1.0" }) }
      await ui.run(["gone Installing the release…", "wait Running v0.2.0", "wait which this server runs", "gone Update to v0.2.0"])
    })
  })

  test("a linked host's release checks, download and Roll back go through the hub", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await page.addInitScript(() => {
        window.huntawayDesktop = {
          setBadgeCount() {},
          focus() {},
          shellUpdateKind: () => "pacman",
          updateShell: () => Promise.reject(new Error("not this app")),
        }
      })
      const pkg = { name: "p", url: "https://example.invalid/huntaway-0.3.0-linux-x64.pacman", size: 1, sha256: "ab" }
      const latest = { ...release().latest, version: "0.3.0", url: "https://github.com/dire-kiwi/huntaway/releases/tag/v0.3.0" }
      let r = release({
        running: "0.2.0",
        staged: null,
        latest,
        previous: "0.1.0",
        rollback_to: "0.1.0",
        shell: { version: "0.2.0", install: "pacman", path: null, outdated: true, package: pkg },
        download: { version: "0.3.0", phase: "downloading", bytes: 10e6, total: 40e6, error: null },
      })
      const { calls } = await fakeAdmin(page, "relay", () => ({ release: r }), {
        rewrite: linkedAs(() => ({ version: "0.2.0", commit: null, updates_from: "releases" })),
      })
      await ui.run([`goto /hosts/${ctx.hostId}`, "wait Downloading v0.3.0 in the background: 10.0 MB of 40.0 MB"])
      await ui.run(["wait The desktop app on this host has an update", "wait that host's app installs from its own Settings → Server"])
      await ui.run([`wait sudo pacman -U ${pkg.url}`])
      assert.equal(await page.getByRole("button", { name: /^(Install|Update app)$/ }).count(), 0)
      assert.equal(await page.getByText(/^Update to [0-9a-f]{7}$/).count(), 0)
      r = { ...r, download: null, staged: "0.3.0" }
      await ui.run(["click Check now", "wait Update to v0.3.0", "gone Downloading v0.3.0"])
      assert.equal(calls.check, 1)
      r = { ...r, prereleases: true }
      await page.getByRole("switch", { name: "Include prereleases" }).click()
      await page.waitForFunction(() => document.querySelector("[role=switch][aria-checked=true]"))
      assert.deepEqual(calls.settings, [{ release_prereleases: true }])
      await ui.run(["click Roll back to v0.1.0", "wait Roll back Huntaway", "wait v0.2.0 may have migrated the database"])
      await ui.run(["wait This page follows it until it's back"])
      await page.getByRole("dialog").getByRole("button", { name: "Roll back to v0.1.0" }).click()
      await ui.run(["gone Roll back Huntaway"])
      assert.equal(calls.rollback, 1)
    })
  })

  test("linked hosts without release updates show a rebuild or a restart", async () => {
    const remote = "a".repeat(40)
    await ctx.open(async (ui) => {
      let s = { source_dir: "/src", source_branch: "master", running_commit: remote }
      await fakeAdmin(ui.page, "relay", () => s, { rewrite: linkedAs(() => ({ commit: remote })) })
      await ui.run([`goto /hosts/${ctx.hostId}`, "wait Running v0.1.0 at aaaaaaa", "wait Builds from /src", "wait Rebuild & restart"])
      await ui.run(["gone Check now", "gone Latest release"])
      assert.equal(await ui.page.getByText(/^Update to [0-9a-f]{7}$/).count(), 1)
      s = {}
      await ui.run([`goto /hosts/${ctx.hostId}`, "wait Not running from a source checkout, so it can restart but not rebuild."])
      await ui.run(["gone Check now", "gone Update to v"])
    })
  })
})
