import assert from "node:assert/strict"
import { createHmac } from "node:crypto"
import { describe, test } from "vite-plus/test"
import { DEMO_TASKS, eventually, failure, gate, pick, pickedValue, routeRpc, updateTask, withBoard } from "./harness.mjs"

const sign = (secret, body) => ({ "x-hub-signature-256": `sha256=${createHmac("sha256", secret).update(body).digest("hex")}` })
const sidebar = (page) => page.locator("aside").innerText()
const failed = (detail) => failure({ _tag: "Conflict", reason: "changed_meanwhile", detail })
const holdSaves = (page) => {
  const saves = gate()
  return routeRpc(page, (r) => (r.tag === "tasks.update" ? saves.hold() : undefined)).then(() => saves)
}
const starSteps = (projectId, card) => [
  `goto /p/${projectId}`,
  `wait ${card}`,
  `rclick ${card}`,
  "click [role=menu] >> text=Star",
  "wait css=aside >> text=Starred",
]
const remindSteps = (target, item) => [`rclick ${target}`, "click role=menuitem[name='Remind me']", `click [role=menu] >> text=${item}`]

describe("automations", () => {
  const ctx = withBoard()
  const create = (automation) => ctx.rpc("automations.create", { project_id: ctx.project.id, automation })
  const get = (id) => ctx.rpc("automations.get", { id })
  const autoUrl = () => `goto /p/${ctx.project.id}/settings/automations`

  test("a new webhook shows its URL and secret, closes cleanly, and its deliveries show live", async () => {
    await ctx.open(async (ui) => {
      await ui.run([autoUrl(), "click New automation", "click Weekly dependency update", "type Issue triage"])
      await ui.run(["click From a webhook", "click Events, e.g. issues", "type issues", "click Generate"])
      await ui.run(["click Triage: {{body.issue.title}}", "type Triage: {{body.issue.title}}", "click Add automation", "wait [data-testid=webhook-url]"])
      const dialog = ui.page.getByRole("dialog")
      const url = await dialog.getByRole("textbox", { name: "Webhook URL", exact: true }).inputValue()
      const secret = await dialog.getByRole("textbox", { name: "Secret", exact: true }).inputValue()
      assert.match(url, new RegExp(`^${ctx.server.url}/api/hooks/[\\w-]+/\\w+$`))
      assert.match(secret, /^[0-9a-f]{40}$/)
      await ui.run(["click [role=dialog] >> text=Done", "gone [role=dialog]", "wait Issue triage", "wait No deliveries yet"])
      const body = JSON.stringify({ action: "opened", issue: { title: "Crash on save" } })
      const deliver = (signed) =>
        fetch(url, { method: "POST", headers: { "content-type": "application/json", "x-github-event": "issues", ...(signed ? sign(secret, body) : {}) }, body })
      assert.deepEqual([(await deliver(false)).status, (await deliver(true)).status], [401, 202])
      await ui.run(["wait Ran", "click Last delivery", "wait Rejected", "wait Triage: Crash on save"])
    })
  })

  test("an automation's editor keeps what it was saved with", async () => {
    const made = await create({
      name: "Weekly",
      trigger: {
        kind: "webhook",
        filters: [
          { path: "action", op: "in", value: ["opened", "labeled"] },
          { path: "body.sender.login", op: "not_equals", value: "dependabot" },
        ],
        coalesce_seconds: 90,
        coalesce_key: "{{body.issue.number}}",
      },
      action: { kind: "create_task", title: "T {{body.issue.title}}", description: "D", status: "backlog", model: "claude-sonnet-4-6", effort: "high" },
    })
    const sched = await create({
      name: "Mondays",
      trigger: { kind: "daily", time: "08:30", weekdays: ["mon", "thu"] },
      action: { kind: "create_task", title: "Plan the week", start: false },
    })
    await ctx.open(async (ui) => {
      for (const a of [made, sched]) {
        await ui.run([autoUrl(), `click ${a.name}`, `wait Edit ${a.name}`, "click Save automation", "gone [role=dialog]"])
        const after = await get(a.id)
        assert.deepEqual([after.trigger, after.action], [a.trigger, a.action], a.name)
      }
      await ctx.rpc("automations.update", { id: sched.id, patch: { trigger: { kind: "interval", every_minutes: 360 } } })
      await ui.run([autoUrl(), "wait Every 6 hours", "click Mondays", "wait Edit Mondays"])
      const dialog = ui.page.getByRole("dialog")
      const combo = (name) => dialog.getByRole("combobox", { name })
      assert.equal(await ui.page.getByRole("spinbutton", { name: "Every" }).inputValue(), "6")
      assert.deepEqual([await pickedValue(combo("Unit")), await pickedValue(combo("Model"))], ["hours", ""])
      await pick(combo("Model"), "opus")
      await pick(combo("Effort"), "low")
      await ui.run(["click Save automation", "gone [role=dialog]", "wait (opus, low effort)"])
      const picked = (await get(sched.id)).action
      assert.deepEqual([picked.model, picked.effort], ["opus", "low"])
      await ui.run(["click Weekly", "wait Edit Weekly"])
      assert.deepEqual([await pickedValue(combo("Model")), await pickedValue(combo("Effort"))], ["claude-sonnet-4-6", "high"])
    })
  })

  test("a webhook's URL that can't be renewed, and a secret with spaces around it, say so", async () => {
    const made = await create({ name: "Renewed hook", trigger: { kind: "webhook" }, action: { kind: "create_task", title: "x" } })
    await ctx.open(async (ui) => {
      await routeRpc(ui.page, (r) =>
        r.tag === "automations.update" && r.payload?.patch?.rotate_token ? failure({ _tag: "Invalid", field: "rotate_token", reason: "disk full" }) : undefined,
      )
      const asking = 'role=dialog[name="Make a new URL"]'
      await ui.run([autoUrl(), "click Renewed hook", "wait Edit Renewed hook", "click Make a new URL"])
      await ui.run([`click ${asking} >> role=button[name="Make a new URL"]`, `wait ${asking} >> text=disk full`])
      assert.equal((await get(made.id)).hook_path, made.hook_path)
      await ui.run(["press Escape", `gone ${asking}`, "wait Edit Renewed hook"])
      const secret = ui.page.getByRole("textbox", { name: "Secret", exact: true })
      await secret.fill("s3cret ")
      await ui.run(["click Save automation", "wait can't start or end with spaces"])
      assert.equal((await get(made.id)).has_secret, false)
      await secret.fill("s3 cret")
      await ui.run(["click Save automation", "gone [role=dialog]"])
      const res = await fetch(`${ctx.server.url}${made.hook_path}`, {
        method: "POST",
        headers: { "content-type": "application/json", ...sign("s3 cret", "{}") },
        body: "{}",
      })
      assert.equal(res.status, 202)
    })
  })
})

