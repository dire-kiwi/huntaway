import assert from "node:assert/strict"
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { describe, test } from "vite-plus/test"
import { eventually, makeProfile, makeProject, pick, pickedValue, seedBoard, seedThread, withBoard, withHubAndHost } from "./harness.mjs"

const TURN = 20_000
const btn = (root, name, exact) => root.getByRole("button", { name, exact })
const box = (root, name) => root.getByRole("textbox", { name })
const openQuestion = (page) => page.getByRole("group", { name: /^Question \d+$/ }).filter({ has: btn(page, "Answer", true) })
const launches = (server) => {
  const log = `${server.dataDir}/fake-claude.log`
  return existsSync(log)
    ? readFileSync(log, "utf8")
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))
    : []
}
const findLaunch = (server, match, msg) =>
  eventually(() => {
    const found = launches(server).find(match)
    assert.ok(found, msg)
    return found
  }, TURN)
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
const openNewSubject = async (ui, path) => {
  if (path) await ui.run([`goto ${path}`])
  await ui.run(["click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
  return ui.page.getByRole("dialog", { name: "New subject" })
}
const submitSubject = async (dialog, name, scope, urlRe) => {
  await box(dialog, "Name").fill(name)
  await box(dialog, "What it should cover, and what for").fill(scope)
  await btn(dialog, "Start learning").click()
  await dialog.page().waitForURL(urlRe)
  return new URL(dialog.page().url()).pathname
}
const answerOpen = async (open, text) => {
  await box(open, "Your answer").fill(text)
  await btn(open, "Answer", true).click()
}
const removeSubject = async (ui, name, afterUrlRe) => {
  await ui.run(["click Remove subject", `wait role=dialog[name='Remove ${name}?']`])
  await btn(ui.page.getByRole("dialog"), "Remove").click()
  await ui.page.waitForURL(afterUrlRe)
}
const shown = async (editor) => (await editor.locator(".view-lines").innerText()).replaceAll("\u00a0", " ")
const expectShown = (editor, re) => eventually(async () => assert.match(await shown(editor), re))
const expectFile = (path, expected) => eventually(() => assert.equal(readFileSync(path, "utf8"), expected))
const waitMonaco = (ed, timeout) =>
  ed
    .locator(".monaco-editor")
    .first()
    .waitFor(timeout ? { timeout } : undefined)
const waitCopy = (ed) => ed.getByText("your copy").waitFor()
const expectNoCopy = async (ed) => assert.equal(await ed.getByText("your copy").count(), 0)
const typeAtEnd = async (page, editor, lineIdx, text) => {
  await editor.locator(".view-line").nth(lineIdx).click()
  await page.keyboard.press("End")
  await page.keyboard.type(text)
}
const resetCopy = async (editor, copyPath, clearedRe) => {
  await btn(editor, /^Reset/).click()
  await eventually(async () => assert.doesNotMatch(await shown(editor), clearedRe))
  await eventually(() => assert.ok(!existsSync(copyPath)))
}
const select = (page, text) =>
  page.evaluate((wanted) => {
    const p = [...document.querySelectorAll("[data-testid=guide-page] p")].find((el) => el.textContent.includes(wanted))
    const node = [...p.childNodes].find((n) => n.nodeType === Node.TEXT_NODE && n.data.includes(wanted))
    const r = document.createRange()
    r.setStart(node, node.data.indexOf(wanted))
    r.setEnd(node, node.data.indexOf(wanted) + wanted.length)
    getSelection().removeAllRanges()
    getSelection().addRange(r)
    p.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }))
  }, text)

