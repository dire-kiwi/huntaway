import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { describe, test } from "vite-plus/test"
import { eventually, failure, gate, git, gitCommit, makeProfile, pick, routeRpc, seedThread, success, updateTask, withBoard } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

const lines = (n, f = (i) => `line ${i}`) => Array.from({ length: n }, (_, i) => `${f(i + 1)}\n`).join("")
const tsLines = (f = (i) => `export const line${i} = ${i};`) => lines(30, f)
const tree = (name) => `role=treeitem[name='${name}']`
const chgPath = (p) => `css=[data-testid=changes-path][title='${p}']`
const codePath = (p) => `css=[data-testid=code-path][title='${p}']`
const waitFor = (check, ms = 5000) => eventually(async () => assert.ok(await check(), `timed out waiting for ${check}`), ms)
const lineNum = (page, i) => page.locator(`[data-diff="src/app.ts"] [data-i="${i}"] > span`).first()
const pickThree = async (page) => lineNum(page, (await diffRows(page))(/^\s*3\s*-export const line3/)).click()

async function openAppInCode(run, task) {
  await run([`goto /t/${task.id}`, "click Changes", `click ${tree("app.txt")}`, `wait ${chgPath("app.txt")}`])
  await run([
    "click css=[data-testid=changes-view] button[title='Open in the Code tab']",
    `wait ${codePath("app.txt")}`,
    "wait css=[data-n='19'].bg-accent\\/15",
  ])
}

function initRepo(dir, files) {
  mkdirSync(dir, { recursive: true })
  git(dir, "init", "-q", "-b", "main")
  for (const [rel, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, rel)), { recursive: true })
    writeFileSync(join(dir, rel), content)
  }
  git(dir, "add", ".")
  gitCommit(dir, "init")
  return dir
}

async function setupWorktreeTask(ctx, { name, key, title, files }) {
  const repo = initRepo(`${ctx.server.dataDir}/${name.toLowerCase()}`, files)
  const project = await ctx.rpc("projects.create", { project: { profile_id: ctx.profile.id, name, repo_path: repo, key, base_branch: "main" } })
  const task = await ctx.rpc("tasks.create", { task: { project_id: project.id, title } })
  return ctx.rpc("git.setupWorktree", { id: task.id })
}

async function clickWord(page, n, word) {
  const at = await page.locator(`css=[data-n='${n}'] [data-code]`).evaluate((code, w) => {
    const walker = document.createTreeWalker(code, NodeFilter.SHOW_TEXT)
    let offset = code.textContent.indexOf(w)
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (offset < node.textContent.length) {
        const range = document.createRange()
        range.setStart(node, offset)
        range.setEnd(node, offset + 1)
        const box = range.getBoundingClientRect()
        return { x: box.left + box.width / 2, y: box.top + box.height / 2 }
      }
      offset -= node.textContent.length
    }
    return null
  }, word)
  if (!at) throw new Error(`${word} isn't in line ${n}`)
  await page.mouse.click(at.x, at.y)
}

async function diffRows(page) {
  const rowsOf = page.locator('[data-diff="src/app.ts"] [data-i]')
  await rowsOf.filter({ hasText: "export const ten" }).first().waitFor()
  const rows = await rowsOf.evaluateAll((els) => els.map((e) => [e.dataset.i, e.textContent]))
  return (re) => {
    const row = rows.find(([, t]) => re.test(t))
    assert.ok(row, `no row matches ${re}`)
    return row[0]
  }
}

