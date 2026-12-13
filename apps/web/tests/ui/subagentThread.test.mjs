import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { describe, test } from "vite-plus/test"
import { eventually, makeProject, seedThread, withBoard } from "./harness.mjs"

const T = (n) => `2026-10-26T07:00:${String(n).padStart(2, "0")}.000Z`
const tool = (n) => ({ id: `t${n}`, name: `tool ${n}`, command: "true" })
const fromList = (name) => ["click Subagents in this thread", `click css=.shadow-xl button:has-text('${name}')`]
const fromSide = (name) => `click css=[data-subagents] button:has-text('${name}')`
const openRow = (name) => `click css=[data-tool-row]:has-text('${name}') [aria-label='Open subagent thread'] >> visible=true`

async function inView(page, text) {
  const el = page.getByText(text, { exact: true })
  await eventually(async () => {
    const shown = await el.evaluate((e) => {
      const r = e.getBoundingClientRect()
      const s = e.closest(".overflow-y-auto").getBoundingClientRect()
      return r.height > 0 && r.top >= s.top && r.bottom <= s.bottom
    })
    assert.ok(shown, `"${text}" isn't scrolled into view`)
  }, 3000)
}

function subagentThread() {
  let n = 0
  const at = () => T(++n)
  const msg = (id, text, parent_id) => ({ id, type: "assistant_message", text, created_at: at(), ...(parent_id ? { parent_id } : {}) })
  const call = (id, name, kind, input, extra = {}) => ({ id, type: "tool_call", name, kind, input, status: "completed", created_at: at(), ...extra })
  const agent = (id, description, prompt, parent_id) =>
    call(
      id,
      "Agent",
      "subagent",
      { description, prompt },
      { title: description, result: { content: "Done" }, subagent: { status: "completed" }, ...(parent_id ? { parent_id } : {}) },
    )
  const items = [
    { id: "legacy:1", type: "user_message", text: "Find out how the config is loaded.", created_at: at() },
    msg("legacy:2:0", "Main agent here, starting a subagent."),
    agent("A1", "Explore config", "Find where the configuration is loaded."),
    msg("legacy:4:0", "Subagent searching now.", "A1"),
    call("b1", "Bash", "shell", { command: "ls server/src" }, { command: "ls server/src", result: { content: "config.rs" }, parent_id: "A1" }),
  ]
  const permission = {
    id: "p1",
    type: "permission",
    tool_call_id: "b1",
    parent_id: "A1",
    name: "Bash",
    kind: "shell",
    input: { command: "ls server/src" },
    resolution: { outcome: "allow" },
    created_at: at(),
  }
  items.push(
    agent("A2", "Check env", "Which env vars override it?", "A1"),
    msg("legacy:8:0", "Nested subagent's answer.", "A2"),
    msg("legacy:9:0", "Subagent report.", "A1"),
    msg("legacy:10:0", "Now the tests."),
    agent("A3", "Look for tests", "List the config tests."),
    msg("legacy:12:0", "Hidden subagent's answer.", "A3"),
    ...Array.from({ length: 6 }, (_, i) =>
      call(`r${i}`, "Read", "read", { file_path: `/repo/file${i}.rs` }, { path: `/repo/file${i}.rs`, result: { content: `contents ${i}` } }),
    ),
    msg("legacy:20:0", "Main agent's summary."),
    { id: "legacy:20:result", type: "turn_result", ok: true, duration_ms: 1000, metadata: { num_turns: 3 }, created_at: at() },
  )
  return { items, requests: [permission] }
}

const headerMetrics = (h1, useLastChild = false) =>
  h1.evaluate((el, last) => {
    const start = last ? el.parentElement : el.closest("header").parentElement
    let clip = { left: 0, right: window.innerWidth }
    for (let p = start; p; p = p.parentElement)
      if (getComputedStyle(p).overflowX !== "visible") {
        clip = p.getBoundingClientRect()
        break
      }
    const edge = last ? el.parentElement.lastElementChild : el.closest("header").querySelector("[title^='Close']")
    return {
      beside: !!el.parentElement.querySelector("[title='Subagents in this thread']"),
      inside: edge.getBoundingClientRect().right <= Math.min(clip.right, window.innerWidth),
      title: el.clientWidth,
      natural: el.scrollWidth,
    }
  }, useLastChild)

