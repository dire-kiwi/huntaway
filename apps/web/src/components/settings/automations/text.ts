import type { HostProject as Project } from "@huntaway/client"
import type { ActiveHours, Filter, FilterOp, HostTimeZone, Trigger, Weekday } from "@huntaway/contracts"
import { nowMillis } from "../../../state/clock"
import { localeString, millisOf, toJson } from "../../ui"

export type TimeZone = HostTimeZone
export interface Owner {
  hostId: string
  profileId: string
  project?: Project | undefined
}

export const DAY_LABELS: Record<Weekday, string> = { mon: "Mon", tue: "Tue", wed: "Wed", thu: "Thu", fri: "Fri", sat: "Sat", sun: "Sun" }
export const OP_LABELS: Record<FilterOp, string> = {
  equals: "is",
  not_equals: "isn't",
  starts_with: "starts with",
  contains: "contains",
  in: "is one of",
  not_in: "isn't any of",
  exists: "is set",
  not_exists: "isn't set",
}
export const SIMPLE_FILTERS = ["event", "action", "labels"] as const

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`
const everyText = (m: number) =>
  m % 1440 === 0
    ? m === 1440
      ? "Every day"
      : `Every ${plural(m / 1440, "day")}`
    : m % 60 === 0
      ? m === 60
        ? "Every hour"
        : `Every ${plural(m / 60, "hour")}`
      : `Every ${plural(m, "minute")}`
const daysText = (days: ReadonlyArray<Weekday>) => {
  if (!days.length || days.length === 7) return "every day"
  const key = days.join(",")
  return key === "mon,tue,wed,thu,fri" ? "weekdays" : key === "sat,sun" ? "weekends" : days.map((d) => DAY_LABELS[d]).join(", ")
}

export const valueText = (v: unknown): string => (Array.isArray(v) ? v.map(String).join(", ") : typeof v === "string" ? v : v == null ? "" : toJson(v))
export const filterText = (f: Filter) =>
  f.op === "exists" || f.op === "not_exists" ? `${f.path} ${OP_LABELS[f.op]}` : `${f.path} ${OP_LABELS[f.op]} ${valueText(f.value)}`

export function triggerText(t: Trigger, tz: TimeZone | null) {
  if (t.kind === "interval") return everyText(t.every_minutes)
  if (t.kind === "daily") return `At ${t.time} on ${daysText(t.weekdays)}${tz?.name ? ` (${tz.name})` : ""}`
  if (t.kind === "cron") return `Cron ${t.expr}${tz?.name ? ` (${tz.name})` : ""}`
  if (t.kind === "at") return `Once, ${localTime(t.at)}`
  return ["Webhook", t.filters.length ? `when ${t.filters.map(filterText).join(" and ")}` : "", t.coalesce_seconds ? `coalescing ${t.coalesce_seconds}s` : ""]
    .filter(Boolean)
    .join(", ")
}

export const activeText = (h: ActiveHours) => `${h.start}–${h.end}${h.weekdays.length ? ` on ${daysText(h.weekdays)}` : ""}`
export const usd = (n: number) => `$${n < 1 && n > 0 ? n.toFixed(3).replace(/0$/, "") : n.toFixed(2)}`
export function timeUntil(iso: string, now: number = nowMillis()) {
  const s = Math.max(0, (millisOf(iso) - now) / 1000)
  return s < 60 ? "in under a minute" : s < 3600 ? `in ${Math.round(s / 60)}m` : s < 86400 * 2 ? `in ${Math.round(s / 3600)}h` : `in ${Math.round(s / 86400)}d`
}
export const localTime = (iso: string) => localeString(iso, { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }, [])
