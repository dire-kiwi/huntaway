import assert from "node:assert/strict"
import { describe, test } from "vite-plus/test"
import { eventually, pick, withBoard } from "./harness.mjs"

async function mouseDrag(page, x1, y1, x2, y2, { steps = 8, button } = {}) {
  await page.mouse.move(x1, y1)
  await page.mouse.down(button ? { button } : undefined)
  await page.mouse.move(x2, y2, { steps })
  await page.mouse.up(button ? { button } : undefined)
}

async function drag(page, from, to, { dx = 0, dy = 0 } = {}) {
  const [a, b] = [await page.locator(from).boundingBox(), to ? await page.locator(to).boundingBox() : null]
  assert.ok(a && (!to || b), `${from} and ${to ?? "offset"} are on the page`)
  const [x1, y1] = [a.x + a.width / 2, a.y + a.height / 2]
  const [x2, y2] = b ? [b.x + b.width / 2, b.y + b.height / 2] : [x1 + dx, y1 + dy]
  await mouseDrag(page, x1, y1, x2, y2)
}

const deleteAll = async (ctx) => {
  for (const w of await ctx.workflows()) await ctx.rpc("workflows.delete", { id: w.id })
}
const workflow = (ctx, name) =>
  eventually(async () => {
    const w = (await ctx.workflows()).find((x) => x.name === name)
    assert.ok(w, `no workflow ${name}`)
    return w
  })
const openPreset = (ui, ctx, button, wait) => ui.run([`goto /p/${ctx.project.id}/settings/workflows`, `click role=button[name=${button}]`, `wait ${wait}`])
const createWf = (ctx, name, nodes, edges) => ctx.rpc("workflows.create", { workflow: { project_id: ctx.project.id, name, graph: { nodes, edges } } })
const transform = (page) => page.locator("[data-testid=workflow-canvas]").evaluate((el) => el.style.transform)
const wfSwitch = (checked) => `[data-testid=use-workflows] [role=switch][aria-checked=${checked}]`
const saveNew = ["click Create workflow", "gone [role=dialog]"]
const insp = "[data-testid=workflow-inspector]"
const addNode = (page, name) => page.getByRole("button", { name, exact: true }).click()

