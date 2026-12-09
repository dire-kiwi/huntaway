import assert from "node:assert/strict"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, gate, goWithin, makeProfile, pick, startServer, success, withBrowser } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

// A host's page with another host linked (docs/plan/09-frontend.md, Step 1 as done for settings/): copying an agent
// config's login to the linked host (`hub.hosts.copyConfig` over the config archives), switching settings sync on there,
// and taking it off the board. Two test servers on the fake agent, so their configs show; nothing is faked.

let hub, host, hubId, hostId
beforeAll(async () => {
  hub = startServer("--fake-claude")
  host = startServer("--fake-claude")
  await makeProfile(hub)
  hubId = (await hub.rpc("host.info")).host_id
  hostId = (await host.rpc("host.info")).host_id
  await hub.rpc("hub.hosts.add", { url: host.url, token: host.token })
  await eventually(async () => assert.ok((await hub.rpc("hub.hosts.list")).find((h) => h.id === hostId)?.connected), 20000)
})
afterAll(() => {
  hub?.stop()
  host?.stop()
})

test("a config's login is copied to the linked host, into a config made there", async () => {
  const from = join(hub.dataDir, "claude-work")
  const to = join(host.dataDir, "claude-work")
  mkdirSync(from, { recursive: true })
  writeFileSync(join(from, ".credentials.json"), '{"token":"t"}')
  writeFileSync(join(from, "settings.json"), "{}")
  await hub.rpc("configs.create", { config: { name: "work", config_dir: from } })
  // The dialog's folder field comes once the page has the linked host (over the hub's relay), slower on CI's runner.
  await withBrowser(hub, { timeout: 20000 }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /hosts/${hubId}`, "wait Agent configs on this host", "click Copy login", 'wait Copy "work" login from', `wait ${from}`])
    const dir = page.locator("[data-modal] input").last()
    assert.equal(await dir.inputValue(), from)
    await dir.fill(to)
    await page.locator("[data-modal]").getByRole("button", { name: "Copy login" }).click()
    await ui.run(["wait Copied .credentials.json, settings.json."])
  })
  const made = (await host.rpc("configs.list")).find((c) => c.name === "work")
  assert.equal(made?.config_dir, to)
  assert.equal(readFileSync(join(to, ".credentials.json"), "utf8"), '{"token":"t"}')
})

/** Where server `s` sends its telemetry, and as whom. */
const saved = async (s) => {
  const t = await s.rpc("admin.telemetry")
  return { url: t.url, user: t.user }
}

// HE-141: what is typed on one host's page stays there. The two pages are one view after another with nothing between
// them, and a save the first had under way answers while the second is open.
test("a host's page shows and saves its own telemetry and tools, whatever was typed on the other host's", async () => {
  // Nothing listens on either: no telemetry goes anywhere.
  const [hubUrl, hostUrl] = ["http://127.0.0.1:9", "http://127.0.0.1:1"]
  await hub.rpc("admin.updateTelemetry", { patch: { url: hubUrl, user: "hub_user" } })
  await host.rpc("admin.updateTelemetry", { patch: { url: hostUrl, user: "host_user" } })
  const saves = gate()
  await withBrowser(hub, { timeout: 20000 }, async (ui) => {
    const { page } = ui
    const { calls } = await routeSockets(page, {
      handle: (r, via) => (r.tag === "admin.updateTelemetry" && via === "rpc" ? saves.hold() : undefined),
    })
    const telemetry = page.locator('section:has(h2:text-is("Telemetry"))')
    const url = page.getByPlaceholder("http://192.168.1.10:8123")
    const user = page.getByPlaceholder("huntaway_host")
    const password = telemetry.locator("input[type=password]")
    const tool = page.getByPlaceholder("Name, e.g. git")
    const shows = (at, name) =>
      eventually(async () => {
        assert.equal(await url.inputValue(), at)
        assert.equal(await user.inputValue(), name)
        assert.equal(await password.inputValue(), "")
        assert.equal(await tool.count(), 0)
      }, 20000)

    await ui.run([`goto /hosts/${hubId}`, "wait Telemetry"])
    await shows(hubUrl, "hub_user")
    await user.fill("typed_on_hub")
    await password.fill("hub-secret")
    await ui.run(["click Add tool"])
    await tool.fill("hubtool")
    await telemetry.getByRole("button", { name: "Save" }).click()
    await eventually(() => assert.equal(saves.held(), 1))

    await goWithin(page, `/hosts/${hostId}`)
    await shows(hostUrl, "host_user")
    await password.fill("host-secret")
    // The hub's save answers now: it goes through to the hub, and nothing of it shows here.
    saves.release(undefined)
    await eventually(async () => assert.equal((await hub.rpc("admin.telemetry")).user, "typed_on_hub"))
    await telemetry.getByRole("button", { name: "Save" }).click()
    await eventually(async () => assert.equal((await host.rpc("admin.telemetry")).has_password, true))
    assert.equal(await url.inputValue(), hostUrl)
    assert.equal(await user.inputValue(), "host_user")
    const sent = calls.filter((c) => c.tag === "admin.updateTelemetry" && c.via === "relay").map((c) => c.payload.patch)
    assert.equal(sent.length, 1)
    assert.equal(sent[0].password, "host-secret")

    // And back: the hub's as saved, with no draft of either.
    await goWithin(page, `/hosts/${hubId}`)
    await shows(hubUrl, "typed_on_hub")
  })
  assert.deepEqual(await saved(hub), { url: hubUrl, user: "typed_on_hub" })
  assert.deepEqual(await saved(host), { url: hostUrl, user: "host_user" })
})

const proxy = (port) => `socks5://127.0.0.1:${port}`
/** Terminal tools called `names`. */
const tools = (...names) => names.map((name, i) => ({ id: `t${i}`, name, command: `run ${name}` }))

// HE-141: on the GPUI page they went on showing what was saved as the page opened.
test("a host's proxy and tools follow its settings until they're edited", async () => {
  const set = (patch) => hub.rpc("host.updateSettings", { patch })
  await set({ socks_proxy: proxy(1001), terminal_tools: tools("git", "top") })
  await withBrowser(hub, {}, async (ui) => {
    const { page } = ui
    const field = page.getByPlaceholder("socks5://127.0.0.1:1080")
    const names = page.getByPlaceholder("Name, e.g. git")
    const shows = (at, ...called) =>
      eventually(async () => {
        assert.equal(await field.inputValue(), at)
        assert.deepEqual(await names.evaluateAll((all) => all.map((i) => i.value)), called)
      })
    const save = page.getByRole("button", { name: "Save", exact: true })
    await ui.run([`goto /hosts/${hubId}`, "wait SOCKS proxy"])
    await shows(proxy(1001), "git", "top")
    // Telemetry's, once it's read.
    await save.waitFor()
    for (const n of [1002, 1003]) {
      await set({ socks_proxy: proxy(n), terminal_tools: tools(`git${n}`, "top") })
      await shows(proxy(n), `git${n}`, "top")
    }
    assert.equal(await save.count(), 1, "nothing to save")

    // Edited, they keep what's typed. The tools are saved as they show, with the name that followed.
    await field.fill(proxy(2000))
    await names.nth(1).fill("htop")
    await set({ socks_proxy: proxy(1004), terminal_tools: tools("other", "top") })
    await shows(proxy(2000), "git1003", "htop")
    // The tools' Save is the one above the proxy's.
    await save.first().click()
    await eventually(async () => {
      const { terminal_tools } = await hub.rpc("host.settings")
      assert.deepEqual(
        terminal_tools.map((t) => t.name),
        ["git1003", "htop"],
      )
    })
    await set({ terminal_tools: tools("git", "top", "more") })
    await shows(proxy(2000), "git", "top", "more")
    // Once what's typed is what's saved (its Save goes), the proxy follows again.
    await set({ socks_proxy: proxy(2000) })
    await eventually(async () => assert.equal(await save.count(), 1))
    await set({ socks_proxy: proxy(1005) })
    await shows(proxy(1005), "git", "top", "more")
  })
  await set({ socks_proxy: null, terminal_tools: [] })
})

/** A plugin as `plugins.list` has it. */
const plugin = (id) => ({ id, name: id, version: "1", description: null, nav: null, settings: null, task: false, mcp: null, error: null })

// HE-141: on the GPUI page, two plugins' pages at one path shared a frame, with the first's hosts.
test("a plugin's page is told its own hosts after another plugin's at the same path", async () => {
  const html =
    "<p id=on></p><script>huntaway.hosts().then((h) => (document.getElementById('on').textContent = huntaway.context.plugin + ' on ' + h.length))</script>"
  await withBrowser(hub, { timeout: 20000 }, async (ui) => {
    const { page } = ui
    await routeSockets(page, {
      // "both" runs on the linked host too.
      handle: (r, via) => {
        if (r.tag === "plugins.list") return success((via === "rpc" ? ["alone", "both"] : ["both"]).map(plugin))
        if (r.tag === "plugins.page") return success({ type: "html", title: null, html, empty: false })
        return undefined
      },
    })
    // Opened once the linked host is connected, so the first answer is the whole one.
    await ui.run([`goto /hosts/${hostId}`, "wait Settings sync"])
    const says = (text) => page.frameLocator("iframe").getByText(text, { exact: true }).waitFor()
    await goWithin(page, "/both/x")
    await goWithin(page, "/alone/x")
    await says("alone on 1")
    await goWithin(page, "/both/x")
    await says("both on 2")
  })
})

test("the linked host's page switches its settings sync off and on again, and Remove takes it off the board", async () => {
  await withBrowser(hub, {}, async (ui) => {
    // On unless switched off (HE-46).
    await ui.run([`goto /hosts/${hostId}`, "wait Settings sync", "wait A setting changed here goes to the other hosts", "click Sync this host's settings"])
    await ui.run(["wait Off: this host keeps its own settings"])
    assert.equal((await host.rpc("host.settings")).settings_sync, false)
    await ui.run(["click Sync this host's settings", "wait A setting changed here goes to the other hosts"])
    assert.equal((await host.rpc("host.settings")).settings_sync, true)
    await ui.run([
      "click role=button[name='Remove from board']",
      "wait Its projects, threads and agents stay on that host",
      "click role=button[name='Remove from board'] >> nth=-1",
    ])
    await ui.run([`gone [data-host="${hostId}"]`, `wait [data-host="${hubId}"]`])
    assert.equal(new URL(ui.page.url()).pathname, "/settings/hosts")
  })
  assert.equal(
    (await hub.rpc("hub.hosts.list")).find((h) => h.id === hostId),
    undefined,
  )
})

// HE-141: on the GPUI page, saving the model typed stopped the board.
test("a specific default model is typed, saved, and typed again", async () => {
  const model = async () => (await hub.rpc("host.settings")).default_model
  await withBrowser(hub, { timeout: 20000 }, async (ui) => {
    const { page } = ui
    const field = page.getByPlaceholder("model id, e.g. claude-opus-5-5")
    const picker = page.getByRole("combobox").first()
    await ui.run([`goto /hosts/${hubId}`, "wait Claude's default"])
    const give = async (text) => {
      await eventually(async () => assert.equal(await field.count(), 0))
      await pick(picker, "__custom")
      await page.locator('input[placeholder^="model id"]:focus').waitFor()
      assert.equal(await field.inputValue(), "")
      await page.keyboard.type(text)
      await page.keyboard.press("Enter")
      await eventually(async () => assert.equal(await model(), text))
      await eventually(async () => assert.equal(await field.inputValue(), text))
    }
    await give("claude-one")
    // Cleared as the field is left, it's a picker again, and a model typed next starts from nothing.
    await field.click()
    await page.keyboard.press("Control+a")
    await page.keyboard.press("Backspace")
    await eventually(async () => assert.equal(await field.inputValue(), ""))
    await page.keyboard.press("Tab")
    await eventually(async () => assert.equal(await model(), null))
    await give("claude-two")
  })
  await hub.rpc("host.updateSettings", { patch: { default_model: null } })
})