describe("changes and code", () => {
  const ctx = withBoard({
    setup: async (c) => {
      c.changesTask = await setupWorktreeTask(c, {
        name: "Shop",
        key: "SHOP",
        title: "Edit the app",
        files: { "app.txt": lines(30), "src/lib/util.txt": lines(5), "untouched.txt": "as it was\n" },
      })
      c.wt = c.changesTask.worktree_path
      writeFileSync(
        `${c.wt}/app.txt`,
        lines(30, (i) => (i === 20 ? "twenty" : `line ${i}`)),
      )
      gitCommit(c.wt, "Name twenty", ["-a"])
      writeFileSync(
        `${c.wt}/src/lib/util.txt`,
        lines(5, (i) => (i === 2 ? "two" : `line ${i}`)),
      )
      writeFileSync(`${c.wt}/new.txt`, "a\nb\n")
      c.codeTask = await setupWorktreeTask(c, {
        name: "CodeShop",
        key: "CODE",
        title: "Read the code",
        files: {
          "README.md": "# The shop\n\nIt sells things.\n",
          "src/util.ts": "export function helper(s: string) {\n  return s.trim()\n}\n",
          "src/parse.ts": 'import { helper } from "./util"\n\nexport const parse = (text: string) => helper(text)\n',
        },
      })
    },
  })
  test("the tree lists only the changed files, and shows the diff of the one picked", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /t/${ctx.changesTask.id}`, "click Changes", `wait ${tree("app.txt")}`, `wait ${tree("util.txt")}`, `wait ${tree("new.txt")}`])
      await run([`wait ${tree("src/lib")}`, "wait 3 files changed against main"])
      assert.equal(await page.locator(tree("untouched.txt")).count(), 0)
      await run(["wait css=[data-diff='app.txt']", "wait css=[data-diff='src/lib/util.txt']"])
      await run([`click ${tree("util.txt")}`, `wait ${chgPath("src/lib/util.txt")}`, `wait ${tree("util.txt")}[selected]`])
      await run(["gone css=[data-diff='app.txt']", "wait css=[data-diff='src/lib/util.txt'] >> text=two"])
      await run(["press j", `wait ${chgPath("app.txt")}`, "press k", `wait ${chgPath("src/lib/util.txt")}`])
      await run(["press Escape", "gone css=[data-testid=changes-path]", "wait css=[data-diff='app.txt']"])
      assert.match(page.url(), /task=/)
      await run([`click ${tree("src/lib")}`, `gone ${tree("util.txt")}`, `click ${tree("src/lib")}`, `wait ${tree("util.txt")}`])
      await run(["press t", "type new", "press Enter", `wait ${chgPath("new.txt")}`])
      await run(["click All changes", "gone css=[data-testid=changes-path]", "press j", "wait css=[data-testid=changes-path]"])
    }))
  test("Escape closes the Discard dialog and leaves the file picked", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /t/${ctx.changesTask.id}`, "click Changes", `click ${tree("util.txt")}`, `wait ${chgPath("src/lib/util.txt")}`])
      await page.locator("[data-diff='src/lib/util.txt'] [data-line]", { hasText: "two" }).locator("> span").first().click()
      await run(["press n", "wait What should the agent know", "type A note.", "press Enter", "wait 1 comment for the agent"])
      await run(["click role=button[name='Discard']", "wait Discard the comments", "press j", "press Escape", "gone Discard the comments"])
      await run([`wait ${chgPath("src/lib/util.txt")}`, "wait 1 comment for the agent"])
    }))
  test("a file opens in the Code tab, at its first change", () =>
    ctx.open(async ({ run }) => {
      await openAppInCode(run, ctx.changesTask)
      await run(["click Changes", `wait ${chgPath("app.txt")}`, "press Escape"])
      await run(["click role=button[name='Open src/lib/util.txt in the Code tab']", `wait ${codePath("src/lib/util.txt")}`])
    }))
  test("narrow, a file opens in the Code tab on the file, at its first change", () =>
    ctx.open({ size: "600x900" }, ({ run }) => openAppInCode(run, ctx.changesTask)))
  test("new changes show as the agent makes them", () =>
    ctx.open(async ({ run }) => {
      await run([`goto /t/${ctx.changesTask.id}`, "click Changes", `wait ${tree("new.txt")}`])
      writeFileSync(`${ctx.wt}/later.txt`, "made later\n")
      await eventually(() => run([`wait ${tree("later.txt")}`]), 15000)
    }))
  test("the keys that work on every page leave the Changes tab's alone", async () => {
    await makeProfile(ctx.server, "Work").catch(() => {})
    await ctx.open(async ({ page, run }) => {
      await run([`goto /t/${ctx.changesTask.id}`, "click Changes", `wait ${tree("new.txt")}`])
      const at = page.url()
      await run(["press a", "press p", "press Shift+P", "sleep 200"])
      assert.equal(page.url(), at)
    })
  })
  test("every new file is listed, those whose contents the diff hasn't too, and a diff cut short says so", async () => {
    mkdirSync(`${ctx.wt}/gen`)
    for (let i = 1; i <= 55; i++) writeFileSync(`${ctx.wt}/gen/n${String(i).padStart(2, "0")}.txt`, `file ${i}\n`)
    writeFileSync(
      `${ctx.wt}/big.txt`,
      lines(250_000, (i) => `a long enough line, number ${i}`),
    )
    try {
      await ctx.open(async ({ run }) => {
        await run([`goto /t/${ctx.changesTask.id}`, "click Changes", `wait ${tree("n55.txt")}`, "wait The diff is too big to read whole"])
        await run(["wait text=/\\d+\\+ files changed/", `click ${tree("n55.txt")}`, `wait ${chgPath("gen/n55.txt")}`])
        await run(["wait Its contents aren't in the diff", "click open it in the Code tab", `wait ${codePath("gen/n55.txt")}`])
      })
    } finally {
      rmSync(`${ctx.wt}/gen`, { recursive: true })
      rmSync(`${ctx.wt}/big.txt`)
    }
  })
  test("finds a file, looks a name up, follows a use and goes back", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /t/${ctx.codeTask.id}`, "click Code", "wait role=heading[name='The shop']", `wait ${tree("src")}`])
      await run(["press t", "type util", "press Enter", "wait css=[data-n='0'] >> text=helper", `wait ${tree("util.ts")}[selected]`])
      await clickWord(page, 0, "helper")
      await run(["wait role=heading[name=/Definitions/]"])
      const panel = page.getByLabel("Symbol")
      await panel.getByText("util.ts").first().waitFor()
      await panel.getByText("parse.ts").first().waitFor()
      await panel.getByRole("button", { name: /export const parse/ }).click()
      await run([`wait ${codePath("src/parse.ts")}`, "wait css=[data-n='2'].bg-accent\\/15"])
      await run(["click Back (Alt+←)", `wait ${codePath("src/util.ts")}`, "press Escape", "gone role=heading[name=/Definitions/]"])
      assert.match(page.url(), /task=/)
    }))
})

describe("line comments", () => {
  const ctx = withBoard({
    args: ["--fake-claude"],
    seed: "agent",
    setup: async (c) => {
      c.task = await setupWorktreeTask(c, { name: "Shop", key: "SHOP", title: "Edit the app", files: { "src/app.ts": tsLines() } })
      const wt = c.task.worktree_path
      writeFileSync(
        `${wt}/src/app.ts`,
        tsLines((i) => (i === 10 ? "export const ten = 10;" : `export const line${i} = ${i};`)),
      )
      gitCommit(wt, "Name ten", ["-a"])
      writeFileSync(
        `${wt}/src/app.ts`,
        tsLines((i) => (i === 3 ? "export const three = 3;" : i === 10 ? "export const ten = 10;" : `export const line${i} = ${i};`)),
      )
    },
  })

  const DRAFT = "What should the agent know"
  const BRANCH = "the branch's changes against main, uncommitted ones too"
  const prompts = () =>
    (existsSync(`${ctx.server.dataDir}/fake-claude.log`) ? readFileSync(`${ctx.server.dataDir}/fake-claude.log`, "utf8") : "")
      .split("\n")
      .filter(Boolean)
      .map((l) => JSON.parse(l).prompt)
  const openFile = () => [`goto /t/${ctx.task.id}`, "click Changes", `click ${tree("app.ts")}`, `wait ${chgPath("src/app.ts")}`]
  test("comments on a file's lines reach the agent in one message", () =>
    ctx.open(async ({ page, run }) => {
      await run(openFile())
      const at = await diffRows(page)
      await page.locator("textarea").first().click()
      await pickThree(page)
      await run(["press n", `wait ${DRAFT}`, "type Name it after its value.", "press Enter", `gone ${DRAFT}`, "wait Comment for the agent on removed line 3"])
      await lineNum(page, at(/^\s*10\s*-export const line10/)).click()
      await lineNum(page, at(/^\s*10\s*\+export const ten/)).click({ modifiers: ["Shift"] })
      await run(["press n", `wait ${DRAFT}`, "type Keep the old name too.", "press Enter", `gone ${DRAFT}`, "wait 2 comments for the agent"])
      await run(["click Send to the agent", "gone 2 comments for the agent"])
      await waitFor(() => prompts().some((p) => p.includes("Keep the old name too.")))
      const prompt = prompts().find((p) => p.includes("Keep the old name too."))
      assert.match(prompt, /2 comments on the diff:/)
      const f = "```"
      assert.ok(prompt.includes(`**src/app.ts**, removed line 3 (${BRANCH}):\n${f}diff\n-export const line3 = 3;\n${f}\nName it after its value.`))
      assert.ok(
        prompt.includes(`**src/app.ts**, line 10 (${BRANCH}):\n${f}diff\n-export const line10 = 10;\n+export const ten = 10;\n${f}\nKeep the old name too.`),
      )
    }))
  test("unsent comments and drafts survive switching tabs and a reload, and show in the composer", () =>
    ctx.open(async ({ page, run }) => {
      await run(openFile())
      await pickThree(page)
      await run(["press n", `wait ${DRAFT}`, "type Half a thought", "click Thread", "click Changes", "wait Half a thought"])
      await run([`goto /t/${ctx.task.id}`, "click Changes", "wait Half a thought", "click Half a thought", "press End"])
      await run(["type , finished.", "press Enter", "wait Half a thought, finished.", "wait 1 comment for the agent"])
      await run(["click Thread", "wait A comment on the diff, sent with this message", "wait app.ts:3", "click Remove the comment", "gone app.ts:3"])
      await run(["click Changes", "wait app.ts", "wait export const three", "gone 1 comment for the agent", "gone Half a thought"])
    }))
  test("the composer sends the comments with what's typed", async () => {
    await waitFor(async () => !(await ctx.rpc("tasks.get", { id: ctx.task.id })).running, 15000)
    await ctx.open(async ({ page, run }) => {
      await run(openFile())
      await pickThree(page)
      await run(["press n", `wait ${DRAFT}`, "type Use a better name.", "press Enter", "wait 1 comment for the agent"])
      await run(["click Thread", "wait app.ts:3", "click Add a message to the comment", "type Two things:", "press Enter", "gone app.ts:3"])
      await waitFor(() => prompts().some((p) => p.includes("Use a better name.")))
      assert.match(
        prompts().find((p) => p.includes("Use a better name.")),
        /Two things:\n\nA comment on the diff:\n\n\*\*src\/app\.ts\*\*, removed line 3 \(the branch's changes against main, uncommitted ones too\):/,
      )
    })
  })
  test("a line's comment button comments on that line, or on the lines picked if it's one of them", () =>
    ctx.open(async ({ page, run }) => {
      await run(openFile())
      const diff = '[data-diff="src/app.ts"]'
      const at = await diffRows(page)
      const button = async (i) => (
        await page.locator(`${diff} [data-i="${i}"]`).hover(),
        page.locator(`${diff} button[title^="Comment for the agent"]`).click()
      )
      await lineNum(page, at(/^\s*8\s*8\s/)).click()
      await button(at(/^\s*12\s*12\s/))
      await run([`wait ${DRAFT}`, "wait Comment for the agent on line 12", "click Discard", `gone ${DRAFT}`])
      await lineNum(page, at(/^\s*8\s*8\s/)).click()
      await lineNum(page, at(/^\s*12\s*12\s/)).click({ modifiers: ["Shift"] })
      await button(at(/^\s*10\s*-/))
      await run([`wait ${DRAFT}`, "wait Comment for the agent on lines 8–12", "type All of these.", "press Enter", "wait 1 comment for the agent"])
      const draft = await page.evaluate(() => JSON.parse(Object.entries(localStorage).find(([k]) => k.startsWith("ia.review."))[1]))
      assert.equal(
        draft.comments[0].lines.join("\n"),
        " export const line8 = 8;\n export const line9 = 9;\n-export const line10 = 10;\n+export const ten = 10;\n export const line11 = 11;\n export const line12 = 12;",
      )
    }))
  test("diffs are highlighted, and the split layout is remembered", () =>
    ctx.open(async ({ page, run }) => {
      await run(openFile())
      await waitFor(async () => (await page.locator('[data-diff="src/app.ts"] span[style*="color"]').count()) > 0, 10000)
      const color = (text) =>
        page
          .locator('[data-diff="src/app.ts"] span[style*="color"]', { hasText: text })
          .first()
          .evaluate((e) => getComputedStyle(e).color)
      assert.notEqual(await color(/^export$/), await color(/^line3$/))
      await run(["press |"])
      const pair = page.locator('[data-diff="src/app.ts"] > div.flex:has(> div.w-1\\/2)', { hasText: "export const three" })
      await pair.waitFor()
      assert.match(await pair.textContent(), /line3 = 3;.*three = 3;/)
      await run(openFile())
      await pair.waitFor()
    }))
})

