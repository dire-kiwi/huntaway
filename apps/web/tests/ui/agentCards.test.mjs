import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { afterAll, describe, test } from "vite-plus/test"
import { eventually, makeProject, pick, pickedValue, routeRpc, seedThread, success, withBoard } from "./harness.mjs"

const reply = (page) => page.getByText(/\(permission /).first()
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="
const row = (n) => `css=[data-testid=suggestion]:nth-child(${n})`
const imgCall = (id, name, input, kept, s) => ({
  id,
  type: "tool_call",
  name,
  kind: "mcp",
  server: "images",
  input,
  status: "completed",
  result: { content: `[image]\nImage ${kept.id} is in the project's gallery.\n(Kept as ${kept.path}.)` },
  created_at: `2026-11-01T09:00:0${s}.000Z`,
})

describe("task cards: approvals, permissions, sign-ins, drafts, a2ui, and images", () => {
  const ctx = withBoard({ args: ["--fake-claude"], seed: "agent" })
  const atTask = (t, ...s) => [`goto /p/${ctx.project.id}?task=${t.id}`, ...s]
  const experiments = async () => (await ctx.rpc("host.settings")).experiments

  async function asking(title, text) {
    const task = await ctx.task({ title })
    await ctx.rpc("tasks.send", { id: task.id, text })
    return task
  }

  test("a deletion shows what goes, and is made once confirmed", async () => {
    const doomed = await ctx.task({ title: "Doomed" })
    const task = await asking("Asks to delete", `fake-board-call delete_task ${JSON.stringify({ task_id: doomed.key, reason: "A duplicate" })}`)
    await ctx.open(async (ui) => {
      await ui.run(atTask(task, `wait Delete the task ${doomed.key} Doomed`, "wait A duplicate", "wait This stops any running agent"))
      await ui.run(['click role=button[name="Delete"s]', "wait confirmed", 'wait text=/board delete_task: .*"deleted": true/'])
    })
    await eventually(async () =>
      assert.equal(
        (await ctx.tasksOf()).find((t) => t.id === doomed.id),
        undefined,
      ),
    )
  })

  test("a project change shows each setting; denied, nothing changes", async () => {
    const change = { project_id: ctx.project.key, setup_script: "npm ci", model: "opus", reason: "Faster setup" }
    await ctx.rpc("assistant.send", { profile_id: ctx.profile.id, text: `fake-settings-call update_project ${JSON.stringify(change)}` })
    await ctx.open(async (ui) => {
      await ui.run(["goto /assistant/Default", "wait Change the project Demo", "wait Faster setup", "wait Setup script", "wait needs approval"])
      await ui.run(['click role=button[name="Deny"s]', "wait denied", "wait text=/didn't approve changing setup_script/"])
    })
    const project = await ctx.rpc("projects.get", { id: ctx.project.id })
    assert.deepEqual([project.setup_script, project.model], ["", null])
  })

  test("a permission is allowed, a question answered with a key, a plan approved into a mode", async () => {
    const task = await asking("Ask everything", "Please fake-ask-permission, fake-ask-question and fake-ask-plan")
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(atTask(task, "wait Claude wants to use", "wait Always allow Bash for this thread", "click Allow", "wait Claude asks"))
      await ui.run(["click css=[aria-label='Questions from Claude'] >> text=Which one?", "press 2", "wait Plan ready for approval", "wait Do a fake thing"])
      assert.equal(await page.getByRole("radio", { name: "b" }).getAttribute("aria-checked"), "true")
      await pick(page.getByLabel("Mode to continue in"), "acceptEdits")
      await ui.run(["click Approve", "wait Continued in Accept edits"])
      const said = await reply(page).textContent()
      assert.match(said, /permission Bash: allow/)
      assert.match(said, /permission AskUserQuestion: allow \{"Which one\?":"b"\}/)
      assert.match(said, /permission ExitPlanMode: allow \[\{"type":"setMode","mode":"acceptEdits","destination":"session"\}\]/)
      await eventually(async () => assert.equal((await ctx.rpc("tasks.get", { id: task.id })).permission_mode, "acceptEdits"))
    })
  })

  test("a permission is denied, questions are dismissed, a plan is sent back with feedback", async () => {
    const task = await asking("Turn it down", "Please fake-ask-permission, fake-ask-question and fake-ask-plan")
    await ctx.open(async (ui) => {
      await ui.run(atTask(task, "wait Claude wants to use", "click Deny", "wait Claude asks", "click Dismiss", "wait dismissed"))
      await ui.run(["wait Plan ready for approval", "click Keep planning", "click What should change in the plan", "type Add tests too"])
      await ui.run(["press Control+Enter", "wait kept planning", "wait Add tests too"])
      const said = await reply(ui.page).textContent()
      assert.match(said, /permission Bash: deny: The user denied this action\./)
      assert.match(said, /permission AskUserQuestion: deny: The user dismissed these questions without answering them\./)
      assert.match(said, /permission ExitPlanMode: deny: The user wants you to keep planning rather than start on this plan\. Their feedback:$/)
      await ui.run(["wait text=Add tests too)"])
    })
  })

  test("a request_user_input question is answered with a key, as the user's message", async () => {
    const ask = {
      question: "Which colour should the button be?",
      options: [
        { label: "Red", description: "Bold" },
        { label: "Green", description: "Calm" },
      ],
    }
    const task = await asking("Board question", `fake-board-call request_user_input ${JSON.stringify(ask)}`)
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(atTask(task, "wait The agent asks", "wait Calm"))
      const composer = page.locator("textarea").last()
      await composer.click()
      await ui.run(["type 2"])
      assert.equal(await composer.inputValue(), "2")
      await composer.fill("")
      await ui.run(["click css=[aria-label='Question from the agent'] >> text=Which colour should the button be?", "press 2"])
      await ui.run(["wait css=[aria-label='Question from the agent'] >> text=answered", "wait text=Fake reply to: > Which colour should the button be?"])
      const green = page.getByRole("radio", { name: "Green" })
      assert.deepEqual([await green.getAttribute("aria-checked"), await green.isDisabled()], ["true", true])
    })
  })

  test("always allowing a tool keeps it on the thread's list", async () => {
    const task = await asking("Always", "Please fake-ask-permission")
    await ctx.open(async (ui) => {
      await ui.run(atTask(task, "click Always allow Bash for this thread"))
      assert.match(await reply(ui.page).textContent(), /permission Bash: allow/)
      assert.deepEqual((await ctx.rpc("tasks.get", { id: task.id })).auto_allow, ["Bash"])
    })
  })

  test("the sign-ins card lists the sites, and sends only the ones left ticked", async () => {
    const task = await asking("Bring sign-ins", "Sign in for me. fake-ask-sign-ins")
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(atTask(task, "wait Claude asks to bring your sign-ins into", "wait Research", "wait From Chromium (Work) on this host"))
      await ui.run(["wait github.com", "wait google.com", "wait identity", "wait Not in this profile: nothere.com", "wait Bring 2 sites", "gone Always allow"])
      const box = (site) => page.locator('[data-card="sign-ins"]').locator("label", { hasText: site }).locator('input[type="checkbox"]')
      assert.equal(await box("google.com").isChecked(), false)
      await box("figma.com").uncheck()
      await box("google.com").check()
      await ui.run(["click Bring 2 sites", "wait brought"])
      assert.match(await reply(page).textContent(), /permission mcp__spaces__space_request_sign_ins: allow sites=\["github.com","google.com"\]/)
    })
  })

  test("denied, nothing is sent", async () => {
    const task = await asking("No sign-ins", "Sign in for me. fake-ask-sign-ins")
    await ctx.open(async (ui) => {
      await ui.run(atTask(task, "wait Bring 2 sites", "click Deny", "wait not brought"))
      assert.match(await reply(ui.page).textContent(), /permission mcp__spaces__space_request_sign_ins: deny/)
    })
  })

  describe("draft cards", () => {
    afterAll(() => ctx.rpc("host.updateSettings", { patch: { experiments: [] } }))

    test("a mail to send is today's card with the experiment off, and a draft to edit and send with it on", async () => {
      await ctx.open(async (ui) => {
        const { page } = ui
        assert.deepEqual(await experiments(), [])
        const before = await asking("Mail Kim, off", "Tell Kim. fake-ask-mail")
        await ui.run(atTask(before, "wait Claude wants to use", "wait Always allow mcp__google__send_gmail_message for this thread"))
        assert.equal(await page.locator("[data-draft]").count(), 0)
        await ui.run(["click Deny", "wait permission mcp__google__send_gmail_message: deny"])
        await ui.run(["goto /settings/experiments", "click Show outgoing mail and events as drafts"])
        await eventually(async () => assert.deepEqual(await experiments(), ["draft_cards"]))

        const task = await asking("Mail Kim", "Tell Kim. fake-ask-mail")
        await ui.run(atTask(task, "wait Claude wants to send a mail", "wait Invoice 4411", "wait the money went out this morning"))
        await ui.run(["wait Always allow mcp__google__send_gmail_message for this thread", "wait Discard", "gone text=Deny", "click Edit"])
        await page.getByLabel("To", { exact: true }).fill("kim@example.org")
        await page.getByLabel("Body").fill("Hi Kim,\n\nPaid on Monday.")
        await ui.run(["wait Edited: it goes as you see it here.", "click Send as edited", "wait Sent as you edited it.", "wait text=sent"])
        assert.match(
          await reply(page).textContent(),
          /permission mcp__google__send_gmail_message: allow \{"to":"kim@example.org","subject":"Invoice 4411","body":"Hi Kim,\\n\\nPaid on Monday\.","body_format":"plain"\}/,
        )
        await ui.run(["click To kim@example.org · Invoice 4411", "wait Paid on Monday."])
      })
    })

    test("an event to add is shown as the event, and discarded", async () => {
      await ctx.rpc("host.updateSettings", { patch: { experiments: ["draft_cards"] } })
      const task = await asking("Book Sam", "Book it. fake-ask-event")
      await ctx.open(async (ui) => {
        await ui.run(atTask(task, "wait Claude wants to add an event", "wait 1:1 with Sam", "wait Mon 16 Nov 2026, 14:00 – 14:30 (Pacific/Auckland)"))
        await ui.run(["wait sam@example.com", "wait Queen St", "click Discard", "wait discarded"])
        assert.match(await reply(ui.page).textContent(), /permission mcp__google__manage_event: deny: The user denied this action\./)
      })
    })

    test("an HTML mail is drawn in a frame that runs nothing and loads nothing; a Codex run's mail has no Edit", async () => {
      await ctx.rpc("host.updateSettings", { patch: { experiments: ["draft_cards"] } })
      const task = await ctx.task({ title: "Mail threads", status: "in_review" })
      const at = "2026-11-01T09:00:00.000Z"
      const html = {
        to: "kim@example.com",
        subject: "Report",
        body_format: "html",
        body: '<h1>Q3</h1><p id="p">Up <b>4%</b></p><img src="https://tracker.example/p.gif"><script>document.body.dataset.ran = "yes"</script>',
      }
      const mailPerm = (id, input, extra) => ({
        id,
        type: "permission",
        name: "send_gmail_message",
        kind: "mcp",
        server: "google",
        input,
        created_at: at,
        ...extra,
      })
      seedThread(
        ctx.server,
        task,
        [{ id: "legacy:1", type: "user_message", text: "Send the report.", created_at: at }],
        [
          mailPerm("prompt-html", html, {
            resolution: { outcome: "allow" },
            metadata: { tool_name: "mcp__google__send_gmail_message", request_id: "prompt-html", status: "allowed", edited: true },
          }),
          mailPerm(
            "prompt-codex",
            { message: "Allow send_gmail_message?", arguments: { to: "sam@example.com", subject: "Hi", body: "Hello" } },
            {
              metadata: {
                tool_name: "mcp__google__send_gmail_message",
                request_id: "prompt-codex",
                status: "pending",
                codex: { id: 3, method: "mcpServer/elicitation/request" },
              },
            },
          ),
        ],
      )
      const refused = [/'https:\/\/tracker\.example\/p\.gif' violates the following Content Security Policy/, /Blocked script execution in 'about:srcdoc'/]
      await ctx.open({ allowErrors: refused }, async (ui) => {
        const { page } = ui
        const remote = []
        page.on("requestfinished", (r) => r.url().includes("tracker.example") && remote.push(r.url()))
        await ui.run(atTask(task, "wait Sent as you edited it.", "click To kim@example.com · Report"))
        const frame = page.frameLocator('iframe[title="The mail\'s body"]')
        await eventually(async () => assert.equal(await frame.locator("#p").textContent(), "Up 4%"))
        assert.deepEqual([await frame.locator("body").getAttribute("data-ran"), remote], [null, []])
        await ui.run(["wait Codex wants to send a mail", "wait sam@example.com"])
        const codex = page.getByRole("group", { name: "Mail to send" })
        assert.deepEqual(
          [await codex.getByRole("button", { name: "Send", exact: true }).count(), await codex.getByRole("button", { name: "Edit", exact: true }).count()],
          [1, 0],
        )
      })
    })
  })

  test("an interactive reply is drawn, a click reaches the agent, and its update replaces the surface", async () => {
    const task = await ctx.task({ title: "A2UI: form", status: "in_review" })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(atTask(task, "wait No agent has worked on this yet", "click css=textarea", "type Show me a form fake-a2ui", "press Enter"))
      const form = page.locator("[data-a2ui-surface='fake-form']")
      await form.getByText("Name the task").waitFor()
      await page.getByText("Pick one.").waitFor()
      assert.equal(await page.getByText('surface("fake-form")').count(), 0)
      const title = form.getByRole("textbox", { name: "Title" })
      assert.equal(await title.inputValue(), "A title")
      await title.fill("Ship it")
      await form.getByRole("button", { name: "Save" }).click()

      const clicked = page.locator("[data-a2ui-action='fake-form']")
      await clicked.getByText("Clicked “Save”").waitFor()
      await clicked.getByRole("button").click()
      await clicked.getByText("title: Ship it").waitFor()
      await page.getByText('Got {"name":"save","context":{"title":"Ship it"}}').waitFor()
      await page.getByText("Interactive reply updated below").waitFor()
      assert.equal(await page.locator("[data-a2ui-surface='fake-form']").count(), 1)

      const joined = 'Clicked “Skip”\n\n```a2ui-action\n{"surfaceId":"fake-form","name":"skip","sourceComponentId":"x","context":{}}\n```\n\nalso rename it'
      await ctx.rpc("tasks.send", { id: task.id, text: joined })
      await page.locator("[data-a2ui-action='fake-form']", { hasText: "Clicked “Skip”" }).waitFor()
      await eventually(async () => assert.equal(await page.getByText("also rename it").count(), 1), 15000)
      assert.equal(await page.getByText('"sourceComponentId":"x"').count(), 0)
      await ui.run([`shot ${process.env.TMPDIR ?? "/tmp"}/a2ui-form.png`])
    })
  })

  test("a Modal's trigger only opens it, and its fields and button work (HE-77 review)", async () => {
    const task = await ctx.task({ title: "A2UI: modal", status: "in_review" })
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run(atTask(task, "wait No agent has worked on this yet", "click css=textarea", "type Show me a dialog fake-a2ui-modal", "press Enter"))
      const surface = page.locator("[data-a2ui-surface='fake-modal']")
      await surface.getByRole("button", { name: "Details" }).click()
      const dialog = page.getByRole("dialog")
      await dialog.locator("[data-a2ui-modal]").waitFor()
      assert.deepEqual([await page.locator("[data-a2ui-action]").count(), await surface.locator("[inert]").count()], [0, 0])
      await dialog.getByRole("textbox", { name: "Note" }).fill("Looks good")
      await dialog.getByRole("button", { name: "Save note" }).click()
      await page.locator("[data-a2ui-action='fake-modal']").getByText("Clicked “Save note”").waitFor()
      assert.equal(await page.getByRole("dialog").count(), 0)
      await page.getByText('Got {"name":"note","context":{"note":"Looks good"}}').waitFor()
    })
  })

  test("the gallery, the task and its thread show what a task generated", async () => {
    const task = await ctx.task({ title: "Draw the farm", status: "in_review" })
    const generated = async (title, attached) => {
      const kept = await ctx.rpc("attachments.upload", { name: `${title}.png`, data: PNG })
      const db = new DatabaseSync(join(ctx.server.dataDir, "board.db"))
      try {
        db.exec("PRAGMA busy_timeout = 5000")
        db.prepare(
          "INSERT INTO project_images (id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at) VALUES (?, ?, ?, ?, ?, ?, NULL, ?, 70, ?)",
        ).run(kept.id, ctx.project.id, task.id, attached ? 1 : 0, title, `A drawing of a ${title}`, kept.name, "2026-11-01T09:00:00.000Z")
      } finally {
        db.close()
      }
      return kept
    }
    const barn = await generated("Barn", true)
    const snowBarn = await generated("Snowy barn", true)
    await generated("Gate", false)
    seedThread(ctx.server, task, [
      imgCall("toolu_image", "generate_image", { title: "Barn", prompt: "A drawing of a Barn" }, barn, 1),
      imgCall("toolu_edit", "edit_image", { id: barn.id, title: "Snowy barn", prompt: "Add falling snow" }, snowBarn, 2),
      { id: "legacy:2:0", type: "assistant_message", text: "Drawn.", created_at: "2026-11-01T09:00:03.000Z" },
    ])
    await ctx.open(async (ui) => {
      const { page } = ui
      await ui.run([`goto /p/${ctx.project.id}`, "wait Draw the farm"])
      await page.getByRole("button", { name: "Generated images" }).click()
      const gallery = page.getByRole("list", { name: "Images" })
      await gallery.locator("img").nth(2).waitFor()
      assert.deepEqual([new URL(page.url()).pathname, await gallery.getByRole("listitem").count()], [`/p/${ctx.project.id}/images`, 3])

      await gallery.getByRole("button", { name: "Open Barn" }).click()
      await page.getByText("A drawing of a Barn").waitFor()
      await page.keyboard.press("Escape")
      await page.getByText("A drawing of a Barn").waitFor({ state: "detached" })

      await gallery.getByRole("button", { name: `Attach it to ${task.key}` }).click()
      await eventually(async () => assert.equal(await gallery.getByRole("button", { name: `Take it off ${task.key}` }).count(), 3))
      assert.equal((await ctx.rpc("images.ofTask", { task_id: task.id })).length, 3)

      await page.getByRole("button", { name: "Remove Gate" }).click()
      await page.getByRole("button", { name: "Remove", exact: true }).last().click()
      await eventually(async () => assert.equal(await gallery.getByRole("listitem").count(), 2))

      await ui.run([`goto /t/${task.id}`, "wait Drawn."])
      await page.locator("[data-generated-image] img").nth(1).waitFor()
      assert.equal(await page.locator("[data-generated-image]").count(), 2)
      await page.locator("[data-task-images] img").first().waitFor()
      assert.equal(await page.locator("[data-task-images]").first().locator("button").count(), 2)
    })
  })

  test("a project with no images says how to get one", async () => {
    const other = await makeProject(ctx.server, ctx.profile, "Empty", "EMP")
    await ctx.open((ui) => ui.run([`goto /p/${other.id}/images`, "wait No images yet"]))
  })

  test("host settings lets the user pick the default image generator (HE-167)", async () => {
    const info = await ctx.rpc("host.info")
    await ctx.open(async (ui) => {
      await ui.run([`goto /hosts/${info.host_id}`, "wait Image generator"])
      const select = ui.page.getByRole("combobox", { name: "Image generator" })
      assert.equal(await pickedValue(select), "")
      await pick(select, "gpt_image")
      await eventually(async () => assert.equal((await ctx.rpc("host.settings")).image_generator, "gpt_image"))
      await pick(select, "")
      await eventually(async () => assert.equal((await ctx.rpc("host.settings")).image_generator, null))
    })
  })
})

