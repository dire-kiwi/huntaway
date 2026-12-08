// HE-130: learning on the web (docs/plan/16-learning.md, The web). Nothing shows while the `learning` experiment is off.
// With it on: a subject made from the project's Learn page (linked from its sidebar row) opens its page, its thread with
// its objectives beside it; the fake agent's quiz (`fake-quiz`) asks each kind of card (a text box, a monospace box
// with the starter code in it, Pick's chips), a Hint opens the card again with the hint, I don't know is marked wrong,
// and answering on the cards gets it to known. A second subject of the project, made at the same time, is left as it
// was, is listed with it on the profile's Learn page, and is removed from its page after asking.
import assert from "node:assert/strict"
import { existsSync, readFileSync } from "node:fs"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProject, pick, pickedValue, seedAgentBoard, seedThread, startServer, withBrowser } from "./harness.mjs"

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
})
afterAll(() => server?.stop())

/** What the agent takes, at most, to answer a card. */
const TURN = 20_000

test("nothing of it shows while the experiment is off", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, "wait Demo"])
    assert.equal(await page.getByRole("button", { name: "Learn Demo" }).count(), 0)
    assert.equal(await page.getByRole("button", { name: "Learn", exact: true }).count(), 0)
    await ui.run([`goto /p/${board.project.id}/learn`, "wait Learning is an experiment"])
    assert.equal(await page.getByRole("button", { name: "New subject" }).count(), 0)
  })
})

