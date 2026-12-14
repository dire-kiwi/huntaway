import { describe, expect, it } from "@effect/vitest"
import { addDays, addMonths, atHour, dayKey, localDay, partsOf, startOfDay, startOfMonth, startOfWeek } from "../../src/components/settings/analytics/analytics"
import { parseDay, PRESETS, presetRange } from "../../src/components/settings/analytics/range"
import { inputMillis, localInput } from "../../src/components/settings/automations/draft"
import { forInput } from "../../src/components/task/thread/a2ui/dates"
import { isoOf, localeDateString, localeString, localeTimeString, localMillis, localParts, millisOf } from "../../src/components/ui/dates"
import { fromLocalInput, reminderLabel, reminderPresets, toLocalInput } from "../../src/components/ui/reminders"

const afternoon = (y: number, m: number, d: number) => atHour(localDay(y, m, d), 15)
const day = (m: number, d: number) => localDay(2026, m, d)

describe("dates", () => {
  const AT = "2026-11-01T09:00:00.000Z"
  const MS = 1_793_523_600_000
  const UTC = { timeZone: "UTC" } as const

  it("reads ISO times and milliseconds; NaN for what isn't one, as Date did", () => {
    expect([millisOf(AT), millisOf(MS), isoOf(MS)]).toEqual([MS, MS, AT])
    expect(millisOf("not a time")).toBeNaN()
  })

  it("formats as Date's toLocale…String, with its defaults when no field is asked for", () => {
    expect(localeString(AT, UTC, "en-US")).toBe("11/1/2026, 9:00:00 AM")
    expect(localeDateString(AT, UTC, "en-US")).toBe("11/1/2026")
    expect(localeTimeString(AT, UTC, "en-US")).toBe("9:00:00 AM")
    expect(localeDateString(AT, { ...UTC, month: "short", day: "numeric" }, "en-US")).toBe("Nov 1")
    expect(localeTimeString(AT, { ...UTC, hour: "2-digit", minute: "2-digit" }, "en-US")).toBe("09:00 AM")
    expect(localeString(AT, { ...UTC, dateStyle: "medium" }, "en-US")).toBe("Nov 1, 2026")
    expect(localeString("not a time")).toBe("Invalid Date")
  })

  it("takes a time apart in the browser's zone and puts it back together", () => {
    const parts = localParts(AT)
    expect(parts.month).toBeGreaterThanOrEqual(1)
    expect(localMillis(parts)).toBe(MS)
  })
})

describe("reminders", () => {
  const NOW = localMillis({ year: 2026, month: 1, day: 31, hour: 15, minute: 20, second: 0, millisecond: 0 })

  it("offers an hour, three hours, tomorrow at 9:00 and next Monday at 9:00, across a month's end", () => {
    const [hour, three, tomorrow, monday] = reminderPresets(NOW).map((p) => p.at)
    expect([hour, three]).toEqual([NOW + 3_600_000, NOW + 3 * 3_600_000])
    expect(localParts(tomorrow ?? 0)).toMatchObject({ year: 2026, month: 2, day: 1, hour: 9, minute: 0 })
    expect(localParts(monday ?? 0)).toMatchObject({ month: 2, day: 2, hour: 9, weekDay: 1 })
  })

  it("puts a time in a datetime-local input and reads it back", () => {
    expect(toLocalInput(NOW)).toBe("2026-01-31T15:20")
    expect(millisOf(fromLocalInput("2026-01-31T15:20") ?? "")).toBe(NOW)
    expect(millisOf(fromLocalInput("2026-01-31T15:20:30") ?? "")).toBe(NOW + 30_000)
    expect([fromLocalInput(""), fromLocalInput("soon")]).toEqual([null, null])
  })

  it("labels a reminder by how far off it is", () => {
    expect([
      reminderLabel(isoOf(NOW - 1), NOW),
      reminderLabel(isoOf(NOW + 12 * 60_000), NOW),
      reminderLabel(isoOf(NOW + 5 * 3_600_000), NOW),
      reminderLabel(isoOf(localMillis({ year: 2026, month: 2, day: 3, hour: 9, minute: 5 })), NOW),
      reminderLabel(isoOf(localMillis({ year: 2026, month: 2, day: 12, hour: 9 })), NOW),
    ]).toEqual(["due", "in 12m", "in 5h", "Tue 09:05", "12 Feb"])
  })
})

