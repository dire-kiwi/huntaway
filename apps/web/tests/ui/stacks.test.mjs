import assert from "node:assert/strict"
import { existsSync, rmSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { describe, test } from "vite-plus/test"
import { eventually, git, gitCommit, makeProfile, pick, routeRpc, updateTask, withBoard } from "./harness.mjs"

const card = (page, t) => page.locator(`[data-task="${t.id}"]`)
const mark = (t) => `[data-task="${t.id}"] [data-merge-work]`
const go = (ctx, q = "") => `goto /p/${ctx.project.id}${q}`
const u = (ctx, t, patch) => updateTask(ctx.server, t, patch)
const getTask = (ctx, id) => ctx.rpc("tasks.get", { id })
const wtTask = (ctx, title, more = {}) => ctx.task({ title, use_worktree: true, ...more })
const spread = (ui) => ui.context.addInitScript(() => window === window.top && localStorage.setItem("ia.board.stacks", "spread"))

const commitFile = (wt, file, content = `${file}\n`, msg = file) => {
  writeFileSync(join(wt, file), content)
  git(wt, "add", "-A")
  gitCommit(wt, msg)
}
const makeWt = async (ctx, fields, file, content, msg) => {
  const t = await ctx.task({ use_worktree: true, ...fields })
  const { worktree_path: wt, branch } = await ctx.rpc("git.setupWorktree", { id: t.id })
  if (file) commitFile(wt, file, content, msg)
  return { ...t, wt, branch }
}
const makeReview = async (ctx, title, more = {}) => {
  const t = await wtTask(ctx, title, more)
  const { worktree_path: wt } = await ctx.rpc("git.setupWorktree", { id: t.id })
  commitFile(wt, `${t.number}.txt`, title, title)
  await u(ctx, t, { status: "in_review" })
  return t
}
const untilTask = (ctx, id, check) =>
  eventually(async () => {
    const t = await getTask(ctx, id)
    assert.ok(check(t), JSON.stringify({ status: t.status, merges_into: t.merges_into, restack: t.restack, base_branch: t.base_branch }))
    return t
  }, 10_000)

const withShop = (setup) =>
  withBoard({
    seed: "none",
    setup: async (ctx) => {
      ctx.profile = await makeProfile(ctx.server)
      ctx.project = await ctx.projectOf("Shop", "SHOP")
      await setup(ctx)
    },
  })

describe("stacks", () => {
  let low, up
  const ctx = withShop(async (c) => {
    low = await makeReview(c, "Checkout rework")
    up = await makeReview(c, "Cart totals", { start_from: "SHOP-1" })
  })
  test("a stack is one card on the board, and spread or gathered lasts over a reload", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const [stack, colEl] = [page.locator("[data-stack]"), page.locator("section[data-status=in_review]")]
      const reloadWait = async (step) => {
        await page.reload()
        await ui.run([step])
      }
      await ui.run([go(ctx), "wait Spread the stack"])
      assert.deepEqual([await colEl.locator("[data-stack]").count(), (await card(page, low).count()) + (await card(page, up).count())], [1, 0])
      const [col, box] = [await colEl.boundingBox(), await stack.boundingBox()]
      assert.ok(box.x > col.x && box.x + box.width < col.x + col.width && box.height > 60, JSON.stringify({ col, box }))
      assert.match(await colEl.locator("span").nth(1).innerText(), /^1$/)
      assert.equal(await stack.locator("[data-part]").count(), 2)
      assert.doesNotMatch(await stack.innerText(), /SHOP-/)
      await ui.run(["click Spread the stack", "wait 1 of 2", "wait 2 of 2"])
      assert.equal(await stack.count(), 0)
      const [list, tabBox] = [
        await colEl.locator(".overflow-y-auto").boundingBox(),
        await page.getByRole("button", { name: "Gather the stack" }).first().boundingBox(),
      ]
      assert.ok(tabBox.y >= list.y, JSON.stringify({ list, tab: tabBox }))
      await reloadWait("wait 2 of 2")
      assert.equal(await stack.count(), 0)
      await ui.run(["click Gather the stack", "wait Spread the stack"])
      await reloadWait("wait Spread the stack")
      assert.equal(await card(page, low).count(), 0)
      const sw = page.getByRole("switch", { name: "Stacks gathered" })
      await sw.click()
      await ui.run(["wait 1 of 2"])
      await reloadWait("wait 1 of 2")
      assert.equal(await sw.getAttribute("aria-checked"), "false")
      await sw.click()
      await ui.run(["wait Spread the stack", "gone 1 of 2"])
    })
    await ctx.open({ size: "390x844", touch: true }, async (ui) => {
      await ui.run([go(ctx), "click role=tab[name=/In review/]", "click [data-stack] >> role=button[name='Stack menu']"])
      await ui.run(["wait Merge the stack", "wait Spread its cards"])
    })
  })
  test("a stack level waits for the one below it, and says so", async () => {
    await u(ctx, up, { status: "ready_for_merge" })
    await ctx.open(async (ui) => {
      const { page } = ui
      await spread(ui)
      await ui.run([go(ctx), "wait Checkout rework", "click button[data-status=ready_for_merge]", "wait Cart totals"])
      assert.match(await card(page, low).locator("[title^='Landing after this task']").innerText(), /1/)
      assert.match(await card(page, up).locator("button[title^='Lands after SHOP-1']").innerText(), /waits for\s*(SHOP-)?1/)
      assert.equal(await card(page, up).locator("[title^='Queued to merge']").count(), 0)
      await ui.run([go(ctx, `?task=${up.id}`), "wait Waits for SHOP-1, which it lands after, to be merged", "wait Lands after"])
      const t = await getTask(ctx, up.id)
      assert.deepEqual([t.status, t.merging, t.running], ["ready_for_merge", true, false])
    })
  })
  test("closing the task below asks where the level goes, and restacks it there", async () => {
    await u(ctx, low, { status: "done", resolution: "wont_fix" })
    await ctx.open(async (ui) => {
      await spread(ui)
      await untilTask(ctx, up.id, (t) => t.status === "needs_attention")
      await ui.run([go(ctx), "wait Cart totals"])
      assert.match(await card(ui.page, up).locator("button[title*='closed without being merged']").innerText(), /closed/)
      await ui.run([go(ctx, `?task=${up.id}`), "wait Choose where it goes now", "wait The board restacks its branch there"])
      await ui.run(["click Go where SHOP-1 was going", "gone The board restacks its branch there"])
      const t = await untilTask(ctx, up.id, (x) => x.restack === null && x.status !== "needs_attention" && x.start_from?.type === "commit")
      assert.equal(git(t.worktree_path, "log", "--format=%s", `${t.base_branch}..HEAD`).trim(), "Cart totals")
    })
  })
  test("dragging a stack's card to Ready for merge merges the whole stack, once its levels are through review", async () => {
    await ctx.rpc("projects.update", { id: ctx.project.id, patch: { auto_review: false } })
    const a = await makeReview(ctx, "Search index")
    const b = await makeReview(ctx, "Search filters", { start_from: `SHOP-${a.number}` })
    await u(ctx, b, { status: "in_progress" })
    await ctx.open(async (ui) => {
      const { page } = ui
      const [stack, queue] = [page.locator("[data-stack]", { hasText: "Search" }), page.locator("button[data-status=ready_for_merge]")]
      const col = (s) => page.locator(`section[data-status=${s}]`)
      const calls = await routeRpc(page)
      const moves = () => calls.filter((c) => c.tag === "tasks.mergeStack" || (c.tag === "tasks.update" && [a.id, b.id].includes(c.payload.id)))
      const checkRefused = async (want) => {
        await stack.dragTo(col("todo"))
        await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
        assert.deepEqual([moves(), [(await getTask(ctx, a.id)).status, (await getTask(ctx, b.id)).status]], [[], want])
      }
      await ui.run([go(ctx), "wait Spread the stack"])
      assert.equal(await col("in_progress").locator("[data-stack]").count(), 1)
      await stack.dragTo(queue)
      await ui.run(["wait The stack can't merge yet. Not through review yet", "wait (in progress)"])
      await checkRefused(["in_review", "in_progress"])
      await u(ctx, b, { status: "in_review" })
      await ui.run(["wait Ready to merge the whole stack"])
      assert.equal(await col("in_review").locator("[data-stack]").count(), 1)
      await checkRefused(["in_review", "in_review"])
      await stack.dragTo(queue)
      const [moved, bottom] = [
        await untilTask(ctx, b.id, (t) => t.status === "ready_for_merge"),
        await untilTask(ctx, a.id, (t) => t.status === "ready_for_merge" || t.merging),
      ]
      assert.ok(moved.stack_run && moved.stack_run === bottom.stack_run, JSON.stringify([bottom.stack_run, moved.stack_run]))
      await ui.run(["wait Merging the stack"])
      await col("in_review").locator("[data-stack]").waitFor({ state: "detached" })
    })
  })
})

