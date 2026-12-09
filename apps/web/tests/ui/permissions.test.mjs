import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeTask, pick, seedBoard, startServer, withBrowser } from "./harness.mjs"

// What agents ask, answered from the cards in the thread (the old questions.test.mjs's AskUserQuestion and plan cases,
// and the permission card's buttons): a test server whose agent is the fake `claude`, which asks for permission on its
// output for "fake-ask-permission", "fake-ask-question" and "fake-ask-plan" in its prompt and says in its reply what each
// answer was. The old checks answered from a thread fed by the page (`routeThread`) and caught what the cards sent;
// these answer a live agent and read its reply.
//
// The board's own request_user_input card is asked with "fake-board-call request_user_input <JSON>" and answered as the
// user's message. Not ported: keys in a task dialog over the page (the dialog comes with the task modal), several
// answers and answered cards of the board's question, late answers and "moved on" (the server's tests have them).

let server, board
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedBoard(server)
})
afterAll(() => server?.stop())

/** A task whose agent was asked `text`, and what its thread shows of it. */
async function asking(title, text) {
  const task = await makeTask(server, board.project, { title })
  await server.rpc("tasks.send", { id: task.id, text })
  return task
}

/** The agent's reply, once it has said what each answer was. */
const reply = (page) => page.getByText(/\(permission /).first()

test("a permission is allowed, a question answered with a key, a plan approved into a mode", async () => {
  const task = await asking("Ask everything", "Please fake-ask-permission, fake-ask-question and fake-ask-plan")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Claude wants to use", "wait Always allow Bash for this thread", "click Allow"])
    // The question: keys 1-9 pick (a lone question's pick answers it), not while typing.
    await ui.run(["wait Claude asks", "click css=[aria-label='Questions from Claude'] >> text=Which one?", "press 2"])
    await ui.run(["wait Plan ready for approval", "wait Do a fake thing"])
    assert.equal(await page.getByRole("radio", { name: "b" }).getAttribute("aria-checked"), "true")
    await pick(page.getByLabel("Mode to continue in"), "acceptEdits")
    await ui.run(["click Approve", "wait Continued in Accept edits"])
    const said = await reply(page).textContent()
    assert.match(said, /permission Bash: allow/)
    assert.match(said, /permission AskUserQuestion: allow \{"Which one\?":"b"\}/)
    assert.match(said, /permission ExitPlanMode: allow \[\{"type":"setMode","mode":"acceptEdits","destination":"session"\}\]/)
    await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).permission_mode, "acceptEdits"))
  })
})

test("a permission is denied, questions are dismissed, a plan is sent back with feedback", async () => {
  const task = await asking("Turn it down", "Please fake-ask-permission, fake-ask-question and fake-ask-plan")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Claude wants to use", "click Deny"])
    await ui.run(["wait Claude asks", "click Dismiss", "wait dismissed"])
    await ui.run(["wait Plan ready for approval", "click Keep planning", "click What should change in the plan", "type Add tests too", "press Control+Enter"])
    await ui.run(["wait kept planning", "wait Add tests too"])
    const said = await reply(page).textContent()
    assert.match(said, /permission Bash: deny: The user denied this action\./)
    assert.match(said, /permission AskUserQuestion: deny: The user dismissed these questions without answering them\./)
    assert.match(said, /permission ExitPlanMode: deny: The user wants you to keep planning rather than start on this plan\. Their feedback:$/)
    // The feedback is the reply's next paragraph (Markdown).
    await ui.run(["wait text=Add tests too)"])
  })
})

test("a request_user_input question is answered with a key, as the user's message", async () => {
  const ask = {
    question: "Which colour should the button be?",
    options: [
      { label: "Red", description: "Bold" },
      { label: "Green", description: "Calm" },
    ],
  }
  const task = await asking("Board question", `fake-board-call request_user_input ${JSON.stringify(ask)}`)
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait The agent asks", "wait Calm"])
    // Typed in the composer, a number is just a number.
    const composer = page.locator("textarea").last()
    await composer.click()
    await ui.run(["type 2"])
    assert.equal(await composer.inputValue(), "2")
    await composer.fill("")
    // Elsewhere, it picks that option and sends it.
    await ui.run(["click css=[aria-label='Question from the agent'] >> text=Which colour should the button be?", "press 2"])
    await ui.run(["wait css=[aria-label='Question from the agent'] >> text=answered", "wait text=Fake reply to: > Which colour should the button be?"])
    assert.equal(await page.getByRole("radio", { name: "Green" }).getAttribute("aria-checked"), "true")
    assert.equal(await page.getByRole("radio", { name: "Green" }).isDisabled(), true)
  })
})