test("a subject from the Learn page, quizzed on every kind of card to known; another left alone, then removed", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  // The second subject, made first: its first question waits, unanswered, all along.
  const other = await server.rpc("learning.create", { subject: { project_id: board.project.id, name: "Demo: the runtime", scope: "fake-quiz: the runtime" } })
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    const cards = page.getByRole("group", { name: /^Question \d+$/ })
    const open = page.getByRole("group", { name: /^Question \d+$/ }).filter({ has: page.getByRole("button", { name: "Answer", exact: true }) })
    const aside = page.getByTestId("subject-aside")

    // The project's row links its Learn page; New subject makes one and opens its page.
    await ui.run([
      `goto /p/${board.project.id}`,
      "wait Demo",
      "hover role=button[name='DEM Demo']",
      "click role=button[name='Learn Demo']",
      "wait Demo: the runtime",
    ])
    await ui.run(["click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    await page.getByRole("textbox", { name: "Name" }).fill("Demo: the language")
    await page.getByRole("textbox", { name: "What it should cover, and what for" }).fill("fake-quiz: read and write charts")
    await page.getByRole("button", { name: "Start learning" }).click()
    await page.waitForURL(/\/learn\/[^/]+$/)
    const subjectUrl = new URL(page.url()).pathname

    // Q1, Predict: a text box. The agent's working is folded, its running turn's too.
    await open.waitFor({ timeout: TURN })
    assert.match(await open.innerText(), /Q1\s*· Predict/)
    assert.equal(await open.getByRole("textbox", { name: "Your answer" }).count(), 1)
    assert.ok((await page.locator("[data-folded-turn]").count()) > 0, "the working is folded")
    assert.equal(await page.locator("[data-tool-row]").count(), 0, "no tool call shows unfolded")
    // Opened, the steps show.
    await page.locator("[data-folded-turn]").first().click()
    await page.locator("[data-tool-row]").first().waitFor()
    await page.locator("[data-folded-turn]").first().click()
    await open.getByRole("textbox", { name: "Your answer" }).fill("It ends in Done")
    await open.getByRole("button", { name: "Answer", exact: true }).click()
    const q1 = cards.first()
    await q1.getByText("correct", { exact: true }).waitFor({ timeout: TURN })
    await q1.getByTestId("quiz-marked").waitFor()
    await aside.getByText("1 shaky · 1 new").waitFor()

    // Q2, Write: a monospace box with the starter code in it, where Tab indents. A hint opens it again with the hint.
    await page.getByText("fake-quiz: a write question on O2.").first().waitFor({ timeout: TURN })
    const code = open.getByRole("textbox", { name: "Your code" })
    await code.waitFor()
    assert.equal(await code.inputValue(), "machine Fake {}")
    assert.match(await code.evaluate((el) => getComputedStyle(el).fontFamily), /mono/i)
    await code.click()
    await page.keyboard.press("End")
    await page.keyboard.press("Enter")
    await page.keyboard.press("Tab")
    await page.keyboard.type("state Open")
    assert.equal(await code.inputValue(), "machine Fake {}\n  state Open")
    // What's typed is kept by the question: the card drawn again (here, the page loaded again) starts from it…
    const drafts = () =>
      page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("ia.quiz.draft.") && JSON.parse(localStorage.getItem(k) ?? "null") !== null))
    await eventually(async () => assert.equal((await drafts()).length, 1))
    await page.reload()
    await open.getByRole("textbox", { name: "Your code" }).waitFor()
    assert.equal(await open.getByRole("textbox", { name: "Your code" }).inputValue(), "machine Fake {}\n  state Open")
    // …and so does the card the agent opens again with a hint.
    await open.getByRole("button", { name: "Hint" }).click()
    await page.getByTestId("quiz-hint").waitFor({ timeout: TURN })
    await cards.getByText("hint asked for").waitFor()
    assert.match(await open.innerText(), /fake hint for Q2/)
    assert.equal(await open.getByRole("textbox", { name: "Your code" }).inputValue(), "machine Fake {}\n  state Open")
    // I don't know: an answer, marked wrong. Answered, the draft is gone.
    await open.getByRole("button", { name: "I don't know" }).click()
    await cards.getByText("wrong", { exact: true }).waitFor({ timeout: TURN })
    await eventually(async () => assert.deepEqual(await drafts(), []))

    // On to known, answering each card as its kind wants; Pick's options are chips.
    const kinds = new Set()
    for (let i = 0; i < 12 && !(await aside.getByText("Known", { exact: true }).isVisible()); i++) {
      await Promise.race([open.waitFor({ timeout: TURN }), aside.getByText("Known", { exact: true }).waitFor({ timeout: TURN })])
      if (!(await open.count())) break
      const head = await open.innerText()
      const kind = /· (Pick|Predict|Read|Write|Final task)/.exec(head)?.[1]
      kinds.add(kind)
      const chips = open.getByRole("radio")
      if (await chips.count()) {
        assert.deepEqual(await chips.allInnerTexts(), ["Idle", "Checkout", "Done"])
        await chips.nth(2).click()
        assert.equal(await chips.nth(2).getAttribute("aria-checked"), "true")
      } else {
        const box = open.getByRole("textbox")
        await box.fill(`${await box.inputValue()}\nstate Closed`)
      }
      const number = /Q(\d+)/.exec(head)?.[1]
      await open.getByRole("button", { name: "Answer", exact: true }).click()
      await page
        .getByRole("group", { name: `Question ${number}` })
        .getByText(/^(correct|waiting for the mark)$/)
        .first()
        .waitFor({ timeout: TURN })
    }
    assert.ok(kinds.has("Pick"), `a Pick question was asked (${[...kinds].join(", ")})`)
    await aside.getByText("Known", { exact: true }).waitFor({ timeout: TURN })
    await aside.getByText("2 solid").waitFor()
    // An objective opened lists its questions, with the answers, the marks and the feedback.
    await aside.getByRole("button", { name: /^O1 / }).click()
    await aside.getByLabel("Q1").getByText("It ends in Done").waitFor()
    await aside.getByLabel("Q1").getByText("fake: right", { exact: false }).waitFor()

    // The Learn page: this one known, the other as it was.
    await ui.run([`goto /p/${board.project.id}/learn`, "wait Demo: the language"])
    const row = (name) => page.getByRole("listitem", { name })
    await row("Demo: the language").getByText("Known").waitFor()
    await row("Demo: the language").getByTestId("levels").getByText("2 solid").waitFor()
    await row("Demo: the runtime").getByText("Learning").waitFor()
    await row("Demo: the runtime").getByTestId("levels").getByText("2 new").waitFor()
    const untouched = await server.rpc("learning.subject", { id: other.id })
    assert.deepEqual(untouched.subject.levels, { new: 2, shaky: 0, solid: 0 })
    assert.deepEqual(
      untouched.questions.map((q) => [q.number, q.answer, q.mark]),
      [[1, null, null]],
    )

    // The profile's Learn page lists both, with their project.
    await ui.run(["click role=button[name='Learn'] >> nth=0", "wait Demo: the language", "wait Demo: the runtime"])
    assert.equal(new URL(page.url()).pathname, "/profile/Default/learn")

    // Removing the other asks first, and leaves this one whole.
    await ui.run([
      `goto /p/${board.project.id}/learn/${other.id}`,
      "wait Remove subject",
      "click Remove subject",
      "wait role=dialog[name='Remove Demo: the runtime?']",
    ])
    await page.getByRole("dialog").getByRole("button", { name: "Remove" }).click()
    await page.waitForURL(new RegExp(`/p/${board.project.id}/learn$`))
    await ui.run(["wait Demo: the language", "gone Demo: the runtime"])
    await eventually(async () =>
      assert.deepEqual(
        (await server.rpc("learning.subjects", { project_id: board.project.id })).map((s) => s.name),
        ["Demo: the language"],
      ),
    )
    // A learning thread's own link opens its subject's page.
    const thread = (await server.rpc("learning.subjects", { project_id: board.project.id }))[0].task_id
    await ui.run([`goto /t/${thread}`])
    await page.waitForURL((u) => u.pathname === subjectUrl)
  })
})

