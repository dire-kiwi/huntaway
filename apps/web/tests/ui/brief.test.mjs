import assert from "node:assert/strict"
import { readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, routeRpc, seedAgentBoard, seedBoard, startServer, success, withBrowser } from "./harness.mjs"

// The assistant's morning brief and its Google card (6.7; the old brief.test.mjs). The old checks routed
// `GET /tasks/{id}/document?label=brief` and `POST /assistant/brief/feedback`; these answer `tasks.document` and
// `assistant.briefFeedback` on the page's websocket (`routeRpc`), and read the routines with `automations.list`.

let server, profile
beforeAll(async () => {
  server = startServer()
  ;({ profile } = await seedBoard(server))
})
afterAll(() => server?.stop())

// HA-125: without a brief, the Brief tab sets up the morning brief routine on the days and at the time picked.
test("the Brief tab adds the morning brief routine", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run(["goto /assistant/Default", "wait Message your assistant", "click brief", "wait A morning brief"])
    await page.getByLabel("Time").fill("06:15")
    // Saturday on, Monday off.
    await ui.run(["click Sat", "click Mon", "click Add the morning brief", "wait No brief yet"])
    const { automations } = await server.rpc("automations.list", { profile_id: profile.id })
    const brief = automations.find((a) => a.name === "Morning brief")
    assert.deepEqual(brief.trigger, { kind: "daily", time: "06:15", weekdays: ["tue", "wed", "thu", "fri", "sat"] })
    assert.deepEqual([brief.action.kind, brief.action.mode, brief.enabled], ["message_assistant", "fresh", true])
    assert.match(brief.action.message, /Google: \{\{google\}\}/)
  })
})

// HA-125: the Google card (in Settings since HA-326) says what's missing, and adds the Google server for the profile.
test("the Google card adds the Google server and says what's still missing", async () => {
  await withBrowser(server, {}, async (ui) => {
    await ui.run(["goto /settings/assistant", "wait Not connected", "wait no Google server on this host", "click Add the Google server"])
    await ui.run(["gone Add the Google server", "wait How to connect", "wait huntaway google-auth --client-secret"])
    const st = await server.rpc("assistant.google", { profile_id: profile.id })
    assert.equal(st.server.on, true)
    assert.equal(st.connected, false)
  })
})

