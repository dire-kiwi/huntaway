// HE-60: a document's link, `/docs/<profile id>/d/<slug>/`, opened on a hub whose own host hasn't that profile (the
// profile is a linked host's) opens the docs plugin's page on the host that has it. It went to the hub's own docs
// plugin, which said "no profile <id>".
// HE-139: and a page of the hub's docs plugin reaches the laptop's (`huntaway.hosts()`, a call's `host`, their events),
// so it can list every host's documents.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProfile, startServer, withBrowser } from "./harness.mjs"

let hub, laptop, ours, theirs
beforeAll(async () => {
  hub = startServer()
  laptop = startServer()
  ours = await makeProfile(hub, "Default")
  theirs = await makeProfile(laptop, "Laptop")
})
afterAll(() => {
  hub?.stop()
  laptop?.stop()
})

/** The laptop linked to the hub, once it's connected. */
async function linked() {
  if ((await hub.rpc("hub.hosts.list")).some((h) => !h.local && h.connected)) return
  const { id } = await hub.rpc("hub.hosts.add", { url: laptop.url, token: laptop.token })
  await eventually(
    async () =>
      assert.ok(
        (await hub.rpc("hub.hosts.list")).some((h) => h.id === id && h.connected),
        "laptop didn't connect",
      ),
    15_000,
  )
}

test("a linked host's document opens on that host from the hub", async () => {
  await linked()
  await withBrowser(hub, {}, async (ui) => {
    const { page } = ui
    // The laptop's docs plugin answers: it knows the profile and says it has no such document (none is published).
    await ui.run([`goto /docs/${theirs.id}/d/rollout-plan/`])
    await page.getByText(`no document "rollout-plan"`).waitFor()
    assert.equal(await page.getByText(`no profile ${theirs.id}`).count(), 0)
    // And the profile's documents page is the laptop's, under its name.
    await ui.run([`goto /docs/${theirs.id}`, "wait Docs · Laptop"])
  })
})

test("a page of the hub's docs plugin is told of the laptop's, calls it there and hears its events", async () => {
  await linked()
  await withBrowser(hub, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /docs/${ours.id}`, "wait Docs · Default"])
    const frame = page.frames().find((f) => f !== page.mainFrame())
    assert.ok(frame, "no frame")
    await frame.waitForFunction(() => typeof window.huntaway?.hosts === "function")

    const hosts = await frame.evaluate(() => window.huntaway.hosts())
    assert.equal(hosts.length, 2)
    const [self, other] = hosts
    assert.equal(self.self, true)
    // Each with its own profiles (settings sync makes each host's on the other, under ids of its own).
    assert.ok(self.profiles.some((p) => p.id === ours.id && p.name === "Default"))
    assert.equal(other.self, false)
    assert.ok(other.profiles.some((p) => p.id === theirs.id && p.name === "Laptop"))
    assert.ok(!self.profiles.some((p) => p.id === theirs.id))

    // A call goes to the host it names: the laptop has its profile, the hub hasn't.
    const there = await frame.evaluate(
      ([host, profile]) =>
        window.huntaway.call("site.status", { profile }, { host }).then(
          () => "ok",
          (e) => e.message,
        ),
      [other.id, theirs.id],
    )
    assert.equal(there, "ok")
    const here = await frame.evaluate(
      (profile) =>
        window.huntaway.call("site.status", { profile }).then(
          () => "ok",
          (e) => e.message,
        ),
      theirs.id,
    )
    assert.notEqual(here, "ok")
    const nowhere = await frame.evaluate(() =>
      window.huntaway.call("site.status", { profile: "x" }, { host: "no-such-host" }).then(
        () => "ok",
        (e) => e.message,
      ),
    )
    assert.match(nowhere, /isn't running on host no-such-host/)

    // The laptop's events reach a listener for every host's, with the host, and not one for the page's own.
    await frame.evaluate(() => {
      window.everyHost = []
      window.ownHost = []
      window.huntaway.onEvent((event, host) => window.everyHost.push({ topic: event.topic, host }), { everyHost: true })
      window.huntaway.onEvent((event) => window.ownHost.push(event.topic))
    })
    await laptop.rpc("plugins.call", {
      plugin: "docs",
      method: "doc.save",
      payload: {
        profile: theirs.id,
        slug: null,
        base_version: null,
        title: "Rollout plan",
        folder: null,
        message: null,
        pages: [{ path: "index", title: "", format: "md", content: "# Rollout" }],
        images: [],
      },
    })
    await frame.waitForFunction((host) => window.everyHost.some((e) => e.topic === "documents" && e.host === host), other.id)
    assert.deepEqual(await frame.evaluate(() => window.ownHost), [])
  })
})