// HE-135: a subject needn't be a part of a project. It's made from the profile's Learn page, where New subject offers
// "No project" first, and learnt in a thread in no project, off the profile's board.
test("a subject of no project: made from the profile's Learn page, quizzed on its own page, off the profile's board", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    const open = page.getByRole("group", { name: /^Question \d+$/ }).filter({ has: page.getByRole("button", { name: "Answer", exact: true }) })
    const aside = page.getByTestId("subject-aside")
    await ui.run(["goto /profile/Default/learn", "click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    const dialog = page.getByRole("dialog", { name: "New subject" })
    // No project is what it offers first, then the profile's projects.
    const where = dialog.getByRole("combobox", { name: "Project" })
    assert.equal((await where.innerText()).trim(), "No project")
    await where.click()
    assert.deepEqual(await page.getByRole("option").allInnerTexts(), ["No project", "Demo"])
    await page.getByRole("option", { name: "No project" }).click()
    await dialog.getByRole("textbox", { name: "Name" }).fill("Rocket engines")
    await dialog.getByRole("textbox", { name: "What it should cover, and what for" }).fill("fake-quiz: the cycles")
    await dialog.getByRole("button", { name: "Start learning" }).click()
    await page.waitForURL(/\/profile\/Default\/learn\/[^/]+$/)
    const subjectUrl = new URL(page.url()).pathname

    // Its thread with its objectives beside it; its first card answered and marked.
    await open.waitFor({ timeout: TURN })
    await open.getByRole("textbox", { name: "Your answer" }).fill("Staged combustion")
    await open.getByRole("button", { name: "Answer", exact: true }).click()
    await aside.getByText("1 shaky · 1 new").waitFor({ timeout: TURN })
    const subject = (await server.rpc("learning.subjects", { profile_id: board.profile.id })).find((s) => s.name === "Rocket engines")
    assert.equal(subject.project_id, null)
    const thread = await server.rpc("tasks.get", { id: subject.task_id })
    assert.deepEqual([thread.key, thread.project_id, thread.task_type], ["S-1", null, "learning"])

    // Its breadcrumb goes back to the profile's Learn page, which lists it as of no project.
    await page.getByRole("button", { name: "Default · Learn" }).click()
    await page.waitForURL((u) => u.pathname === "/profile/Default/learn")
    const row = page.getByRole("listitem", { name: "Rocket engines" })
    await row.getByText("No project").waitFor()
    await row.getByTestId("levels").getByText("1 shaky · 1 new").waitFor()
    // A second of its name is refused, and said so.
    await ui.run(["click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    await dialog.getByRole("textbox", { name: "Name" }).fill("rocket engines")
    await dialog.getByRole("button", { name: "Start learning" }).click()
    await dialog.getByText("You have a subject called that already.").waitFor()
    await dialog.getByRole("button", { name: "Cancel" }).click()

    // Its thread isn't on the profile's board, where a scratch task in no project is.
    await server.rpc("tasks.create", { task: { profile_id: board.profile.id, task_type: "scratch", title: "A scratch one", status: "in_review" } })
    await ui.run(["goto /profile/Default", "wait A scratch one"])
    assert.equal(await page.getByText("Rocket engines").count(), 0)
    // Its own link opens its subject's page; Continue does too.
    await ui.run([`goto /t/${subject.task_id}`])
    await page.waitForURL((u) => u.pathname === subjectUrl)
    await aside.waitFor()

    // Removed from its page, after asking: back on the profile's Learn page, without it.
    await ui.run(["click Remove subject", "wait role=dialog[name='Remove Rocket engines?']"])
    await page.getByRole("dialog").getByRole("button", { name: "Remove" }).click()
    await page.waitForURL((u) => u.pathname === "/profile/Default/learn")
    await ui.run(["gone Rocket engines"])
    await eventually(async () => assert.equal(await server.rpc("tasks.get", { id: subject.task_id }).catch(() => null), null))
  })
})

/** A quiz question's card as the board opens it (`learning/Quiz.ts`): a board question whose metadata is the card. */
const quizRequest = (n, card, prompt, resolution) => ({
  id: `legacy:${n}`,
  type: "question",
  questions: [
    {
      id: "q",
      question: prompt,
      options: [...(card.options ?? []), "Hint", "I don't know"].map((label) => ({ label })),
      multi_select: false,
      allow_other: true,
    },
  ],
  metadata: {
    call_id: `call-${n}`,
    quiz: { subject_id: "s", question_id: `q${n}`, number: n, objectives: ["O1"], final: false, options: null, starter: null, language: null, ...card },
  },
  created_at: `2026-11-29T09:00:0${n}.000Z`,
  ...(resolution ? { resolution } : {}),
})

test("a card's prompt has its code highlighted; cards closed without an answer say so", async () => {
  const task = await server.rpc("tasks.create", { task: { project_id: board.project.id, title: "Cards", status: "in_review" } })
  const prompt = 'Why doesn\'t this compile?\n\n```rust\nfn main() {\n    let x: u32 = "one";\n}\n```'
  seedThread(
    server,
    task,
    [],
    [
      quizRequest(1, { kind: "read" }, "What does `run` return?", { outcome: "cancel", message: "Not answered" }),
      quizRequest(2, { kind: "pick", options: ["A", "B"] }, "Which?", { outcome: "cancel", message: "A hint was given: answer on the card below" }),
      quizRequest(3, { kind: "fix", starter: "fn main() {}", language: "rust", hint: "Look at the type" }, `${prompt}\n\n**Hint:** Look at the type`),
    ],
  )
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Why doesn't this compile?"])
    const card = (n) => page.getByRole("group", { name: `Question ${n}` })
    await card(1).getByText("not answered").waitFor()
    await card(2).getByText("hint given below").waitFor()
    // The prompt's code, highlighted in its language; the hint below it, not in the prompt; the starter in a monospace box.
    const code = card(3).locator('pre[data-lang="rust"]')
    await code.waitFor()
    await eventually(async () => assert.ok((await code.locator("span[style*='color']").count()) > 1, "the code is coloured"))
    assert.match(await code.innerText(), /let x: u32 = "one";/)
    await card(3).getByTestId("quiz-hint").getByText("Look at the type").waitFor()
    assert.equal(await card(3).getByText("**Hint:**").count(), 0)
    assert.equal(await card(3).getByRole("textbox", { name: "Your code" }).inputValue(), "fn main() {}")
    // Answer is off until the code is changed from the starter.
    assert.equal(await card(3).getByRole("button", { name: "Answer", exact: true }).isDisabled(), true)
  })
})