describe("forInput", () => {
  it("shows a time from a time, a date-time or what the input wrote", () => {
    expect([forInput("time", "14:30"), forInput("time", "09:00:00"), forInput("time", "2026-03-14T09:15:00Z")]).toEqual(["14:30", "09:00", "09:15"])
  })

  it("shows a date, and a date-time", () => {
    expect([
      forInput("date", "2026-03-14T09:15:00Z"),
      forInput("datetime-local", "2026-03-14T09:15:00Z"),
      forInput("datetime-local", "2026-03-14"),
      forInput("datetime-local", ""),
    ]).toEqual(["2026-03-14", "2026-03-14T09:15", "2026-03-14T00:00", ""])
  })
})

describe("automation draft times", () => {
  it("writes a time as a datetime-local value in the browser's zone, and reads it back to the minute", () => {
    const at = "2026-11-01T09:30:45.123Z"
    const value = localInput(at)
    expect(value).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/)
    const p = localParts(at)
    expect(inputMillis(value)).toBe(localMillis({ year: p.year, month: p.month, day: p.day, hour: p.hour, minute: p.minute }))
    expect(localInput(isoOf(inputMillis(value)))).toBe(value)
  })

  it("reads seconds when the value has them, and nothing from what isn't a value", () => {
    expect(inputMillis("2026-11-01T09:30:15") - inputMillis("2026-11-01T09:30")).toBe(15_000)
    expect(inputMillis("")).toBeNaN()
    expect(inputMillis("tomorrow")).toBeNaN()
  })
})

describe("analytics dates", () => {
  it("takes a time to its day, week (from Monday) and month", () => {
    const t = afternoon(2026, 11, 12)
    expect(partsOf(t)).toMatchObject({ year: 2026, month: 11, day: 12, hour: 15, weekDay: 4 })
    expect([startOfDay(t), startOfWeek(t), startOfWeek(afternoon(2026, 11, 15)), startOfWeek(afternoon(2026, 11, 16)), startOfMonth(t)]).toEqual([
      day(11, 12),
      day(11, 9),
      day(11, 9),
      day(11, 16),
      day(11, 1),
    ])
    expect(dayKey(atHour(day(3, 5), 23))).toBe("2026-03-05")
  })

  it("moves by calendar days and months, keeping the time of day", () => {
    expect([addDays(afternoon(2026, 12, 30), 3), addDays(day(3, 1), -1), addMonths(afternoon(2026, 1, 31), 1), addMonths(day(1, 15), -2)]).toEqual([
      afternoon(2027, 1, 2),
      day(2, 28),
      afternoon(2026, 2, 1),
      localDay(2025, 11, 1),
    ])
  })

  it("goes from each day of a year to the next, across daylight saving changes", () => {
    for (let i = 0; i < 365; i++) {
      const d = localDay(2026, 1, 1 + i)
      const next = localDay(2026, 1, 2 + i)
      const { year, month, day: date } = partsOf(next)
      expect(startOfDay(addDays(d, 1))).toBe(next)
      expect(startOfDay(atHour(next, 12))).toBe(next)
      expect(dayKey(addDays(d, 1))).toBe(`${year}-${String(month).padStart(2, "0")}-${String(date).padStart(2, "0")}`)
    }
    expect(dayKey(localDay(2026, 1, 366))).toBe("2027-01-01")
  })

  it("reads a picked day, rolling over as Date did", () => {
    expect([parseDay("2026-11-02"), parseDay("2026-13-01")]).toEqual([day(11, 2), localDay(2027, 1, 1)])
  })
})

describe("presetRange", () => {
  const now = afternoon(2026, 11, 12)
  const custom = { from: "2026-11-05", to: "2026-11-01" }

  it("covers what each preset says, the end not included", () => {
    expect(Object.fromEntries(PRESETS.map((p) => [p.id, presetRange(p.id, custom, now)]))).toEqual({
      today: { from: day(11, 12), to: day(11, 13) },
      yesterday: { from: day(11, 11), to: day(11, 12) },
      this_week: { from: day(11, 9), to: day(11, 16) },
      last_week: { from: day(11, 2), to: day(11, 9) },
      this_month: { from: day(11, 1), to: day(12, 1) },
      last_month: { from: day(10, 1), to: day(11, 1) },
      last_7: { from: day(11, 6), to: day(11, 13) },
      last_30: { from: day(10, 14), to: day(11, 13) },
      custom: { from: day(11, 1), to: day(11, 6) },
    })
  })

  it("takes January's last month from the year before", () => {
    expect(presetRange("last_month", custom, afternoon(2026, 1, 20))).toEqual({ from: localDay(2025, 12, 1), to: day(1, 1) })
  })
})
