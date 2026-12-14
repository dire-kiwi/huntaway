import { assert, describe, it } from "@effect/vitest"
import { DateTime } from "effect"
import type { ActiveHours, Trigger, Weekday } from "@huntaway/contracts"
import { activeContains, formatLocal, HOUR, nextAfter, nextRun, parseAt } from "./schedule.ts"
import { NZ, nz, utc } from "./tests/board.ts"

const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)
const daily = (time: string, weekdays: ReadonlyArray<Weekday>): Trigger => ({ kind: "daily", time, weekdays })
const cron = (expr: string): Trigger => ({ kind: "cron", expr })
const next = (t: Trigger, after: number) => nextAfter(t, after, NZ) ?? assert.fail(`${t.kind} never runs`)
const c = (e: string, after: number) => next(cron(e), after)
const hours = (start: string, end: string, weekdays: ReadonlyArray<Weekday>): ActiveHours => ({ start, end, weekdays })

describe("schedules", () => {
  it("times of day follow weekdays and daylight saving", () => {
    const weekdays = daily("09:00", ["mon", "tue", "wed", "thu", "fri"])
    const early = daily("02:30", [])
    const twice = daily("11:00, 16:30", ["mon", "tue", "wed", "thu", "fri"])
    for (const [t, after, want] of [
      [weekdays, "2026-09-25 08:59", "2026-09-25 09:00"],
      [weekdays, "2026-09-25 09:00", "2026-09-28 09:00"],
      [early, "2026-09-26 03:00", "2026-09-27 03:00"],
      [early, "2026-09-27 03:00", "2026-09-28 02:30"],
      [daily("10:00", ["sun"]), "2026-09-27 10:00", "2026-10-04 10:00"],
      [twice, "2026-09-25 08:00", "2026-09-25 11:00"],
      [twice, "2026-09-25 11:00", "2026-09-25 16:30"],
      [twice, "2026-09-25 16:30", "2026-09-28 11:00"],
    ] as const)
      is(next(t, nz(after)), nz(want))
    const first = next(early, nz("2027-04-04 01:00"))
    const second = first + HOUR
    is(nz("2026-09-28 09:00") - nz("2026-09-25 09:00"), (3 * 24 - 1) * HOUR)
    is(nz("2026-09-27 03:00"), utc("2026-09-26T14:00:00Z"))
    is(first, utc("2027-04-03T13:30:00Z"))
    is(formatLocal(NZ, second).slice(11), "02:30")
    is(next(early, first), utc("2027-04-04T14:30:00Z"))
    assert.isTrue(next(early, first) > second)
  })

  it("cron expressions follow their fields and daylight saving", () => {
    for (const [e, after, want] of [
      ["0 8 * * mon-fri", "2026-09-25 08:00", "2026-09-28 08:00"],
      ["*/15 9-17 * * *", "2026-09-25 17:50", "2026-09-26 09:00"],
      ["*/15 9-17 * * *", "2026-09-25 10:01", "2026-09-25 10:15"],
      ["30 7 1 * *", "2026-09-25 00:00", "2026-10-01 07:30"],
      ["0 12 * jan,jul *", "2026-09-25 00:00", "2027-01-01 12:00"],
      ["0 9 13 * fri", "2026-09-25 10:00", "2026-10-02 09:00"],
      ["0 9 1 * fri", "2026-09-26 10:00", "2026-10-01 09:00"],
      ["@daily", "2026-09-25 13:00", "2026-09-26 00:00"],
      ["@HOURLY", "2026-09-25 13:10", "2026-09-25 14:00"],
      ["30 2 * * *", "2026-09-26 03:00", "2026-09-27 03:00"],
      ["30 2 * * *", "2026-09-27 03:00", "2026-09-28 02:30"],
      ["0 0 29 2 *", "2026-09-25 00:00", "2028-02-29 00:00"],
    ] as const)
      is(c(e, nz(after)), nz(want), e)
    is(c("0 10 * * 7", nz("2026-09-25 00:00")), c("0 10 * * sun", nz("2026-09-25 00:00")))
    const first = c("30 2 * * *", nz("2027-04-04 01:00"))
    is(first, utc("2027-04-03T13:30:00Z"))
    is(c("30 2 * * *", first), utc("2027-04-04T14:30:00Z"))
    assert.isNull(nextAfter(cron("0 0 30 2 *"), nz("2026-09-25 00:00"), NZ))
  })

  it("a day field that starts with a star keeps its steps and must match too", () => {
    for (const [e, after, want] of [
      ["0 9 */2 * *", "2026-09-25 10:00", "2026-09-27 09:00"],
      ["0 9 */2 * *", "2026-09-29 10:00", "2026-10-01 09:00"],
      ["0 9 * * */2", "2026-09-27 10:00", "2026-09-29 09:00"],
      ["0 9 */2 * mon", "2026-09-25 10:00", "2026-10-05 09:00"],
      ["0 9 1 * */2", "2026-09-25 10:00", "2026-10-01 09:00"],
      ["0 9 1 * wed", "2026-09-25 10:00", "2026-09-30 09:00"],
      ["0 9 */31 * wed", "2026-09-25 10:00", "2027-09-01 09:00"],
    ] as const)
      is(c(e, nz(after)), nz(want), e)
  })

  it("active hours hold back a schedule until they start", () => {
    const [night, fridayNight, day] = [
      hours("22:00", "06:00", []),
      hours("22:00", "02:00", ["fri"]),
      hours("08:00", "18:00", ["mon", "tue", "wed", "thu", "fri"]),
    ]
    for (const [h, t, want] of [
      [night, "2026-09-25 23:30", true],
      [night, "2026-09-26 05:59", true],
      [night, "2026-09-26 06:00", false],
      [night, "2026-09-25 12:00", false],
      [fridayNight, "2026-09-26 01:00", true],
      [fridayNight, "2026-09-27 01:00", false],
    ] as const)
      is(activeContains(h, nz(t), NZ), want)
    const every: Trigger = { kind: "interval", every_minutes: 30 }
    const at: Trigger = { kind: "at", at: DateTime.formatIso(DateTime.makeUnsafe(nz("2026-09-26 03:00"))) }
    for (const [tr, after, want] of [
      [every, "2026-09-25 17:45", "2026-09-28 08:00"],
      [every, "2026-09-25 10:00", "2026-09-25 10:30"],
      [cron("15 * * * *"), "2026-09-25 17:20", "2026-09-28 08:15"],
      [at, "2026-09-25 17:20", "2026-09-26 03:00"],
    ] as const)
      is(nextRun(tr, day, nz(after), NZ), nz(want))
  })

  it("an at is a UTC time or a local one", () => {
    for (const [raw, want] of [
      ["2026-11-04T20:30:00Z", utc("2026-11-04T20:30:00Z")],
      [" 2026-11-05 09:30 ", nz("2026-11-05 09:30")],
      ["2026-11-05T09:30:15", nz("2026-11-05 09:30") + 15_000],
      ["2026-02-30 09:00", null],
      ["tomorrow", null],
      ["2026-09-27 02:30", null],
    ] as const)
      is(parseAt(raw, NZ), want)
  })
})
