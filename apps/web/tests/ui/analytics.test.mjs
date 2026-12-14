import assert from "node:assert/strict"
import { createServer } from "node:http"
import { afterAll, describe, test } from "vite-plus/test"
import { makeProfile, routeRpc, success, withBoard } from "./harness.mjs"

const fakeAnalytics = (page, tokens, activity = () => undefined) =>
  routeRpc(page, (r) => {
    if (r.tag === "analytics.tokenStats") return success(tokens(r))
    if (r.tag === "analytics.report") {
      const a = activity(r)
      return a === undefined ? undefined : success(a)
    }
    return undefined
  })

const at = new Date().toISOString()
const ago = (min) => new Date(Date.now() - min * 60_000).toISOString()
const prompt = (task_id, when) => ({ at: when, task_id, kind: "prompt", text: "go" })
const baseTask = {
  project_id: null,
  kind: "task",
  status: "in_review",
  parent_id: null,
  task_type: null,
  subproject: false,
  group_name: null,
  model: "claude-opus-5-5",
}
const task = (id, number, title, extra) => ({ ...baseTask, id, number, title, ...extra })
const baseUsage = {
  call_id: null,
  cache_write_1h_tokens: null,
  cache_write_5m_tokens: null,
  kind: "prompt",
  at,
  runtime: "claude",
  input_tokens: 10,
  cache_read_tokens: 1000,
  cache_write_tokens: 0,
  reasoning_tokens: 0,
  estimated: false,
}
const usage = (run_id, task_id, model, output_tokens, extra) => ({
  ...baseUsage,
  run_id,
  task_id,
  model,
  output_tokens,
  cost_usd: output_tokens / 1000,
  ...extra,
})
const baseReview = { at, minor: null, minor_noted: false, label: null, model: "claude-opus-5-5", effort: null }
const review = (task_id, thread_id, verdict, serious, round, task_model, extra) => ({
  ...baseReview,
  task_id,
  thread_id,
  verdict,
  serious,
  round,
  task_model,
  ...extra,
})
const report = {
  usage: [
    usage("r1", "child", "claude-opus-5-5", 1000),
    usage("r2", "child", "claude-opus-5-5", 4000),
    usage("r3", "thread", "gpt-6.1-sol", 2000, { kind: "review", runtime: "codex", cost_usd: null }),
    usage("r4", "solo", "claude-sonnet-5-5", 500),
  ],
  reviews: [
    review("child", "thread", "issues", 2, 2, "claude-opus-5-5", { minor: 1, minor_noted: true, label: "codex · xhigh", model: "gpt-6.1-sol", effort: "high" }),
    review("solo", "thread2", "pass", 0, 1, "claude-sonnet-5-5"),
  ],
  rounds: [
    { task_id: "child", round: 1, at, verdict: "issues", serious: 1, reviewers: 1 },
    { task_id: "child", round: 2, at, verdict: "issues", serious: 2, reviewers: 1 },
    { task_id: "solo", round: 1, at, verdict: "pass", serious: 0, reviewers: 1 },
  ],
  follow_ups: [{ task_id: "follow", created_by: "child", at: new Date(Date.now() + 1000).toISOString() }],
  tasks: [
    task("child", 2, "Its task"),
    task("thread", 0, "Review", { kind: "review", parent_id: "child" }),
    task("solo", 3, "On its own", { model: "claude-sonnet-5-5" }),
    task("follow", 4, "A follow-up"),
  ],
  projects: [],
  pending: 2,
}
const plain = (over) => ({ ...report, reviews: [], rounds: [], follow_ups: [], pending: 0, ...over })
const rowOf = (root, text) => root.locator("tr", { hasText: text })
const matchAll = (str, ...res) => {
  for (const r of res) assert.match(str, r)
}
const openTokens = async (ui, data, ...waits) => {
  await fakeAnalytics(ui.page, () => data)
  await ui.run(["goto /analytics", "click tokens", ...waits])
}