describe("workflow editor and runs", () => {
  const ctx = withBoard()

  test("a workflow made in its editor saves the graph it shows", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}/settings/workflows`, "wait No workflows yet"])
      await ui.run(["click role=button[name=/Review and summarise/]", "wait [data-testid=workflow-canvas]"])
      await drag(page, "[data-port='summary.done']", "[data-node=changed]")
      await ui.run(["wait That would make a loop", "click role=button[name=/^Agent$/]", "wait [data-node=agent1]"])
      await drag(page, "[data-port='reviewer.failed']", "[data-node=agent1]")
      await ui.run([`click ${insp} >> role=textbox[name="Name"s]`, "press Control+a", "type Notes"])
      await page.locator("[data-edge='changed.yes->reviewer']").dispatchEvent("pointerdown", { button: 0 })
      await ui.run(["wait text=Connection", `click ${insp} >> role=button[name=/Remove/]`])
      const before = await page.locator("[data-node=summary]").boundingBox()
      await drag(page, "[data-node=summary] >> text=Writes text", null, { dy: 60 })
      const moved = await page.locator("[data-node=summary]").boundingBox()
      assert.ok(Math.abs(moved.y - before.y - 60) <= 10, `moved by ${moved.y - before.y}`)
      await ui.run([...saveNew, "wait Review and summarise"])
      const list = await ctx.workflows()
      assert.equal(list.length, 1)
      const g = list[0].graph
      const gotEdges = g.edges.map((e) => `${e.from}.${e.port}->${e.to}`).toSorted()
      assert.deepEqual(gotEdges, ["reviewer.failed->agent1", "reviewer.issues->fix", "reviewer.pass->summary", "start.done->changed"])
      const [notes, summary] = [g.nodes.find((n) => n.id === "agent1"), g.nodes.find((n) => n.id === "summary")]
      assert.deepEqual([notes.kind, notes.name], ["agent", "Notes"])
      assert.ok(Math.abs(summary.y - 250) <= 10, `summary at ${summary.y}`)
      await ui.run(["click role=button[name=/^Edit$/]", "wait Edit Review and summarise", "wait [data-node=agent1]", "click Save", "gone [role=dialog]"])
      assert.deepEqual((await ctx.rpc("workflows.get", { id: list[0].id })).graph, g)
    })
  })

  test("a task's workflow runs show in the tabs its steps name", async () => {
    const w = await createWf(
      ctx,
      "Notes by hand",
      [
        { id: "start", kind: "trigger", on: "manual", x: 0, y: 0 },
        { id: "notes", kind: "agent", name: "Release notes", prompt: "Write release notes.", output: "text", tab: "Notes", x: 200, y: 0 },
      ],
      [{ from: "start", port: "out", to: "notes" }],
    )
    const task = await ctx.task({ title: "Release it", status: "todo" })
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}?task=${task.id}`, "wait Notes by hand", 'click role=button[name="Run Notes by hand"s]'])
      await ui.run(['wait role=button[name="Notes"s]', 'click role=button[name="Notes"s]', "wait Release notes", "wait Notes by hand"])
    })
    const { runs } = await eventually(() => ctx.rpc("workflows.runsOfTask", { task_id: task.id }))
    assert.deepEqual([runs.length, runs[0].workflow_id], [1, w.id])
  })

  test("an A/B test's paths and weights save as the editor shows them", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await openPreset(ui, ctx, "/Review and summarise/", "[data-testid=workflow-canvas]")
      await ui.run(["click role=button[name=/^A\\/B test$/]", "wait [data-node=ab1]", "wait [data-testid=split-paths]"])
      await ui.run(["click Add a path", "wait [data-port='ab1.c']"])
      await drag(page, "[data-port='changed.yes']", "[data-node=ab1]")
      await drag(page, "[data-port='ab1.b']", "[data-node=reviewer]")
      await drag(page, "[data-port='ab1.c']", "[data-node=summary]")
      await ui.run(["click [data-node=ab1] >> text=A/B test", "click role=button[name=/Remove path A/]", "gone [data-port='ab1.c']"])
      await ui.run(["click role=spinbutton[name=/Weight of path B/]", "press Control+a", "type 150", "wait [data-node=ab1] >> text=B · 75%"])
      await ui.run(["wait [data-node=ab1] >> text=A · 25%", "click [data-node=reviewer] >> text=Pass or issues"])
      await ui.run(["click Keep its conversation from one run to the next", "wait [data-node=reviewer] >> text=keeps its conversation"])
      await ui.run(["wait role=switch[name=/Keep its conversation/][checked=true]", ...saveNew])
      const g = (await ctx.workflows()).find((w) => w.graph.nodes.some((n) => n.kind === "split")).graph
      const ab = g.nodes.find((n) => n.id === "ab1")
      assert.deepEqual([ab.kind, ab.weights, g.nodes.find((n) => n.id === "reviewer").keep_conversation], ["split", [50, 150], true])
      const abEdges = g.edges
        .filter((e) => e.from === "ab1" || e.to === "ab1")
        .map((e) => `${e.from}.${e.port}->${e.to}`)
        .toSorted()
      assert.deepEqual(abEdges, ["ab1.a->reviewer", "ab1.b->summary", "changed.yes->ab1"])
    })
  })
})

