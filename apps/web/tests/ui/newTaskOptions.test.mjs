// What the new task dialog keeps and offers besides its tokens (HE-141): the model, effort and "Start agent now" last
// picked where a task goes, the group task if that was picked last, the project's branches after `from:`, the description
// dictated, and the files and Asana tasks that don't go along to another host.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, failure, makeProfile, makeProject, makeTask, routeRpc, startServer, success, UI, withBrowser } from "./harness.mjs"

let server, profile, shop, depot
beforeAll(async () => {
  server = startServer("--fake-claude")
  profile = await makeProfile(server, "Default")
  shop = await makeProject(server, profile, "Shop", "SHOP")
  depot = await makeProject(server, profile, "Depot", "DEP")
  await makeTask(server, shop, { title: "Checkout rework" })
})
afterAll(() => server?.stop())

const value = "document.querySelector('[data-modal] textarea').value"
const kept = (page, key) => page.evaluate((k) => localStorage.getItem(k), key)
const tasksOf = (filter) => server.rpc("tasks.list", { filter })
const inProject = (project) => tasksOf({ _tag: "ByProject", project_id: project.id })
const readsAs = (page) => page.locator("[aria-label='Reads as']").innerText()
const startNow = (page) => page.locator("[data-modal] [role=switch]", { hasText: "Start agent now" })

test("the model, effort and Start agent now last picked are remembered where the task went", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${shop.id}`, "click New task", "wait New task in Shop", "type A first one !sonnet ^high", "press Space"])
    await ui.run(["wait high effort", "press Control+Enter", "gone [data-modal]"])
    assert.equal(await kept(page, `ia.newTask.model.${shop.id}`), "sonnet")
    assert.equal(await kept(page, `ia.newTask.effort.${shop.id}`), "high")
    // The next one there starts with them, and is made with them.
    await ui.run(["click New task", "wait New task in Shop", "wait high effort"])
    assert.match(await readsAs(page), /Sonnet\s+high effort/)
    assert.equal(await startNow(page).getAttribute("aria-checked"), "false")
    await ui.run(["type A second one", "press Control+Enter", "gone [data-modal]"])
    await eventually(async () => {
      const t = (await inProject(shop)).find((x) => x.description === "A second one")
      assert.deepEqual([t?.model, t?.effort], ["sonnet", "high"])
    })
    // Taken out with their ×, it has the defaults, and Start agent now is kept as it's switched.
    await ui.run(["click New task", "click button[title='Use the default model']", "click button[title='Use the default effort']", "wait default model"])
    assert.match(await readsAs(page), /default model\s+default effort/)
    await startNow(page).click()
    await ui.run(["wait Create & start", "press Escape", "gone [data-modal]"])
    assert.equal(await kept(page, `ia.startAgent.${shop.id}`), "1")
    // Another project has its own.
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot", "wait default model"])
    assert.equal(await startNow(page).getAttribute("aria-checked"), "false")
    // On the profile's board, an `in:` brings those of the project it names.
    await ui.run([
      "press Escape",
      "goto /profile/Default",
      `eval localStorage.setItem('ia.newTask.project', '${depot.id}')`,
      "click New task",
      "wait New task in Depot",
      "type in:SHOP",
      "press Space",
      "wait New task in Shop",
      "wait high effort",
    ])
    assert.match(await readsAs(page), /Sonnet\s+high effort/)
    assert.equal(await startNow(page).getAttribute("aria-checked"), "true")
  })
})

test("from: offers the project's branches, but those of its tasks by their keys", async () => {
  execFileSync("git", ["-C", shop.repo_path, "branch", "spring-sale"])
  await withBrowser(server, {}, async (ui) => {
    await ui.run([
      `goto /p/${shop.id}`,
      "click New task",
      "wait New task in Shop",
      "type Price it from:spr",
      "wait role=option[name=/from:spring-sale.*branch/]",
      "press Tab",
      `assert ${value} === 'Price it from:spring-sale '`,
      "wait from spring-sale",
      "wait Its worktree starts from spring-sale, which its pull request targets",
    ])
  })
})

test("a group's dialog offers its projects and the group task, and starts with the one picked last", async () => {
  for (const p of [shop, depot]) await server.rpc("projects.update", { id: p.id, patch: { group_name: "Retail" } })
  const outside = await makeProject(server, profile, "Elsewhere", "ELSE")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const { id: host } = (await server.rpc("hub.hosts.list")).find((h) => h.local)
    await ui.run([
      `goto /g/${host}/Retail`,
      "click New task",
      "wait New task in Depot",
      "type in:",
      "wait role=option[name=/in:group Group task \\(Retail\\)/]",
      "wait role=option[name=/in:SHOP/]",
    ])
    assert.equal(await page.getByRole("option", { name: "Elsewhere" }).count(), 0, `${outside.name} isn't in the group`)
    await ui.run([
      "type gr",
      "press Tab",
      "wait New group task for Retail",
      "wait In no project: it shows on this group's board, and its agent breaks the work into tasks in Depot, Shop and follows them.",
      "type Plan the sale",
      "click Create group task",
      "gone [data-modal]",
    ])
    const made = await eventually(async () => {
      const t = (await tasksOf({ _tag: "ByProfile", profile_id: profile.id })).find((x) => x.description === "Plan the sale")
      assert.ok(t)
      return t
    })
    assert.deepEqual([made.project_id, made.group_name], [null, "Retail"])
    // Opened again, it starts as a group task; with a type that isn't one, in the project.
    await ui.run(["click New task", "wait New group task for Retail", "type /scratch", "press Space", "wait New scratch task in Depot"])
  })
})