describe("learning subjects and quiz", () => {
  const ctx = withBoard({ args: ["--fake-claude"], seed: "agent" })
  const enable = () => ctx.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })

  test("nothing of it shows while the experiment is off", async () => {
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}`, "wait Demo"])
      assert.deepEqual([await btn(ui.page, "Learn Demo").count(), await btn(ui.page, "Learn", true).count()], [0, 0])
      await ui.run([`goto /p/${ctx.project.id}/learn`, "wait Learning is an experiment"])
      assert.equal(await btn(ui.page, "New subject").count(), 0)
    })
  })

  test("a subject from the Learn page, quizzed on every kind of card to known; another left alone, then removed", async () => {
    await enable()
    const other = await ctx.rpc("learning.create", { subject: { project_id: ctx.project.id, name: "Demo: the runtime", scope: "fake-quiz: the runtime" } })
    await ctx.open({ timeout: TURN }, async (ui) => {
      const { page } = ui
      const [cards, open, aside] = [page.getByRole("group", { name: /^Question \d+$/ }), openQuestion(page), page.getByTestId("subject-aside")]
      await ui.run([`goto /p/${ctx.project.id}`, "wait Demo", "hover role=button[name='DEM Demo']", "click role=button[name='Learn Demo']"])
      await ui.run(["wait Demo: the runtime"])
      const subjectUrl = await submitSubject(await openNewSubject(ui), "Demo: the language", "fake-quiz: read and write charts", /\/learn\/[^/]+$/)
      await open.waitFor({ timeout: TURN })
      assert.match(await open.innerText(), /Q1\s*· Predict/)
      assert.deepEqual([await box(open, "Your answer").count(), await page.locator("[data-tool-row]").count()], [1, 0])
      assert.ok((await page.locator("[data-folded-turn]").count()) > 0, "the working is folded")
      await page.locator("[data-folded-turn]").first().click()
      await page.locator("[data-tool-row]").first().waitFor()
      await page.locator("[data-folded-turn]").first().click()
      await answerOpen(open, "It ends in Done")
      await cards.first().getByText("correct", { exact: true }).waitFor({ timeout: TURN })
      await cards.first().getByTestId("quiz-marked").waitFor()
      await aside.getByText("1 shaky · 1 new").waitFor()
      await page.getByText("fake-quiz: a write question on O2.").first().waitFor({ timeout: TURN })
      const code = box(open, "Your code")
      await code.waitFor()
      assert.equal(await code.inputValue(), "machine Fake {}")
      assert.match(await code.evaluate((el) => getComputedStyle(el).fontFamily), /mono/i)
      await code.click()
      for (const key of ["End", "Enter", "Tab"]) await page.keyboard.press(key)
      await page.keyboard.type("state Open")
      assert.equal(await code.inputValue(), "machine Fake {}\n  state Open")
      const drafts = () =>
        page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("ia.quiz.draft.") && JSON.parse(localStorage.getItem(k) ?? "null") !== null))
      await eventually(async () => assert.equal((await drafts()).length, 1))
      await page.reload()
      await code.waitFor()
      assert.equal(await code.inputValue(), "machine Fake {}\n  state Open")
      await btn(open, "Hint").click()
      await page.getByTestId("quiz-hint").waitFor({ timeout: TURN })
      await cards.getByText("hint asked for").waitFor()
      assert.match(await open.innerText(), /fake hint for Q2/)
      assert.equal(await code.inputValue(), "machine Fake {}\n  state Open")
      await btn(open, "I don't know").click()
      await cards.getByText("wrong", { exact: true }).waitFor({ timeout: TURN })
      await eventually(async () => assert.deepEqual(await drafts(), []))
      const kinds = new Set()
      for (let i = 0; i < 12 && !(await aside.getByText("Known", { exact: true }).isVisible()); i++) {
        await Promise.race([open.waitFor({ timeout: TURN }), aside.getByText("Known", { exact: true }).waitFor({ timeout: TURN })])
        if (!(await open.count())) break
        const head = await open.innerText()
        kinds.add(/· (Pick|Predict|Read|Write|Final task)/.exec(head)?.[1])
        const chips = open.getByRole("radio")
        if (await chips.count()) {
          assert.deepEqual(await chips.allInnerTexts(), ["Idle", "Checkout", "Done"])
          await chips.nth(2).click()
          assert.equal(await chips.nth(2).getAttribute("aria-checked"), "true")
        } else await open.getByRole("textbox").fill(`${await open.getByRole("textbox").inputValue()}\nstate Closed`)
        await btn(open, "Answer", true).click()
        await page
          .getByRole("group", { name: `Question ${/Q(\d+)/.exec(head)?.[1]}` })
          .getByText(/^(correct|waiting for the mark)$/)
          .first()
          .waitFor({ timeout: TURN })
      }
      assert.ok(kinds.has("Pick"), `a Pick question was asked (${[...kinds].join(", ")})`)
      await aside.getByText("Known", { exact: true }).waitFor({ timeout: TURN })
      await aside.getByText("2 solid").waitFor()
      await btn(aside, /^O1 /).click()
      await aside.getByLabel("Q1").getByText("It ends in Done").waitFor()
      await aside.getByLabel("Q1").getByText("fake: right", { exact: false }).waitFor()
      await ui.run([`goto /p/${ctx.project.id}/learn`, "wait Demo: the language"])
      const row = (name) => page.getByRole("listitem", { name })
      await Promise.all([
        row("Demo: the language").getByText("Known").waitFor(),
        row("Demo: the language").getByTestId("levels").getByText("2 solid").waitFor(),
        row("Demo: the runtime").getByText("Learning").waitFor(),
        row("Demo: the runtime").getByTestId("levels").getByText("2 new").waitFor(),
      ])
      const untouched = await ctx.rpc("learning.subject", { id: other.id })
      assert.deepEqual(untouched.subject.levels, { new: 2, shaky: 0, solid: 0 })
      assert.deepEqual(
        untouched.questions.map((q) => [q.number, q.answer, q.mark]),
        [[1, null, null]],
      )
      await ui.run(["click role=button[name='Learn'] >> nth=0", "wait Demo: the language", "wait Demo: the runtime"])
      assert.equal(new URL(page.url()).pathname, "/profile/Default/learn")
      await ui.run([`goto /p/${ctx.project.id}/learn/${other.id}`, "wait Remove subject"])
      await removeSubject(ui, "Demo: the runtime", new RegExp(`/p/${ctx.project.id}/learn$`))
      await ui.run(["wait Demo: the language", "gone Demo: the runtime"])
      const listNames = async () => (await ctx.rpc("learning.subjects", { project_id: ctx.project.id })).map((s) => s.name)
      await eventually(async () => assert.deepEqual(await listNames(), ["Demo: the language"]))
      await ui.run([`goto /t/${(await ctx.rpc("learning.subjects", { project_id: ctx.project.id }))[0].task_id}`])
      await page.waitForURL((u) => u.pathname === subjectUrl)
    })
  })

  test("a subject of no project: made from the profile's Learn page, quizzed on its own page, off the profile's board", async () => {
    await enable()
    await ctx.open({ timeout: TURN }, async (ui) => {
      const { page } = ui
      const [open, aside] = [openQuestion(page), page.getByTestId("subject-aside")]
      const dialog = await openNewSubject(ui, "/profile/Default/learn")
      const where = dialog.getByRole("combobox", { name: "Project" })
      assert.equal((await where.innerText()).trim(), "No project")
      await where.click()
      assert.deepEqual(await page.getByRole("option").allInnerTexts(), ["No project", "Demo"])
      await page.getByRole("option", { name: "No project" }).click()
      const subjectUrl = await submitSubject(dialog, "Rocket engines", "fake-quiz: the cycles", /\/profile\/Default\/learn\/[^/]+$/)
      await open.waitFor({ timeout: TURN })
      await answerOpen(open, "Staged combustion")
      await aside.getByText("1 shaky · 1 new").waitFor({ timeout: TURN })
      const subject = (await ctx.rpc("learning.subjects", { profile_id: ctx.profile.id })).find((s) => s.name === "Rocket engines")
      const thread = await ctx.rpc("tasks.get", { id: subject.task_id })
      assert.deepEqual([subject.project_id, thread.key, thread.project_id, thread.task_type], [null, "S-1", null, "learning"])
      await btn(page, "Default · Learn").click()
      await page.waitForURL((u) => u.pathname === "/profile/Default/learn")
      const row = page.getByRole("listitem", { name: "Rocket engines" })
      await Promise.all([row.getByText("No project").waitFor(), row.getByTestId("levels").getByText("1 shaky · 1 new").waitFor()])
      await openNewSubject(ui)
      await box(dialog, "Name").fill("rocket engines")
      await btn(dialog, "Start learning").click()
      await dialog.getByText("You have a subject called that already.").waitFor()
      await btn(dialog, "Cancel").click()
      await ctx.rpc("tasks.create", { task: { profile_id: ctx.profile.id, task_type: "scratch", title: "A scratch one", status: "in_review" } })
      await ui.run(["goto /profile/Default", "wait A scratch one"])
      assert.equal(await page.getByText("Rocket engines").count(), 0)
      await ui.run([`goto /t/${subject.task_id}`])
      await page.waitForURL((u) => u.pathname === subjectUrl)
      await aside.waitFor()
      await removeSubject(ui, "Rocket engines", (u) => u.pathname === "/profile/Default/learn")
      await ui.run(["gone Rocket engines"])
      await eventually(async () => assert.equal(await ctx.rpc("tasks.get", { id: subject.task_id }).catch(() => null), null))
    })
  })

  test("a card's prompt has its code highlighted; cards closed without an answer say so", async () => {
    const task = await ctx.task({ title: "Cards", status: "in_review" })
    const prompt = 'Why doesn\'t this compile?\n\n```rust\nfn main() {\n    let x: u32 = "one";\n}\n```'
    seedThread(
      ctx.server,
      task,
      [],
      [
        quizRequest(1, { kind: "read" }, "What does `run` return?", { outcome: "cancel", message: "Not answered" }),
        quizRequest(2, { kind: "pick", options: ["A", "B"] }, "Which?", { outcome: "cancel", message: "A hint was given: answer on the card below" }),
        quizRequest(3, { kind: "fix", starter: "fn main() {}", language: "rust", hint: "Look at the type" }, `${prompt}\n\n**Hint:** Look at the type`),
      ],
    )
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, "wait Why doesn't this compile?"])
      const card = (n) => page.getByRole("group", { name: `Question ${n}` })
      await Promise.all([card(1).getByText("not answered").waitFor(), card(2).getByText("hint given below").waitFor()])
      const code = card(3).locator('pre[data-lang="rust"]')
      await code.waitFor()
      await eventually(async () => assert.ok((await code.locator("span[style*='color']").count()) > 1, "the code is coloured"))
      assert.match(await code.innerText(), /let x: u32 = "one";/)
      await card(3).getByTestId("quiz-hint").getByText("Look at the type").waitFor()
      assert.equal(await card(3).getByText("**Hint:**").count(), 0)
      assert.equal(await box(card(3), "Your code").inputValue(), "fn main() {}")
      assert.equal(await btn(card(3), "Answer", true).isDisabled(), true)
    })
  })

  test("a subject's page shows its agent's subagents above the subject, as the key items do", async () => {
    await enable()
    const subject = await ctx.rpc("learning.create", { subject: { project_id: ctx.project.id, name: "Demo: subagents", scope: "fake-subagent: read widely" } })
    await ctx.open({ timeout: TURN }, async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}/learn/${subject.id}`, "wait Remove subject"])
      const col = ui.page.locator("[data-key-items]")
      await Promise.all([col.getByText("Look around").waitFor({ timeout: TURN }), col.getByTestId("subject-aside").waitFor()])
    })
  })

  test("a subject's two models: its thread's own, and the one its guide and questions are built on", async () => {
    await enable()
    const BUILD = '[role=combobox][title="Model for the guide and questions"]'
    await ctx.open({ timeout: TURN }, async (ui) => {
      const { page } = ui
      const dialog = await openNewSubject(ui, `/p/${ctx.project.id}/learn`)
      const threadModel = dialog.locator('[role=combobox][title="Thread\'s model"]')
      assert.deepEqual([await pickedValue(threadModel), await pickedValue(dialog.locator(BUILD))], ["", ""])
      assert.match(await dialog.locator(BUILD).innerText(), /Same as the thread/)
      await pick(threadModel, "sonnet")
      await pick(dialog.locator(BUILD), "opus")
      const id = (await submitSubject(dialog, "Demo: two models", "fake-quiz: two models", /\/learn\/[^/]+$/)).split("/").pop()
      const made = await ctx.rpc("learning.subject", { id })
      assert.deepEqual([made.subject.build_model, (await ctx.rpc("tasks.get", { id: made.subject.task_id })).model], ["opus", "sonnet"])
      const launch = await findLaunch(ctx.server, (l) => String(l.prompt).includes("Demo: two models") && l.args.includes("--agents"), "launched with builder")
      const agents = JSON.parse(launch.args[launch.args.indexOf("--agents") + 1])
      assert.equal(launch.args[launch.args.indexOf("--model") + 1], "sonnet")
      assert.deepEqual([Object.keys(agents), agents["learning-builder"].model], [["learning-builder"], "opus"])
      const built = page.getByTestId("subject-aside").locator(BUILD)
      await built.waitFor()
      assert.deepEqual([await pickedValue(built), await pickedValue(page.locator('[role=combobox][title="Model"]'))], ["opus", "sonnet"])
      await pick(built, "haiku")
      await eventually(async () =>
        assert.deepEqual([(await ctx.rpc("learning.subject", { id })).subject.build_model, await pickedValue(built)], ["haiku", "haiku"]),
      )
      await pick(built, { label: "Same as the thread" })
      await eventually(async () => assert.equal((await ctx.rpc("learning.subject", { id })).subject.build_model, null))
    })
  })

  test("a new subject's effort and the other projects it reads", async () => {
    await enable()
    const shop = await ctx.projectOf("Shop", "SHP")
    await ctx.open({ timeout: TURN }, async (ui) => {
      const dialog = await openNewSubject(ui, "/profile/Default/learn")
      const reads = dialog.getByRole("group", { name: "Projects to read" })
      assert.deepEqual(await reads.getByRole("button").allInnerTexts(), ["DEM\nDemo", "SHP\nShop"])
      assert.equal(await reads.locator("[aria-pressed=true]").count(), 0)
      await pick(dialog.getByRole("combobox", { name: "Project" }), { label: "Demo" })
      assert.deepEqual(await reads.getByRole("button").allInnerTexts(), ["SHP\nShop"])
      await pick(dialog.getByRole("combobox", { name: "Project" }), { label: "No project" })
      await btn(reads, /Shop/).click()
      assert.equal(await btn(reads, /Shop/).getAttribute("aria-pressed"), "true")
      const effort = dialog.getByRole("combobox", { name: "Thread's effort" })
      assert.equal(await pickedValue(effort), "")
      await pick(effort, "high")
      const id = (await submitSubject(dialog, "Effect in the shop", "fake-quiz: effect", /\/profile\/Default\/learn\/[^/]+$/)).split("/").pop()
      const made = await ctx.rpc("learning.subject", { id })
      assert.deepEqual([made.subject.projects, (await ctx.rpc("tasks.get", { id: made.subject.task_id })).effort], [[shop.id], "high"])
      const launch = await findLaunch(ctx.server, (l) => String(l.prompt).includes("Effect in the shop"), "the thread's agent was launched")
      assert.deepEqual([launch.args[launch.args.indexOf("--effort") + 1], launch.args.includes(shop.repo_path)], ["high", true])
    })
  })
})