// Keys 1-9 are "anywhere" keys: no click in the thread first, however the task was opened.
test("a question is answered with a key as soon as its task is open", async () => {
  const next = await asking("Opened from another", "Please fake-ask-question")
  const linked = await asking("Opened by link", `Please fake-ask-question, as ${next.key} does`)
  const carded = await asking("Opened by card", "Please fake-ask-question")
  await withBrowser(server, {}, async (ui) => {
    const answered = (key, said) => ui.run([`press ${key}`, `wait css=[data-thread] >> text=/AskUserQuestion: allow .*"${said}"/`])
    await ui.run([`goto /p/${board.project.id}?task=${linked.id}`, "wait Claude asks"])
    await answered(2, "b")
    await ui.run([`click css=[data-thread] a:text-is("${next.key}")`, "wait Claude asks"])
    await answered(1, "a")
    await ui.run([`goto /p/${board.project.id}`, `click [data-task="${carded.id}"]`, "wait Claude asks"])
    await answered(2, "b")
  })
})

/** A message long enough to take a screen or more. */
const long = (n) => Array.from({ length: 60 }, (_, i) => `Line ${i} of message ${n}.`).join("\n\n")

// A field keeps the keys typed in it when its card is scrolled far out of the thread: the GPUI page stopped drawing the
// card, and a digit then answered the question.
test("a digit typed in a question's own answer stays there, however far the thread is scrolled", async () => {
  const task = await makeTask(server, board.project, { title: "Long before asking" })
  for (const n of [1, 2, 3]) {
    await server.rpc("tasks.send", { id: task.id, text: long(n) })
    await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false))
  }
  await server.rpc("tasks.send", { id: task.id, text: "Please fake-ask-question" })
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const own = page.getByPlaceholder("Other: your own answer")
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Claude asks"])
    await own.click()
    await ui.run(["type x"])
    const thread = await page.locator("[data-thread]").boundingBox()
    await page.mouse.move(thread.x + thread.width / 2, thread.y + thread.height / 2)
    for (let i = 0; i < 30; i++) await page.mouse.wheel(0, -1000)
    await ui.run(["wait Line 0 of message 1.", "type 2y"])
    for (let i = 0; i < 30; i++) await page.mouse.wheel(0, 1000)
    await eventually(async () => assert.equal(await own.inputValue(), "x2y"))
    assert.equal(await page.getByText(/AskUserQuestion: allow/).count(), 0, "the question is still open")
  })
})

// A card's field sent from the keyboard keeps the focus, with nothing drawn to type in: the next question's keys are
// still the page's.
for (const [how, ask] of [
  ["an own answer sent with Enter", "Please fake-ask-question"],
  ["plan feedback sent with Ctrl+Enter", "Please fake-ask-plan"],
])
  test(`a question after ${how} is answered with a key`, async () => {
    const task = await asking(`After ${how}`, ask)
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${board.project.id}?task=${task.id}`])
      if (ask.endsWith("question")) {
        await ui.run(["wait Claude asks"])
        await page.getByPlaceholder("Other: your own answer").click()
        await ui.run(["type mine", "press Enter", "wait css=[data-thread] >> text=/AskUserQuestion: allow .*mine/"])
      } else {
        await ui.run(["wait Plan ready for approval", "click Keep planning", "click What should change in the plan", "type Smaller", "press Control+Enter"])
        await ui.run(["wait kept planning"])
      }
      await eventually(async () => assert.equal((await server.rpc("tasks.get", { id: task.id })).running, false))
      await server.rpc("tasks.send", { id: task.id, text: "Please fake-ask-question once more" })
      // The new card, not the one answered before it.
      const cards = page.locator("[aria-label='Questions from Claude']")
      await eventually(async () => assert.equal(await cards.count(), ask.endsWith("question") ? 2 : 1))
      await cards.last().getByText("Which one?").waitFor()
      await ui.run(["press 2"])
      await ui.run(['wait css=[data-thread] >> text=/AskUserQuestion: allow .*"b"/'])
    })
  })

test("always allowing a tool keeps it on the thread's list", async () => {
  const task = await asking("Always", "Please fake-ask-permission")
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "click Always allow Bash for this thread"])
    assert.match(await reply(page).textContent(), /permission Bash: allow/)
    assert.deepEqual((await server.rpc("tasks.get", { id: task.id })).auto_allow, ["Bash"])
    // Its next calls of the tool are let through by the board without a card (the server's tests have it).
  })
})
