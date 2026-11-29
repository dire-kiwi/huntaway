// The next-run times the TypeScript host gives (apps/server/src/automations/schedule.ts, on effect's Cron), for
// rust/flow's cron to be checked against: src/automations/fixtures/next-runs.json. Run from the repository's top:
//
//   node rust/flow/scripts/cron-fixture.mjs
//
// For each zone, trigger and start, the next 12 runs in a row (epoch milliseconds; null once there's none).

import { writeFileSync } from "node:fs"
// effect as apps/server resolves it (the same module schedule.ts uses).
const { DateTime } = await import("../../../apps/server/node_modules/effect/dist/index.js")

const { nextAfter, parseTime } = await import("../../../apps/server/src/automations/schedule.ts")

const zones = ["Pacific/Auckland", "America/New_York", "Europe/London", "Australia/Lord_Howe", "Asia/Kolkata", "UTC"]
const crons = [
  "* * * * *",
  "*/7 * * * *",
  "0 * * * *",
  "30 2 * * *",
  "0 1-3 * * *",
  "15,45 */2 * * *",
  "0 8 * * mon-fri",
  "0 9 13 * fri",
  "0 9 */2 * mon",
  "0 9 * * */2",
  "0 0 29 2 *",
  "0 12 1 jan,jul *",
  "5 4 * * sun",
  "0 0 31 * *",
  "@weekly",
  "@monthly",
  "59 23 * * 7",
  "0 2 * 3,4,10,11 0",
]
const dailies = [
  { time: "02:30", weekdays: [] },
  { time: "01:30", weekdays: ["sun"] },
  { time: "09:00, 17:45", weekdays: ["mon", "wed", "fri"] },
  { time: "00:00", weekdays: [] },
]
// Around the 2026/2027 changes of the zones above, and an ordinary day.
const starts = [
  "2026-03-07T10:00:00Z",
  "2026-03-28T22:00:00Z",
  "2026-04-04T10:00:00Z",
  "2026-09-26T10:00:00Z",
  "2026-10-03T10:00:00Z",
  "2026-10-24T22:00:00Z",
  "2026-10-31T22:00:00Z",
  "2026-06-15T12:34:56.789Z",
]

const out = []
for (const name of zones) {
  const zone = DateTime.zoneMakeNamedUnsafe(name)
  const triggers = [...crons.map((expr) => ({ kind: "cron", expr })), ...dailies.map((d) => ({ kind: "daily", ...d }))]
  for (const trigger of triggers) {
    for (const start of starts) {
      const runs = []
      let t = parseTime(start)
      for (let i = 0; i < 12 && t !== null; i++) {
        t = nextAfter(trigger, t, zone)
        runs.push(t)
      }
      out.push({ zone: name, trigger, start, runs })
    }
  }
}
writeFileSync(new URL("../src/automations/fixtures/next-runs.json", import.meta.url), `${JSON.stringify(out)}\n`)
console.log(`${out.length} cases`)
