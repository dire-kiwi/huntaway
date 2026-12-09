// HE-137: a subject's guide on the web (docs/plan/16-learning.md, "The guide on the web"). The fake agent writes and
// publishes a guide (`fake-guide`, packages/testing/bin/fake-quiz.ts); the Learn page links it; its pages are read on
// the subject's Guide tab, an answer folded until opened, an `editor` fence a code editor on its file with the host's
// language server (the fake one, put where the board looks for the project's own): what is typed is kept as the
// user's copy and checked by the server, a name hovered is explained, Reset drops the copy. A passage selected is
// asked about, and the agent's answer shows under it; the quiz question that was waiting is open again in the thread.
import assert from "node:assert/strict"
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, gate, routeRpc, seedAgentBoard, startServer, withBrowser } from "./harness.mjs"

const FAKE_LSP = fileURLToPath(new URL("../../../../packages/testing/bin/fake-lsp", import.meta.url))
const RUN = 'import { fakeDep } from "dep"\n\nexport const run = (events: ReadonlyArray<string>): number => {\n  return events.length + fakeDep\n}\n'
const OTHER = "export const other = 7\n"
/** A dependency as pnpm lays one out: a path a language server escapes in its addresses (`@` as `%40`). */
const DEP = "node_modules/.pnpm/dep@1.0.0/node_modules/dep"
const STARTER = "// fake-guide: make this return 42\nexport const answer = (): number => {\n  return 0\n}\n"

/** What the agent takes, at most, for a turn. */
const TURN = 20_000

let server, board, subject
beforeAll(async () => {
  server = startServer("--fake-claude")
  board = await seedAgentBoard(server)
  const repo = board.project.repo_path
  mkdirSync(join(repo, "src"), { recursive: true })
  writeFileSync(join(repo, "src/run.ts"), RUN)
  writeFileSync(join(repo, "src/other.ts"), OTHER)
  mkdirSync(join(repo, DEP), { recursive: true })
  writeFileSync(join(repo, DEP, "index.d.ts"), "export declare const fakeDep: number\n")
  // The project's own language server, where the board looks first.
  mkdirSync(join(repo, "node_modules/.bin"), { recursive: true })
  symlinkSync(FAKE_LSP, join(repo, "node_modules/.bin/typescript-language-server"))
  await server.rpc("host.updateSettings", { patch: { experiments: ["learning"] } })
  // Its agent writes the guide, publishes it, and asks its first question.
  const made = await server.rpc("learning.create", {
    subject: { project_id: board.project.id, name: "Demo: the language", scope: "fake-quiz fake-guide repo:src/run.ts" },
  })
  subject = await eventually(async () => {
    const detail = await server.rpc("learning.subject", { id: made.id })
    assert.ok(detail.subject.guide_at !== null && detail.questions.length === 1 && detail.questions[0].request_id !== null)
    return detail.subject
  }, TURN)
})
afterAll(() => server?.stop())

/** An editor's text as it shows (Monaco draws a space as a no-break space). */
const shown = async (editor) => (await editor.locator(".view-lines").innerText()).replaceAll("\u00a0", " ")

/** Selects `text` in the first paragraph of the page that has it, as a drag over it does. */
const select = (page, text) =>
  page.evaluate((wanted) => {
    const paragraph = [...document.querySelectorAll("[data-testid=guide-page] p")].find((p) => p.textContent.includes(wanted))
    const node = [...paragraph.childNodes].find((n) => n.nodeType === Node.TEXT_NODE && n.data.includes(wanted))
    const range = document.createRange()
    range.setStart(node, node.data.indexOf(wanted))
    range.setEnd(node, node.data.indexOf(wanted) + wanted.length)
    const selection = getSelection()
    selection.removeAllRanges()
    selection.addRange(range)
    paragraph.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }))
  }, text)

