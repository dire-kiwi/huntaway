import assert from "node:assert/strict"
import crypto from "node:crypto"
import http from "node:http"
import { afterAll, describe, test } from "vite-plus/test"
import { eventually, makeTask, pick, pickedValue, seedBoard, startServer, updateTask, withBoard, withBrowser } from "./harness.mjs"

function recordNotifications() {
  const Real = window.Notification
  window.notes = []
  window.Notification = class extends Real {
    constructor(title, opts) {
      super(title, opts)
      window.notes.push({ title, body: opts?.body, silent: opts?.silent, n: this })
    }
  }
}

const notes = (page) => page.evaluate(() => window.notes.map((n) => `${n.title} | ${n.body}`))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const key = (t) => `DEM-${t.number}`
const b64 = (b) => Buffer.from(b).toString("base64url")
const hkdf = (ikm, s, info, len) => Buffer.from(crypto.hkdfSync("sha256", ikm, s, Buffer.from(info), len))
const waitTitle = (page, n) => page.waitForFunction((c) => document.title === `(${c}) Huntaway`, n)
const waitNotes = (page, n, timeout) => page.waitForFunction((c) => window.notes.length === c, n, timeout ? { timeout } : undefined)
const deviceKeys = () => {
  const ecdh = crypto.createECDH("prime256v1")
  ecdh.generateKeys()
  return { ecdh, auth: crypto.randomBytes(16) }
}
const setupNotifs = async (context, origin, initFn) => {
  await context.grantPermissions(["notifications"], { origin })
  await context.addInitScript(recordNotifications)
  if (initFn) await context.addInitScript(initFn)
}

function decrypt({ ecdh, auth }, body) {
  const [salt, idlen] = [body.subarray(0, 16), body[20]]
  assert.equal(body.readUInt32BE(16), 4096)
  const [asPublic, sealed] = [body.subarray(21, 21 + idlen), body.subarray(21 + idlen)]
  const ikm = hkdf(ecdh.computeSecret(asPublic), auth, Buffer.concat([Buffer.from("WebPush: info\0"), ecdh.getPublicKey(), asPublic]), 32)
  const d = crypto.createDecipheriv("aes-128-gcm", hkdf(ikm, salt, "Content-Encoding: aes128gcm\0", 16), hkdf(ikm, salt, "Content-Encoding: nonce\0", 12))
  d.setAuthTag(sealed.subarray(-16))
  const plain = Buffer.concat([d.update(sealed.subarray(0, -16)), d.final()])
  assert.equal(plain.at(-1), 2)
  return JSON.parse(plain.subarray(0, -1).toString())
}

async function pushService() {
  const [got, waiting] = [[], []]
  const srv = http.createServer((req, res) => {
    const chunks = []
    req.on("data", (c) => chunks.push(c))
    req.on("end", () => {
      const msg = { path: req.url, headers: req.headers, body: Buffer.concat(chunks) }
      const w = waiting.shift()
      if (w) w(msg)
      else got.push(msg)
      res.writeHead(201).end()
    })
  })
  await new Promise((r) => srv.listen(0, "127.0.0.1", r))
  return {
    url: `http://127.0.0.1:${srv.address().port}`,
    next: (ms = 10_000) =>
      got.length
        ? Promise.resolve(got.shift())
        : new Promise((resolve) => {
            const done = (m) => (clearTimeout(t), resolve(m))
            const t = setTimeout(() => (waiting.splice(waiting.indexOf(done), 1), resolve(null)), ms)
            waiting.push(done)
          }),
    close: () => srv.close(),
  }
}