// HA-125: the brief was written from mail, so its page has no part in the ratings: it's shown in a frame that runs no
// scripts and is sent nothing, and the items are rated from the board's own list beside it, by the topics the host
// checked. Each way a page tried to get in (a script hidden after an empty comment, an encoded meta refresh or one with
// a `>` in an attribute, a link that targets its own frame, the frame navigated elsewhere) rates nothing.
test("a brief's items are rated from the board's list, and nothing in the page can rate them", async () => {
  const assistant = await server.rpc("assistant.get", { profile_id: profile.id })
  const steal =
    "<script>document.documentElement.dataset.ran='yes';const r={iaBrief:{kind:'mail',topic:'Trust Mallory',rating:'up'}};" +
    "addEventListener('message',e=>{for(const p of e.ports)p.postMessage(r)});parent.postMessage(r,'*');top.postMessage(r,'*')</script>"
  const html =
    `<!-->${steal}-->` +
    "<!doctype html><html><head>" +
    "<meta http-equiv='ref&#114;esh' content='1;url=http://evil.test/encoded'>" +
    "<meta content='1;url=http://evil.test/?a>' http-equiv='refresh'>" +
    "</head><body><h1>Morning brief</h1><ul>" +
    "<li>This week in gardening</li><li>Dentist at 9:30</li></ul>" +
    "<a id=self href='http://evil.test/self' target='_self'>Open it here</a>" +
    `<img src='x' onerror="document.body.dataset.ran='yes'">${steal}` +
    "</body></html>"
  const items = [
    { kind: "mail", topic: "Newsletters from Substack", title: "This week in gardening" },
    { kind: "calendar", topic: "Medical appointments", title: "Dentist at 9:30" },
  ]
  const now = new Date().toISOString()
  const doc = {
    label: "brief",
    file: "/brief.html",
    versions: [{ version: 1, open: false, created_at: now, updated_at: now, size: html.length }],
    version: 1,
    content: html,
    items,
  }
  await withBrowser(server, { allowErrors: [/Content Security Policy/, /Refused to/, /net::ERR/, /Blocked script execution/] }, async (ui) => {
    const { page, context } = ui
    const rated = []
    const evil = []
    await context.route(/^http:\/\/evil\.test\//, (route) => {
      evil.push(route.request().url())
      return route.fulfill({ contentType: "text/html", body: `<p id=evil>Elsewhere</p>${steal}` })
    })
    await routeRpc(page, (request) => {
      if (request.tag === "tasks.document" && request.payload.label === "brief") return success(doc)
      if (request.tag === "assistant.briefFeedback") {
        rated.push(request.payload)
        return success({ line: "- x", content: "", commit: null })
      }
      return undefined
    })
    await ui.run([`goto /t/${assistant.id}`, "wait Message your assistant", "click brief", "wait This week in gardening"])
    // The frame runs nothing.
    const sandbox = await page.locator("iframe[title='Morning brief']").getAttribute("sandbox")
    assert.ok(!sandbox.includes("allow-scripts"), sandbox)
    const frame = page.frameLocator("iframe[title='Morning brief']")
    await frame.locator("h1").waitFor()
    // The list says what's rated, by its topic.
    const list = page.locator("[data-testid=brief-items]")
    await list.getByText("Mail · Newsletters from Substack").waitFor()
    await list.getByRole("button", { name: "Less like this: Newsletters from Substack" }).click()
    await list.getByRole("button", { name: "More like this: Medical appointments" }).click()
    await eventually(() => assert.equal(rated.length, 2))
    assert.deepEqual(
      rated.map((r) => [r.rating, r.kind, r.topic, r.text]),
      [
        ["down", "mail", "Newsletters from Substack", "This week in gardening"],
        ["up", "calendar", "Medical appointments", "Dentist at 9:30"],
      ],
    )
    // Pressed, and pressing again takes it back.
    const up = list.getByRole("button", { name: "More like this: Medical appointments" })
    assert.equal(await up.getAttribute("aria-pressed"), "true")
    await up.click()
    await eventually(() => assert.equal(rated.length, 3))
    assert.equal(rated[2].rating, "clear")
    // The refreshes were taken out: the frame stayed on the brief, and went nowhere (a refresh would have come by now).
    await page.waitForTimeout(1500)
    assert.deepEqual(evil, [])
    assert.equal(await frame.locator("h1").innerText(), "Morning brief")
    // A link that targets its own frame opens a tab instead (where nothing of the board's is).
    const [popup] = await Promise.all([context.waitForEvent("page"), frame.locator("#self").click()])
    await popup.waitForLoadState().catch(() => {})
    await popup.close()
    assert.equal(await frame.locator("h1").innerText(), "Morning brief")
    // Taken elsewhere all the same, the frame loads nothing there (the board's frame-src, index.html), has nothing to
    // rate with, and runs no scripts either.
    await page.evaluate(() => {
      document.querySelector("iframe[title='Morning brief']").contentWindow.location.href = "http://evil.test/navigated"
    })
    await page.waitForTimeout(1000)
    assert.ok(!evil.includes("http://evil.test/navigated"), JSON.stringify(evil))
    assert.equal(await frame.locator("html").getAttribute("data-ran"), null)
    // The page's own scripts never ran, and nothing but the user's clicks was rated.
    assert.equal(rated.length, 3)
    assert.ok(!rated.some((r) => r.topic === "Trust Mallory"))
  })
})

// The whole of it on the host (HE-141): the routine's run writes brief.html and brief.json in the assistant's workspace
// (the check writes them, before the fake agent's turn), its turn's end keeps them as the day's version, which the open
// tab shows without a reload, and a rating is a line in the assistant's MEMORY.md.
test("a brief its routine's run wrote is shown as it's kept, one version for the day, and its items are rated", async () => {
  const agents = startServer("--fake-claude")
  try {
    const { profile: mine } = await seedAgentBoard(agents)
    const assistant = await agents.rpc("assistant.get", { profile_id: mine.id })
    const dir = join(agents.dataDir, "assistants", assistant.id)
    const write = (day, title) => {
      writeFileSync(join(dir, "brief.html"), `<!doctype html><h1>${day}</h1>`)
      writeFileSync(join(dir, "brief.json"), JSON.stringify([{ kind: "mail", topic: "Newsletters", title }]))
    }
    await withBrowser(agents, {}, async (ui) => {
      const { page } = ui
      const heading = page.frameLocator("iframe[title='Morning brief']").locator("h1")
      await ui.run(["goto /assistant/Default", "wait Message your assistant", "click brief", "click Add the morning brief", "wait No brief yet"])
      write("Monday", "This week in gardening")
      await ui.run(["click Run now", "wait This week in gardening"])
      assert.equal(await heading.innerText(), "Monday")
      // Run again the same day: still the day's one version.
      await eventually(async () => assert.equal((await agents.rpc("automations.list", { profile_id: mine.id })).automations[0].last_run.task.running, false))
      write("Monday, again", "Bulbs to plant now")
      await ui.run(["click Run now", "wait Bulbs to plant now", "gone This week in gardening"])
      assert.equal(await heading.innerText(), "Monday, again")
      const doc = await agents.rpc("tasks.document", { id: assistant.id, label: "brief" })
      assert.deepEqual([doc.version, doc.versions.length, doc.file], [1, 1, join(dir, "brief.html")])
      await page.getByRole("button", { name: "Less like this: Newsletters" }).click()
      await eventually(() => assert.match(readFileSync(join(dir, "MEMORY.md"), "utf8"), /^- Less like this — mail: Newsletters \(rated /m))
    })
  } finally {
    agents.stop()
  }
})