test("a guide read on the subject's page: its pages, an editor with its language server, a question answered under its passage", async () => {
  const folder = join(server.dataDir, "documents", subject.task_id)
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    // The Learn page's row links the guide; it opens on the subject's Guide tab, at its first page.
    await ui.run([`goto /p/${board.project.id}/learn`, "wait Demo: the language"])
    await page.getByRole("list", { name: "Subjects" }).getByRole("button", { name: "Guide" }).click()
    await page.waitForURL(/\/learn\/[^/]+\/guide$/)
    const guide = page.getByTestId("guide")
    await guide.getByRole("heading", { name: "The fake subject" }).waitFor()
    const pages = page.getByRole("navigation", { name: "The guide's pages" })
    assert.deepEqual(await pages.getByRole("button").allInnerTexts(), ["1\nThe fake subject", "2\nHow it runs"])

    // An answer is folded until it's opened.
    assert.equal(await guide.getByText("Its first state.").count(), 0)
    await guide.getByRole("button", { name: "Show the answer" }).click()
    await guide.getByText("Its first state.").waitFor()

    // The exercise's starter, in an editor with the language server for its language.
    const editor = page.locator('[data-editor="work:exercises/first.ts"]')
    await editor.locator(".monaco-editor").first().waitFor()
    await editor.getByTitle(/^TypeScript.* is running on the host: hover a name/).waitFor()
    await eventually(async () => assert.match(await shown(editor), /make this return 42/))
    // The lines the guide is about are marked.
    assert.ok((await editor.locator(".guide-lines").count()) > 0)

    // Typed in: the server says what's wrong with it, and it's kept as the user's copy, the file itself as it was.
    await editor.locator(".view-line").nth(2).click()
    await page.keyboard.press("End")
    await page.keyboard.type(" + fake-error")
    await editor.locator(".squiggly-error").first().waitFor()
    await editor.getByText("your copy").waitFor()
    const copy = join(folder, "edits/work/exercises/first.ts")
    await eventually(() => assert.match(readFileSync(copy, "utf8"), /return 0 \+ fake-error/))
    assert.equal(readFileSync(join(folder, "exercises/first.ts"), "utf8"), STARTER)

    // A name hovered is explained by the language server.
    const name = editor.locator(".view-line").nth(1).getByText("answer")
    const box = await name.boundingBox()
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
    await page.mouse.move(box.x + box.width / 2 + 1, box.y + box.height / 2)
    await page.locator(".monaco-hover").getByText("fake-lsp hover:").waitFor()
    await page.mouse.move(5, 5)

    // The page loaded again starts from the copy; Reset drops it.
    await page.reload()
    await editor.getByText("your copy").waitFor()
    await eventually(async () => assert.match(await shown(editor), /fake-error/))
    await editor.getByRole("button", { name: /^Reset/ }).click()
    await eventually(async () => assert.doesNotMatch(await shown(editor), /fake-error/))
    await eventually(() => assert.ok(!existsSync(copy)))
    assert.equal(await editor.getByText("your copy").count(), 0)

    // A passage selected is asked about: the question goes under it, and the agent's answer after.
    await select(page, "its first state")
    await guide.getByRole("button", { name: "Ask about this", exact: true }).click()
    const ask = page.getByTestId("guide-ask")
    assert.match(await ask.innerText(), /its first state/)
    await ask.getByRole("textbox").fill("Why the first?")
    await ask.getByRole("button", { name: "Ask", exact: true }).click()
    const question = page.locator('[aria-label="Question C1"]')
    await question.getByText("Why the first?").waitFor()
    await question.getByTestId("guide-answer").getByText("fake answer for C1").waitFor({ timeout: TURN })
    // Its passage is marked on the page, and stronger while its question is pointed at.
    const marked = (which) => page.evaluate((n) => [...(CSS.highlights.get(n) ?? [])].map(String), which)
    await question.hover()
    await eventually(async () => assert.deepEqual([await marked("guide-asked"), await marked("guide-asked-active")], [[], ["its first state"]]))
    await page.mouse.move(5, 5)
    await eventually(async () => assert.deepEqual([await marked("guide-asked"), await marked("guide-asked-active")], [["its first state"], []]))
    // A click on the passage points at its question, and scrolls it in where it's out of sight; one beside it doesn't.
    const size = page.viewportSize()
    await page.setViewportSize({ width: size.width, height: 300 })
    const passage = guide.getByText("A chart runs from its first state")
    await passage.scrollIntoViewIfNeeded()
    const below = async () => {
      const b = await question.boundingBox()
      return b.y + b.height - 300
    }
    await eventually(async () => assert.ok((await below()) > 0))
    const line = await passage.boundingBox()
    await page.mouse.click(line.x + 20, line.y + line.height / 2)
    assert.deepEqual(await marked("guide-asked-active"), [])
    assert.ok((await below()) > 0)
    await page.mouse.click(line.x + 150, line.y + line.height / 2)
    await eventually(async () => {
      assert.deepEqual(await marked("guide-asked-active"), ["its first state"])
      assert.ok((await below()) <= 1)
    })
    await page.setViewportSize(size)
    // It's under the paragraph it's about, before the next heading.
    assert.ok(
      await page.evaluate(() => {
        const thread = document.querySelector('[aria-label="Question C1"]')
        const heading = [...document.querySelectorAll("[data-testid=guide-page] h2")].find((h) => h.textContent === "Check yourself")
        return (thread.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
      }),
    )
    // Resolved, it folds to a line.
    await question.getByRole("button", { name: /^Resolve/ }).click()
    await guide.getByRole("button", { name: /C1\s*Why the first\?/ }).waitFor()
    assert.equal(await question.count(), 0)

    // The second page: an editor on a file of the repository.
    await pages.getByRole("button", { name: "How it runs" }).click()
    await page.waitForURL(/\/guide\/how-it-runs$/)
    const real = page.locator('[data-editor="repo:src/run.ts"]')
    await real.locator(".monaco-editor").first().waitFor()
    assert.match(await real.innerText(), /repository/)
    // (An editor draws its lines a moment after it is there.)
    await eventually(async () => assert.match(await shown(real), /export const run/))

    // The thread: the quiz question that was waiting when the guide was asked about is open again, and takes its answer.
    await page.getByRole("button", { name: "thread", exact: true }).click()
    await page.waitForURL(/\/learn\/[^/]+$/)
    const open = page.getByRole("group", { name: /^Question \d+$/ }).filter({ has: page.getByRole("button", { name: "Answer", exact: true }) })
    await open.waitFor()
    assert.match(await open.innerText(), /Q1/)
    await open.getByRole("textbox", { name: "Your answer" }).fill("It ends in Done")
    await open.getByRole("button", { name: "Answer", exact: true }).click()
    await page.getByText("correct", { exact: true }).first().waitFor({ timeout: TURN })
    // Back on the guide, at the page that was being read.
    await page.getByRole("button", { name: "guide", exact: true }).click()
    await page.waitForURL(/\/guide\/how-it-runs$/)
    await real.locator(".monaco-editor").first().waitFor()

    // A definition in a dependency, whose path the server escapes in its address: the file opens in the same editor,
    // read-only, with a way back.
    await real.getByText("TypeScript").waitFor()
    await real.locator(".view-line").first().getByText("fakeDep").click()
    await page.keyboard.press("F12")
    await real.getByRole("button", { name: "Back to run.ts" }).waitFor()
    await eventually(async () => assert.match(await shown(real), /export declare const fakeDep: number/))
    assert.match(await real.innerText(), /node_modules\/\.pnpm\/dep@1\.0\.0\/node_modules\/dep\/index\.d\.ts/)
    await real.getByRole("button", { name: "Back to run.ts" }).click()
    await eventually(async () => assert.match(await shown(real), /export const run/))

    // The file changes on disk while its editor isn't shown (its agent edits it, a branch is checked out): the editor
    // made again on it has the file as it is now, not what it said before, and what is typed is a copy of that.
    const repo = board.project.repo_path
    const CHANGED = RUN.replace("events.length + fakeDep", "events.length * 2 + fakeDep")
    writeFileSync(join(repo, "src/run.ts"), CHANGED)
    const leaveAndReturn = async () => {
      await pages.getByRole("button", { name: "The fake subject" }).click()
      await page.waitForURL(/\/guide\/index$/)
      await pages.getByRole("button", { name: "How it runs" }).click()
      await page.waitForURL(/\/guide\/how-it-runs$/)
      await real.locator(".monaco-editor").first().waitFor()
    }
    await leaveAndReturn()
    await eventually(async () => assert.match(await shown(real), /events\.length \* 2 \+ fakeDep/))
    assert.equal(await real.getByText("your copy").count(), 0)
    const runCopy = join(folder, "edits/repo/src/run.ts")
    await real.locator(".view-line").nth(2).click()
    await page.keyboard.press("End")
    await page.keyboard.type(" // mine")
    // The page left at once, before what was typed is kept: it's kept all the same, and is there on coming back.
    await leaveAndReturn()
    await eventually(async () => assert.match(await shown(real), /=> \{ \/\/ mine/))
    await real.getByText("your copy").waitFor()
    await eventually(() => assert.equal(readFileSync(runCopy, "utf8"), CHANGED.replace("=> {", "=> { // mine")))
    // Reset drops it: the file as it is, and no copy.
    await real.getByRole("button", { name: /^Reset/ }).click()
    await eventually(async () => assert.doesNotMatch(await shown(real), /\/\/ mine/))
    await eventually(() => assert.ok(!existsSync(runCopy)))
    assert.match(await shown(real), /events\.length \* 2 \+ fakeDep/)

    // The guide published again while its page is open, with another file's editor where this one was: the editor is
    // the other file's, with its text, and what is typed in it is kept as that file's copy.
    // (Sent once its agent's turn is over, Q2 asked: a message to a run that is ending waits for the next one.)
    await eventually(async () => {
      const detail = await server.rpc("learning.subject", { id: subject.id })
      const thread = await server.rpc("tasks.get", { id: subject.task_id })
      assert.ok(detail.questions.length === 2 && detail.questions[1].request_id !== null && !thread.running)
    }, TURN)
    await server.rpc("tasks.send", { id: subject.task_id, text: "fake-guide-again repo:src/other.ts" })
    await eventually(async () => {
      const published = await server.rpc("learning.guide", { id: subject.id })
      assert.match(published.pages[1].content, /editor repo:src\/other\.ts/)
    }, TURN)
    const other = page.locator('[data-editor="repo:src/other.ts"]')
    await other.locator(".monaco-editor").first().waitFor({ timeout: TURN })
    assert.equal(await real.count(), 0)
    await eventually(async () => assert.match(await shown(other), /export const other = 7/))
    assert.doesNotMatch(await shown(other), /export const run/)
    await other.locator(".view-line").first().click()
    await page.keyboard.press("End")
    await page.keyboard.type(" // mine")
    await other.getByText("your copy").waitFor()
    await eventually(() => assert.equal(readFileSync(join(folder, "edits/repo/src/other.ts"), "utf8"), "export const other = 7 // mine\n"))
    assert.ok(!existsSync(join(folder, "edits/repo/src/run.ts")))

    // The guide published again with the page open and the same file's editor at other lines (and an editor on that
    // file on the first page too): the editor is the one that was there, with what was typed in it, not the file as it
    // was read when the page opened; its copy is as it was, and what is typed next is added to it.
    const otherCopy = join(folder, "edits/repo/src/other.ts")
    const idle = () =>
      eventually(async () => {
        const thread = await server.rpc("tasks.get", { id: subject.task_id })
        assert.ok(!thread.running)
      }, TURN)
    await idle()
    await server.rpc("tasks.send", { id: subject.task_id, text: "fake-guide-again repo:src/other.ts repo-lines=1-1 repo-on-index" })
    await eventually(async () => {
      const published = await server.rpc("learning.guide", { id: subject.id })
      assert.match(published.pages[1].content, /editor repo:src\/other\.ts lines=1-1/)
    }, TURN)
    // (Its lines are marked once the page has the guide as published.)
    await other.locator(".guide-lines").first().waitFor({ timeout: TURN })
    assert.match(await shown(other), /export const other = 7 \/\/ mine/)
    await other.getByText("your copy").waitFor()
    assert.equal(readFileSync(otherCopy, "utf8"), "export const other = 7 // mine\n")
    await other.locator(".view-line").first().click()
    await page.keyboard.press("End")
    await page.keyboard.type("!")
    await eventually(() => assert.equal(readFileSync(otherCopy, "utf8"), "export const other = 7 // mine!\n"))
    assert.match(await shown(other), /export const other = 7 \/\/ mine!/)

    // The same file's editor on two pages, and the file changed on disk between them: going straight from one page to
    // the other, the editor made there reads the file itself, and has it as it is now.
    await other.getByRole("button", { name: /^Reset/ }).click()
    await eventually(() => assert.ok(!existsSync(otherCopy)))
    await eventually(async () => assert.doesNotMatch(await shown(other), /\/\/ mine/))
    writeFileSync(join(repo, "src/other.ts"), "export const other = 8\n")
    await pages.getByRole("button", { name: "The fake subject" }).click()
    await page.waitForURL(/\/guide\/index$/)
    await other.locator(".monaco-editor").first().waitFor()
    await eventually(async () => assert.match(await shown(other), /export const other = 8/))
    assert.equal(await other.getByText("your copy").count(), 0)
    // And back the same way: the file as it is now there too, and what is typed a copy of that.
    await pages.getByRole("button", { name: "How it runs" }).click()
    await page.waitForURL(/\/guide\/how-it-runs$/)
    await other.locator(".monaco-editor").first().waitFor()
    await eventually(async () => assert.match(await shown(other), /export const other = 8/))
    await other.locator(".view-line").first().click()
    await page.keyboard.press("End")
    await page.keyboard.type(" // eight")
    await eventually(() => assert.equal(readFileSync(otherCopy, "utf8"), "export const other = 8 // eight\n"))
  })
})