test("a subject's page shows its agent's subagents above the subject, as the key items do", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  const subject = await server.rpc("learning.create", {
    subject: { project_id: board.project.id, name: "Demo: subagents", scope: "fake-subagent: read widely" },
  })
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}/learn/${subject.id}`, "wait Remove subject"])
    const column = page.locator("[data-key-items]")
    await column.getByText("Look around").waitFor({ timeout: TURN })
    await column.getByTestId("subject-aside").waitFor()
  })
})

// HE-134
test("a subject's two models: its thread's own, and the one its guide and questions are built on", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  /** The fake agent's launches (its arguments and prompt), which it logs. */
  const launches = () => {
    const log = `${server.dataDir}/fake-claude.log`
    return existsSync(log)
      ? readFileSync(log, "utf8")
          .split("\n")
          .filter(Boolean)
          .map((line) => JSON.parse(line))
      : []
  }
  const BUILD = '[role=combobox][title="Model for the guide and questions"]'
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}/learn`, "click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    const dialog = page.getByRole("dialog", { name: "New subject" })
    await dialog.getByRole("textbox", { name: "Name" }).fill("Demo: two models")
    await dialog.getByRole("textbox", { name: "What it should cover, and what for" }).fill("fake-quiz: two models")
    // Neither is picked to start with: the thread inherits its model, and builds for itself.
    const threadModel = dialog.locator('[role=combobox][title="Thread\'s model"]')
    assert.deepEqual([await pickedValue(threadModel), await pickedValue(dialog.locator(BUILD))], ["", ""])
    assert.match(await dialog.locator(BUILD).innerText(), /Same as the thread/)
    await pick(threadModel, "sonnet")
    await pick(dialog.locator(BUILD), "opus")
    await dialog.getByRole("button", { name: "Start learning" }).click()
    await page.waitForURL(/\/learn\/[^/]+$/)
    const id = new URL(page.url()).pathname.split("/").pop()
    const made = await server.rpc("learning.subject", { id })
    assert.equal(made.subject.build_model, "opus")
    assert.equal((await server.rpc("tasks.get", { id: made.subject.task_id })).model, "sonnet")
    // Its agent runs on the thread's model, with the builder (a subagent) on the other.
    const launch = await eventually(() => {
      const found = launches().find((l) => String(l.prompt).includes("Demo: two models") && l.args.includes("--agents"))
      assert.ok(found, "the thread's agent was launched with its builder")
      return found
    }, TURN)
    assert.equal(launch.args[launch.args.indexOf("--model") + 1], "sonnet")
    const agents = JSON.parse(launch.args[launch.args.indexOf("--agents") + 1])
    assert.deepEqual([Object.keys(agents), agents["learning-builder"].model], [["learning-builder"], "opus"])
    // The subject's column has the builder's model, and the thread's own is beside its message box.
    const built = page.getByTestId("subject-aside").locator(BUILD)
    await built.waitFor()
    assert.equal(await pickedValue(built), "opus")
    assert.equal(await pickedValue(page.locator('[role=combobox][title="Model"]')), "sonnet")
    // Changed there, it's the subject's from then on; "Same as the thread" clears it.
    await pick(built, "haiku")
    await eventually(async () => assert.equal((await server.rpc("learning.subject", { id })).subject.build_model, "haiku"))
    await eventually(async () => assert.equal(await pickedValue(built), "haiku"))
    await pick(built, { label: "Same as the thread" })
    await eventually(async () => assert.equal((await server.rpc("learning.subject", { id })).subject.build_model, null))
  })
})

