import { Cron, DateTime, Option, Result } from "effect"
import type { ActiveHours, HostTimeZone, Trigger } from "@huntaway/contracts"

export const MINUTE = 60_000
export const HOUR = 60 * MINUTE
export const DAY = 24 * HOUR
export type Zone = DateTime.TimeZone

const WEEKDAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const
const DAY_NAMES = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
const MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
const ALIASES: Readonly<Record<string, string>> = {
  "@hourly": "0 * * * *",
  "@daily": "0 0 * * *",
  "@midnight": "0 0 * * *",
  "@weekly": "0 0 * * 0",
  "@monthly": "0 0 1 * *",
  "@yearly": "0 0 1 1 *",
  "@annually": "0 0 1 1 *",
}

const pad = (n: number, w = 2) => String(n).padStart(w, "0")
const zoned = (zone: Zone, t: number) => DateTime.makeZonedUnsafe(t, { timeZone: zone })
export const localParts = (zone: Zone, t: number) => DateTime.toParts(zoned(zone, t))
export const offsetAt = (zone: Zone, t: number): number => DateTime.zonedOffset(zoned(zone, t))

export const naive = (year: number, month: number, day: number, hour = 0, minute = 0, second = 0): number | null => {
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) return null
  const made = DateTime.make({ year, month, day, hour, minute, second, millisecond: 0 })
  if (Option.isNone(made)) return null
  const p = DateTime.toPartsUtc(made.value)
  return p.year === year && p.month === month && p.day === day ? DateTime.toEpochMillis(made.value) : null
}

export const toLocal = (zone: Zone, t: number): number => t + offsetAt(zone, t)

export const fromLocal = (zone: Zone, local: number): number | null => {
  const made = DateTime.makeZoned(local, { timeZone: zone, adjustForTimeZone: true, disambiguation: "earlier" })
  if (Option.isNone(made)) return null
  const t = DateTime.toEpochMillis(made.value)
  return toLocal(zone, t) === local ? t : null
}

export const resolveLocal = (zone: Zone, local: number): number | null => {
  for (let m = 0; m <= 24 * 60; m++) {
    const t = fromLocal(zone, local + m * MINUTE)
    if (t !== null) return t
  }
  return null
}

export const formatLocal = (zone: Zone, t: number): string => {
  const p = localParts(zone, t)
  return `${pad(p.year, 4)}-${pad(p.month)}-${pad(p.day)} ${pad(p.hour)}:${pad(p.minute)}`
}

export const offsetText = (ms: number): string => {
  const secs = Math.round(ms / 1000)
  const a = Math.abs(secs)
  return `${secs < 0 ? "-" : "+"}${pad(Math.floor(a / 3600))}:${pad(Math.floor((a % 3600) / 60))}`
}

export const nowText = (zone: Zone, t: number): string => {
  const p = localParts(zone, t)
  return `${pad(p.year, 4)}-${pad(p.month)}-${pad(p.day)}T${pad(p.hour)}:${pad(p.minute)}:${pad(p.second)}${offsetText(offsetAt(zone, t))}`
}

export const whenText = (zone: Zone, t: number): string => {
  const p = localParts(zone, t)
  return `${DAY_NAMES[p.weekDay] ?? ""} ${p.day} ${MONTH_NAMES[p.month - 1] ?? ""} ${pad(p.hour)}:${pad(p.minute)}`
}

export const dayTimeText = (zone: Zone, t: number): string => {
  const p = localParts(zone, t)
  return `${DAY_NAMES[p.weekDay] ?? ""} ${pad(p.hour)}:${pad(p.minute)}`
}

export const timeZoneOf = (zone: Zone, t: number): HostTimeZone => ({
  name: DateTime.isTimeZoneNamed(zone) ? zone.id : null,
  offset: offsetText(offsetAt(zone, t)),
})

export const dayStart = (zone: Zone, t: number): number => {
  const p = localParts(zone, t)
  const midnight = naive(p.year, p.month, p.day)
  return (midnight === null ? null : resolveLocal(zone, midnight)) ?? t
}

export const parseTime = (s: string | null | undefined): number | null => {
  if (s === null || s === undefined || !/^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/u.test(s)) return null
  const t = DateTime.make(s.replace(" ", "T"))
  return Option.isSome(t) ? DateTime.toEpochMillis(t.value) : null
}

export const isoOf = (t: number): string => DateTime.formatIso(DateTime.makeUnsafe(t))

