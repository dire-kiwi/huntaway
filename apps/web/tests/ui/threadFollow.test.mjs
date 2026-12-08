// What a thread scrolls to and links to (HE-141): a subagent's own thread opens at its latest and follows it, "Show in
// thread" opens the finished turn a subagent is folded in, a question asked while the thread is scrolled up leaves it
// there, and the links of a published document and of the pull request an agent waits on.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, replies, seedBoard, seedThread, startServer, threadScroller, withBrowser } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

let server, board
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
})
afterAll(() => server?.stop())

const newTask = (title) => server.rpc("tasks.create", { task: { project_id: board.project.id, title, status: "in_review" } })

/** Where the page's thread is scrolled to, and how far from its end. */
const scrolledAt = (page) =>
  threadScroller(page).evaluate((el) => ({ top: Math.round(el.scrollTop), gap: Math.round(el.scrollHeight - el.scrollTop - el.clientHeight) }))

const scrollTo = (page, top) =>
  threadScroller(page).evaluate((el, y) => {
    el.scrollTop = y
    el.dispatchEvent(new Event("scroll"))
  }, top)

const subagent = (id, description, status = "completed") => ({
  id,
  type: "tool_call",
  name: "Agent",
  kind: "subagent",
  input: { description, prompt: "Look at every file." },
  title: description,
  status,
  ...(status === "completed" ? { result: { content: "Done" } } : {}),
  subagent: { status },
})

/** A thread's last seq, for the events pushed after it. */
const seqOf = (items, requests = []) => items.length + requests.length

/** A message of the subagent A1's. */
const found = (n) => ({ id: `legacy:${200 + n}:0`, type: "assistant_message", text: `Found ${n}`, parent_id: "A1" })

test("a subagent's own thread opens at its latest, follows it, and leaves the main one where it was", async () => {
  const task = await newTask("Follow the subagent")
  const items = [...replies(40), subagent("A1", "Read it all", "running"), ...Array.from({ length: 60 }, (_, i) => found(i)), ...replies(40, 40)]
  seedThread(server, task, items)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const { push } = await routeSockets(page)
    let seq = seqOf(items)
    const say = (n) => push({ type: "item.added", thread_id: task.id, seq: ++seq, item: found(n) }, "threads.watch")
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Reply 79"])
    const open = page.locator("[aria-label='Open subagent thread']")
    await scrollTo(page, 900)
    const row = page.locator("[data-tool-row]", { hasText: "Read it all" })
    await row.scrollIntoViewIfNeeded()
    assert.equal(await open.getAttribute("title"), "Open its thread")
    const left = await scrolledAt(page)
    assert.ok(left.gap > 500, JSON.stringify(left))
    await open.click()
    await ui.run(["wait Found 59", "wait Show in thread"])
    assert.equal(await page.getByTitle("Back to the main thread (Esc)").count(), 1)
    await eventually(async () => assert.ok((await scrolledAt(page)).gap < 2, "it opens at its end"))
    const opened = await scrolledAt(page)
    assert.ok(opened.top > 500, JSON.stringify(opened))
    // What it says next is followed.
    for (const n of [60, 61, 62, 63]) say(n)
    await ui.run(["wait Found 63"])
    await eventually(async () => {
      const at = await scrolledAt(page)
      assert.ok(at.gap < 2 && at.top > opened.top, JSON.stringify(at))
    })
    // Scrolled up, it stays.
    await scrollTo(page, 100)
    say(64)
    await ui.run(["wait Found 64"])
    assert.equal((await scrolledAt(page)).top, 100)
    await page.getByTitle("Back to the main thread (Esc)").click()
    await ui.run(["gone Show in thread"])
    await eventually(async () => assert.ok(Math.abs((await scrolledAt(page)).top - left.top) <= 2, JSON.stringify([left, await scrolledAt(page)])))
  })
})

test("show in thread opens the finished turn a subagent is folded in", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["fold_turns"] } })
  try {
    const task = await newTask("A folded subagent")
    seedThread(server, task, [
      { id: "legacy:101", type: "user_message", text: "Look around." },
      { id: "legacy:102:0", type: "assistant_message", text: "Starting one." },
      subagent("A1", "Read it all"),
      { id: "legacy:103:0", type: "assistant_message", text: "Found by the subagent.", parent_id: "A1" },
      { id: "legacy:104:0", type: "assistant_message", text: "All read." },
      { id: "legacy:104:result", type: "turn_result", ok: true, duration_ms: 5000, metadata: { num_turns: 2 } },
      ...replies(40, 200),
    ])
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      const turn = page.locator("[data-folded-turn]")
      await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Reply 239", "click css=[data-subagents] button:has-text('Read it all')"])
      await ui.run(["wait Found by the subagent.", "click Show in thread", "gone Show in thread", "wait Found by the subagent."])
      assert.equal(await turn.getAttribute("aria-expanded"), "true")
      // On screen, its row opened.
      const said = page.getByText("Found by the subagent.", { exact: true })
      await eventually(async () => {
        const shown = await said.evaluate((e) => {
          const [r, s] = [e.getBoundingClientRect(), e.closest(".overflow-y-auto").getBoundingClientRect()]
          return r.height > 0 && r.top >= s.top && r.bottom <= s.bottom
        })
        assert.ok(shown, "the subagent's row isn't scrolled to")
      })
    })
  } finally {
    await server.rpc("host.updateSettings", { patch: { experiments: [] } })
  }
})

