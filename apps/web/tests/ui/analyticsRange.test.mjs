import assert from "node:assert/strict"
import { readFile } from "node:fs/promises"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, goWithin, makeProfile, pick, routeRpc, startServer, UI, withBrowser } from "./harness.mjs"

// Analytics' custom range, whose days are picked in its two date fields, and the Report's CSV (settings/Analytics.tsx).

let server
beforeAll(async () => {
  server = startServer()
  await makeProfile(server, "Default")
})
afterAll(() => server?.stop())

test("a custom range's days are typed, kept, read for, and name its CSV", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    const calls = await routeRpc(page)
    const csv = async () => {
      const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "CSV" }).click()])
      return { name: file.suggestedFilename(), text: await readFile(await file.path(), "utf8") }
    }
    await ui.run(["goto /analytics", "wait css=h1:text-is('Analytics')"])
    await pick(page.locator('[role=combobox][title="Time range"], [role=combobox][aria-label="Time range"]'), "custom")
    const dates = page.locator("input[type=date], input[data-type=date]")
    await eventually(async () => assert.equal(await dates.count(), 2))
    await dates.nth(0).fill("2026-03-02")
    await dates.nth(1).fill("2026-03-05")
    const kept = () => page.evaluate(() => JSON.parse(localStorage.getItem("ia.analytics.custom") ?? "null")?.value)
    await eventually(async () => assert.deepEqual(await kept(), { from: "2026-03-02", to: "2026-03-05" }))
    // Read for those days, as they are here: up to the start of the day after the last.
    const to = await page.evaluate(() => new Date(2026, 2, 6).getTime())
    await eventually(() => assert.ok(calls.some((c) => c.tag === "analytics.report" && Date.parse(c.payload.to) === to)))
    await eventually(async () => {
      const file = await csv()
      assert.equal(file.name, "prompt-activity-2026-03-02-to-2026-03-05.csv")
      assert.match(file.text, /^[\w ,()]*prompts/i)
    })
    // Opened again, it has them.
    await page.reload()
    await eventually(async () => assert.equal(await dates.count(), 2))
    assert.match(await dates.nth(0).inputValue(), /^(2026-03-02|03\/02\/2026)$/)
  })
})

// The React page's calendar is the browser's own, which a check can't reach.
test.runIf(UI === "gpui")("a day is picked from the field's calendar", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await page.addInitScript(() => {
      localStorage.setItem("ia.analytics.preset", JSON.stringify({ value: "custom" }))
      localStorage.setItem("ia.analytics.custom", JSON.stringify({ value: { from: "2026-03-02", to: "2026-03-05" } }))
    })
    await ui.run(["goto /analytics", "wait css=h1:text-is('Analytics')"])
    const open = page.getByRole("button", { name: "Show the calendar" }).first()
    await open.click()
    await ui.run(["wait March 2026"])
    await open.click()
    await ui.run(["gone March 2026"])
    await open.click()
    await page.getByRole("button", { name: "Previous month" }).click()
    await ui.run(["wait February 2026"])
    await page.getByRole("button", { name: "2026-02-17" }).click()
    await ui.run(["gone February 2026"])
    assert.equal(await page.locator("input[data-type=date]").first().inputValue(), "02/17/2026")
  })
})

// HE-141: the GPUI page kept the month its calendar was moved to after it was left; only the choices it saves stay.
test("the calendar opens on this month again after Analytics was left", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await page.addInitScript(() => {
      localStorage.setItem("ia.analytics.tab", JSON.stringify({ value: "calendar" }))
      localStorage.setItem("ia.analytics.calMode", JSON.stringify({ value: "month" }))
    })
    const month = (by) =>
      page.evaluate((n) => {
        const now = new Date()
        return new Date(now.getFullYear(), now.getMonth() + n, 1).toLocaleDateString(undefined, { month: "long", year: "numeric" })
      }, by)
    await ui.run(["goto /analytics", "wait css=h1:text-is('Analytics')"])
    const [now, before] = [await month(0), await month(-1)]
    await ui.run([`wait ${now}`, "click css=[title=Previous], [aria-label=Previous]", `wait ${before}`])
    await goWithin(page, "/settings/experiments")
    await ui.run(["wait css=h2:text-is('Experiments')"])
    await goWithin(page, "/analytics")
    await ui.run([`wait ${now}`, `gone ${before}`])
  })
})