describe("token stats and report", () => {
  const ctx = withBoard({
    seed: "none",
    setup: async (c) => {
      c.mine = await makeProfile(c.server, "Default")
    },
  })

  test("the Tokens tab shows where tokens went and what reviews found", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await openTokens(ui, report, "wait What they were spent on", "wait 2 finished runs are still being counted")
      matchAll(await page.locator("main, body").first().innerText(), /Output tokens\s+8k/, /Claude's; Codex used 3k tokens/)
      const row = rowOf(page, "Its task").first()
      await row.waitFor()
      assert.match(await row.innerText(), /\b10k\b/)
      await ui.run(["wait codex · xhigh · gpt-6.1-sol", "wait 1 of 1 task got 1 follow-up"])
      const byModel = page.locator("div", { has: page.getByText("By the model that did the work", { exact: true }) }).last()
      assert.match(await rowOf(byModel, "claude-opus-5-5").innerText(), /^claude-opus-5-5\t1\t0% · 0\t2\.0\t/)
      const issues = page.locator("div", { has: page.getByText("Serious issues by model and effort", { exact: true }) }).last()
      assert.match(await issues.locator("thead").innerText(), /Model\s+All efforts\s+high\s+Default/)
      assert.match(await rowOf(issues, "claude-opus-5-5").innerText(), /^claude-opus-5-5\t2 · 2\.0\/task\t2 · 2\.0\/task\t–$/)
      assert.match(await rowOf(issues, "claude-sonnet-5-5").innerText(), /^claude-sonnet-5-5\t0 · 0\.0\/task\t–\t0 · 0\.0\/task$/)
      assert.match(await rowOf(issues, "All models").innerText(), /^All models\t2 · 1\.0\/task\t2 · 2\.0\/task\t0 · 0\.0\/task$/)
      await ui.run(["click Cost", "wait Cost by day"])
      assert.match(await rowOf(page, "gpt-6.1-sol · Codex").innerText(), /0%/)
    })
  })

  test("titles and window restarts show as calls of their own, outside tasks' totals", async () => {
    const calls = plain({
      usage: [
        usage("r4", "solo", "claude-sonnet-5-5", 500),
        usage(null, "solo", "claude-haiku-5-5", 30, { kind: "title", call_id: "c1" }),
        usage(null, "solo", "claude-haiku-5-5", 20, { kind: "title", call_id: "c2" }),
        usage(null, null, "claude-haiku-5-5", 7, { kind: "window", call_id: "c3" }),
      ],
    })
    await ctx.open(async (ui) => {
      const { page } = ui
      await openTokens(ui, calls, "wait What they were spent on", "wait Window restarts")
      assert.match(await page.locator("main, body").first().innerText(), /on 2 models, and 3 title or window calls/)
      assert.match(await rowOf(page, "Titles").innerText(), /Titles\s+· 2 calls/)
      assert.match(await rowOf(page, "Window restarts").innerText(), /Window restarts\s+· 1 call/)
      assert.equal(await rowOf(page, "claude-haiku-5-5 · Claude").locator("td").first().getAttribute("title"), "claude-haiku-5-5, in 3 calls")
      assert.equal(await rowOf(page, "claude-sonnet-5-5 · Claude").locator("td").first().getAttribute("title"), "claude-sonnet-5-5, in 1 run")
      assert.match(await rowOf(page, "On its own").innerText(), /On its own\s+2k\s+2k\s+99%\s+claude-sonnet-5-5$/)
    })
  })

  test("the Tokens tab shows the prompt cache's hit rates, which cache writes went to, and flags poor hit rates", async () => {
    const cache = plain({
      usage: [
        usage("r1", "solo", "claude-opus-5-5", 100, {
          input_tokens: 0,
          cache_read_tokens: 900_000,
          cache_write_tokens: 100_000,
          cache_write_1h_tokens: 90_000,
          cache_write_5m_tokens: 10_000,
        }),
        usage("r2", "child", "claude-opus-5-5", 100, { input_tokens: 0, cache_read_tokens: 1_000_000, cache_write_tokens: 1_000_000 }),
        usage("r3", "thread", "gpt-6.1-sol", 100, { kind: "review", runtime: "codex", cost_usd: null, input_tokens: 100_000, cache_read_tokens: 900_000 }),
      ],
    })
    await ctx.open(async (ui) => {
      const { page } = ui
      await openTokens(ui, cache, "wait Prompt cache")
      const tiles = await page.locator("section", { has: page.getByText("Prompt cache", { exact: true }) }).innerText()
      matchAll(tiles, /Cache hit rate\s+70%/, /Cache writes\s+1\.1M\s+1h 90k, 5m 10k, 1M unknown/, /Low hit rate\s+1\s+task under 85%/)
      const opus = rowOf(page, "claude-opus-5-5 · Claude")
      assert.match(await opus.innerText(), /\b63%/)
      assert.match(await opus.locator("td").nth(4).getAttribute("title"), /^Low cache hit rate/)
      assert.match(await rowOf(page, "gpt-6.1-sol · Codex").innerText(), /\b90%/)
      const [busted, fine] = [rowOf(page, "Its task").first(), rowOf(page, "On its own")]
      assert.match(await busted.innerText(), /\b63%/)
      assert.match(await fine.innerText(), /\b90%/)
      assert.deepEqual([await busted.locator("svg.lucide-triangle-alert, svg.lucide-alert-triangle").count(), await fine.locator("svg").count()], [1, 0])
    })
  })

  test("Analytics shows each profile's on its tab and every profile's under All, and a reload keeps the tab", async () => {
    const work = await makeProfile(ctx.server, "work")
    try {
      const ofProfile = (r) => (r.payload.profile_id === work.id ? "work" : r.payload.profile_id === ctx.mine.id ? "Default" : null)
      const tokens = {
        Default: plain({ usage: [usage("d1", "solo", "claude-opus-5-5", 1000)], tasks: [task("solo", 3, "On its own")] }),
        work: plain({ usage: [usage("w1", "theirs", "claude-opus-5-5", 3000)], tasks: [task("theirs", 1, "Their task")] }),
      }
      const activity = {
        Default: { events: [prompt("solo", ago(30)), prompt("solo", ago(10))], runs: [], tasks: [task("solo", 3, "On its own")], projects: [] },
        work: { events: [prompt("theirs", ago(20))], runs: [], tasks: [task("theirs", 1, "Their task")], projects: [] },
      }
      const asked = []
      await ctx.open(async (ui) => {
        const { page } = ui
        await ui.context.addInitScript(() => {
          localStorage.setItem("ia.analytics.preset", JSON.stringify({ value: "last_7" }))
          localStorage.setItem("ia.analytics.rules", JSON.stringify({ value: { idleMin: 30, leadMin: 5 } }))
        })
        const answer = (kind, data) => (r) => {
          const p = ofProfile(r)
          asked.push(`${kind}:${p}`)
          return data[p]
        }
        await fakeAnalytics(page, answer("tokens", tokens), answer("activity", activity))
        const tabs = page.getByRole("tablist", { name: "Profile" })
        const selected = () => tabs.locator("[aria-selected=true]").innerText()
        const text = () => page.locator("main, body").first().innerText()
        const switchTab = async (name, urlRe, steps) => {
          await tabs.getByRole("tab", { name }).click()
          await page.waitForURL(urlRe)
          await ui.run(steps)
        }
        await ui.run(["goto /analytics", "click tokens", "wait What they were spent on"])
        assert.deepEqual([await selected(), await tabs.getByRole("tab").allInnerTexts()], ["All", ["All", "Default", "work"]])
        assert.match(await text(), /Output tokens\s+4k/)
        await ui.run(["wait Their task", "wait On its own"])
        await switchTab("work", /\/analytics\/work$/, ["wait Their task", "gone On its own"])
        assert.match(await text(), /Output tokens\s+3k/)
        assert.equal(asked.at(-1), "tokens:work")
        await page.reload()
        await ui.run(["wait Their task"])
        assert.equal(await selected(), "work")
        assert.match(await text(), /Output tokens\s+3k/)
        await ui.run(["click report", "wait Active time"])
        await page.getByText("Their task").first().waitFor()
        matchAll(await text(), /Active time\s+10m/, /Prompts\s+1\b/)
        await switchTab("Default", /\/analytics\/Default$/, ["wait On its own", "gone Their task"])
        assert.match(await text(), /Active time\s+15m/)
        await switchTab("All", /\/analytics$/, ["wait On its own", "wait Their task"])
        matchAll(await text(), /Active time\s+25m/, /Prompts\s+3\b/)
      })
    } finally {
      await ctx.rpc("profiles.delete", { id: work.id })
    }
  })
})