describe("learning guide", () => {
  const FAKE_LSP = fileURLToPath(new URL("../../../../packages/testing/bin/fake-lsp", import.meta.url))
  const RUN = 'import { fakeDep } from "dep"\n\nexport const run = (events: ReadonlyArray<string>): number => {\n  return events.length + fakeDep\n}\n'
  const OTHER = "export const other = 7\n"
  const DEP = "node_modules/.pnpm/dep@1.0.0/node_modules/dep"
  const STARTER = "// fake-guide: make this return 42\nexport const answer = (): number => {\n  return 0\n}\n"

  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: "agent",
    setup: async (c) => {
      const repo = c.project.repo_path
      for (const dir of ["src", DEP, "node_modules/.bin"]) mkdirSync(join(repo, dir), { recursive: true })
      writeFileSync(join(repo, "src/run.ts"), RUN)
      writeFileSync(join(repo, "src/other.ts"), OTHER)
      writeFileSync(join(repo, DEP, "index.d.ts"), "export declare const fakeDep: number\n")
      symlinkSync(FAKE_LSP, join(repo, "node_modules/.bin/typescript-language-server"))
      await c.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
      const made = await c.rpc("learning.create", {
        subject: { project_id: c.project.id, name: "Demo: the language", scope: "fake-quiz fake-guide repo:src/run.ts" },
      })
      c.subject = await eventually(async () => {
        const detail = await c.rpc("learning.subject", { id: made.id })
        assert.ok(detail.subject.guide_at !== null && detail.questions.length === 1 && detail.questions[0].request_id !== null)
        return detail.subject
      }, TURN)
    },
  })

  test("a guide read on the subject's page: its pages, an editor with its language server, a question answered under its passage", async () => {
    const folder = join(ctx.server.dataDir, "documents", ctx.subject.task_id)
    const republish = async (text, re) => {
      await ctx.rpc("tasks.send", { id: ctx.subject.task_id, text })
      await eventually(async () => assert.match((await ctx.rpc("learning.guide", { id: ctx.subject.id })).pages[1].content, re), TURN)
    }
    await ctx.open({ timeout: TURN }, async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}/learn`, "wait Demo: the language"])
      await btn(page.getByRole("list", { name: "Subjects" }), "Guide").click()
      await page.waitForURL(/\/learn\/[^/]+\/guide$/)
      const [guide, pages] = [page.getByTestId("guide"), page.getByRole("navigation", { name: "The guide's pages" })]
      await guide.getByRole("heading", { name: "The fake subject" }).waitFor()
      assert.deepEqual(await pages.getByRole("button").allInnerTexts(), ["1\nThe fake subject", "2\nHow it runs"])
      assert.equal(await guide.getByText("Its first state.").count(), 0)
      await btn(guide, "Show the answer").click()
      await guide.getByText("Its first state.").waitFor()
      const editor = page.locator('[data-editor="work:exercises/first.ts"]')
      await waitMonaco(editor)
      await editor.getByText("TypeScript").waitFor()
      await expectShown(editor, /make this return 42/)
      assert.ok((await editor.locator(".guide-lines").count()) > 0)
      await typeAtEnd(page, editor, 2, " + fake-error")
      await Promise.all([editor.locator(".squiggly-error").first().waitFor(), waitCopy(editor)])
      const copy = join(folder, "edits/work/exercises/first.ts")
      await eventually(() => assert.match(readFileSync(copy, "utf8"), /return 0 \+ fake-error/))
      assert.equal(readFileSync(join(folder, "exercises/first.ts"), "utf8"), STARTER)
      const hoverBox = await editor.locator(".view-line").nth(1).getByText("answer").boundingBox()
      await page.mouse.move(hoverBox.x + hoverBox.width / 2, hoverBox.y + hoverBox.height / 2)
      await page.mouse.move(hoverBox.x + hoverBox.width / 2 + 1, hoverBox.y + hoverBox.height / 2)
      await page.locator(".monaco-hover").getByText("fake-lsp hover:").waitFor()
      await page.mouse.move(5, 5)
      await page.reload()
      await waitCopy(editor)
      await expectShown(editor, /fake-error/)
      await resetCopy(editor, copy, /fake-error/)
      await expectNoCopy(editor)
      await select(page, "its first state")
      await btn(guide, "Ask about this", true).click()
      const ask = page.getByTestId("guide-ask")
      assert.match(await ask.innerText(), /its first state/)
      await ask.getByRole("textbox").fill("Why the first?")
      await btn(ask, "Ask", true).click()
      const question = page.locator('[aria-label="Question C1"]')
      await Promise.all([
        question.getByText("Why the first?").waitFor(),
        question.getByTestId("guide-answer").getByText("fake answer for C1").waitFor({ timeout: TURN }),
      ])
      assert.ok(await page.evaluate(() => (CSS.highlights.get("guide-asked")?.size ?? 0) + (CSS.highlights.get("guide-asked-active")?.size ?? 0) > 0))
      const beforeHeading = await page.evaluate(() => {
        const thread = document.querySelector('[aria-label="Question C1"]')
        const heading = [...document.querySelectorAll("[data-testid=guide-page] h2")].find((h) => h.textContent === "Check yourself")
        return (thread.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
      })
      assert.ok(beforeHeading)
      await btn(question, /^Resolve/).click()
      await btn(guide, /C1\s*Why the first\?/).waitFor()
      assert.equal(await question.count(), 0)
      const openPage = async (name, urlRe, ed) => {
        await btn(pages, name).click()
        await page.waitForURL(urlRe)
        if (ed) await waitMonaco(ed)
      }
      const real = page.locator('[data-editor="repo:src/run.ts"]')
      await openPage("How it runs", /\/guide\/how-it-runs$/, real)
      assert.match(await real.innerText(), /repository/)
      await expectShown(real, /export const run/)
      await btn(page, "thread", true).click()
      await page.waitForURL(/\/learn\/[^/]+$/)
      const open = openQuestion(page)
      await open.waitFor()
      assert.match(await open.innerText(), /Q1/)
      await answerOpen(open, "It ends in Done")
      await page.getByText("correct", { exact: true }).first().waitFor({ timeout: TURN })
      await btn(page, "guide", true).click()
      await page.waitForURL(/\/guide\/how-it-runs$/)
      await waitMonaco(real)
      await real.getByText("TypeScript").waitFor()
      await real.locator(".view-line").first().getByText("fakeDep").click()
      await page.keyboard.press("F12")
      await btn(real, "Back to run.ts").waitFor()
      await expectShown(real, /export declare const fakeDep: number/)
      assert.match(await real.innerText(), /node_modules\/\.pnpm\/dep@1\.0\.0\/node_modules\/dep\/index\.d\.ts/)
      await btn(real, "Back to run.ts").click()
      await expectShown(real, /export const run/)
      const repo = ctx.project.repo_path
      const CHANGED = RUN.replace("events.length + fakeDep", "events.length * 2 + fakeDep")
      writeFileSync(join(repo, "src/run.ts"), CHANGED)
      const bounce = async () => {
        await openPage("The fake subject", /\/guide\/index$/)
        await openPage("How it runs", /\/guide\/how-it-runs$/, real)
      }
      await bounce()
      await expectShown(real, /events\.length \* 2 \+ fakeDep/)
      await expectNoCopy(real)
      const runCopy = join(folder, "edits/repo/src/run.ts")
      await typeAtEnd(page, real, 2, " // mine")
      await bounce()
      await expectShown(real, /=> \{ \/\/ mine/)
      await waitCopy(real)
      await expectFile(runCopy, CHANGED.replace("=> {", "=> { // mine"))
      await resetCopy(real, runCopy, /\/\/ mine/)
      assert.match(await shown(real), /events\.length \* 2 \+ fakeDep/)
      await eventually(async () => {
        const [detail, thread] = await Promise.all([ctx.rpc("learning.subject", { id: ctx.subject.id }), ctx.rpc("tasks.get", { id: ctx.subject.task_id })])
        assert.ok(detail.questions.length === 2 && detail.questions[1].request_id !== null && !thread.running)
      }, TURN)
      await republish("fake-guide-again repo:src/other.ts", /editor repo:src\/other\.ts/)
      const other = page.locator('[data-editor="repo:src/other.ts"]')
      await waitMonaco(other, TURN)
      assert.equal(await real.count(), 0)
      await expectShown(other, /export const other = 7/)
      assert.doesNotMatch(await shown(other), /export const run/)
      await typeAtEnd(page, other, 0, " // mine")
      await waitCopy(other)
      const otherCopy = join(folder, "edits/repo/src/other.ts")
      await expectFile(otherCopy, "export const other = 7 // mine\n")
      assert.ok(!existsSync(runCopy))
      await eventually(async () => assert.ok(!(await ctx.rpc("tasks.get", { id: ctx.subject.task_id })).running), TURN)
      await republish("fake-guide-again repo:src/other.ts repo-lines=1-1 repo-on-index", /editor repo:src\/other\.ts lines=1-1/)
      await other.locator(".guide-lines").first().waitFor({ timeout: TURN })
      assert.match(await shown(other), /export const other = 7 \/\/ mine/)
      await waitCopy(other)
      assert.equal(readFileSync(otherCopy, "utf8"), "export const other = 7 // mine\n")
      await typeAtEnd(page, other, 0, "!")
      await expectFile(otherCopy, "export const other = 7 // mine!\n")
      assert.match(await shown(other), /export const other = 7 \/\/ mine!/)
      await resetCopy(other, otherCopy, /\/\/ mine/)
      writeFileSync(join(repo, "src/other.ts"), "export const other = 8\n")
      await openPage("The fake subject", /\/guide\/index$/, other)
      await expectShown(other, /export const other = 8/)
      await expectNoCopy(other)
      await openPage("How it runs", /\/guide\/how-it-runs$/, other)
      await expectShown(other, /export const other = 8/)
      await typeAtEnd(page, other, 0, " // eight")
      await expectFile(otherCopy, "export const other = 8 // eight\n")
    })
  })

  test("a subject without a guide says so on its Guide tab, and New subject takes a Docs document to work from", async () => {
    const bare = await ctx.rpc("learning.create", { subject: { project_id: ctx.project.id, name: "Demo: no guide", scope: "fake-quiz" } })
    await ctx.open({ timeout: TURN }, async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}/learn/${bare.id}/guide`, "wait No guide yet", `goto /p/${ctx.project.id}/learn`, "wait Demo: no guide"])
      const dialog = await openNewSubject(ui)
      assert.equal(await dialog.getByRole("radio", { name: "None", exact: true }).getAttribute("aria-checked"), "true")
      await dialog.getByRole("radio", { name: "A Docs document" }).click()
      await box(dialog, "The document's link or slug").waitFor()
    })
  })
})