// HE-138: New subject sets its thread's effort, and may give it other projects of the profile to read (none to start
// with). Its thread runs on that effort, with those projects' repositories.
test("a new subject's effort and the other projects it reads", async () => {
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  const shop = await makeProject(server, board.profile, "Shop", "SHP")
  const launches = () => {
    const log = `${server.dataDir}/fake-claude.log`
    return existsSync(log)
      ? readFileSync(log, "utf8")
          .split("\n")
          .filter(Boolean)
          .map((line) => JSON.parse(line))
      : []
  }
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    await ui.run(["goto /profile/Default/learn", "click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    const dialog = page.getByRole("dialog", { name: "New subject" })
    const reads = dialog.getByRole("group", { name: "Projects to read" })
    // Of no project, it may read any of the profile's; none is picked to start with.
    assert.deepEqual(await reads.getByRole("button").allInnerTexts(), ["DEM\nDemo", "SHP\nShop"])
    assert.equal(await reads.locator("[aria-pressed=true]").count(), 0)
    // In a project, the others.
    await pick(dialog.getByRole("combobox", { name: "Project" }), { label: "Demo" })
    assert.deepEqual(await reads.getByRole("button").allInnerTexts(), ["SHP\nShop"])
    await pick(dialog.getByRole("combobox", { name: "Project" }), { label: "No project" })
    await reads.getByRole("button", { name: /Shop/ }).click()
    assert.equal(await reads.getByRole("button", { name: /Shop/ }).getAttribute("aria-pressed"), "true")
    const effort = dialog.getByRole("combobox", { name: "Thread's effort" })
    assert.equal(await pickedValue(effort), "")
    await pick(effort, "high")
    await dialog.getByRole("textbox", { name: "Name" }).fill("Effect in the shop")
    await dialog.getByRole("textbox", { name: "What it should cover, and what for" }).fill("fake-quiz: effect")
    await dialog.getByRole("button", { name: "Start learning" }).click()
    await page.waitForURL(/\/profile\/Default\/learn\/[^/]+$/)
    const id = new URL(page.url()).pathname.split("/").pop()
    const made = await server.rpc("learning.subject", { id })
    assert.deepEqual(made.subject.projects, [shop.id])
    assert.equal((await server.rpc("tasks.get", { id: made.subject.task_id })).effort, "high")
    const launch = await eventually(() => {
      const found = launches().find((l) => String(l.prompt).includes("Effect in the shop"))
      assert.ok(found, "the thread's agent was launched")
      return found
    }, TURN)
    assert.equal(launch.args[launch.args.indexOf("--effort") + 1], "high")
    assert.ok(launch.args.includes(shop.repo_path), "it reads the shop's repository")
  })
})
