import { DocumentLabel, Weekday, type Action, type Automation, type Filter, type NewAutomation, type Trigger } from "@huntaway/contracts"
import { nowMillis } from "../../../state/clock"
import { isoOf, localMillis, localParts } from "../../ui"
import { SIMPLE_FILTERS, valueText } from "./text"

export const WEEKDAYS: ReadonlyArray<Weekday> = Weekday.literals
export const LABELS: ReadonlyArray<DocumentLabel> = DocumentLabel.literals
export type Unit = "minutes" | "hours" | "days"
const UNIT_MINUTES: Record<Unit, number> = { minutes: 1, hours: 60, days: 1440 }
export interface DraftFilter {
  key: number
  path: string
  op: Filter["op"]
  value: unknown
}

const pad = (n: number) => String(n).padStart(2, "0")
export const localInput = (iso: string) => {
  const d = localParts(iso)
  return `${d.year}-${pad(d.month)}-${pad(d.day)}T${pad(d.hour)}:${pad(d.minute)}`
}
export const inputMillis = (value: string): number => {
  const m = /^(\d{4,})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?/.exec(value)
  if (!m) return Number.NaN
  const n = (i: number) => Number(m[i] ?? 0)
  return localMillis({ year: n(1), month: n(2), day: n(3), hour: n(4), minute: n(5), second: n(6) })
}

export const listText = valueText
const splitList = (s: string) =>
  s
    .split(",")
    .map((x) => x.trim())
    .filter(Boolean)

export function draftOf(a: Automation | null, routine = false) {
  const d = {
    name: "",
    enabled: true,
    when: "daily" as Trigger["kind"],
    cron: "0 8 * * mon-fri",
    at: localInput(isoOf(nowMillis() + 3600_000)),
    every: 1,
    unit: "days" as Unit,
    time: "09:00",
    weekdays: ["mon", "tue", "wed", "thu", "fri"] as Array<Weekday>,
    simple: { event: "", action: "", labels: "" } as Record<(typeof SIMPLE_FILTERS)[number], string>,
    filters: [] as Array<DraftFilter>,
    coalesce: 0,
    coalesceKey: "",
    secret: "",
    removeSecret: false,
    does: (routine ? "message_assistant" : "create_task") as Action["kind"],
    title: "",
    description: "",
    taskType: "" as "scratch" | "",
    labels: [] as Array<DocumentLabel>,
    config: "",
    model: "",
    effort: "",
    status: "todo" as "todo" | "backlog",
    start: false,
    taskId: "",
    message: "",
    mode: "fresh" as "fresh" | "thread",
    active: false,
    activeStart: "08:00",
    activeEnd: "22:00",
    activeDays: [] as Array<Weekday>,
    precheck: "",
    budget: "",
  }
  if (!a) return d
  d.name = a.name
  d.enabled = a.enabled
  const t = a.trigger
  d.when = t.kind
  if (t.kind === "interval") {
    d.unit = t.every_minutes % 1440 === 0 ? "days" : t.every_minutes % 60 === 0 ? "hours" : "minutes"
    d.every = t.every_minutes / UNIT_MINUTES[d.unit]
  } else if (t.kind === "daily") {
    d.time = t.time
    d.weekdays = t.weekdays.length ? [...t.weekdays] : [...WEEKDAYS]
  } else if (t.kind === "cron") d.cron = t.expr
  else if (t.kind === "at") d.at = localInput(t.at)
  else {
    for (const f of t.filters) {
      const simple = SIMPLE_FILTERS.find((p) => p === f.path)
      if (simple && f.op === "in" && !d.simple[simple]) d.simple[simple] = listText(f.value)
      else d.filters.push({ key: d.filters.length, path: f.path, op: f.op, value: f.value })
    }
    d.coalesce = t.coalesce_seconds
    d.coalesceKey = t.coalesce_key
  }
  const act = a.action
  d.does = act.kind
  if (act.kind === "create_task") {
    Object.assign(d, {
      title: act.title,
      description: act.description,
      taskType: act.task_type === "scratch" ? "scratch" : "",
      labels: [...(act.labels ?? [])],
      config: act.claude_config_id ?? "",
      model: act.model ?? "",
      effort: act.effort ?? "",
      status: act.status,
      start: act.start,
    })
  } else if (act.kind === "send_to_task") {
    d.taskId = act.task_id
    d.message = act.message
  } else {
    d.message = act.message
    d.mode = act.mode
  }
  if (a.active_hours) {
    d.active = true
    d.activeStart = a.active_hours.start
    d.activeEnd = a.active_hours.end
    d.activeDays = [...a.active_hours.weekdays]
  }
  d.precheck = a.precheck ?? ""
  d.budget = a.budget_usd ? String(a.budget_usd) : ""
  return d
}

export type Draft = ReturnType<typeof draftOf>
type Mutable<T> = { -readonly [K in keyof T]: T[K] }
const pickDays = (days: ReadonlyArray<Weekday>) => (days.length === 7 ? [] : WEEKDAYS.filter((w) => days.includes(w)))

export function inputOf(d: Draft, existing: Automation | null): Mutable<NewAutomation> {
  const trigger: NewAutomation["trigger"] =
    d.when === "interval"
      ? { kind: "interval", every_minutes: Math.round(d.every * UNIT_MINUTES[d.unit]) }
      : d.when === "daily"
        ? { kind: "daily", time: d.time, weekdays: pickDays(d.weekdays) }
        : d.when === "cron"
          ? { kind: "cron", expr: d.cron.trim() }
          : d.when === "at"
            ? { kind: "at", at: existing?.trigger.kind === "at" && localInput(existing.trigger.at) === d.at ? existing.trigger.at : isoOf(inputMillis(d.at)) }
            : {
                kind: "webhook",
                filters: [
                  ...SIMPLE_FILTERS.filter((p) => splitList(d.simple[p]).length).map((p) => ({ path: p, op: "in" as const, value: splitList(d.simple[p]) })),
                  ...d.filters.filter((f) => f.path.trim()).map((f) => ({ path: f.path, op: f.op, value: f.value })),
                ],
                coalesce_seconds: Math.max(0, Math.round(d.coalesce || 0)),
                coalesce_key: d.coalesceKey,
              }
  const action: NewAutomation["action"] =
    d.does === "create_task"
      ? {
          kind: "create_task",
          title: d.title,
          description: d.description,
          task_type: d.taskType || null,
          labels: d.labels,
          claude_config_id: d.config || null,
          model: d.model.trim() || null,
          effort: d.effort || null,
          status: d.status,
          start: d.start,
        }
      : d.does === "send_to_task"
        ? { kind: "send_to_task", task_id: d.taskId, message: d.message }
        : { kind: "message_assistant", message: d.message, mode: d.mode }
  const b: Mutable<NewAutomation> = {
    name: d.name,
    enabled: d.enabled,
    trigger,
    action,
    active_hours: d.active ? { start: d.activeStart, end: d.activeEnd, weekdays: pickDays(d.activeDays) } : null,
    precheck: d.precheck.trim() || null,
    budget_usd: Number(d.budget) > 0 ? Number(d.budget) : null,
  }
  if (d.when === "webhook") {
    if (d.secret.trim()) b.secret = d.secret
    else if (d.removeSecret && existing?.has_secret) b.secret = ""
  }
  return b
}
