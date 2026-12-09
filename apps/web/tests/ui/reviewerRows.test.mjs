import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, pick, pickedValue, seedBoard, startServer, withBrowser } from "./harness.mjs"

// HE-141: each row of a project's or a profile's reviewers and summarizers edits its own reviewer, whichever rows have
// gone and come. On the GPUI page a row's fields went on editing the place it had when they were made, and typing a
// specific model stopped the board.

let server, profile, project
beforeAll(async () => {
  server = startServer()
  ;({ profile, project } = await seedBoard(server))
})
afterAll(() => server?.stop())

const none = { claude_config_id: null, model: null, effort: null }
const lists = {
  reviewers: [
    { ...none, prompt: "look A" },
    { ...none, prompt: "look B" },
    { ...none, prompt: "look C" },
  ],
  summarizers: [
    { ...none, name: "AAA", skills: ["aaa"], prompt: "sum AAA" },
    { ...none, name: "BBB", skills: ["bbb"], prompt: "sum BBB" },
    { ...none, name: "CCC", skills: ["ccc"], prompt: "sum CCC" },
  ],
}

const values = (fields) => fields.evaluateAll((els) => els.map((e) => e.value))
const shows = (fields, want) => eventually(async () => assert.deepEqual(await values(fields), want))

/** Where the two lists are edited: how each is opened, saved and read back. */
const forms = {
  "a project's settings": {
    write: () => server.rpc("projects.update", { id: project.id, patch: lists }),
    open: () => [`goto /p/${project.id}/settings/review`, "wait Add summarizer"],
    save: async (page) => page.getByRole("button", { name: "Save changes" }).click(),
    read: () => server.rpc("projects.get", { id: project.id }),
  },
  "a profile's form": {
    write: () => server.rpc("profiles.update", { id: profile.id, patch: lists }),
    open: () => ["goto /settings/profiles", "wait css=h2:text-is('Profiles')", "click Edit", "wait css=[role=dialog] >> text=Add summarizer"],
    save: async (page) => page.locator("[role=dialog]").getByRole("button", { name: "Save", exact: true }).click(),
    read: async () => (await server.rpc("profiles.list")).find((p) => p.id === profile.id),
  },
}

for (const [where, form] of Object.entries(forms)) {
  test(`in ${where}, a row edits its own reviewer after the one above it is removed`, async () => {
    await form.write()
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await ui.run(form.open())
      const options = page.getByRole("button", { name: "Instructions and skills" })
      const prompts = page.getByRole("textbox", { name: "What it looks for" })
      const skills = page.getByLabel("Skills it uses", { exact: true })
      const names = page.locator('input[placeholder="Name"]')
      const summarySkills = page.locator('input[placeholder^="Skills to use"]')
      const summaryPrompts = page.locator('textarea[placeholder^="How to write the summary"]')
      const remove = page.locator('button[title="Remove this reviewer"]')
      await options.first().waitFor()
      for (let i = 0; i < 3; i++) await options.nth(i).click()
      await shows(prompts, ["look A", "look B", "look C"])
      await shows(names, ["AAA", "BBB", "CCC"])

      // The first reviewer goes, then the first summarizer (the summarizers' buttons come after the reviewers').
      await remove.nth(0).click()
      await shows(prompts, ["look B", "look C"])
      await remove.nth(2).click()
      await shows(names, ["BBB", "CCC"])

      await prompts.nth(0).fill("look B edited")
      await skills.nth(0).fill("audit")
      // The last one's place was past the end of the list.
      await prompts.nth(1).fill("look C edited")
      await names.nth(0).fill("BBB-edited")
      await summarySkills.nth(0).fill("bbb, tldr")
      await summaryPrompts.nth(1).fill("sum CCC edited")
      await shows(prompts, ["look B edited", "look C edited"])
      await shows(names, ["BBB-edited", "CCC"])
      await shows(summaryPrompts, ["sum BBB", "sum CCC edited"])
      await form.save(page)
      await eventually(async () => {
        const { reviewers, summarizers } = await form.read()
        assert.deepEqual(reviewers, [
          { ...none, prompt: "look B edited", skills: ["audit"] },
          { ...none, prompt: "look C edited" },
        ])
        assert.deepEqual(summarizers, [
          { ...none, name: "BBB-edited", skills: ["bbb", "tldr"], prompt: "sum BBB" },
          { ...none, name: "CCC", skills: ["ccc"], prompt: "sum CCC edited" },
        ])
      })
    })
  })

  test(`in ${where}, a reviewer and a summarizer are given a specific model`, async () => {
    await form.write()
    await withBrowser(server, {}, async (ui) => {
      const { page } = ui
      await ui.run(form.open())
      const pickers = page.locator('[role=combobox][title="Model"]')
      const typed = page.getByRole("textbox", { name: "Model", exact: true })
      // The lists' pickers only: the profile's own default model is a field.
      await eventually(async () => assert.equal(await pickers.count(), 6))
      const give = async (row, model) => {
        await pick(pickers.nth(row), "__custom")
        const field = page.locator('input[aria-label="Model"]:focus')
        await field.waitFor()
        await page.keyboard.type(model)
        assert.equal(await field.inputValue(), model)
        // Left, it's a picker again, with the model picked.
        await page.keyboard.press("Tab")
        await eventually(async () => assert.equal(await typed.count(), 0))
        assert.equal(await pickedValue(pickers.nth(row)), model)
      }
      await give(1, "claude-two")
      await give(5, "claude-six")
      await page.locator('button[title="Remove this reviewer"]').first().click()
      await eventually(async () => assert.equal(await pickers.count(), 5))
      // Typed again in the same row, now in another place.
      await pick(pickers.nth(0), "opus")
      await give(1, "claude-three")
      await form.save(page)
      await eventually(async () => {
        const { reviewers, summarizers } = await form.read()
        assert.deepEqual(
          reviewers.map((r) => [r.prompt, r.model]),
          [
            ["look B", "opus"],
            ["look C", "claude-three"],
          ],
        )
        assert.deepEqual(
          summarizers.map((s) => s.model),
          [null, null, "claude-six"],
        )
      })
    })
  })
}
