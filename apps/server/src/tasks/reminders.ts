import { DateTime, Option } from "effect"
import { rfc3339Utc } from "./checks.ts"

const MINUTE = 60_000
const UNITS: ReadonlyArray<readonly [ReadonlyArray<string>, number]> = [
  [["m", "min", "mins", "minute", "minutes"], MINUTE],
  [["h", "hr", "hrs", "hour", "hours"], 60 * MINUTE],
  [["d", "day", "days"], 24 * 60 * MINUTE],
  [["w", "wk", "week", "weeks"], 7 * 24 * 60 * MINUTE],
]

const delay = (v: string): number | null => {
  const rest = (v.startsWith("in ") ? v.slice(3) : v).toLowerCase().replace(/[\s,]/g, "")
  let total = 0
  let any = false
  for (let i = 0; i < rest.length;) {
    const m = /^(\d*)([a-z]*)/.exec(rest.slice(i))
    const n = m?.[1] ?? ""
    const unit = m?.[2] ?? ""
    const num = Number(n)
    const ms = n === "" || num > 10_000 ? undefined : UNITS.find(([names]) => names.includes(unit))?.[1]
    if (ms === undefined) return null
    total += num * ms
    any = true
    i += n.length + unit.length
  }
  return any ? total : null
}

export const reminderTime = (given: string, now: DateTime.Utc, zone: DateTime.TimeZone): string | null => {
  const v = given.trim()
  if (v === "") return ""
  if (rfc3339Utc(v) !== null) return v
  const local = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?$/.exec(v)
  if (local !== null) {
    const [year = 0, month = 0, day = 0] = local.slice(1, 4).map(Number)
    const [hour, minute, second] = local[4] === undefined ? [9, 0, 0] : [Number(local[4]), Number(local[5]), local[6] === undefined ? 0 : Number(local[6])]
    if (hour > 23 || minute > 59 || second > 59) return null
    const at = DateTime.makeZoned({ year, month, day, hour, minute, second }, { timeZone: zone, adjustForTimeZone: true })
    if (Option.isNone(at)) return null
    const parts = DateTime.toParts(at.value)
    return parts.year === year && parts.month === month && parts.day === day ? DateTime.formatIso(at.value) : null
  }
  const ms = delay(v)
  return ms === null ? null : DateTime.formatIso(DateTime.add(now, { milliseconds: ms }))
}

export const BAD_REMIND_AT =
  "remind_at must be a delay like 30m, 2h, 3d or 1w, a time like 2026-05-01T09:00:00Z (or 2026-05-01 09:00 in the host's time zone), or an empty string to clear the reminder"