describe("workflow presets and inspectors", () => {
  const ctx = withBoard()
  const updateProject = (patch) => ctx.rpc("projects.update", { id: ctx.project.id, patch })
  const getProject = () => ctx.rpc("projects.get", { id: ctx.project.id })

  test("the pull request preset saves its columns and its pull request step", async () => {
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Open a PR when done'", "Pushes the branch")
      await ui.run(["click [data-node=pr]", "click Open it as a draft", ...saveNew])
      await ui.run(["wait In progress → In review → Needs attention · pull request"])
      const w = await workflow(ctx, "Open a pull request, then review")
      const k = Object.fromEntries(w.graph.nodes.map((n) => [n.id, n]))
      assert.deepEqual([k.start.kind, k.start.status, k.review.kind, k.review.status], ["column", "in_progress", "column", "in_review"])
      assert.deepEqual([k.pr.kind, k.pr.draft, w.graph.edges.some((e) => e.from === "pr" && e.port === "opened" && e.to === "review")], ["open_pr", true, true])
    })
  })

  test("a column step's prompt and done signal are saved, with what's added to the prompt", async () => {
    await deleteAll(ctx)
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Work, PR and review'", "Pushes the branch")
      await ui.run(["click [data-node=work]", `click ${insp} textarea`, "type Build it, with tests.", "wait [data-testid=column-done-note]"])
      const note = await ui.page.textContent("[data-testid=column-done-note]")
      assert.ok(
        note.includes("The board then pushes your branch and opens its pull request (so don't open one yourself) and moves the task to In review"),
        note,
      )
      await pick(ui.page.locator(`${insp} button[role=combobox] >> nth=1`), "finish")
      await ui.run(["wait call `finish_work`", ...saveNew])
      const work = (await workflow(ctx, "Work, pull request and review")).graph.nodes.find((n) => n.id === "work")
      assert.deepEqual([work.kind, work.status, work.prompt, work.done_when], ["column", "in_progress", "Build it, with tests.", "finish"])
    })
  })

  test("an agent step's input-only switch is saved", async () => {
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Summarise, then a skill'", "from the steps before")
      await ui.run(["click [data-node=skill]", "click Work only on what the steps before it wrote", "click [data-node=summary]"])
      await ui.run(["click Work only on what the steps before it wrote", ...saveNew])
      const n = Object.fromEntries((await workflow(ctx, "Summarise, then a skill")).graph.nodes.map((x) => [x.id, x]))
      assert.deepEqual([n.summary.input_only, "input_only" in n.skill], [true, false])
    })
  })

  test("In progress's rounds are set once a line goes back into it", async () => {
    await deleteAll(ctx)
    const w = await createWf(
      ctx,
      "Loop back",
      [
        { id: "work", kind: "column", status: "in_progress", prompt: "", x: 0, y: 0 },
        { id: "review", kind: "column", status: "in_review", prompt: "", x: 300, y: 0 },
        { id: "c", kind: "condition", check: "has_pr", x: 600, y: 0 },
      ],
      [
        { from: "work", port: "done", to: "review" },
        { from: "review", port: "done", to: "c" },
        { from: "c", port: "no", to: "work" },
      ],
    )
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "/^Edit$/", "[data-node=work]")
      await ui.run(["click [data-node=work]", "wait Rounds", `click ${insp} input[type=number]`, "type 5", "click Save", "gone [role=dialog]"])
    })
    assert.equal((await ctx.rpc("workflows.get", { id: w.id })).graph.nodes.find((n) => n.id === "work").max_rounds, 5)
  })

  test("a template's values are completed as they're typed", async () => {
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Work, PR and review'", "Pushes the branch")
      await ui.run(["click [data-node=fix]", `click ${insp} textarea`, "type Fix {{iss", "wait role=option[name=/reviewer\\.issues/]"])
      await ui.run(["press ArrowDown", "press Enter", "gone [role=listbox]", "press Space", "type for {{ task.ti"])
      await ui.run(["wait role=option[name=/task\\.title/]", "press Tab", "gone [role=listbox]", "press Space", "type {{"])
      await ui.run(["wait [role=listbox]", "press Escape", "gone [role=listbox]", "wait Pushes the branch"])
      assert.equal(await ui.page.inputValue(`${insp} textarea`), "Fix {{reviewer.issues}} for {{task.title}} {{")
    })
  })

  test("an agent step's skills are saved", async () => {
    await deleteAll(ctx)
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Work, PR and review'", "Pushes the branch")
      await ui.run(["click [data-node=reviewer]", "click [data-testid=step-skills] >> role=textbox", "type security-review", "press Enter"])
      await ui.run(["wait [data-testid=step-skills] >> role=button[name=/security-review/]", ...saveNew])
    })
    const reviewer = (await ctx.workflows())[0].graph.nodes.find((n) => n.id === "reviewer")
    assert.deepEqual([reviewer.skills, "disabled_mcp_servers" in reviewer], [["security-review"], false])
  })

  test("Board's default replicates the board's handling and switches the project to workflows", async () => {
    await deleteAll(ctx)
    await updateProject({ use_workflows: false, auto_review: true, auto_summary: true, review_rounds: 3 })
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}/settings/workflows`, `wait ${wfSwitch(false)}`])
      await ui.run(['click role=button[name="Board\'s default"]', "wait [data-node=reviewer]", ...saveNew, `wait ${wfSwitch(true)}`])
      const g = (await ctx.workflows())[0].graph
      const n = Object.fromEntries(g.nodes.map((x) => [x.id, x]))
      assert.deepEqual([n.work.status, n.review.status, n.merge.status, n.done.status], ["in_progress", "in_review", "ready_for_merge", "done"])
      assert.deepEqual(
        [n.commits.check, n.changed.check, n.reviewer.output, n.fix.max_rounds, n.summary.output],
        ["has_commits", "changed", "verdict", 3, "text"],
      )
      const has = (from, port, to) => g.edges.some((e) => e.from === from && e.port === port && e.to === to)
      assert.ok(has("work", "done", "review") && has("review", "done", "commits") && has("commits", "yes", "changed") && has("changed", "yes", "reviewer"))
      assert.ok(has("reviewer", "issues", "fix") && has("reviewer", "pass", "summary") && has("merge", "done", "done"))
      assert.equal((await getProject()).use_workflows, true)
      await ui.run(["click [data-testid=use-workflows] [role=switch]", `wait ${wfSwitch(false)}`])
      assert.equal((await getProject()).use_workflows, false)
    })
  })

  test("switching to workflows moves the Review tab's reviews into a workflow", async () => {
    const task = await ctx.task({ title: "Reviewed by whom", status: "todo" })
    const boardReviewTab =
      "[...document.querySelectorAll('button')].some((b) => b.textContent.trim().toLowerCase() === 'review' && !b.querySelector('[title]'))"
    await deleteAll(ctx)
    await updateProject({ use_workflows: false, auto_review: true, auto_summary: true, review_rounds: 4 })
    await ctx.open(async (ui) => {
      await ui.run([`goto /p/${ctx.project.id}/settings/workflows`, "click [data-testid=use-workflows] [role=switch]"])
      await ui.run([`wait ${wfSwitch(true)}`, "wait In review · Reviewer, Summary"])
      const w = await workflow(ctx, "Review and summarise")
      assert.deepEqual([w.enabled, w.graph.nodes.find((n) => n.id === "fix").max_rounds], [true, 4])
      await ui.run([`goto /t/${task.id}`, "wait Changes", `assert !${boardReviewTab}`, `goto /p/${ctx.project.id}/settings/workflows`])
      await ui.run(["click [data-testid=use-workflows] [role=switch]", `wait ${wfSwitch(false)}`])
      await ui.run([`goto /t/${task.id}`, "wait Changes", `assert ${boardReviewTab}`])
    })
  })

  test("a column shows the prompt its agent is sent, the project's when it's blank", async () => {
    await updateProject({ merge_prompt: "Squash it, then delete the branch." })
    await ctx.open(async (ui) => {
      const preview = () => ui.page.textContent("[data-testid=column-prompt-preview]")
      await ui.run([`goto /p/${ctx.project.id}/settings/workflows`, 'click role=button[name="Board\'s default"]', "click [data-node=merge]"])
      await ui.run(["wait [data-testid=column-prompt-preview] >> text=Squash it, then delete the branch."])
      const merge = await preview()
      assert.ok(merge.includes("The project's merge prompt:") && !merge.includes("When you're done"), merge)
      assert.ok(merge.includes("Once it is merged, call `finish_work`") && merge.includes("the board then moves the task to Done."), merge)
      await ui.run(["click [data-node=work]", "wait [data-testid=column-prompt-preview] >> text=The board's default start prompt."])
      assert.ok((await preview()).includes("The board then moves the task to In review."))
      await ui.run(["click [data-node=review]", "wait text=Its done comes as soon as a task moves here", "gone [data-testid=column-prompt-preview]"])
      await ui.run(["click [data-node=merge]", `click ${insp} textarea`, "type Rebase, then merge."])
      await ui.run(["wait [data-testid=column-prompt-preview] >> text=Rebase, then merge."])
      assert.ok(!(await preview()).includes("Squash it"))
    })
    await updateProject({ merge_prompt: null })
  })
})

describe("workflow data wires and canvas", () => {
  const ctx = withBoard()

  test("a value wired into a column's prompt is saved, and unwiring it brings its field back", async () => {
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'Work, PR and review'", "Pushes the branch")
      await addNode(ui.page, "Text")
      await ui.run(["wait [data-node=text1]", `click ${insp} textarea`, "type Use TDD."])
      await drag(ui.page, "[data-output='text1.text']", "[data-input='work.prompt']")
      await ui.run(["wait [data-edge='text1.text->work.prompt']", "click [data-node=work]", "wait [data-testid=wired-prompt]"])
      await addNode(ui.page, "Compose")
      await ui.run(["wait [data-node=compose1]"])
      await drag(ui.page, "[data-output='compose1.text']", "[data-input='compose1.a']")
      await ui.run(["gone [data-edge='compose1.text->compose1.a']", ...saveNew])
      const w = (await ctx.workflows()).find((x) => x.name === "Work, pull request and review")
      assert.ok(w.graph.edges.some((e) => e.from === "text1" && e.port === "text" && e.to === "work" && e.input === "prompt"))
      assert.equal(w.graph.nodes.find((n) => n.id === "text1").text, "Use TDD.")
      await ui.run(["wait Work, pull request and review", "click role=button[name='Edit']", "click [data-node=work]", "wait [data-testid=wired-prompt]"])
      await ui.page.getByTitle("Unwire it, to use its own text").click()
      await ui.run(["gone [data-testid=wired-prompt]", "gone [data-edge='text1.text->work.prompt']"])
    })
  })

  test("a wire into an input that goes from a template goes with it", async () => {
    await ctx.open(async (ui) => {
      await openPreset(ui, ctx, "'New workflow'", "[data-node=start]")
      await addNode(ui.page, "Compose")
      await addNode(ui.page, "Text")
      await ui.run(["wait [data-node=text1]"])
      await drag(ui.page, "[data-output='text1.text']", "[data-input='compose1.b']")
      await ui.run(["wait [data-edge='text1.text->compose1.b']", "click [data-node=compose1]"])
      await ui.page.locator(`${insp} textarea`).fill("Only {{a}} now.")
      await ui.run(["gone [data-edge='text1.text->compose1.b']", "gone [data-input='compose1.b']"])
    })
  })

  test("the canvas pans and zooms, and a right-drag cuts the wires it crosses", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await openPreset(ui, ctx, "'Open a PR when done'", "[data-edge='start.done->commits']")
      const box = await page.locator("[data-testid=workflow-viewport]").boundingBox()
      await page.mouse.move(box.x + 200, box.y + 200)
      await page.mouse.wheel(0, 400)
      await ui.run(["assert document.querySelector('[data-testid=workflow-zoom]').textContent !== '100%'"])
      const before = await transform(page)
      assert.match(before, /scale\(0\.\d+\)/)
      await mouseDrag(page, box.x + box.width - 60, box.y + 30, box.x + box.width - 160, box.y + 80, { steps: 5 })
      assert.notEqual(await transform(page), before)
      await page.getByTitle("Fit the whole workflow in view").click()
      for (const id of ["start", "commits", "pr", "review", "attention"]) {
        const b = await page.locator(`[data-node=${id}]`).boundingBox()
        assert.ok(b.x >= box.x && b.x + b.width <= box.x + box.width && b.y >= box.y && b.y + b.height <= box.y + box.height, `${id} is in view`)
      }
      await addNode(page, "Text")
      await ui.run(["wait [data-node=text1]"])
      await page.getByTitle("Fit the whole workflow in view").click()
      await drag(page, "[data-output='text1.text']", "[data-input='start.prompt']")
      await ui.run(["wait [data-edge='text1.text->start.prompt']"])
      const edge = await page.locator("[data-edge='start.done->commits']").boundingBox()
      const [cx, cy] = [edge.x + edge.width / 2, edge.y + edge.height / 2]
      await page.mouse.move(cx, cy - 40)
      await page.mouse.down({ button: "right" })
      await page.mouse.move(cx, cy, { steps: 4 })
      await page.mouse.move(cx, cy + 40, { steps: 4 })
      await ui.run(["assert !!document.querySelector('[data-testid=workflow-cut]')"])
      await page.mouse.up({ button: "right" })
      await ui.run(["gone [data-edge='start.done->commits']", "assert !document.querySelector('[data-testid=workflow-cut]')"])
      await ui.run(["wait [data-edge='commits.yes->pr']"])
    })
  })

  test("delete and x remove the selected node or line", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      await openPreset(ui, ctx, "'Open a PR when done'", "[data-edge='start.done->commits']")
      await page.locator("[data-edge='start.done->commits']").click({ force: true })
      await page.keyboard.press("Delete")
      await ui.run(["gone [data-edge='start.done->commits']", "click [data-node=attention]"])
      await page.keyboard.press("x")
      await ui.run(["gone [data-node=attention]", "gone [data-edge='pr.failed->attention']", "click [data-node=pr]"])
      await page.locator(`${insp} input`).nth(1).click()
      await page.keyboard.type("x")
      await ui.run(["wait [data-node=pr]"])
    })
  })

  test("a node can be moved left of and above the first ones", async () => {
    await deleteAll(ctx)
    await ctx.open(async (ui) => {
      const { page } = ui
      await openPreset(ui, ctx, "'Open a PR when done'", "[data-node=start]")
      const view = await page.locator("[data-testid=workflow-viewport]").boundingBox()
      await mouseDrag(page, view.x + 30, view.y + view.height - 30, view.x + 330, view.y + view.height + 170, { steps: 6 })
      const node = await page.locator("[data-node=start]").boundingBox()
      await mouseDrag(page, node.x + 60, node.y + 12, node.x - 190, node.y - 188)
      await ui.run(saveNew)
      const start = (await ctx.workflows())[0].graph.nodes.find((n) => n.id === "start")
      assert.ok(start.x < 0 && start.y < 0, `start is at ${start.x}, ${start.y}`)
      await openPreset(ui, ctx, "/^Edit$/", "[data-node=start]")
      const [v, n] = await Promise.all([page.locator("[data-testid=workflow-viewport]").boundingBox(), page.locator("[data-node=start]").boundingBox()])
      assert.ok(n.x >= v.x && n.y >= v.y, `start at ${n.x}, ${n.y}; the view at ${v.x}, ${v.y}`)
    })
  })

  test("Arrange puts the steps in columns in order, and a value's name shows and is saved", async () => {
    await deleteAll(ctx)
    await ctx.open(async (ui) => {
      const { page } = ui
      await openPreset(ui, ctx, "'Open a PR when done'", "[data-node=start]")
      const node = await page.locator("[data-node=start]").boundingBox()
      await mouseDrag(page, node.x + 60, node.y + 12, node.x + 700, node.y + 12)
      const left = (id) => page.locator(`[data-node=${id}]`).evaluate((el) => parseFloat(el.style.left))
      assert.ok((await left("start")) > (await left("review")))
      await ui.run(["click role=button[name=Arrange]"])
      const xs = await Promise.all(["start", "commits", "pr", "review"].map(left))
      assert.ok(xs[0] < xs[1] && xs[1] < xs[2] && xs[2] < xs[3], xs.join())
      await ui.run(["click role=button[name=/^Text$/]", `wait ${insp} >> text=What the canvas`])
      await page.locator(insp).getByPlaceholder("Text", { exact: true }).fill("House rules")
      await ui.run(["wait css=[data-node] >> text=House rules", ...saveNew])
    })
    const [w] = await ctx.workflows()
    assert.equal(w.graph.nodes.find((n) => n.kind === "text").label, "House rules")
    const at = Object.fromEntries(w.graph.nodes.map((n) => [n.id, n.x]))
    assert.ok(at.start < at.commits && at.commits < at.pr && at.pr < at.review, JSON.stringify(at))
  })
})