describe("merges into", () => {
  let target, open, merged, plain
  const ctx = withShop(async (c) => {
    target = await wtTask(c, "Checkout rework")
    open = await wtTask(c, "Cart totals", { merges_into: target.id })
    merged = await wtTask(c, "Payment form", { merges_into: "SHOP-1" })
    plain = await wtTask(c, "Shipping options")
    await u(c, merged, { status: "done", resolution: "done" })
  })
  test("cards show what a task merges into, and how many merging into a task are merged", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx), "wait Checkout rework", "wait Payment form"])
      assert.match(await card(page, target).innerText(), /1\/2/)
      assert.match(
        await card(page, target).locator("[title^='Merging into this task']").getAttribute("title"),
        /SHOP-2 Cart totals \(To do\)\nSHOP-3 Payment form \(merged\)/,
      )
      assert.match(await card(page, open).innerText(), /→\s*(SHOP-)?1/)
      assert.match(await card(page, merged).locator("button[title^='Merged into SHOP-1']").getAttribute("class"), /text-st-done/)
      await card(page, open).locator("button[title^='Merges into SHOP-1']").click()
      await page.waitForURL((url) => url.searchParams.get("task") === target.id)
    }))
  test("the sidebar picks what a task merges into", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([go(ctx, `?task=${plain.id}`), "wait Merges into"])
      const picker = page.getByRole("combobox", { name: "Merges into" })
      await picker.click()
      assert.deepEqual((await page.getByRole("listbox").getByRole("option").allInnerTexts()).slice(1), ["SHOP-2 Cart totals", "SHOP-1 Checkout rework"])
      await page.keyboard.press("Escape")
      await pick(picker, { label: "SHOP-1 Checkout rework" })
      assert.deepEqual((await untilTask(ctx, plain.id, (x) => x.merges_into === target.id)).start_from, { type: "task", task_id: target.id })
      await ui.run(["wait 1/3", go(ctx, `?task=${target.id}`), "wait Merging into this", "wait Shipping options"])
    }))
  test("closing the task they merge into asks where they go, for all of them at once", async () => {
    await u(ctx, target, { status: "done", resolution: "wont_fix" })
    await ctx.open(async (ui) => {
      await untilTask(ctx, open.id, (t) => t.status === "needs_attention")
      await ui.run([go(ctx), "wait Cart totals"])
      assert.match(await card(ui.page, open).locator("button[title*='closed without being merged']").innerText(), /closed/)
      await ui.run([go(ctx, `?task=${open.id}`), "wait Choose where they all go now", "wait Close them (SHOP-2 and SHOP-4) too"])
      await ui.run(["click Go where SHOP-1 was going", "gone Choose where they all go now"])
      for (const id of [open.id, plain.id]) assert.notEqual((await untilTask(ctx, id, (x) => x.merges_into === null)).status, "needs_attention")
      assert.equal((await getTask(ctx, merged.id)).merges_into, target.id)
    })
  })
  test("closing the last task of a chain asks where the tasks reaching it go", async () => {
    const c = await wtTask(ctx, "Search revamp")
    const b = await wtTask(ctx, "Search index", { merges_into: c.id })
    const a = await wtTask(ctx, "Search box", { merges_into: b.id })
    await u(ctx, b, { status: "done", resolution: "done" })
    await u(ctx, c, { status: "done", resolution: "wont_fix" })
    await ctx.open(async (ui) => {
      await untilTask(ctx, a.id, (t) => t.status === "needs_attention")
      await ui.run([go(ctx), "wait Search box"])
      assert.match(
        await card(ui.page, a).locator("button[title*='closed without being merged']").getAttribute("title"),
        new RegExp(`SHOP-${c.number} .*by way of SHOP-${b.number}`),
      )
      await ui.run([go(ctx, `?task=${a.id}`), `wait SHOP-${c.number} was closed without being merged`])
      await ui.run([`click Go where SHOP-${c.number} was going`, "gone Choose where it goes now"])
      assert.notEqual((await untilTask(ctx, a.id, (x) => x.merges_into === null)).status, "needs_attention")
    })
  })
})