describe("routines", () => {
  const ctx = withBoard({ args: ["--fake-claude"], seed: "agent" })
  const createRoutine = (automation) => ctx.rpc("automations.create", { profile_id: ctx.profile.id, automation })

  test("a routine's report links to its thread, which opens though no list has it", async () => {
    const assistant = await ctx.rpc("assistant.get", { profile_id: ctx.profile.id })
    const routine = await createRoutine({
      name: "Inbox",
      trigger: { kind: "cron", expr: "0 8 * * mon-fri" },
      action: { kind: "message_assistant", message: "Anything new?" },
    })
    const run = await ctx.rpc("automations.run", { id: routine.id })
    assert.equal(run.status, "ok", JSON.stringify(run))
    const threadId = run.task_id
    const ended = await eventually(async () => {
      const { runs } = await ctx.rpc("automations.runs", { id: routine.id })
      assert.ok(runs[0].outcome, JSON.stringify(runs[0]))
      return runs[0]
    }, 30_000)
    assert.notEqual(ended.outcome, "quiet", JSON.stringify(ended))
    const thread = await ctx.rpc("tasks.get", { id: threadId })
    assert.deepEqual([thread.task_type, thread.parent_id], ["routine", assistant.id])
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(["goto /assistant/Default", "wait css=[data-testid=routine-report] >> text=Inbox"])
      await page.locator("[data-testid=routine-report]").getByRole("button", { name: thread.key }).click()
      await page.waitForURL((u) => u.pathname === "/assistant/Default" && u.searchParams.get("modal") === threadId)
      await ui.run(["wait css=[data-task-modal] >> text=Anything new?", `goto /t/${threadId}`, "wait Anything new?"])
      assert.equal(await page.getByText("Task not found.").count(), 0)
      assert.match(new URL(page.url()).pathname, new RegExp(`/t/${threadId}$`))
      await ui.run(["goto /assistant/Default", "click routines", "wait css=[data-testid=routine] >> text=Inbox"])
      await ui.run([`wait css=[data-testid=routine] >> text=${thread.key}`, "goto /profile/Default", "wait Drop a task here to start its agent"])
      assert.equal(await page.getByText(thread.title, { exact: true }).count(), 0)
    })
  })

  test("an at routine whose time has passed can be edited while it's off", async () => {
    await ctx.rpc("assistant.get", { profile_id: ctx.profile.id })
    const at = new Date(Math.floor(Date.now() / 60_000) * 60_000 - 3600_000 + 17_000).toISOString()
    const routine = await createRoutine({
      name: "Reminder",
      enabled: false,
      trigger: { kind: "at", at },
      action: { kind: "message_assistant", message: "Renew the domain" },
    })
    await ctx.open(async (ui) => {
      const dialog = ui.page.getByRole("dialog")
      await ui.run(["goto /assistant/Default", "click routines", "click css=[data-testid=routine] >> text=Reminder", "wait Edit Reminder"])
      await dialog.getByPlaceholder("Morning inbox check").fill("Domain reminder")
      await dialog.getByRole("button", { name: "Save routine" }).click()
      await ui.run(["gone Edit Reminder", "wait css=[data-testid=routine] >> text=Domain reminder"])
      const renamed = await ctx.rpc("automations.get", { id: routine.id })
      assert.deepEqual([renamed.name, renamed.enabled], ["Domain reminder", false])
      assert.deepEqual(renamed.trigger, { kind: "at", at }, "its time is kept to the second")
      await ui.run(["click css=[data-testid=routine] >> text=Domain reminder", "wait Edit Domain reminder"])
      await dialog.getByRole("switch", { name: "On", exact: true }).click()
      await dialog.getByRole("button", { name: "Save routine" }).click()
      await ui.run(["wait Pick a time to come."])
      assert.equal((await ctx.rpc("automations.get", { id: routine.id })).enabled, false)
    })
  })
})