test("a group's header opens its projects' boards, and says when only its group tasks are left", async () => {
  for (const p of [shop, depot]) await server.rpc("projects.update", { id: p.id, patch: { group_name: "Market" } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const { id: host } = (await server.rpc("hub.hosts.list")).find((h) => h.local)
    await ui.run([`goto /g/${host}/Market`, "wait role=heading[name='Market']"])
    await page.getByTitle("Open the Depot board").waitFor()
    await page.getByTitle("Open the Shop board").click()
    await ui.run(["wait role=heading[name='Shop']"])
    assert.equal(new URL(page.url()).pathname, `/p/${shop.id}`)

    await ui.run([
      `goto /g/${host}/Market`,
      "click New task",
      "wait [data-modal]",
      "type in:gr",
      "press Tab",
      "wait New group task for Market",
      "type Count the stalls",
      "click Create group task",
      "gone [data-modal]",
    ])
    const note = page.getByText("Market has no projects any more, so only its group tasks are left.")
    assert.equal(await note.count(), 0)
    for (const p of [shop, depot]) await server.rpc("projects.update", { id: p.id, patch: { group_name: null } })
    await note.waitFor()
    // The group task is the one left, once the fake agent has named it.
    await ui.run(["wait Fake title"])
    assert.equal(await page.getByRole("button", { name: "New task", exact: true }).count(), 0)
    await ui.run([`goto /g/${host}/Nowhere`, "wait Group not found."])
  })
})

/** A page whose microphone is a tone, and whose host hears `words` in it. */
async function withSpeech(page, words, active = "base.en") {
  await page.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => {
      const context = new AudioContext()
      const out = context.createMediaStreamDestination()
      const tone = context.createOscillator()
      tone.connect(out)
      tone.start()
      return out.stream
    }
  })
  return routeRpc(page, (r) => {
    if (r.tag === "speech.status") return success({ unsupported: null, active, models: [], downloading: null, failed: null })
    if (r.tag === "speech.transcribe") return success({ text: words })
    return undefined
  })
}