describe("merge work indicators", () => {
  let base
  const tasks = {}
  const ctx = withShop(async (c) => {
    const repo = c.project.repo_path
    base = git(repo, "branch", "--show-current").trim()
    for (const title of ["Has work", "Nothing left", "Worktree deleted", "Branch deleted", "Still in progress"])
      tasks[title] = await makeWt(c, { title, status: "backlog" })
    for (const [k, f] of [
      ["Has work", "a.txt"],
      ["Has work", "b.txt"],
      ["Worktree deleted", "c.txt"],
      ["Still in progress", "d.txt"],
    ])
      commitFile(tasks[k].wt, f)
    writeFileSync(`${tasks["Has work"].wt}/draft.txt`, "not committed\n")
    rmSync(tasks["Worktree deleted"].wt, { recursive: true })
    rmSync(tasks["Branch deleted"].wt, { recursive: true })
    git(repo, "worktree", "prune")
    git(repo, "branch", "-qD", tasks["Branch deleted"].branch)
    for (const title of ["Has work", "Nothing left", "Worktree deleted", "Branch deleted"]) await u(c, tasks[title], { status: "in_review" })
    await u(c, tasks["Still in progress"], { status: "needs_attention" })
  })
  test("marks what each task in review has to merge, and nothing on a task in another column", () =>
    ctx.open(async (ui) => {
      await ui.run([go(ctx), `wait ${mark(tasks["Has work"])}`, `wait ${mark(tasks["Nothing left"])} >> text=nothing to merge`])
      await ui.run([`wait ${mark(tasks["Branch deleted"])} >> text=branch gone`, `wait ${mark(tasks["Worktree deleted"])}`])
      const marked = async (t) => [await ui.page.locator(mark(t)).getAttribute("data-merge-work"), await ui.page.locator(mark(t)).getAttribute("title")]
      assert.deepEqual(await marked(tasks["Has work"]), ["changes", `To merge: 2 commits not on ${base}, 1 file with uncommitted changes`])
      assert.deepEqual(await marked(tasks["Nothing left"]), ["nothing", `Nothing to merge: ${base} has all of its commits, and nothing is uncommitted`])
      assert.deepEqual(await marked(tasks["Worktree deleted"]), ["changes", `To merge: 1 commit not on ${base}; its worktree's folder is gone`])
      assert.deepEqual(await marked(tasks["Branch deleted"]), ["gone", "Its branch is gone, and so is its worktree"])
      assert.equal(await ui.page.locator(mark(tasks["Still in progress"])).count(), 0, "no mark outside In review")
      await ui.run([go(ctx, `?task=${tasks["Has work"].id}`), `wait To merge: 2 commits not on ${base}, 1 file with uncommitted changes`])
    }))
})