describe("learning across hosts", () => {
  const ctx = withHubAndHost({
    hubArgs: ["--no-agents"],
    link: false,
    setup: async (c) => {
      await seedBoard(c.hub)
      const profile = await makeProfile(c.host, "Default")
      c.theirs = { profile, project: await makeProject(c.host, profile, "Roadbook", "RB") }
      await c.host.rpc("host.updateSettings", { patch: { settings_sync: false } })
      await c.hub.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
    },
  })

  test("a profile's Learn page leaves out a host without Learning, and lists its subjects once it has it", async () => {
    const { id } = await ctx.hub.rpc("hub.hosts.add", { url: ctx.host.url, token: ctx.host.token })
    let name
    await eventually(async () => {
      const host = (await ctx.hub.rpc("hub.hosts.list")).find((h) => h.id === id && h.connected)
      assert.ok(host, "laptop didn't connect")
      name = host.name
    }, 15_000)
    assert.deepEqual((await ctx.host.rpc("host.settings")).experiments ?? [], [])
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /", "wait Roadbook", "wait Demo"])
      await btn(page, "Learn Demo").waitFor({ state: "attached" })
      assert.equal(await btn(page, "Learn Roadbook").count(), 0)
      await ui.run(["goto /profile/Default/learn", "wait No subjects yet"])
      const without = page.getByTestId("hosts-without")
      await without.waitFor()
      assert.match(await without.innerText(), new RegExp(`subjects on ${name}, which hasn't Learning`))
      assert.deepEqual([await page.getByText("No subjects yet").count(), await page.getByText(/Unknown request tag|Learning is an experiment/).count()], [1, 0])
      await btn(page, "New subject").first().click()
      await page.getByRole("dialog").getByText("Name").waitFor()
      await page.getByRole("combobox", { name: "Project" }).click()
      assert.deepEqual(await page.getByRole("option").allInnerTexts(), ["No project", "Demo"])
      await page.keyboard.press("Escape")
      await page.keyboard.press("Escape")
      await ui.run([`goto /p/${ctx.theirs.project.id}/learn`, `wait Roadbook is on ${name}, which hasn't Learning`])
      assert.equal(await btn(page, "New subject").count(), 0)
      await ctx.host.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
      await ctx.host.rpc("learning.create", { subject: { project_id: ctx.theirs.project.id, name: "Roadbook: the language", scope: "" } })
      await ui.run(["goto /profile/Default/learn", "wait Roadbook: the language"])
      await without.waitFor({ state: "detached" })
      assert.deepEqual([await page.getByText("No subjects yet").count(), await page.getByRole("list", { name: "Subjects" }).count()], [0, 1])
    })
  })
})