describe("check-ins", () => {
  const ctx = withBoard()
  const routines = async () => (await ctx.rpc("automations.list", { profile_id: ctx.profile.id })).automations
  const openRoutines = ["goto /assistant/Default", "wait Message your assistant", "click Routines", "wait New routine"]

  test("the check-ins experiment adds the Check-in routine from the Routines tab", async () => {
    await ctx.open(async (ui) => {
      await ui.run([...openRoutines, "gone Add check-ins", "goto /settings/experiments"])
      await ui.run(["wait Features that are still being tried", "click Assistant check-ins"])
      await eventually(async () => assert.deepEqual((await ctx.rpc("host.settings")).experiments, ["check_ins"]))
      await ui.run([...openRoutines, "click Add check-ins", "wait It skips a check-in"])
      const setup = ui.page.getByTestId("check-in-setup")
      await setup.getByLabel("Time 1").fill("09:15")
      await ui.run(["click Add a time", "click Sat"])
      assert.equal(await setup.getByRole("checkbox").count(), 0)
      await setup.getByRole("button", { name: "Add check-ins" }).click()
      await ui.run(["gone It skips a check-in", "wait css=[data-testid=routine] >> text=Check-in", "gone Add check-ins"])
      const [made] = await routines()
      assert.deepEqual([made.name, made.enabled, made.action.kind, made.action.mode], ["Check-in", true, "message_assistant", "fresh"])
      assert.deepEqual(made.trigger, { kind: "daily", time: "09:15, 16:30, 17:30", weekdays: ["mon", "tue", "wed", "thu", "fri", "sat"] })
      assert.match(made.action.message, /\{\{last_run\}\}/)
      assert.doesNotMatch(made.action.message, /\{\{google\}\}/)
      assert.match(made.precheck, /HUNTAWAY_MINUTES_SINCE_USER_MESSAGE/)
      await ui.run(["click css=[data-testid=routine] >> text=Check-in", "wait Time 3", "click Remove 09:15", "gone Time 3"])
      await ui.run(["click Save routine", "gone Edit Check-in"])
      await eventually(async () => assert.equal((await routines())[0].trigger.time, "16:30, 17:30"))
      assert.equal((await routines())[0].precheck, made.precheck)
    })
  })
})

