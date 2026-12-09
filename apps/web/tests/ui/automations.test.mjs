import assert from "node:assert/strict"
import { createHmac } from "node:crypto"
import { mkdirSync } from "node:fs"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import { eventually, failure, pick, pickedValue, routeRpc, seedBoard, startServer, success, UI, withBrowser } from "./harness.mjs"

// A project's automations in its settings (the old automations.test.mjs): a new webhook's URL and secret, its deliveries
// shown as they come, the editor keeping what an automation was saved with, a URL that can't be renewed and a secret
// with spaces around it. The old checks called the HTTP API and routed `PATCH /automations/{id}`; these call the RPCs and
// answer `automations.update` on the page's websocket (`routeRpc`).

let server, project
beforeAll(async () => {
  server = startServer()
  ;({ project } = await seedBoard(server))
})
afterAll(() => server?.stop())

const create = (automation) => server.rpc("automations.create", { project_id: project.id, automation })
const get = (id) => server.rpc("automations.get", { id })
/** A model as `configs.models` lists it. */
const model = (id, name, efforts, is_default = false) => ({ id, name, description: null, is_default, efforts, default_effort: null })
/** The automation called `name`, as it's saved. */
const named = async (name) => (await server.rpc("automations.list", { project_id: project.id })).automations.find((a) => a.name === name)
/** A new automation's editor with its name filled in. */
const openNew = async (ui, name) => {
  await ui.run([`goto /p/${project.id}/settings/automations`, "click New automation"])
  const dialog = ui.page.getByRole("dialog")
  await dialog.getByPlaceholder("Weekly dependency update").fill(name)
  return dialog
}
const showsNumber = (field, n) => eventually(async () => assert.equal(await field.inputValue(), n))
const values = (fields) => fields.evaluateAll((els) => els.map((e) => e.value))
/** A time field's text, without the AM the GPUI page's has. */
const morning = async (field) => (await field.inputValue()).replace(/ AM$/, "")