describe("subagent views and layout", () => {
  const ctx = withBoard()
  const openThread = (task, side = "") => [`goto /p/${ctx.project.id}?task=${task.id}${side}`, "click Thread", "wait Main agent's summary."]

  async function threadTask(title) {
    const task = await ctx.task({ title, status: "todo" })
    const { items, requests } = subagentThread()
    seedThread(ctx.server, task, items, requests)
    return task
  }

  async function withTools(count, fn) {
    await ctx.rpc("host.updateSettings", { patch: { terminal_tools: Array.from({ length: count }, (_, n) => tool(n)) } })
    try {
      await fn()
    } finally {
      await ctx.rpc("host.updateSettings", { patch: { terminal_tools: [] } })
    }
  }

  test("a subagent opens in its own thread view, and goes back to the main thread", async () => {
    const task = await threadTask("Subagents")
    await ctx.open(async (ui) => {
      await ui.run([...openThread(task), "wait css=[data-subagents]", "gone Subagents in this thread"])
      await ui.run(["click Details", "gone css=[data-subagents]", ...fromList("Explore config"), "wait Show in thread"])
      await ui.run(["wait Find where the configuration is loaded.", "wait Subagent searching now.", "wait Subagent report."])
      await ui.run(["wait Permission for Bash", "gone from Explore config", "gone Main agent's summary."])
      await ui.run([openRow("Check env"), "wait Nested subagent's answer.", "gone Subagent searching now.", "press Escape", "wait Subagent searching now."])
      await ui.run(["gone Nested subagent's answer.", "press Escape", "wait Main agent's summary.", "gone Show in thread", "wait css=header >> text=Subagents"])
      await ui.run(["click from Explore config", "wait Subagent searching now.", "gone Main agent's summary.", "click Show in thread"])
      await ui.run(["wait Main agent's summary.", "wait Subagent searching now.", "gone Show in thread"])
      assert.equal(await ui.page.getByText("Subagent searching now.").count(), 1)
    })
  })

  test("escape with a menu open in a subagent's thread only closes the menu", async () => {
    const task = await threadTask("Subagent menus")
    await ctx.open(async (ui) => {
      await ui.run(["size 800x900", ...openThread(task), ...fromList("Explore config"), "wait Subagent searching now.", "gone Main agent's summary."])
      await ui.run(["click Subagents in this thread", "wait css=.shadow-xl button:has-text('Look for tests')", "press Escape"])
      await ui.run([
        "gone css=.shadow-xl button:has-text('Look for tests')",
        "wait Subagent searching now.",
        "wait Show in thread",
        "gone Main agent's summary.",
      ])
      await ui.run(["click css=[title^='Permission mode']", "wait css=.bottom-full.shadow-xl", "press Escape", "gone css=.bottom-full.shadow-xl"])
      await ui.run(["wait Subagent searching now.", "wait Show in thread", "press Escape", "wait Main agent's summary."])
      await ui.run(["gone Show in thread", "wait css=header >> text=Subagent menus"])
    })
  })

  test("a reopened task shows its main thread, not the subagent last viewed", async () => {
    const task = await threadTask("Subagents reopened")
    const other = await ctx.task({ title: "Another task", status: "todo" })
    const open = [openRow("Explore config"), "wait Subagent searching now.", "gone Main agent's summary."]
    await ctx.open(async (ui) => {
      await ui.run([...openThread(task, "&side"), ...open, "click Expand", "wait Subagent searching now."])
      await ui.run(["click Collapse into the side panel", "wait Subagent searching now.", "click Close (Esc)", "gone Show in thread"])
      await ui.run([`click css=[data-task='${task.id}']`, "click Thread", "wait Main agent's summary.", "gone Show in thread"])
      await ui.run(["click Collapse into the side panel", ...open, `click css=[data-task='${other.id}']`, "gone Show in thread"])
      await ui.run([`click css=[data-task='${task.id}']`, "click Thread", "wait Main agent's summary.", "gone Show in thread"])
    })
  })

  test("show in thread reaches a nested subagent and one in a group's hidden calls", async () => {
    const task = await threadTask("Hidden subagents")
    await ctx.open(async (ui) => {
      await ui.run(["size 1900x500", ...openThread(task), "gone Subagent searching now.", "gone Hidden subagent's answer.", "wait Show 1 earlier tool call"])
      await ui.run([fromSide("Check env"), "wait Nested subagent's answer.", "click Show in thread", "gone Show in thread", "wait Subagent searching now."])
      await inView(ui.page, "Nested subagent's answer.")
      await ui.run([fromSide("Look for tests"), "wait Show in thread", "click Show in thread", "gone Show in thread", "gone Show 1 earlier tool call"])
      await inView(ui.page, "Hidden subagent's answer.")
    })
  })

  test("the Agents list shows in the narrow layout, and opens a subagent", async () => {
    const task = await threadTask("Subagents narrow")
    await ctx.open(async (ui) => {
      await ui.run(["size 600x900", ...openThread(task), "click Subagents in this thread"])
      const item = ui.page.locator(".shadow-xl button:has-text('Explore config')")
      await item.waitFor()
      assert.ok(
        await item.evaluate((el) => {
          const r = el.getBoundingClientRect()
          return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
        }),
      )
      await item.click()
      await ui.run(["wait Show in thread", "wait Subagent searching now.", "gone css=.shadow-xl button:has-text('Explore config')"])
    })
  })

  test("the Agents list and the header stay within the task view, however crowded its controls", async () => {
    const task = await threadTask("Subagents in a small window")
    await ctx.open(async (ui) => {
      const { page } = ui
      for (const tools of [0, 1, 3]) {
        await withTools(tools, async () => {
          for (const [size, side] of [
            ["760x900", ""],
            ["950x900", ""],
            ["962x900", ""],
            ["980x900", ""],
            ["1020x900", ""],
            ["1400x900", "&side"],
          ]) {
            const where = `${size}${side} with ${tools} terminal tools`
            await ui.run([`size ${size}`, `goto /p/${ctx.project.id}?task=${task.id}${side}`, "click Details", "click Subagents in this thread"])
            const title = page.locator(".shadow-xl button:has-text('Explore config') span.truncate").first()
            await title.waitFor()
            const fits = await title.evaluate((el) => {
              let clip = { left: 0, right: window.innerWidth }
              for (let p = el.closest(".shadow-xl").parentElement; p; p = p.parentElement)
                if (getComputedStyle(p).overflowX !== "visible") {
                  clip = p.getBoundingClientRect()
                  break
                }
              const list = el.closest(".shadow-xl").getBoundingClientRect()
              const r = el.getBoundingClientRect()
              return list.left >= clip.left && list.right <= clip.right && el.contains(document.elementFromPoint(r.x + 4, r.y + r.height / 2))
            })
            assert.ok(fits, `the list isn't all shown at ${where}`)
            await ui.run(["press Escape", "gone css=.shadow-xl button:has-text('Explore config')"])
            const header = await headerMetrics(page.locator("h1[title='Double-click to rename']"), true)
            assert.ok(header.inside, `the header's last button is cut off at ${where}`)
            assert.ok(header.title >= 100, `the title is ${header.title}px wide at ${where}`)
          }
        })
      }
    })
  })

  test("the controls come back beside the title once the view is wide again", async () => {
    const task = await threadTask("Subagents, with a title long enough to need its room in the header of the task view")
    await withTools(2, () =>
      ctx.open(async (ui) => {
        const beside = () => headerMetrics(ui.page.locator("h1[title='Double-click to rename']")).then((h) => h.beside)
        await ui.run(["size 1900x1000", `goto /p/${ctx.project.id}?task=${task.id}`, "click Details", "wait Subagents in this thread"])
        assert.ok(await beside())
        await ui.run(["click Collapse into the side panel", "wait Expand"])
        await eventually(async () => assert.ok(!(await beside())))
        await ui.run(["click Expand", "wait Collapse into the side panel"])
        await eventually(async () => assert.ok(await beside()))
        await ui.run(["size 1000x1000"])
        await eventually(async () => assert.ok(!(await beside())))
        await ui.run(["size 1900x1000"])
        await eventually(async () => assert.ok(await beside()))
      }),
    )
  })

  test("a crowded review thread's header keeps its buttons within the side panel", async () => {
    const project = await makeProject(ctx.server, ctx.profile, "Longer project name", "LNG")
    const parent = await ctx.task({ title: "Reviewed work", status: "in_review" }, project)
    const thread = await ctx.task({ title: "Review", status: "in_review" }, project)
    const db = new DatabaseSync(join(ctx.server.dataDir, "board.db"))
    try {
      db.exec("PRAGMA busy_timeout = 5000")
      db.prepare("UPDATE tasks SET kind = 'review', parent_id = ? WHERE id = ?").run(parent.id, thread.id)
    } finally {
      db.close()
    }
    const { items, requests } = subagentThread()
    seedThread(ctx.server, thread, items, requests)
    await ctx.open(async (ui) => {
      const { page } = ui
      for (const size of ["1000x900", "720x900", "1900x900"]) {
        await ui.run([`size ${size}`, `goto /p/${project.id}?task=${thread.id}&side`, "wait Main agent's summary."])
        await page.locator("[title='Subagents in this thread'], [data-subagents]").first().waitFor()
        const h = await headerMetrics(page.locator("header:has([title^='Close']) h1"))
        assert.ok(h.inside, `Close is cut off at ${size}`)
        assert.ok(h.title >= Math.min(100, h.natural), `the title is ${h.title}px wide at ${size}`)
      }
      await ui.run(["size 720x900", ...fromList("Explore config"), "wait Show in thread"])
      await ui.run(["size 1900x900", `goto /p/${project.id}?task=${thread.id}`, "wait Main agent's summary.", "gone Subagents in this thread"])
      await ui.run([fromSide("Check env"), "wait Show in thread"])
    })
  })

  test("the controls still leave the title row after the title is edited", async () => {
    const long = "Subagents, with a title long enough to need its room in the header of the task view"
    await withTools(2, () =>
      ctx.open(async (ui) => {
        const h1 = ui.page.locator("h1[title='Double-click to rename']")
        const fits = (where) =>
          eventually(async () => {
            const h = await headerMetrics(h1)
            assert.ok(h.inside, `Close is cut off ${where}`)
            assert.ok(h.title >= Math.min(100, h.natural), `the title is ${h.title}px wide ${where}`)
          })
        const open = async (task, size) => {
          await ui.run([`size ${size}`, `goto /p/${ctx.project.id}?task=${task.id}`, "click Details", "wait Subagents in this thread"])
          assert.ok((await headerMetrics(h1)).beside)
        }

        await open(await threadTask(long), "1900x1000")
        await h1.dblclick()
        await ui.run(["press Control+a", `type ${long}, renamed`, "press Enter", `wait ${long}, renamed`, "size 1000x1000"])
        await eventually(async () => assert.ok(!(await headerMetrics(h1)).beside))
        await fits("after a rename and a smaller window")

        await open(await threadTask(long), "1500x1000")
        await h1.dblclick()
        await ui.run(["press Escape", `wait ${long}`, "size 1000x1000"])
        await eventually(async () => assert.ok(!(await headerMetrics(h1)).beside))
        await fits("after an edit and a smaller window")

        await open(await threadTask("Short"), "1300x1000")
        await h1.dblclick()
        await ui.run(["press Control+a", `type ${long}`, "press Enter", `wait ${long}`])
        await fits("after a short title was renamed to a long one")
      }),
    )
  })
})

