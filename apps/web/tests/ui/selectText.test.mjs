// HE-141: text on the page can be selected and copied with the keys, as a browser's page has it. The GPUI page draws its
// text on a canvas, so what the browser does by itself is its own there: a user's message, a tool's input and output, a
// diff and a file are dragged over, their words double-clicked and their lines triple-clicked, here on either page.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdirSync, writeFileSync } from "node:fs"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, makeProfile, seedThread, startServer, withBrowser } from "./harness.mjs"

const SAID = "Keep  two spaces here\n\nand this last line"
const OUTPUT = "alpha beta\n\tgamma\ndelta"
const CODE = "export const port = 1\nexport const host = port\n"

const git = (dir, ...args) => execFileSync("git", ["-C", dir, ...args], { encoding: "utf8" })

let server, task
beforeAll(async () => {
  server = startServer()
  const repo = `${server.dataDir}/shop`
  mkdirSync(repo, { recursive: true })
  git(repo, "init", "-q")
  git(repo, "config", "user.name", "t")
  git(repo, "config", "user.email", "t@t")
  writeFileSync(`${repo}/app.ts`, CODE)
  git(repo, "add", ".")
  git(repo, "commit", "-qm", "init")
  const profile = await makeProfile(server, "Default")
  const base = git(repo, "branch", "--show-current").trim()
  const project = await server.rpc("projects.create", { project: { profile_id: profile.id, name: "Shop", repo_path: repo, key: "SHOP", base_branch: base } })
  task = await server.rpc("tasks.create", { task: { project_id: project.id, title: "Select the text", status: "in_review" } })
  task = await server.rpc("git.setupWorktree", { id: task.id })
  writeFileSync(`${task.worktree_path}/app.ts`, CODE.replace("port = 1", "port = 2"))
  seedThread(server, task, [
    { id: "legacy:101", type: "user_message", text: SAID },
    {
      id: "toolu_1",
      type: "tool_call",
      name: "Bash",
      kind: "shell",
      input: { command: "echo names" },
      command: "echo names",
      status: "completed",
      result: { content: OUTPUT },
    },
    {
      id: "toolu_2",
      type: "tool_call",
      name: "Edit",
      kind: "edit",
      input: { file_path: "/repo/src/config.ts", old_string: "const port = 1", new_string: "const port = 2" },
      status: "completed",
      result: { content: "The file was updated." },
    },
    { id: "legacy:102:0", type: "assistant_message", text: "Done." },
  ])
})
afterAll(() => server?.stop())

/** What Ctrl+C puts on the clipboard. */
async function copied(page) {
  await page.evaluate(() => navigator.clipboard.writeText("(nothing)"))
  await page.keyboard.press("Control+c")
  return eventually(async () => {
    const text = await page.evaluate(() => navigator.clipboard.readText())
    assert.notEqual(text, "(nothing)")
    return text.replaceAll("\r\n", "\n")
  })
}

/** Drags from the start of `from`'s first line to the end of `to`'s last. */
async function drag(page, from, to, inset = 14) {
  const a = await from.boundingBox()
  const b = await to.boundingBox()
  await page.mouse.move(a.x + 1, a.y + inset)
  await page.mouse.down()
  await page.mouse.move(a.x + 30, a.y + inset, { steps: 3 })
  await page.mouse.move(b.x + b.width - 1, b.y + b.height - inset, { steps: 5 })
  await page.mouse.up()
}

const withPage = (f) =>
  withBrowser(server, {}, async (ui) => {
    await ui.page.context().grantPermissions(["clipboard-read", "clipboard-write"])
    await f(ui, ui.page)
  })

test("a user's message is selected by dragging, by the word and by the line", () =>
  withPage(async (ui, page) => {
    await ui.run([`goto /t/${task.id}`, "wait and this last line"])
    const said = page.getByText("and this last line").last()
    await drag(page, said, said)
    assert.equal(await copied(page), SAID)
    // "Keep", then its line.
    const at = await said.boundingBox()
    await page.mouse.click(at.x + 24, at.y + 14, { clickCount: 2 })
    assert.equal((await copied(page)).trim(), "Keep")
    await page.mouse.click(at.x + 24, at.y + 14, { clickCount: 3 })
    assert.equal((await copied(page)).trim(), "Keep  two spaces here")
  }))

test("a tool's output and an edit's diff are selected, and their rows still fold", () =>
  withPage(async (ui, page) => {
    await ui.run([`goto /t/${task.id}`, "wait Done.", "click echo names", "wait delta"])
    const out = page.getByText("delta").last()
    await drag(page, out, out, 10)
    assert.equal(await copied(page), OUTPUT)
    await ui.run(["click echo names", "gone delta"])
    await ui.run(["click config.ts", "wait + const port = 2"])
    await drag(page, page.getByText("- const port = 1").last(), page.getByText("+ const port = 2").last(), 8)
    assert.equal(await copied(page), "- const port = 1\n+ const port = 2")
  }))

test("a diff is selected without its line numbers and marks", () =>
  withPage(async (ui, page) => {
    await ui.run([`goto /t/${task.id}`, "click Changes", "wait css=[data-diff='app.ts']"])
    // Once its colours have come: React draws the lines again with them, which drops what was selected.
    await page.locator("[data-diff='app.ts'] [data-line] span[style*=color]").first().waitFor()
    const line = (text) => page.locator("[data-diff='app.ts'] [data-line]").filter({ hasText: text }).last()
    const from = await line("port = 1").boundingBox()
    const to = await line("host = port").boundingBox()
    // From the code's start (after the numbers and the mark) to past the last line's end.
    await page.mouse.move(from.x + 62, from.y + 9)
    await page.mouse.down()
    await page.mouse.move(from.x + 90, from.y + 9, { steps: 3 })
    await page.mouse.move(to.x + 400, to.y + 9, { steps: 5 })
    await page.mouse.up()
    const text = await copied(page)
    assert.match(text, /port = 1\n+export const port = 2\n+export const host = port\s*$/)
    assert.doesNotMatch(text, /^[-+]|\n[-+]/)
  }))

test("a file's text is selected by dragging, and a click on a name still looks it up", () =>
  withPage(async (ui, page) => {
    await ui.run([`goto /t/${task.id}`, "click Code", "click role=treeitem[name='app.ts']", "wait css=[data-n='1'] span[style*=color]"])
    const row = (n) => page.locator(`[data-n='${n}'] [data-code]`)
    const a = await row(0).boundingBox()
    const b = await row(1).boundingBox()
    const url = page.url()
    await page.mouse.move(a.x + 1, a.y + 10)
    await page.mouse.down()
    await page.mouse.move(a.x + 40, a.y + 10, { steps: 3 })
    await page.mouse.move(b.x + 300, b.y + 10, { steps: 5 })
    await page.mouse.up()
    assert.equal((await copied(page)).trimEnd(), CODE.replace("port = 1", "port = 2").trimEnd())
    assert.equal(page.url(), url, "a drag doesn't look a name up")
    // Off the selection (a browser's click on selected text only drops it), then "host", on the second line.
    await page.mouse.click(b.x + 300, b.y + 200)
    await page.mouse.click(b.x + 14 * 7.5, b.y + 10)
    await ui.run(["wait role=heading[name=/Definitions/]"])
  }))