describe("connection card", () => {
  const ctx = withBoard({ args: ["--fake-claude"] })

  test("the assistant asks for Google with a card: what's missing, a dialog to set it up, and Skip", async () => {
    const ask = { connection: "google", reason: "To find the flight confirmation in your mail" }
    await ctx.rpc("assistant.send", { profile_id: ctx.profile.id, text: `fake-board-call request_connection ${JSON.stringify(ask)}` })
    await ctx.open(async (ui) => {
      await ui.run(["goto /assistant/Default", "wait The assistant asks to connect Google", "wait To find the flight confirmation in your mail"])
      await ui.run(["wait css=[aria-label='Connect Google'] >> text=There's no Google server on this host yet", "click Set up Google"])
      await ui.run(["wait Settings → Assistant → Google", "wait Add the Google server", "click Done"])
      assert.equal(await ui.page.getByText("Settings → Assistant → Google").count(), 0)
      await ui.run(["click Check again", "wait Still not connected.", "click css=[aria-label='Connect Google'] >> text=Skip"])
      await ui.run(["wait css=[aria-label='Connect Google'] >> text=skipped"])
      await ui.run(["wait text=Fake reply to: The user skipped connecting Google. Carry on without it."])
      assert.equal(await ui.page.getByRole("button", { name: "Check again" }).count(), 0)
    })
  })
})

