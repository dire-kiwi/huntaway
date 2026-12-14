import { Schema } from "effect"
import { nowMillis } from "../../../state/clock"
import { addDays, addMonths, localDay, startOfDay, startOfMonth, startOfWeek } from "./analytics"

export const Preset = Schema.Literals(["today", "yesterday", "this_week", "last_week", "this_month", "last_month", "last_7", "last_30", "custom"])
export type Preset = typeof Preset.Type
export const PRESETS: { id: Preset; label: string }[] = [
  { id: "today", label: "Today" },
  { id: "yesterday", label: "Yesterday" },
  { id: "this_week", label: "This week" },
  { id: "last_week", label: "Last week" },
  { id: "this_month", label: "This month" },
  { id: "last_month", label: "Last month" },
  { id: "last_7", label: "Last 7 days" },
  { id: "last_30", label: "Last 30 days" },
  { id: "custom", label: "Custom…" },
]
export const isPreset = (v: unknown): v is Preset => PRESETS.some((p) => p.id === v)
export type Range = { from: number; to: number }
export const parseDay = (s: string) => {
  const [y, m, d] = s.split("-").map(Number)
  return localDay(y ?? 1970, m || 1, d || 1)
}

export function presetRange(p: Preset, custom: { from: string; to: string }, now = nowMillis()): Range {
  const today = startOfDay(now)
  const week = startOfWeek(today)
  const month = startOfMonth(today)
  if (p === "today") return { from: today, to: addDays(today, 1) }
  if (p === "yesterday") return { from: addDays(today, -1), to: today }
  if (p === "this_week") return { from: week, to: addDays(week, 7) }
  if (p === "last_week") return { from: addDays(week, -7), to: week }
  if (p === "this_month") return { from: month, to: addMonths(month, 1) }
  if (p === "last_month") return { from: addMonths(month, -1), to: month }
  if (p === "last_7") return { from: addDays(today, -6), to: addDays(today, 1) }
  if (p === "last_30") return { from: addDays(today, -29), to: addDays(today, 1) }
  const [a, b] = [parseDay(custom.from), parseDay(custom.to)]
  return { from: Math.min(a, b), to: addDays(Math.max(a, b), 1) }
}