test("the microphone dictates the description, at its caret", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const calls = await withSpeech(page, "with the new prices")
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot", "type Label it please", "press Control+ArrowLeft"])
    await page.locator("[data-modal] button[aria-label=Dictate]").click()
    const pill = page.locator("[data-modal] [role=status][aria-label=Recording]")
    await pill.waitFor()
    // Escape drops the recording, not the dialog.
    await page.locator("[data-modal] textarea").press("Escape")
    await pill.waitFor({ state: "detached" })
    assert.equal(await page.locator("[data-modal]").count(), 1)
    await page.locator("[data-modal] button[aria-label=Dictate]").click()
    // A second of it, or more on a slow machine: less than 0.3 s is a tap, with nothing said.
    await pill.getByText(/^0:(0[1-9]|[1-5]\d)$/).waitFor()
    await page.locator("[data-modal] button[aria-label='Finish dictation']").click()
    await eventually(async () => assert.equal(await page.evaluate(value), "Label it with the new prices please"))
    assert.equal(calls.filter((c) => c.tag === "speech.transcribe").length, 1)
  })
})

// The browser asks whether the page may use the microphone, and the dialog can be gone by the time it's allowed.
test("a dialog closed while the browser asks for the microphone leaves nothing recording", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const errors = []
    page.on("pageerror", (e) => errors.push(String(e)))
    await withSpeech(page, "")
    await page.addInitScript(() => {
      const granted = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices)
      globalThis.recorders = []
      globalThis.MediaRecorder = class extends MediaRecorder {
        constructor(...args) {
          super(...args)
          globalThis.recorders.push(this)
        }
      }
      navigator.mediaDevices.getUserMedia = async () => {
        await new Promise((allow) => (globalThis.allowMic = allow))
        globalThis.mic = await granted()
        return globalThis.mic
      }
    })
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot"])
    await page.locator("[data-modal] button[aria-label=Dictate]").click()
    await page.waitForFunction(() => globalThis.allowMic !== undefined)
    await page.locator("[data-modal] button[aria-label=Close]").click()
    await ui.run(["gone [data-modal]"])
    await page.evaluate(() => globalThis.allowMic())
    await page.waitForFunction(() => globalThis.mic?.getTracks().every((t) => t.readyState === "ended"))
    assert.deepEqual(await page.evaluate(() => globalThis.recorders.filter((r) => r.state !== "inactive").length), 0)
    assert.deepEqual(errors, [])
  })
})

/** Opens a page whose `tasks.create` waits: `answer(exit)` answers it, with the server's own answer for undefined. */
async function heldCreate(page) {
  let answer
  const promise = new Promise((resolve) => (answer = resolve))
  const calls = await routeRpc(page, (r) => (r.tag === "tasks.create" ? promise : undefined))
  return { answer, asked: () => eventually(() => assert.ok(calls.some((c) => c.tag === "tasks.create"))) }
}

test("what follows a task's making is done with the dialog closed meanwhile", async () => {
  const pen = await server.rpc("pens.create", { pen: { profile_id: profile.id, name: "Slow" } })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const create = await heldCreate(page)
    await ui.run(["goto /profile/Default", `eval localStorage.setItem('ia.newTask.project', '${shop.id}')`, "click role=tab[name=/^Slow/]"])
    await ui.run(["click New task", "wait New task in Shop", "type Made slowly !haiku in:DEP", "press Space", "wait New task in Depot"])
    const drafts = () =>
      page.evaluate(() => Object.entries(localStorage).filter(([k, v]) => k.startsWith("ia.newTask.draft.") && v.includes("Made slowly")).length)
    await eventually(async () => assert.equal(await drafts(), 1))
    await ui.run(["press Control+Enter"])
    await create.asked()
    await page.locator("[data-modal] button[aria-label=Close]").click()
    await ui.run(["gone [data-modal]"])
    create.answer()
    await eventually(async () => {
      const made = (await inProject(depot)).find((t) => t.description === "Made slowly")
      assert.equal(made?.pen_id, pen.id)
    })
    await eventually(async () => {
      assert.equal(await drafts(), 0)
      assert.equal(await kept(page, `ia.newTask.model.${depot.id}`), "haiku")
      assert.equal(await kept(page, "ia.newTask.project"), depot.id)
    })
  })
})