// HE-141: the GPUI page lost what was typed in the last 0.7 s before the subject was left.
test("what's typed in a guide's editor is kept as the subject is left, and there on coming back", async () => {
  const copy = join(server.dataDir, "documents", subject.task_id, "edits/work/exercises/first.ts")
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    const saves = gate()
    await routeRpc(page, (r) => (r.tag === "learning.saveFile" ? saves.hold() : undefined))
    await ui.run([`goto /p/${board.project.id}/learn`, "wait Demo: the language"])
    const openGuide = () => page.getByRole("list", { name: "Subjects" }).getByRole("button", { name: "Guide" }).click()
    await openGuide()
    const editor = page.locator('[data-editor="work:exercises/first.ts"]')
    await editor.getByTitle(/^TypeScript.* is running on the host: hover a name/).waitFor()
    await eventually(async () => assert.match(await shown(editor), /make this return 42/))
    await editor.locator(".view-line").nth(2).click()
    await page.keyboard.press("End")
    await page.keyboard.type(" + 42")
    // Left at once, by the page's own history: sent as it goes, and not answered yet.
    await page.goBack()
    await ui.run(["wait Demo: the language", "gone [data-editor]"])
    await eventually(() => assert.ok(saves.held() > 0))
    assert.ok(!existsSync(copy))
    // Opened again before it's kept, the editor has what was typed, not the file as its host still has it.
    await openGuide()
    await eventually(async () => assert.match(await shown(editor), /return 0 \+ 42/))
    await eventually(() => {
      saves.release()
      assert.match(readFileSync(copy, "utf8"), /return 0 \+ 42/)
    })
    await editor.getByText("your copy").waitFor()
  })
  await server.rpc("learning.resetFile", { id: subject.id, file: { root: "work", path: "exercises/first.ts" } })
})

test("a subject without a guide says so on its Guide tab, and New subject takes a Docs document to work from", async () => {
  const bare = await server.rpc("learning.create", { subject: { project_id: board.project.id, name: "Demo: no guide", scope: "fake-quiz" } })
  await withBrowser(server, { timeout: TURN }, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}/learn/${bare.id}/guide`, "wait No guide yet"])
    await ui.run([`goto /p/${board.project.id}/learn`, "wait Demo: no guide"])
    await ui.run(["click role=button[name='New subject'] >> nth=0", "wait role=dialog[name='New subject']"])
    const dialog = page.getByRole("dialog", { name: "New subject" })
    assert.equal(await dialog.getByRole("radio", { name: "None", exact: true }).getAttribute("aria-checked"), "true")
    await dialog.getByRole("radio", { name: "A Docs document" }).click()
    await dialog.getByRole("textbox", { name: "The document's link or slug" }).waitFor()
  })
})