test("a question asked while the thread is scrolled up leaves it there", async () => {
  const task = await newTask("Asked meanwhile")
  const items = replies(80)
  seedThread(server, task, items)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const { push } = await routeSockets(page)
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Reply 79"])
    await scrollTo(page, 600)
    const before = (await scrolledAt(page)).top
    const card = { subject_id: "s", question_id: "q1", number: 1, objectives: ["O1"], final: false, options: null, starter: null, language: null, kind: "read" }
    const request = {
      id: "legacy:900",
      type: "question",
      questions: [
        { id: "q", question: "What does it return?", options: [{ label: "Hint" }, { label: "I don't know" }], multi_select: false, allow_other: true },
      ],
      metadata: { call_id: "call-1", quiz: card },
      created_at: "2026-11-29T09:00:01.000Z",
    }
    push({ type: "request.opened", thread_id: task.id, seq: seqOf(items) + 1, request }, "threads.watch")
    await page.getByRole("group", { name: "Question 1" }).waitFor()
    const after = await scrolledAt(page)
    assert.equal(after.top, before)
    assert.ok(after.gap > 500, JSON.stringify(after))
    // Its box is there, and typing in it goes to it.
    const box = page.getByRole("textbox", { name: "Your answer" })
    await box.click()
    await page.keyboard.type("A number")
    assert.equal(await box.inputValue(), "A number")
    await eventually(async () => assert.ok((await scrolledAt(page)).gap < 80))
  })
})

const publish = (id, input, content, status = "completed") => ({
  id,
  type: "tool_call",
  name: "mcp__docs__publish_document",
  kind: "mcp",
  input,
  status,
  result: { content },
})

test("a published document is linked under its call, and opens in the board", async () => {
  const task = await newTask("Publishes a document")
  const doc = "/docs/p1/d/the-plan/-/v/3/"
  const result = JSON.stringify({ slug: "the-plan", version: 3, url: "http://127.0.0.1:1/docs/p1/d/the-plan/", version_url: `http://127.0.0.1:1${doc}` })
  seedThread(server, task, [
    publish("d1", { title: "The plan" }, result),
    publish("d2", {}, result),
    publish("d3", { title: "Refused" }, "A page has no title", "failed"),
  ])
  await withBrowser(server, { allowErrors: [/docs/] }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Open “The plan” (v3) in Docs", "wait Open “the-plan” (v3) in Docs"])
    const links = page.locator("a", { hasText: "in Docs" })
    assert.equal(await links.count(), 2)
    assert.equal(await links.first().getAttribute("href"), doc)
    await links.first().click()
    await page.waitForURL((u) => u.pathname.startsWith("/docs/p1/d/the-plan/-/v/3"))
  })
})

test("a waiting agent's thread says what for, with the pull request it watches", async () => {
  const task = await newTask("Waits for a pull request")
  const other = await newTask("Waits for nothing named")
  for (const t of [task, other]) seedThread(server, t, replies(2))
  const wait = { since: new Date().toISOString(), until: new Date(Date.now() + 1800_000).toISOString(), tasks: [], call_id: "call", run_id: "run" }
  const pull_request = { url: "https://github.com/o/r/pull/12", repo: "o/r", number: 12, events: ["checks_failed"] }
  const waits = { [task.id]: { ...wait, reason: "CI on the branch", pull_request }, [other.id]: { ...wait, reason: null } }
  const dress = (t) => (waits[t.id] ? { ...t, running: true, agent_wait: waits[t.id] } : t)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await routeSockets(page, {
      rewrite: (tag, value) => (tag === "board.watch" && value.type === "snapshot" ? { ...value, tasks: value.tasks.map(dress) } : value),
    })
    const thread = page.locator("[data-thread]")
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Reply 1"])
    const link = thread.locator("a", { hasText: "watching #12" })
    await link.waitFor()
    assert.equal(await link.getAttribute("href"), "https://github.com/o/r/pull/12")
    const title = /^(Waiting: )?CI on the branch · until .* · or until o\/r#12 has failed checks, or is merged or closed$/
    assert.match(await thread.locator("[title*='or until o/r#12']").first().getAttribute("title"), title)
    assert.match((await thread.innerText()).replace(/\s+/g, " "), /Waiting: CI on the branch · watching #12/)
    await ui.run([`goto /p/${board.project.id}?task=${other.id}`, "wait Waiting…"])
    assert.match(await thread.locator("[title^='Waiting · until']").first().getAttribute("title"), /^Waiting · until /)
  })
})