describe("checks, reviewers, and terminal", () => {
  const ctx = withBoard({
    setup: async (c) => {
      const checksProject = await c.projectOf("Shop", "SHOP")
      c.checksProject = await c.rpc("projects.update", { id: checksProject.id, patch: { watch_pull_requests: "off", done_when_merged: false } })
      c.previewProject = await c.projectOf("Previews", "PRV")
    },
  })

  const PR = "https://github.com/o/r/pull/7"
  const prSnapshot = (outcome, failed = []) => ({
    url: PR,
    head: "c0ffee1234",
    outcome,
    failed,
    more_failed: 0,
    pending: 0,
    passed: 2,
    since: new Date().toISOString(),
  })

  async function taskWithChecks(page, title, checks) {
    const task = await ctx.task({ title }, ctx.checksProject)
    await updateTask(ctx.server, task, { pr_url: PR })
    const given = (t) => (t.id === task.id ? { ...t, pr_checks: checks } : t)
    const calls = []
    await routeSockets(page, {
      rewrite: (tag, v) =>
        tag !== "board.watch" ? v : v.type === "snapshot" ? { ...v, tasks: v.tasks.map(given) } : v.task ? { ...v, task: given(v.task) } : v,
      handle: (r) =>
        r.tag === "tasks.fixChecks"
          ? (calls.push(r.payload.id), failure({ _tag: "Conflict", reason: "nothing_failed", detail: "no checks have failed on o/r#7's head commit" }))
          : undefined,
    })
    return { task, calls }
  }
  for (const { name, checks, shown } of [
    { name: "never read", checks: null, shown: "Reads the pull request's checks now" },
    { name: "last read when they passed", checks: prSnapshot("passed"), shown: "Checks passed on c0ffee1 as last read" },
  ]) {
    test(`Fix broken checks is there for a pull request ${name}, and says when nothing failed`, () =>
      ctx.open(async ({ page, run }) => {
        const { task, calls } = await taskWithChecks(page, `Unwatched, ${name}`, checks)
        await run([`goto /p/${ctx.checksProject.id}?task=${task.id}`, `wait ${shown}`])
        assert.equal(await page.locator("[title*='checks failed'], [title*='check failed']").count(), 0)
        await run(["click Fix broken checks", "wait no checks have failed on o/r#7's head commit"])
        assert.deepEqual(calls, [task.id])
      }))
  }
  test("failed checks from the last read are listed with links to their runs, and marked on the card", () =>
    ctx.open(async ({ page, run }) => {
      const failed = [{ name: "Tests / server", conclusion: "failure", url: "https://github.com/o/r/actions/runs/9/job/42" }]
      const { task } = await taskWithChecks(page, "Failing", prSnapshot("failed", failed))
      await run([`goto /p/${ctx.checksProject.id}?task=${task.id}`, "wait 1 check failed on", "wait Fix broken checks"])
      assert.equal(await page.getByRole("link", { name: "Tests / server" }).getAttribute("href"), failed[0].url)
      assert.equal(await page.locator(`[data-task='${task.id}'] [title^='1 check failed on #7']`).count(), 1)
    }))
  test("preview checks leave the browser's connections for the rest of the board", async () => {
    const names = Array.from({ length: 8 }, (_, i) => `Preview ${i}`)
    for (const title of names) {
      const task = await ctx.task({ title, status: "in_review" }, ctx.previewProject)
      await updateTask(ctx.server, task, { preview_url: `http://127.0.0.1:1/${title.replace(" ", "-")}` })
      if (title === "Preview 0") seedThread(ctx.server, task, [{ id: "legacy:1", type: "user_message", text: "Is the preview up?" }])
    }
    await ctx.open(async ({ page, run }) => {
      const held = gate()
      const checked = new Set()
      await routeRpc(page, (r) => (r.tag === "board.previewStatus" ? (checked.add(r.payload.url), held.hold()) : undefined))
      await run([`goto /p/${ctx.previewProject.id}`, ...names.map((t) => `wait ${t}`)])
      await eventually(() => assert.equal(held.held(), names.length), 15_000)
      await run(["click Preview 0", "wait Is the preview up?"])
      while (checked.size < names.length) {
        await eventually(() => assert.ok(held.held() > 0), 15_000)
        held.release(success({ up: false, status: null }))
      }
      assert.equal(checked.size, names.length)
    })
  })
  test("a reviewer's own instructions and skills are saved, and kept when its other settings change", async () => {
    const saved = (until) =>
      eventually(async () => {
        const { reviewers } = await ctx.rpc("projects.get", { id: ctx.project.id })
        assert.ok(until(reviewers))
        return reviewers
      })
    await ctx.rpc("projects.update", {
      id: ctx.project.id,
      patch: {
        reviewers: [
          { claude_config_id: null, model: null, effort: null },
          { claude_config_id: null, model: "haiku", effort: null },
        ],
      },
    })
    await ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}/settings/review`, "wait Reviewers"])
      const toggles = page.getByRole("button", { name: "Instructions and skills" })
      await toggles.first().waitFor()
      assert.equal(await toggles.count(), 2)
      await toggles.nth(1).click()
      const prompt = page.getByRole("textbox", { name: "What it looks for" })
      assert.match(await prompt.inputValue(), /^Look for correctness problems/)
      await prompt.fill("Only look for security holes.")
      await page.getByLabel("Skills it uses", { exact: true }).fill("audit, /security-review")
      await pick(page.locator("[role=combobox][title='Effort']").nth(1), { index: 1 })
      await run(["click Save changes"])
      let r = await saved((xs) => xs[1].prompt)
      assert.deepEqual(
        [r.length, r[0].prompt, r[1].prompt, r[1].skills, r[1].model],
        [2, undefined, "Only look for security holes.", ["audit", "security-review"], "haiku"],
      )
      await page.reload()
      await run(["wait Reviewers"])
      await toggles.first().waitFor()
      await toggles.nth(1).click()
      assert.equal(await page.getByRole("textbox", { name: "What it looks for" }).inputValue(), "Only look for security holes.")
      assert.equal(await page.getByLabel("Skills it uses", { exact: true }).inputValue(), "audit, security-review")
      await run(["click Reset to default", "click Save changes"])
      r = await saved((xs) => !xs[1].prompt)
      assert.deepEqual([r[1].prompt, r[1].skills], [undefined, ["audit", "security-review"]])
    })
  })
  for (const tool of [false, true])
    test(`${tool ? "lazygit" : "terminal"} opens without a canvas context and survives hiding and reconnecting`, async () => {
      const task = await ctx.task({ title: "Terminal rendering", status: "in_review" })
      if (tool) await ctx.rpc("host.updateSettings", { patch: { terminal_tools: [{ id: "lg", name: "lazygit", command: "lazygit" }] } })
      await ctx.open(async ({ page, run }) => {
        await page.addInitScript(() => {
          const orig = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, "getContext").value
          HTMLCanvasElement.prototype.getContext = function (...args) {
            return this.classList.contains("xterm-text-layer") ? null : Reflect.apply(orig, this, args)
          }
        })
        let tickets = 0,
          socket,
          connections = 0
        const calls = await routeRpc(page, (r) => {
          if (r.tag === "terminal.status") return success({ available: true, running: true, cwd: "/test", reason: null, tool: null })
          if (r.tag === "terminal.open") return success({ ticket: `t${++tickets}` })
          return r.tag === "terminal.kill" ? success(null) : undefined
        })
        const input = [],
          resizes = []
        await page.routeWebSocket(/\/api\/terminal\//, (ws) => {
          socket = ws
          connections++
          assert.match(new URL(ws.url()).pathname, new RegExp(`/api/terminal/t${tickets}$`))
          const sized = { before: 0, after: [] }
          resizes.push(sized)
          let output = false
          ws.onMessage((data) => {
            const frame = typeof data === "string" ? JSON.parse(data) : null
            if (frame === null) input.push(data.toString())
            else if (frame.type === "resize" && output) sized.after.push(frame)
            else if (frame.type === "resize") {
              sized.before++
              output = true
              ws.send(Buffer.from("Terminal output ready\r\n$ "))
            }
          })
          ws.send(JSON.stringify({ type: "ready" }))
        })
        await run([`goto /t/${task.id}`, tool ? "click Open lazygit in a terminal" : "click terminal"])
        await page.locator(".xterm").waitFor({ timeout: 20000 })
        await eventually(() => assert.ok(connections))
        assert.deepEqual(calls.find((c) => c.tag === "terminal.open")?.payload, { task_id: task.id, tool: tool ? "lg" : null })
        await page.getByText("Terminal output ready", { exact: false }).waitFor()
        await eventually(() => assert.ok(resizes[0]?.before >= 1 && resizes[0].after.length >= 1))
        assert.ok(resizes[0].after[0].cols > 0 && resizes[0].after[0].rows > 0)
        await page.locator(".xterm-helper-textarea").press("a")
        await eventually(() => assert.ok(input.includes("a")))
        await run(["click thread"])
        await page.waitForTimeout(100)
        await run([tool ? 'click [title="lazygit (open)"]' : "click terminal"])
        await page.getByText("Terminal output ready", { exact: false }).waitFor({ state: "visible" })
        assert.equal(connections, 1)
        socket.close({ code: 1000, reason: "Session ended" })
        await run([tool ? "click Start lazygit again" : "click Start a new session"])
        await page.getByText("Terminal output ready", { exact: false }).waitFor()
        assert.equal(connections, 2)
      })
      if (tool) await ctx.rpc("host.updateSettings", { patch: { terminal_tools: [] } })
    })
  test("a real tmux shell displays command output", { skip: spawnSync("tmux", ["-V"]).status !== 0 }, async () => {
    const task = await ctx.task({ title: "Real terminal", status: "in_review" })
    try {
      await ctx.open(async ({ page, run }) => {
        await run([`goto /t/${task.id}`, "click terminal"])
        await page.getByText("tmux", { exact: true }).waitFor()
        const input = page.locator(".xterm-helper-textarea")
        await input.fill("printf '\\110\\101\\055\\061\\063\\061\\055\\117\\113\\n'")
        await input.press("Enter")
        await page.locator(".xterm-rows").getByText("HA-131-OK", { exact: false }).waitFor()
      })
    } finally {
      await ctx.rpc("terminal.kill", { task_id: task.id, tool: null })
    }
  })
})