describe("reminders", () => {
  const ctx = withBoard({ tasks: DEMO_TASKS })
  const taskNamed = async (title) => (await ctx.byTitle())[title]
  const update = (task, patch) => updateTask(ctx.server, task, patch)

  test("stars tasks and sets reminders, and lists them in the sidebar", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const [card, other] = ["Try dragging this card to another column", "A task waiting on an answer"]
      await ui.run([`goto /p/${ctx.project.id}`, `wait ${card}`])
      assert.doesNotMatch(await sidebar(page), /Starred|Reminders/, "no sections while nothing is starred or reminded")
      await ui.run([`rclick ${card}`, "click [role=menu] >> text=Star", "wait css=aside >> text=Starred", "wait css=aside >> text=Try dragging"])
      await eventually(async () => assert.equal((await taskNamed(card)).starred, true))
      await ui.run([...remindSteps(other, "In 3 hours"), "wait css=aside >> text=Reminders", "wait css=aside >> text=in 3h"])
      const at = await eventually(async () => Date.parse((await taskNamed(other)).remind_at))
      assert.ok(Math.abs(at - (Date.now() + 3 * 3600_000)) < 60_000, `reminder at ${new Date(at).toISOString()}`)
      await update(await taskNamed(other), { remind_at: new Date(Date.now() - 60_000).toISOString(), reminder: "Answer it" })
      await ui.run(["wait css=aside >> text=due"])
      assert.match(await sidebar(page), /Reminders\s+1\s/i)
      await ui.run([`goto /p/${ctx.project.id}`, "wait css=aside >> text=due", "click css=aside >> text=A task waiting", "wait Answer it"])
      await ui.run(["press Escape", "gone Close (Esc)", ...remindSteps("css=aside >> text=A task waiting", "Clear reminder")])
      await ui.run(["gone css=aside >> text=Reminders"])
      await eventually(async () => assert.deepEqual([(await taskNamed(other)).remind_at, (await taskNamed(other)).reminder], [null, null]))
      await ui.run(["rclick css=aside >> text=Try dragging", "click [role=menu] >> text=Unstar", "gone css=aside >> text=Starred"])
      await eventually(async () => assert.equal((await taskNamed(card)).starred, false))
    })
  })

  test("a failed star puts back only the star", async () => {
    await ctx.open(async (ui) => {
      const { page } = ui
      const [card, renamed] = ["Edit this task's title and description", "Renamed while the star was saving"]
      const t = await taskNamed(card)
      const saves = await holdSaves(page)
      await ui.run(starSteps(ctx.project.id, card))
      await update(t, { title: renamed, remind_at: new Date(Date.now() - 60_000).toISOString() })
      await ui.run([`wait ${renamed}`, "wait css=aside >> text=due"])
      await eventually(() => assert.equal(saves.held(), 1))
      saves.release(failed("star failed"))
      await ui.run(["wait star failed", "gone css=aside >> text=Starred"])
      const side = await sidebar(page)
      assert.match(side, /Reminders/i)
      assert.match(side, /Renamed while/)
      assert.deepEqual([await page.getByText(renamed).first().isVisible(), (await taskNamed(renamed)).starred], [true, false])
      await update(t, { title: card, remind_at: null })
    })
  })

  test("a failed star doesn't undo the same star saved meanwhile", async () => {
    await ctx.open(async (ui) => {
      const [card, renamed] = ["Something being worked on", "Starred elsewhere meanwhile"]
      const t = await taskNamed(card)
      const saves = await holdSaves(ui.page)
      await ui.run(starSteps(ctx.project.id, card))
      await update(t, { title: renamed, starred: true })
      await ui.run([`wait ${renamed}`])
      await eventually(() => assert.equal(saves.held(), 1))
      saves.release(failed("star failed"))
      await ui.run(["wait star failed", `wait css=aside >> text=${renamed}`])
      assert.equal((await taskNamed(renamed)).starred, true)
      assert.match(await sidebar(ui.page), /Starred[\s\S]*Starred elsewhere meanwhile/i)
      await update(t, { title: card, starred: false })
    })
  })

  test("overlapping failed saves end up as the server has the task", async () => {
    await ctx.open(async (ui) => {
      const card = "Merged and closed"
      const saves = await holdSaves(ui.page)
      await ui.run([...starSteps(ctx.project.id, card), `rclick ${card}`, "click [role=menu] >> text=Unstar", "gone css=aside >> text=Starred"])
      await eventually(() => assert.equal(saves.held(), 2))
      saves.release(failed("save failed"))
      saves.release(failed("save failed"))
      await ui.run(["wait save failed", "gone css=aside >> text=Starred"])
      assert.equal((await taskNamed(card)).starred, false)
      assert.doesNotMatch(await sidebar(ui.page), /Starred/i)
    })
  })

  test("a failed snooze doesn't bring back a reminder cleared meanwhile", async () => {
    await ctx.open(async (ui) => {
      const card = "An idea for later"
      await update(await taskNamed(card), { remind_at: new Date(Date.now() + 86400_000).toISOString(), reminder: "Think it over" })
      const saves = await holdSaves(ui.page)
      const row = "css=aside >> text=An idea for later"
      await ui.run([`goto /p/${ctx.project.id}`, `wait ${row}`, ...remindSteps(row, "In 1 hour"), "wait css=aside >> text=in 1h"])
      await ui.run([...remindSteps(row, "Clear reminder"), "gone css=aside >> text=Reminders"])
      await eventually(() => assert.equal(saves.held(), 2))
      saves.release(failed("snooze failed"))
      await ui.run(["wait snooze failed", "gone css=aside >> text=Reminders"])
      saves.release(undefined)
      await eventually(async () => assert.deepEqual([(await taskNamed(card)).remind_at, (await taskNamed(card)).reminder], [null, null]))
      await ui.run(["gone css=aside >> text=Reminders"])
    })
  })
})