export const parseAt = (at: string, zone: Zone): number | null => {
  const s = at.trim()
  const t = parseTime(s)
  if (t !== null) return t
  const m = /^(\d{4})-(\d{1,2})-(\d{1,2})[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?$/u.exec(s)
  const local = m === null ? null : naive(Number(m[1]), Number(m[2]), Number(m[3]), Number(m[4]), Number(m[5]), Number(m[6] ?? 0))
  return local === null ? null : fromLocal(zone, local)
}

export const parseDailyTime = (t: string): number | null => {
  const m = /^(\d{1,2}):(\d{1,2})$/u.exec(t.trim())
  if (m === null) return null
  const h = Number(m[1])
  const mi = Number(m[2])
  return h < 24 && mi < 60 ? h * 60 + mi : null
}

export const parseDailyTimes = (t: string): ReadonlyArray<number> | null => {
  const out = new Set<number>()
  for (const part of t.split(",")) {
    const at = parseDailyTime(part)
    if (at === null) return null
    out.add(at)
  }
  return [...out].toSorted((a, b) => a - b)
}

export const weekdayIndex = (d: string): number | null => {
  const i = WEEKDAYS.findIndex((w) => w === d.trim().toLowerCase())
  return i < 0 ? null : i
}

export const parseCron = (expr: string, zone: Zone): Result.Result<Cron.Cron, string> => {
  const e = expr.trim().toLowerCase()
  const fields = (ALIASES[e] ?? e).split(/\s+/u).filter(Boolean)
  if (fields.length !== 5) return Result.fail("a cron expression has five fields: minute hour day-of-month month day-of-week (e.g. 0 8 * * mon-fri)")
  return Result.mapError(Cron.parse(fields.join(" "), zone), (err) => `the cron expression ${expr.trim()} can't be read: ${err.message}`)
}

const cronNextOf = Option.liftThrowable((cron: Cron.Cron, after: number) => Cron.next(cron, after).getTime())

export const cronNext = (cron: Cron.Cron, zone: Zone, after: number): number | null => {
  let from = after
  for (let i = 0; i < 4; i++) {
    const found = cronNextOf(cron, from)
    if (Option.isNone(found)) return null
    const r = found.value
    if (Cron.match(cron, r)) return r
    const afterGap = resolveLocal(zone, toLocal(zone, r) - (offsetAt(zone, r) - offsetAt(zone, r - DAY)))
    if (afterGap !== null && afterGap > after) return afterGap
    from = r
  }
  return null
}

export const nextDaily = (zone: Zone, at: number, days: ReadonlyArray<number>, after: number): number | null =>
  cronNext(Cron.make({ minutes: [at % 60], hours: [Math.floor(at / 60)], days: [], months: [], weekdays: days.map((d) => (d + 1) % 7), tz: zone }), zone, after)

const weekdayIndices = (list: ReadonlyArray<string>) =>
  list.flatMap((d) => {
    const i = weekdayIndex(d)
    return i === null ? [] : [i]
  })

export const nextAfter = (trigger: Trigger, now: number, zone: Zone): number | null => {
  switch (trigger.kind) {
    case "interval":
      return now + trigger.every_minutes * MINUTE
    case "daily": {
      const times = parseDailyTimes(trigger.time)
      if (times === null) return null
      const days = weekdayIndices(trigger.weekdays)
      let next: number | null = null
      for (const at of times) {
        const n = nextDaily(zone, at, days, now)
        if (n !== null && (next === null || n < next)) next = n
      }
      return next
    }
    case "cron": {
      const cron = parseCron(trigger.expr, zone)
      return Result.isSuccess(cron) ? cronNext(cron.success, zone, now) : null
    }
    case "at": {
      const t = parseTime(trigger.at)
      return t !== null && t > now ? t : null
    }
    case "webhook":
    default:
      return null
  }
}

const hoursOf = (h: ActiveHours) => {
  const start = parseDailyTime(h.start)
  const end = parseDailyTime(h.end)
  return start === null || end === null ? null : { start, end, days: weekdayIndices(h.weekdays) }
}

export const activeContains = (h: ActiveHours, t: number, zone: Zone): boolean => {
  const times = hoursOf(h)
  if (times === null) return true
  const p = localParts(zone, t)
  const time = p.hour * 60 + p.minute
  const today = (p.weekDay + 6) % 7
  const on = (d: number) => times.days.length === 0 || times.days.includes((d + 7) % 7)
  return times.start < times.end
    ? on(today) && time >= times.start && time < times.end
    : (time >= times.start && on(today)) || (time < times.end && on(today - 1))
}

export const activeText = (h: ActiveHours): string => `${h.start}–${h.end}${h.weekdays.length > 0 ? ` on ${h.weekdays.join(", ")}` : ""}`

export const align = (trigger: Trigger, active: ActiveHours | null, when: number, zone: Zone): number | null => {
  if (active === null || trigger.kind === "at" || trigger.kind === "webhook") return when
  let t = when
  for (let i = 0; i < 800; i++) {
    if (activeContains(active, t, zone)) return t
    const times = hoursOf(active)
    const start = times === null ? null : nextDaily(zone, times.start, times.days, t)
    if (start === null) return null
    const n = trigger.kind === "interval" ? start : nextAfter(trigger, start - 1000, zone)
    if (n === null) return null
    t = n
  }
  return null
}

export const nextRun = (trigger: Trigger, active: ActiveHours | null, now: number, zone: Zone): number | null => {
  const n = nextAfter(trigger, now, zone)
  return n === null ? null : align(trigger, active, n, zone)
}