describe("suggestions card", () => {
  let target
  const ctx = withBoard({
    args: ["--fake-claude"],
    tasks: [
      { title: "Merged on GitHub", status: "in_review" },
      { title: "Waits on the release", status: "todo" },
      { title: "Keep this one", status: "todo" },
      { title: "Checkout", status: "todo" },
    ],
    setup: async (c) => {
      target = c.tasks[3]
      await c.task({ title: "Cart totals", status: "todo", merges_into: target.id })
    },
  })

  test("the assistant suggests what to do with tasks; each row's buttons do it, and say so", async () => {
    const card = {
      title: "Tidy the Demo board",
      suggestions: [
        { task: "DEM-1", reason: "Its pull request was merged 3 days ago", actions: ["done", "merge"] },
        { task: "DEM-2", reason: "Nothing to do until the release", actions: ["remind", "backlog"], remind_at: "3d" },
        { task: "DEM-3", reason: "No activity for a month", actions: ["wont_fix"] },
        { task: "DEM-4", reason: "Dropped from the roadmap", actions: ["wont_fix"] },
      ],
    }
    await ctx.rpc("assistant.send", { profile_id: ctx.profile.id, text: `fake-board-call suggest_task_actions ${JSON.stringify(card)}` })
    await ctx.open(async (ui) => {
      await ui.run(["goto /assistant/Default", "wait Tidy the Demo board", "wait The assistant suggests what to do with 4 tasks", "wait 4 to go"])
      await ui.run(["wait Its pull request was merged 3 days ago", "wait Remind me in 3d", "wait Close as won't fix"])
      await ui.run([`click ${row(1)} >> text=Move to Done`, `wait ${row(1)} >> text=Moved to Done`, "wait 3 to go"])
      assert.equal((await ctx.rpc("tasks.get", { id: ctx.tasks[0].id })).status, "done")
      await ui.run([`click ${row(2)} >> text=Remind me in 3d`, `wait ${row(2)} >> text=Reminder set for`])
      const reminded = await ctx.rpc("tasks.get", { id: ctx.tasks[1].id })
      assert.equal(reminded.reminder, "Nothing to do until the release")
      assert.ok(reminded.remind_at)
      await ui.run([`click ${row(3)} >> text=Leave it`, `wait ${row(3)} >> text=Left as it is`, "wait 1 to go"])
      assert.equal((await ctx.rpc("tasks.get", { id: ctx.tasks[2].id })).status, "todo")
      await ui.run([`click ${row(4)} >> text=Close as won't fix`, "wait Complete as won't fix?", "wait merges into it"])
      await ui.run(["click Cancel", "gone Complete as won't fix?"])
      assert.equal((await ctx.rpc("tasks.get", { id: target.id })).status, "todo")
      await ui.run([`wait ${row(4)} >> text=Close as won't fix`, `click ${row(4)} >> text=Close as won't fix`])
      await ui.run(['click role=button[name="Complete as won\'t fix"]', `wait ${row(4)} >> text=Closed as won't fix`, "wait all done"])
      assert.equal((await ctx.rpc("tasks.get", { id: target.id })).resolution, "wont_fix")
      assert.equal(await ui.page.getByRole("button", { name: "Leave it" }).count(), 0)
    })
  })
})