async function fakePush(page, endpoint, keys) {
  await page.context().grantPermissions(["notifications"])
  await page.addInitScript(
    ([url, p256dh, auth]) => {
      const KEY = "test.pushSubscription"
      const make = (k) => ({
        endpoint: url,
        options: { userVisibleOnly: true, applicationServerKey: new Uint8Array(k).buffer },
        toJSON: () => ({ endpoint: url, keys: { p256dh, auth } }),
        unsubscribe: async () => (localStorage.removeItem(KEY), true),
      })
      PushManager.prototype.getSubscription = async () => {
        const k = JSON.parse(localStorage.getItem(KEY) ?? "null")
        return k && make(k)
      }
      PushManager.prototype.subscribe = async ({ applicationServerKey }) => {
        const k = [...new Uint8Array(applicationServerKey)]
        localStorage.setItem(KEY, JSON.stringify(k))
        return make(k)
      }
    },
    [endpoint, b64(keys.ecdh.getPublicKey()), b64(keys.auth)],
  )
}

describe("browser notifications", () => {
  const ctx = withBoard({ args: ["--fake-claude"] })
  const create = (title, status) => ctx.task({ title, status })
  const getTask = (t) => ctx.rpc("tasks.get", { id: t.id })
  const setStatus = (t, status) => updateTask(ctx.server, t, { status })
  const waiting = async () => (await ctx.tasksOf()).filter((t) => t.status === "needs_attention").length

  test("tasks that need you notify once, with their key, title and reason, and the count is in the title", async () => {
    await create("Notify: waiting already", "needs_attention")
    const [live, stopped, shared, moved] = await Promise.all([
      create("Notify: live", "in_progress"),
      create("Notify: stopped", "todo"),
      create("Notify: two tabs", "in_progress"),
      create("Notify: moved here", "in_review"),
    ])
    await ctx.open({ fullBrowser: true }, async (ui) => {
      const { page } = ui
      const context = page.context()
      await setupNotifs(context, ctx.server.url)
      await context.clock.install()
      const settle = async (ms) => {
        await context.clock.runFor(ms)
        await sleep(200)
      }
      await ui.run(["goto /settings/notifications", "click role=radio[name='Notifications']", "wait This browser shows the board's notifications"])
      assert.equal(JSON.parse(await page.evaluate(() => localStorage.getItem("ia.notifications"))).mode, "notify")
      await ui.run([`goto /p/${ctx.project.id}`, "wait Notify: waiting already"])
      const n = await waiting()
      await waitTitle(page, n)
      assert.match(await page.evaluate(() => document.querySelector('link[rel="icon"]').href), /^data:image\/png/)
      await settle(500)
      assert.deepEqual(await notes(page), [])
      await setStatus(live, "needs_attention")
      await waitNotes(page, 1)
      assert.deepEqual(await notes(page), [`${key(live)} Notify: live | Needs attention`])
      assert.equal(await page.evaluate(() => window.notes[0].silent), true)
      await waitTitle(page, n + 1)
      await page.evaluate(() => window.notes[0].n.dispatchEvent(new Event("click")))
      await page.waitForURL(new RegExp(`\\?task=${live.id}`))
      assert.equal(await page.evaluate(() => document.hasFocus()), true)
      await setStatus(live, "in_progress")
      await setStatus(live, "needs_attention")
      await ctx.rpc("tasks.send", { id: stopped.id, text: "Take your time fake-until-interrupted" })
      await eventually(async () => assert.ok((await getTask(stopped)).running), 10_000)
      await ctx.rpc("tasks.stop", { id: stopped.id })
      await eventually(async () => assert.equal((await getTask(stopped)).attention_reason, "Stopped by user"), 10_000)
      await settle(500)
      assert.equal((await notes(page)).length, 1)
      await setStatus(stopped, "in_review")
      await settle(1000)
      assert.equal((await notes(page)).length, 1)
      await context.clock.runFor(4000)
      await waitNotes(page, 2, 8000)
      assert.equal((await notes(page))[1], `${key(stopped)} ${(await getTask(stopped)).title} | Ready to review`)
      await page.reload()
      await ui.run(["wait Notify: waiting already"])
      await settle(1000)
      assert.deepEqual(await notes(page), [])
      const other = await context.newPage()
      await other.goto(`${ctx.server.url}/p/${ctx.project.id}`)
      await other.getByText("Notify: two tabs").first().waitFor()
      await setStatus(shared, "needs_attention")
      await waitNotes(page, 1)
      await settle(500)
      assert.deepEqual([...(await notes(page)), ...(await notes(other))], [`${key(shared)} Notify: two tabs | Needs attention`])
      await waitTitle(other, await waiting())
      await other.evaluate(() => {
        const s = JSON.parse(localStorage.getItem("ia.notifications"))
        localStorage.setItem("ia.notifications", JSON.stringify({ ...s, events: { ...s.events, done: true } }))
      })
      await other.locator(`[data-task="${moved.id}"]`).click({ button: "right" })
      await other.getByRole("menu").waitFor()
      await other.getByRole("menuitem", { name: "Move to" }).click()
      await other.getByRole("menuitemradio", { name: "Done", exact: true }).click()
      await eventually(async () => assert.equal((await getTask(moved)).status, "done"))
      await settle(1000)
      assert.equal((await notes(page)).length + (await notes(other)).length, 1)
      await setStatus(shared, "done")
      await waitNotes(page, 2)
      assert.equal((await notes(page))[1], `${key(shared)} Notify: two tabs | Done`)
      await other.close()
    })
  })

  test("without Web Locks, one of the tabs still notifies", async () => {
    const task = await create("Notify: no locks", "in_progress")
    await ctx.open({ fullBrowser: true }, async (ui) => {
      const context = ui.page.context()
      await setupNotifs(context, ctx.server.url, () => {
        Object.defineProperty(Navigator.prototype, "locks", { get: () => undefined })
        localStorage.setItem("ia.notifications", JSON.stringify({ mode: "notify" }))
      })
      const pages = [ui.page, await context.newPage(), await context.newPage()]
      for (const page of pages) {
        await page.goto(`${ctx.server.url}/p/${ctx.project.id}`)
        await page.getByText("Notify: no locks").first().waitFor()
      }
      await setStatus(task, "needs_attention")
      await pages[0].waitForFunction(() => document.title.startsWith("("))
      await sleep(1000)
      assert.deepEqual((await Promise.all(pages.map(notes))).flat(), [`${key(task)} Notify: no locks | Needs attention`])
    })
  })

  test("Settings says why notifications can't work on a page that isn't secure", async () => {
    await ctx.open({ fullBrowser: true }, async (ui) => {
      await ui.page.addInitScript(() => Object.defineProperty(window, "isSecureContext", { value: false }))
      await ui.run(["goto /settings/notifications", "click role=radio[name='Both']", "wait Notifications can't work here"])
      await ui.run(["click Help: Notify with", "wait role=tooltip >> text=The sound plays once", "press Escape", "gone role=tooltip"])
      assert.equal(await ui.page.getByRole("button", { name: "Enable" }).count(), 0)
    })
  })

  test("a PR preview doesn't show system notifications", async () => {
    const preview = startServer("--open-token")
    try {
      const demo = await seedBoard(preview)
      const task = await makeTask(preview, demo.project, { title: "Notify: preview", status: "in_progress" })
      await withBrowser(preview, { fullBrowser: true }, async (ui) => {
        await setupNotifs(ui.page.context(), preview.url, () => localStorage.setItem("ia.notifications", JSON.stringify({ mode: "notify" })))
        await ui.run([`goto /p/${demo.project.id}`, "wait Notify: preview"])
        await updateTask(preview, task, { status: "needs_attention" })
        await waitTitle(ui.page, 1)
        await sleep(1000)
        assert.deepEqual(await notes(ui.page), [])
        await ui.run(["goto /settings/notifications", "wait it doesn't show system notifications"])
        assert.equal(await ui.page.getByRole("button", { name: "Enable" }).count(), 0)
      })
    } finally {
      preview.stop()
    }
  })
})