describe("forked skills", () => {
  const ctx = withBoard({ args: ["--fake-claude"] })
  const PROMPT = "Please run the review fake-skill-fork"
  const row = "css=[data-tool-row]:has-text('/code-review')"
  const openSkill = openRow("/code-review")

  test("a streamed forked Skill becomes a running subagent, then completes with its report", async () => {
    const task = await ctx.task({ title: "Live forked Skill" })
    await ctx.rpc("tasks.send", { id: task.id, text: PROMPT })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, `wait ${row}`, "wait Claude wants to use", "wait from /code-review"])
      assert.match(await page.locator(row).first().innerText(), /needs approval|running/)
      assert.match(await page.locator("section:has([data-subagents])").innerText(), /1 running/)
      await ui.run([openSkill, "wait Show in thread", "wait git diff main...HEAD", "press Escape", "gone Show in thread", "click Allow"])
      await ui.run(["wait Turn complete", openSkill, "wait No runtime bugs found.", "click git diff main...HEAD", "wait The reviewed diff."])
      assert.match(await page.locator("section:has([data-subagents])").innerText(), /1 done/)
      await ui.run(["press Escape", "gone Show in thread", "wait Turn complete"])
    })
  })

  test("an older forked Skill, before the thread's window, opens from the Subagents list with its transcript and report", async () => {
    const task = await ctx.task({ title: "Review of work" })
    await ctx.rpc("tasks.send", { id: task.id, text: PROMPT })
    const request = await eventually(async () => {
      const [r] = await ctx.rpc("permissions.pending", { task_id: task.id })
      assert.ok(r)
      return r
    }, 15_000)
    await ctx.rpc("permissions.answer", { id: request.id, answer: { decision: "allow" } })
    await eventually(async () => assert.equal((await ctx.rpc("tasks.get", { id: task.id })).running, false), 15_000)
    seedThread(
      ctx.server,
      task,
      Array.from({ length: 320 }, (_, i) => ({ id: `follow-up-${i + 1}`, type: "assistant_message", text: `Review follow-up ${i + 1}.` })),
    )
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, "wait Review follow-up 320.", "wait Load earlier messages"])
      assert.equal(await page.getByText("No runtime bugs found.").count(), 0)
      assert.match(await page.locator("section:has([data-subagents])").innerText(), /1 done/)
      await ui.run(["click css=[data-subagents] button:has-text('/code-review')", "wait Show in thread", "wait git diff main...HEAD"])
      await ui.run(["wait Permission for Bash", "wait No runtime bugs found.", "click git diff main...HEAD", "wait The reviewed diff."])
      await ui.run(["gone Review follow-up 320.", "click Show in thread", "gone Show in thread", `wait ${row}`])
      await page.getByRole("button", { name: "Open subagent thread", exact: true }).first().waitFor()
    })
  })
})