describe("fan-out compare", () => {
  let tasks
  const ctx = withShop(async (c) => {
    tasks = []
    for (const [i, m] of ["opus", "sonnet", "haiku"].entries()) {
      const t = await makeWt(c, { title: "Add a health check", model: m, fanout_id: "fan-1" }, `health-${m}.txt`, `ok from ${m}\n`, `Health check (${m})`)
      if (i === 2) writeFileSync(`${t.wt}/draft.txt`, "not committed\n")
      tasks.push(t)
    }
  })
  test("compares the tasks from one prompt, and picking one completes the others but keeps uncommitted work", async () => {
    const [opus, sonnet, haiku] = tasks
    const [cmp, sel] = ["[data-compare]", "[role=tab][aria-selected=true]"]
    await ctx.open({ timeout: 20000 }, async (ui) => {
      await ui.run([go(ctx), `click css=[data-task="${opus.id}"] >> button:has-text("opus")`, `wait ${cmp} >> text=Compare 3 tasks from one prompt`])
      await ui.run([`wait [data-sibling="${haiku.id}"] >> text=health-haiku.txt`, `wait [data-sibling="${sonnet.id}"] >> text=ok from sonnet`])
      await ui.run([`wait ${cmp} >> text=4 files changed between them`, `click css=${cmp} button:has-text('One at a time')`])
      await ui.run(["press ArrowRight", `wait ${sel} >> text=sonnet`, `click css=${cmp} button[title="SHOP-3: go to its diff of draft.txt"]`])
      await ui.run([`wait ${sel} >> text=haiku`, `wait [data-sibling="${haiku.id}"] [data-file="draft.txt"]`, "press Escape", `gone ${cmp}`])
      await ui.run([`assert location.search === '?task=${opus.id}'`, "click Compare all 3", `wait ${cmp} >> text=Pick this one`, "press ArrowRight"])
      await ui.run([`wait ${sel} >> text=sonnet`, `click css=${cmp} button:has-text('Pick this one')`, "wait Pick SHOP-2 (sonnet)?"])
      await ui.run(["wait 1 uncommitted change in its worktree: draft.txt", "wait SHOP-3 keeps its worktree with the changes in", "click Pick SHOP-2"])
      await ui.run(["wait Picked SHOP-2 (sonnet)", "wait Kept its worktree", "click css=[role=dialog] button:text-is('Done')"])
      await ui.run(["gone Picked SHOP-2 (sonnet)", `wait ${cmp} >> text=Picked`])
    })
    const [o, s, h] = await Promise.all(tasks.map((t) => getTask(ctx, t.id)))
    assert.deepEqual([o.status, o.resolution, o.worktree_state], ["done", "not_done", "none"])
    assert.deepEqual([s.status, s.resolution ?? null, s.worktree_state], [sonnet.status, null, "ready"])
    assert.deepEqual([h.status, h.resolution, h.worktree_state, existsSync(`${haiku.wt}/draft.txt`)], ["done", "not_done", "ready", true])
    await ctx.open(async (ui) => {
      await ui.run([go(ctx, `?task=${sonnet.id}&compare`), `wait [data-sibling="${sonnet.id}"]`])
      await ui.run([`click css=${cmp} section[aria-label="SHOP-2"] button:has-text('Pick this one')`, "wait Discard their uncommitted changes"])
      await ui.run(["click Discard their uncommitted changes", "wait The uncommitted changes in SHOP-3 are lost."])
      await ui.run(["click Pick SHOP-2", "gone Pick SHOP-2 (sonnet)?"])
    })
    assert.deepEqual([(await getTask(ctx, haiku.id)).worktree_state, existsSync(haiku.wt)], ["none", false])
    const baseRev = { thread_id: "rev-opus", state: "passed", head: "abc1234", verdict: "pass", fixes: 0, extra_rounds: 0 }
    const rev = { ...baseRev, summary: "Health check looks solid.", issues: [], reviewers: [], updated_at: new Date().toISOString() }
    const db = new DatabaseSync(`${ctx.server.dataDir}/board.db`)
    try {
      db.prepare("UPDATE tasks SET review = ? WHERE id = ?").run(JSON.stringify(rev), opus.id)
    } finally {
      db.close()
    }
    await ctx.open(async (ui) => {
      await ui.run([go(ctx, `?task=${sonnet.id}&compare`), `wait section[aria-label="SHOP-1"] >> text=No serious issues`])
      await ui.run([`wait section[aria-label="SHOP-1"] >> text=Health check looks solid.`])
    })
  })
})