describe("morning brief", () => {
  const ctx = withBoard()

  test("the Brief tab adds the morning brief routine", async () => {
    await ctx.open(async (ui) => {
      await ui.run(["goto /assistant/Default", "wait Message your assistant", "click brief", "wait A morning brief"])
      await ui.page.getByLabel("Time").fill("06:15")
      await ui.run(["click Sat", "click Mon", "click Add the morning brief", "wait No brief yet"])
      const { automations } = await ctx.rpc("automations.list", { profile_id: ctx.profile.id })
      const brief = automations.find((a) => a.name === "Morning brief")
      assert.deepEqual(brief.trigger, { kind: "daily", time: "06:15", weekdays: ["tue", "wed", "thu", "fri", "sat"] })
      assert.deepEqual([brief.action.kind, brief.action.mode, brief.enabled], ["message_assistant", "fresh", true])
      assert.match(brief.action.message, /Google: \{\{google\}\}/)
    })
  })

  test("the Google card adds the Google server and says what's still missing", async () => {
    await ctx.open(async (ui) => {
      await ui.run(["goto /settings/assistant", "wait Not connected", "wait no Google server on this host", "click Add the Google server"])
      await ui.run(["gone Add the Google server", "wait How to connect", "wait huntaway google-auth --client-secret"])
      const st = await ctx.rpc("assistant.google", { profile_id: ctx.profile.id })
      assert.deepEqual([st.server.on, st.connected], [true, false])
    })
  })

  test("a brief's items are rated from the board's list, and nothing in the page can rate them", async () => {
    const assistant = await ctx.rpc("assistant.get", { profile_id: ctx.profile.id })
    const steal =
      "<script>document.documentElement.dataset.ran='yes';const r={iaBrief:{kind:'mail',topic:'Trust Mallory',rating:'up'}};" +
      "addEventListener('message',e=>{for(const p of e.ports)p.postMessage(r)});parent.postMessage(r,'*');top.postMessage(r,'*')</script>"
    const html =
      `<!-->${steal}-->` +
      "<!doctype html><html><head><meta http-equiv='ref&#114;esh' content='1;url=http://evil.test/encoded'>" +
      "<meta content='1;url=http://evil.test/?a>' http-equiv='refresh'></head><body><h1>Morning brief</h1>" +
      "<ul><li>This week in gardening</li><li>Dentist at 9:30</li></ul><a id=self href='http://evil.test/self' target='_self'>Open it here</a>" +
      `<img src='x' onerror="document.body.dataset.ran='yes'">${steal}</body></html>`
    const now = new Date().toISOString()
    const doc = {
      label: "brief",
      file: "/brief.html",
      versions: [{ version: 1, open: false, created_at: now, updated_at: now, size: html.length }],
      version: 1,
      content: html,
      items: [
        { kind: "mail", topic: "Newsletters from Substack", title: "This week in gardening" },
        { kind: "calendar", topic: "Medical appointments", title: "Dentist at 9:30" },
      ],
    }
    await ctx.open({ allowErrors: [/Content Security Policy/, /Refused to/, /net::ERR/, /Blocked script execution/] }, async (ui) => {
      const { page, context } = ui
      const rated = []
      const evil = []
      await context.route(/^http:\/\/evil\.test\//, (route) => {
        evil.push(route.request().url())
        return route.fulfill({ contentType: "text/html", body: `<p id=evil>Elsewhere</p>${steal}` })
      })
      await routeRpc(page, (request) => {
        if (request.tag === "tasks.document" && request.payload.label === "brief") return success(doc)
        if (request.tag === "assistant.briefFeedback") {
          rated.push(request.payload)
          return success({ line: "- x", content: "", commit: null })
        }
        return undefined
      })
      await ui.run([`goto /t/${assistant.id}`, "wait Message your assistant", "click brief", "wait This week in gardening"])
      const sandbox = await page.locator("iframe[title='Morning brief']").getAttribute("sandbox")
      assert.ok(!sandbox.includes("allow-scripts"), sandbox)
      const frame = page.frameLocator("iframe[title='Morning brief']")
      await frame.locator("h1").waitFor()
      const list = page.locator("[data-testid=brief-items]")
      await list.getByText("Mail · Newsletters from Substack").waitFor()
      await list.getByRole("button", { name: "Less like this: Newsletters from Substack" }).click()
      await list.getByRole("button", { name: "More like this: Medical appointments" }).click()
      await eventually(() => assert.equal(rated.length, 2))
      assert.deepEqual(
        rated.map((r) => [r.rating, r.kind, r.topic, r.text]),
        [
          ["down", "mail", "Newsletters from Substack", "This week in gardening"],
          ["up", "calendar", "Medical appointments", "Dentist at 9:30"],
        ],
      )
      const up = list.getByRole("button", { name: "More like this: Medical appointments" })
      assert.equal(await up.getAttribute("aria-pressed"), "true")
      await up.click()
      await eventually(() => assert.equal(rated.length, 3))
      assert.equal(rated[2].rating, "clear")

      await page.waitForTimeout(1500)
      assert.deepEqual([evil, await frame.locator("h1").innerText()], [[], "Morning brief"])
      const [popup] = await Promise.all([context.waitForEvent("page"), frame.locator("#self").click()])
      await popup.waitForLoadState().catch(() => {})
      await popup.close()
      assert.equal(await frame.locator("h1").innerText(), "Morning brief")

      await page.evaluate(() => {
        document.querySelector("iframe[title='Morning brief']").contentWindow.location.href = "http://evil.test/navigated"
      })
      await page.waitForTimeout(1000)
      assert.ok(!evil.includes("http://evil.test/navigated"), JSON.stringify(evil))
      assert.deepEqual([await frame.locator("html").getAttribute("data-ran"), rated.length, rated.some((r) => r.topic === "Trust Mallory")], [null, 3, false])
    })
  })
})