const depotDraft = (page) => kept(page, `ia.newTask.draft.${depot.id}`)

// React's page says nothing of it, and takes away whatever draft is there.
test.skipIf(UI !== "gpui")("a task that couldn't be made with the dialog closed says so, and another's draft stays", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const create = await heldCreate(page)
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot", "type Never made", "press Control+Enter"])
    await create.asked()
    await ui.run(["press Escape", "gone [data-modal]"])
    create.answer(failure({ _tag: "Invalid", field: "project_id", reason: "the project is closed" }))
    await ui.run(["wait the project is closed"])
    assert.match(await depotDraft(page), /Never made/)
    // It's there to try again with.
    await ui.run(["click New task", "wait New task in Depot"])
    assert.equal(await page.evaluate(value), "Never made")
  })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const create = await heldCreate(page)
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot", "type The first", "press Control+Enter"])
    await create.asked()
    await ui.run(["press Escape", "gone [data-modal]", "click New task", "wait New task in Depot", "press Control+a", "type The second"])
    await eventually(async () => assert.match(await depotDraft(page), /The second/))
    create.answer()
    await ui.run(["wait The first"])
    assert.match(await depotDraft(page), /The second/)
    assert.equal(await page.evaluate(value), "The second")
  })
})

test("without a speech model, the microphone goes to Settings to get one", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await withSpeech(page, "", null)
    await ui.run([`goto /p/${depot.id}`, "click New task", "wait New task in Depot"])
    await page.locator("[data-modal] button[title^='Set up dictation']").click()
    await page.waitForURL(/\/settings\/voice/)
  })
})

test("files and Asana tasks stay behind when an in: moves the task to another host", async () => {
  const remote = startServer("--fake-claude")
  try {
    const theirs = await makeProfile(remote, "Default")
    await makeProject(remote, theirs, "Faraway", "FAR")
    const link = await server.rpc("hub.hosts.add", { url: remote.url, token: remote.token })
    await server.rpc("hub.hosts.update", { id: link.id, name: "remote" })
    await eventually(async () => assert.ok((await server.rpc("hub.hosts.list")).find((h) => h.id === link.id)?.connected), 20000)
    await withBrowser(server, { timeout: 20000 }, async (ui) => {
      const { page } = ui
      const asana = { provider: "asana", id: "1", url: "https://app.asana.com/0/0/1", title: "Reprice the range" }
      const draft = { v: 2, description: "Reprice", files: [], links: [asana] }
      await ui.run([
        "goto /profile/Default",
        `eval localStorage.setItem('ia.newTask.project', '${depot.id}')`,
        `eval localStorage.setItem('ia.newTask.draft.${depot.id}', ${JSON.stringify(JSON.stringify(draft))})`,
        "goto /profile/Default",
        "wait Faraway",
        "click New task",
        "wait New task in Depot",
        "wait Reprice the range",
      ])
      await page.locator("[data-modal] input[type=file]").setInputFiles({ name: "prices.txt", mimeType: "text/plain", buffer: Buffer.from("1") })
      await ui.run(["wait prices.txt", "press Control+End", "press Space"])
      const saved = () => page.evaluate((k) => JSON.parse(localStorage.getItem(k)), `ia.newTask.draft.${depot.id}`)
      await eventually(async () => assert.equal((await saved()).files.length, 1))
      // To another project on this host, they go along.
      await ui.run(["type in:SHOP", "press Space", "wait New task in Shop", "wait prices.txt", "wait Reprice the range"])
      // To another host, they don't: the file isn't there, nor its profile's Asana.
      await ui.run(["type in:FAR", "press Space", "wait New task in Faraway (remote)", "gone prices.txt", "gone Reprice the range"])
      await eventually(async () => {
        const d = await saved()
        assert.deepEqual([d.files, d.links], [[], []])
      })
    })
  } finally {
    remote.stop()
  }
})