describe("automations", () => {
  // HA-12: closing the editor of a webhook it had just made blanked the page (an effect returned scrollIntoView's promise).
  test("a new webhook shows its URL and secret, closes cleanly, and its deliveries show live", async () => {
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await ui.run([
        `goto /p/${project.id}/settings/automations`,
        "click New automation",
        "click Weekly dependency update",
        "type Issue triage",
        "click From a webhook",
        "click Events, e.g. issues",
        "type issues",
        "click Generate",
        "click Triage: {{body.issue.title}}",
        "type Triage: {{body.issue.title}}",
        "click Add automation",
        "wait [data-testid=webhook-url]",
      ])
      const dialog = page.getByRole("dialog")
      const url = await dialog.getByRole("textbox", { name: "Webhook URL", exact: true }).inputValue()
      assert.match(url, new RegExp(`^${server.url}/api/hooks/[\\w-]+/\\w+$`))
      // The secret it was given is still there to copy until the dialog closes.
      const secret = await dialog.getByRole("textbox", { name: "Secret", exact: true }).inputValue()
      assert.match(secret, /^[0-9a-f]{40}$/)
      await ui.run(["click [role=dialog] >> text=Done", "gone [role=dialog]", "wait Issue triage", "wait No deliveries yet"])

      const deliver = (body, signed) =>
        fetch(url, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            "x-github-event": "issues",
            ...(signed ? { "x-hub-signature-256": `sha256=${createHmac("sha256", secret).update(body).digest("hex")}` } : {}),
          },
          body,
        })
      const body = JSON.stringify({ action: "opened", issue: { title: "Crash on save" } })
      assert.equal((await deliver(body, false)).status, 401)
      assert.equal((await deliver(body, true)).status, 202)
      // The list follows the deliveries as they come.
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
    await withBrowser(server, {}, async (ui) => {
      for (const a of [made, sched]) {
        await ui.run([`goto /p/${project.id}/settings/automations`, `click ${a.name}`, `wait Edit ${a.name}`, "click Save automation", "gone [role=dialog]"])
        const after = await get(a.id)
        assert.deepEqual(after.trigger, a.trigger, a.name)
        assert.deepEqual(after.action, a.action, a.name)
      }
      // An interval in hours shows as hours.
      await server.rpc("automations.update", { id: sched.id, patch: { trigger: { kind: "interval", every_minutes: 360 } } })
      await ui.run([`goto /p/${project.id}/settings/automations`, "wait Every 6 hours", "click Mondays", "wait Edit Mondays"])
      assert.equal(await ui.page.getByRole("spinbutton", { name: "Every" }).inputValue(), "6")
      assert.equal(await pickedValue(ui.page.getByRole("combobox", { name: "Unit" })), "hours")
      // HA-403: the model and effort are picked as in the new task dialog, saved, and shown in the list.
      const dialog = ui.page.getByRole("dialog")
      assert.equal(await pickedValue(dialog.getByRole("combobox", { name: "Model" })), "")
      await pick(dialog.getByRole("combobox", { name: "Model" }), "opus")
      await pick(dialog.getByRole("combobox", { name: "Effort" }), "low")
      await ui.run(["click Save automation", "gone [role=dialog]", "wait (opus, low effort)"])
      const picked = (await get(sched.id)).action
      assert.equal(picked.model, "opus")
      assert.equal(picked.effort, "low")
      await ui.run(["click Weekly", "wait Edit Weekly"])
      assert.equal(await pickedValue(dialog.getByRole("combobox", { name: "Model" })), "claude-sonnet-4-6")
      assert.equal(await pickedValue(dialog.getByRole("combobox", { name: "Effort" })), "high")
    })
  })

  // The model and effort are the chosen config's own: a Codex config's as its host lists them, started over as another
  // agent is picked.
  test("the editor offers the chosen agent's models and efforts", async () => {
    const config = (name, agent) => {
      mkdirSync(`${server.dataDir}/${name}`, { recursive: true })
      return server.rpc("configs.create", { config: { name, config_dir: `${server.dataDir}/${name}`, agent } })
    }
    const claude = await config("Claude", "claude")
    const codex = await config("Codex", "codex")
    await server.rpc("profiles.update", { id: project.profile_id, patch: { claude_config_ids: [claude.id, codex.id], default_model: "sonnet" } })
    const models = [model("gpt-6.1-sol", "GPT-6.1 Sol", ["low", "high"], true), model("gpt-6.1-luna", "GPT-6.1 Luna", ["medium"])]
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await routeRpc(page, (r) => (r.tag === "configs.models" && r.payload.id === codex.id ? success(models) : undefined))
      await ui.run([`goto /p/${project.id}/settings/automations`, "click New automation", "click Weekly dependency update", "type Codex nightly"])
      const dialog = page.getByRole("dialog")
      const [agent, modelPicker, effort] = ["Agent config", "Model", "Effort"].map((name) => dialog.getByRole("combobox", { name }))
      const offered = async (combobox) => {
        await combobox.click()
        const texts = await page.getByRole("option").allTextContents()
        await page.keyboard.press("Escape")
        await eventually(async () => assert.equal(await page.getByRole("option").count(), 0))
        return texts
      }
      assert.deepEqual(await offered(modelPicker), ["Default model (sonnet)", "Fable", "Opus", "Sonnet", "Haiku", "Specific model…"])
      await pick(modelPicker, "opus")
      await pick(effort, "max")
      await pick(agent, codex.id)
      // Claude's picks are gone, and Codex doesn't inherit the profile's Claude model.
      await eventually(async () => assert.equal(await modelPicker.innerText(), "Default model (gpt-6.1-sol)"))
      assert.equal(await pickedValue(effort), "")
      assert.deepEqual(await offered(modelPicker), ["Default model (gpt-6.1-sol)", "GPT-6.1 Sol", "GPT-6.1 Luna", "Specific model…"])
      assert.deepEqual(await offered(effort), ["Default effort", "low effort", "high effort"])
      await pick(modelPicker, "gpt-6.1-luna")
      assert.deepEqual(await offered(effort), ["Default effort", "medium effort"])
      await pick(effort, "medium")
      await dialog.getByPlaceholder("Update dependencies ({{date}})").fill("Nightly")
      await ui.run(["click Add automation", "gone [role=dialog]", "wait Codex nightly"])
      const { action } = (await server.rpc("automations.list", { project_id: project.id })).automations.find((a) => a.name === "Codex nightly")
      assert.deepEqual([action.claude_config_id, action.model, action.effort], [codex.id, "gpt-6.1-luna", "medium"])
    })
  })

  // HA-19: a failed "Make a new URL" was an unhandled rejection, and a secret was trimmed before it was saved, so a
  // GitHub secret with a space around it never matched.
  test("a webhook's URL that can't be renewed, and a secret with spaces around it, say so", async () => {
    const made = await create({ name: "Renewed hook", trigger: { kind: "webhook" }, action: { kind: "create_task", title: "x" } })
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await routeRpc(page, (request) =>
        request.tag === "automations.update" && request.payload?.patch?.rotate_token
          ? failure({ _tag: "Invalid", field: "rotate_token", reason: "disk full" })
          : undefined,
      )
      const asking = 'role=dialog[name="Make a new URL"]'
      await ui.run([
        `goto /p/${project.id}/settings/automations`,
        "click Renewed hook",
        "wait Edit Renewed hook",
        "click Make a new URL",
        `click ${asking} >> role=button[name="Make a new URL"]`,
        `wait ${asking} >> text=disk full`,
      ])
      assert.equal((await get(made.id)).hook_path, made.hook_path)
      // HA-40: Escape closes the confirmation, not the editor under it too.
      await ui.run(["press Escape", `gone ${asking}`, "wait Edit Renewed hook"])

      const secret = page.getByRole("textbox", { name: "Secret", exact: true })
      await secret.fill("s3cret ")
      await ui.run(["click Save automation", "wait can't start or end with spaces"])
      assert.equal((await get(made.id)).has_secret, false)
      await secret.fill("s3 cret")
      await ui.run(["click Save automation", "gone [role=dialog]"])
      const body = "{}"
      const res = await fetch(`${server.url}${made.hook_path}`, {
        method: "POST",
        headers: { "content-type": "application/json", "x-hub-signature-256": `sha256=${createHmac("sha256", "s3 cret").update(body).digest("hex")}` },
        body,
      })
      assert.equal(res.status, 202)
    })
  })

  // HE-141: on the GPUI page it stayed as it was when the editor opened.
  test("the host's public address follows its settings until it's edited", async () => {
    await create({ name: "Addressed hook", trigger: { kind: "webhook" }, action: { kind: "create_task", title: "x" } })
    const set = (url) => server.rpc("host.updateSettings", { patch: { public_url: url } })
    const save = "role=button[name='Save address']"
    await withBrowser(server, {}, async (ui) => {
      const address = ui.page.getByRole("textbox", { name: "This host's public address" })
      const url = ui.page.getByRole("textbox", { name: "Webhook URL", exact: true })
      /** The field shows `typed` once the board has `saved`. */
      const shows = (typed, saved = typed) =>
        eventually(async () => {
          assert.ok((await url.inputValue()).startsWith(saved))
          assert.equal(await address.inputValue(), typed)
        })
      await ui.run([`goto /p/${project.id}/settings/automations`, "click Addressed hook", "wait Edit Addressed hook"])
      for (const u of ["https://one.example", "https://two.example"]) {
        await set(u)
        await shows(u)
      }
      await ui.run([`gone ${save}`])
      await address.fill("https://mine.example")
      await set("https://three.example")
      await shows("https://mine.example", "https://three.example")
      await ui.run([`click ${save}`, `gone ${save}`])
      assert.equal((await server.rpc("host.settings")).public_url, "https://mine.example")
      await set("https://four.example")
      await shows("https://four.example")
    })
    await set(null)
  })

  // HE-141: the GPUI page saved the time it had before.
  test("a time that isn't one is refused, not saved as the last one", async () => {
    await withBrowser(server, {}, async (ui) => {
      const dialog = await openNew(ui, "Timed")
      await dialog.getByPlaceholder("Update dependencies ({{date}})").fill("T")
      const refused = async (why) => {
        await ui.run(["click Add automation", `wait ${why}`])
        assert.equal(await named("Timed"), undefined)
      }
      const time = dialog.getByLabel("Time", { exact: true })
      await time.fill("")
      await refused("of day like")
      await time.fill("17:00")
      await dialog.getByRole("switch", { name: "Only in active hours" }).click()
      await dialog.getByLabel("Active until", { exact: true }).fill("")
      await refused("of day like")
      await dialog.getByLabel("Active until", { exact: true }).fill("18:30")
      await ui.run(["click Once"])
      await dialog.getByLabel("At", { exact: true }).fill("")
      await refused("Pick a time to come.")
      await ui.run(["click At a time of day", "click Add automation", "gone [role=dialog]"])
      const { trigger, active_hours } = await named("Timed")
      assert.equal(trigger.time, "17:00")
      assert.deepEqual([active_hours.start, active_hours.end], ["08:00", "18:30"])
    })
  })

  // The GPUI page's fields are typed in as text, where a browser's own hold only a time.
  test.runIf(UI === "gpui")("a time is taken as it's written", async () => {
    const year = new Date().getFullYear() + 1
    await withBrowser(server, {}, async (ui) => {
      const dialog = await openNew(ui, "Written")
      await dialog.getByPlaceholder("Update dependencies ({{date}})").fill("T")
      const time = dialog.getByLabel("Time", { exact: true })
      await time.fill("soon")
      await ui.run(["click Add automation", "wait of day like"])
      await time.fill("5 PM")
      await ui.run(["click Add automation", "gone [role=dialog]"])
      assert.equal((await named("Written")).trigger.time, "17:00")

      await ui.run(["click Written", "wait Edit Written", "click Once"])
      const at = dialog.getByLabel("At", { exact: true })
      await at.fill(`25 December ${year}`)
      await ui.run(["click Save automation", "wait Pick a time to come."])
      await at.fill(`12/25/${year} 09:00 AM`)
      await ui.run(["click Save automation", "gone [role=dialog]"])
      assert.equal((await named("Written")).trigger.at, new Date(year, 11, 25, 9).toISOString())
    })
  })

  test("a specific model is typed, and picked once it's left", async () => {
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      const dialog = await openNew(ui, "Modelled")
      await dialog.getByPlaceholder("Update dependencies ({{date}})").fill("T")
      const picker = dialog.locator('[role=combobox][title="Model"]')
      for (const [id, key] of [
        ["claude-one", "Tab"],
        ["claude-two", "Enter"],
      ]) {
        await pick(picker, "__custom")
        await page.locator('input[placeholder^="model id"]:focus').waitFor()
        await page.keyboard.press("Control+a")
        await page.keyboard.type(id)
        await page.keyboard.press(key)
        await eventually(async () => assert.equal(await pickedValue(picker), id))
      }
      await ui.run(["click Add automation", "gone [role=dialog]"])
      assert.equal((await named("Modelled")).action.model, "claude-two")
    })
  })

  // HE-141: on the GPUI page a number the field can't take stayed in it, and another was saved.
  test("a number's field shows what will be saved", async () => {
    await withBrowser(server, {}, async (ui) => {
      const dialog = await openNew(ui, "Numbered")
      await dialog.getByPlaceholder("Update dependencies ({{date}})").fill("T")
      await ui.run(["click Every…"])
      const every = dialog.getByRole("spinbutton", { name: "Every" })
      await every.fill("0")
      await showsNumber(every, "1")
      await every.fill("1.5")
      await showsNumber(every, "1.5")
      await pick(dialog.getByRole("combobox", { name: "Unit" }), "hours")
      const budget = dialog.getByRole("spinbutton", { name: /Budget a day/ })
      // Only a number's characters can be typed.
      await budget.click()
      await ui.page.keyboard.type("$2a.5")
      await showsNumber(budget, "2.5")
      await ui.run(["click Add automation", "gone [role=dialog]"])
      const made = await named("Numbered")
      assert.deepEqual([made.trigger.every_minutes, made.budget_usd], [90, 2.5])

      await ui.run(["click Numbered", "wait Edit Numbered", "click From a webhook"])
      const coalesce = dialog.getByRole("spinbutton", { name: /Coalesce for/ })
      await coalesce.fill("9999")
      await showsNumber(coalesce, "3600")
      await coalesce.fill("")
      await showsNumber(coalesce, "0")
    })
  })

  // HE-141: on the GPUI page a removed condition's text showed in the next one, which was saved without it.
  test("a webhook's conditions show what they're saved with", async () => {
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      const dialog = await openNew(ui, "Guarded")
      await ui.run(["click From a webhook"])
      await dialog.getByPlaceholder("Triage: {{body.issue.title}}").fill("T")
      const paths = dialog.getByRole("textbox", { name: "Value to check" })
      const wanted = dialog.getByRole("textbox", { name: "Filter value" })
      const shows = (want) => eventually(async () => assert.deepEqual([await values(paths), await values(wanted)], want))
      const remove = dialog.locator('button[title="Remove this filter"]')
      const add = dialog.getByRole("button", { name: "Another condition" })
      await add.click()
      await paths.fill("body.issue.user.login")
      await wanted.fill("ivan")
      await remove.click()
      await shows([[], []])
      await add.click()
      await shows([[""], [""]])

      await paths.fill("body.aaa")
      await wanted.fill("a")
      await add.click()
      await paths.nth(1).fill("body.bbb")
      await wanted.nth(1).fill("b")
      await remove.first().click()
      await shows([["body.bbb"], ["b"]])
      await ui.run(["click Add automation", "wait [data-testid=webhook-url]"])
      // It stays open, showing what was saved.
      await shows([["body.bbb"], ["b"]])
      await paths.fill("body.ccc")
      await add.click()
      await shows([
        ["body.ccc", ""],
        ["b", ""],
      ])
      await page.getByRole("button", { name: "Save automation" }).click()
      await ui.run(["gone [role=dialog]"])
      assert.deepEqual((await named("Guarded")).trigger.filters, [{ path: "body.ccc", op: "equals", value: "b" }])
    })
  })

  // HE-141: the times a new webhook had before it was one, still shown on the GPUI page once it was saved.
  test("a saved webhook made daily shows the times it would run at", async () => {
    await withBrowser(server, {}, async (ui) => {
      const dialog = await openNew(ui, "Turned daily")
      const time = dialog.getByLabel("Time", { exact: true })
      const active = dialog.getByLabel("Active from", { exact: true })
      const on = dialog.getByRole("switch", { name: "Only in active hours" })
      await time.fill("17:00")
      await on.click()
      await active.fill("10:00")
      await on.click()
      await ui.run(["click From a webhook"])
      await dialog.getByPlaceholder("Triage: {{body.issue.title}}").fill("T")
      await ui.run(["click Add automation", "wait [data-testid=webhook-url]", "click At a time of day"])
      await on.click()
      assert.deepEqual([await morning(time), await morning(active)], ["09:00", "08:00"])
      await ui.run(["click Save automation", "gone [role=dialog]"])
      const made = await named("Turned daily")
      assert.deepEqual([made.trigger.time, made.active_hours.start], ["09:00", "08:00"])
    })
  })
})