describe("telemetry", () => {
  const seen = []
  const ctx = withBoard({
    seed: "none",
    setup: async (c) => {
      await makeProfile(c.server, "me")
      c.clickhouse = createServer((req, res) => {
        req.resume()
        req.on("end", () => {
          const q = new URL(req.url ?? "/", "http://x").searchParams.get("query") ?? ""
          seen.push({ query: q, user: req.headers["x-clickhouse-user"], key: req.headers["x-clickhouse-key"] })
          res.writeHead(200).end("")
        })
      })
      await new Promise((r) => c.clickhouse.listen(0, "127.0.0.1", r))
    },
  })
  afterAll(() => ctx.clickhouse?.close())

  test("Settings → the host's Telemetry section saves, tests and turns off", async () => {
    const url = `http://127.0.0.1:${ctx.clickhouse.address().port}`
    const hostId = (await ctx.rpc("host.info")).host_id
    const section = 'css=section:has(h2:text-is("Telemetry"))'
    await ctx.open(async (ui) => {
      await ui.run([`goto /hosts/${hostId}`, "wait Telemetry", "wait Off", 'click [placeholder="http://192.168.1.10:8123"]', `type ${url}`])
      await ui.run(['click [placeholder="huntaway_host"]', "type huntaway_test", `click ${section} >> input[type=password]`, "type s3cret"])
      await ui.run([`click ${section} >> role=button[name="Save"]`, "wait Sending"])
      const t = await ctx.rpc("admin.telemetry")
      assert.deepEqual([t.url, t.user, t.has_password, t.password], [url, "huntaway_test", true, undefined])
      await ui.run([`click ${section} >> role=button[name="Test"]`, "wait ClickHouse took a test insert"])
      const test_insert = seen.find((s) => s.query === "INSERT INTO events FORMAT JSONEachRow")
      assert.ok(test_insert, "the Test button inserted")
      assert.deepEqual([test_insert.user, test_insert.key], ["huntaway_test", "s3cret"])
      await ui.run([`goto /hosts/${hostId}`, "wait Sending"])
      assert.equal(await ui.page.locator('[placeholder="http://192.168.1.10:8123"]').inputValue(), url)
      const pw = ui.page.locator('section:has(h2:text-is("Telemetry")) input[type=password]')
      assert.deepEqual([await pw.inputValue(), await pw.getAttribute("placeholder")], ["", "Saved (type to change)"])
      await ui.run(['click [placeholder="http://192.168.1.10:8123"]', "press Control+a", "press Backspace", `click ${section} >> role=button[name="Save"]`])
      await ui.run(["wait Stop sending this host's telemetry?", 'click role=dialog >> role=button[name="Turn off"]'])
      await ui.run(["gone Stop sending this host's telemetry?", "wait Off"])
      assert.equal((await ctx.rpc("admin.telemetry")).url, null)
    })
  })
})