const evt = (label) => `click role=group[name^='Events pushed to'] >> text=${label}`

describe("web push", () => {
  const ctx = withBoard({
    args: ["--fake-claude"],
    tasks: [{ title: "Moved by hand", status: "todo" }],
    setup: async (c) => {
      c.service = await pushService()
    },
  })
  afterAll(() => ctx.service?.close())
  const asking = async (title) => {
    const task = await ctx.task({ title })
    await ctx.rpc("tasks.send", { id: task.id, text: "Please fake-ask-permission" })
    return task
  }
  const pushes = () => ctx.rpc("hub.push.info").then((i) => i.subscriptions)
  const onThisDevice = ["goto /settings/notifications", "wait On for this device"]

  test("a device turns push on in Settings and gets the board's notifications", async () => {
    const keys = deviceKeys()
    const endpoint = `${ctx.service.url}/push/phone`
    const { host_id } = await ctx.rpc("host.info")
    await ctx.open({ fullBrowser: true, size: "390x844", touch: true }, async (ui) => {
      const { page } = ui
      await fakePush(page, endpoint, keys)
      await ui.run([
        "goto /settings/notifications",
        "wait Push to this device",
        "click Turn on push for this device",
        "wait On for this device",
        "wait Send a test",
      ])
      const subs = await pushes()
      assert.deepEqual([subs.length, subs[0].endpoint], [1, endpoint])
      assert.match(subs[0].name, /^Chrome on \w+$/)
      assert.deepEqual(subs[0].events, { attention: true, review: true, merge: false, done: false, prompts: "assistant", replies: false, reports: true })
      await ui.run(["click Send a test", "wait It should show on this device"])
      let push = await ctx.service.next()
      assert.equal(push.path, "/push/phone")
      assert.deepEqual(decrypt(keys, push.body), {
        title: "Huntaway",
        body: "Push notifications work on this device.",
        url: "/settings/notifications",
        tag: "test",
      })
      const first = await asking("Push: asks")
      push = await ctx.service.next()
      assert.deepEqual([push.headers["content-encoding"], push.headers.urgency], ["aes128gcm", "high"])
      assert.match(push.headers.authorization, /^vapid t=[\w-]+\.[\w-]+\.[\w-]+, k=[\w-]+$/)
      const msg = decrypt(keys, push.body)
      const { title } = await ctx.rpc("tasks.get", { id: first.id })
      assert.deepEqual(
        { ...msg, body: undefined },
        { title: `DEM-${first.number} ${title}`, body: undefined, url: `/t/${first.id}`, tag: `${host_id}:${first.id}`, task_id: first.id, event: "attention" },
      )
      assert.match(msg.body, /^Needs attention/)
      await ctx.rpc("tasks.update", { id: ctx.tasks[0].id, patch: { status: "needs_attention" } })
      assert.equal(await ctx.service.next(1500), null)
      await ui.run([evt("Done"), evt("Needs attention")])
      const events = { attention: false, review: true, merge: false, done: true, prompts: "assistant", replies: false, reports: true }
      await eventually(async () => assert.deepEqual((await pushes())[0].events, events))
      await ui.run([evt("Routine reports"), evt("Assistant's replies")])
      await eventually(async () => assert.deepEqual((await pushes())[0].events, { ...events, replies: true, reports: false }))
      await ui.run(onThisDevice)
      assert.equal(await page.getByRole("checkbox", { name: /Routine reports/ }).isChecked(), false)
      assert.equal(await page.getByRole("checkbox", { name: /Assistant's replies/ }).isChecked(), true)
      await pick(page.getByLabel(/^Permission prompts pushed to/), "all")
      await eventually(async () => assert.equal((await pushes())[0].events.prompts, "all"))
      await ui.run(onThisDevice)
      assert.equal(await pickedValue(page.getByLabel(/^Permission prompts pushed to/)), "all")
      const second = await asking("Push: asks again")
      push = await ctx.service.next()
      const p = decrypt(keys, push.body)
      assert.deepEqual([p.event, p.body, p.task_id, p.answer, push.headers.urgency], ["prompt", "Approve Bash?", second.id, undefined, "high"])
      await ui.run([...onThisDevice, "click Turn off", "wait Turn on push for this device"])
      assert.deepEqual(await pushes(), [])
      await asking("Push: asks once off")
      assert.equal(await ctx.service.next(1500), null)
    })
  })

  test("the board is installable, and its service worker caches nothing", async () => {
    const manifest = await (await fetch(`${ctx.server.url}/manifest.webmanifest`)).json()
    assert.deepEqual([manifest.display, manifest.start_url], ["standalone", "/"])
    for (const icon of manifest.icons) {
      const res = await fetch(`${ctx.server.url}${icon.src}`)
      assert.deepEqual([res.status, res.headers.get("content-type")?.split(";")[0]], [200, icon.type], icon.src)
    }
    assert.ok(manifest.icons.some((i) => i.purpose === "maskable" && i.sizes === "512x512"))
    const sw = await fetch(`${ctx.server.url}/sw.js`)
    assert.equal(sw.headers.get("cache-control"), "no-cache")
    assert.doesNotMatch(await sw.text(), /addEventListener\("fetch"|caches\./)
    await ctx.open({ fullBrowser: true }, async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "wait Moved by hand"])
      assert.equal(await ui.page.evaluate(() => navigator.serviceWorker.ready.then((r) => new URL(r.active.scriptURL).pathname)), "/sw.js")
      assert.equal(await ui.page.evaluate(() => document.querySelector("link[rel=manifest]").getAttribute("href")), "/manifest.webmanifest")
    })
  })

  test("a push shows a notification, and a tap opens its task", async () => {
    const t = ctx.tasks[0]
    await ctx.open({ fullBrowser: true }, async (ui) => {
      const { page } = ui
      await page.context().grantPermissions(["notifications"])
      await ui.run([`goto /p/${ctx.project.id}`, "wait Moved by hand"])
      await page.evaluate(() => navigator.serviceWorker.ready)
      const sw = page.context().serviceWorkers()[0] ?? (await page.context().waitForEvent("serviceworker"))
      const shown = await sw.evaluate(async () => {
        await self.registration.showNotification("Huntaway", { body: "test", tag: "x", data: { url: "/settings" } })
        return (await self.registration.getNotifications()).map((n) => n.title)
      })
      assert.deepEqual(shown, ["Huntaway"])
      await page.evaluate(() => (window.loadedOnce = true))
      const errors = []
      sw.on("console", (m) => m.type() === "error" && errors.push(m.text()))
      await sw.evaluate(
        async ([id]) => {
          self.__errors = []
          self.addEventListener("error", (e) => self.__errors.push(e.message))
          self.addEventListener("unhandledrejection", (e) => self.__errors.push(`${e.reason}`))
          await self.registration.showNotification("DEM-1 A task", { body: "Needs attention", tag: "tap", data: { url: `/t/${id}`, task_id: id } })
          const [n] = await self.registration.getNotifications({ tag: "tap" })
          const waits = []
          const e = new Event("notificationclick")
          Object.assign(e, { notification: n, action: "", waitUntil: (p) => waits.push(p) })
          self.dispatchEvent(e)
          await Promise.all(waits)
        },
        [t.id],
      )
      await page.waitForURL((url) => url.searchParams.get("task") === t.id)
      assert.deepEqual([await page.evaluate(() => window.loadedOnce), errors, await sw.evaluate(() => self.__errors)], [true, [], []])
    })
  })

  test("Settings says push needs HTTPS on a plain HTTP address", async () => {
    await ctx.open({ fullBrowser: true }, async (ui) => {
      await ui.page.addInitScript(() => Object.defineProperty(window, "isSecureContext", { value: false }))
      await ui.run(["goto /settings/notifications", "wait Push to this device", "wait Push needs the board on HTTPS"])
      assert.equal(await ui.page.getByRole("button", { name: "Turn on push for this device" }).count(), 0)
    })
  })
})
