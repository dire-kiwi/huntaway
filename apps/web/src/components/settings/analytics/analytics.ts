import type { AnalyticsReport, ContextReport, TokenReport } from "@huntaway/contracts"
import { DateTime } from "effect"
import type { CCompaction, CompactSource, CTurn } from "../../task/contextStatsData"
import { millisOf } from "../../ui/dates"
import type { TokenData } from "../tokenStatsData"
import type { Answered } from "./useActivity"

export const PALETTE = ["#3987e5", "#d95926", "#199e70", "#c98500", "#d55181", "#008300", "#9085e9", "#e66767"]
export const NEUTRAL = "#6b6b7b"
export const SCRATCH = "scratch"
export const MIN = 60_000
export const HOUR = 60 * MIN

export interface Rules {
  idleMin: number
  leadMin: number
}
export interface AProject {
  id: string
  profile?: string
  name: string
  key: string
  color: string
}
export interface ATask {
  id: string
  hostId: string
  profile: string
  projectId: string
  kind: string
  number: number
  title: string
  status: string
  key: string
}
export interface AEvent {
  at: number
  taskId: string
  kind: "prompt" | "start" | "merge"
  text: string
}
export interface Span {
  taskId: string
  start: number
  end: number
}
export type RunSpan = Span & { running: boolean }
export interface Activity {
  from: number
  to: number
  events: AEvent[]
  runs: RunSpan[]
  tasks: Record<string, ATask>
  projects: Record<string, AProject>
  errors: string[]
}
export interface ContextData extends Pick<Activity, "tasks" | "projects"> {
  from: number
  to: number
  turns: CTurn[]
  compactions: CCompaction[]
  errors: string[]
}
export interface TaskTotals {
  taskId: string
  active: number
  agent: number
  prompts: number
  first: number | null
  last: number | null
}

const EVENT_KINDS: ReadonlyArray<AEvent["kind"]> = ["prompt", "start", "merge"]
const COMPACT_SOURCES: ReadonlyArray<CompactSource> = ["idle", "user", "auto"]
const named = () => ({
  tasks: {} as Record<string, ATask>,
  projects: { [SCRATCH]: { id: SCRATCH, name: "No project", key: "No project", color: NEUTRAL } } as Record<string, AProject>,
})

function addNames(out: Pick<Activity, "tasks" | "projects">, { target: { host, profile }, report }: Answered<Pick<AnalyticsReport, "tasks" | "projects">>) {
  let slot = Object.keys(out.projects).length - 1
  for (const p of report.projects) out.projects[p.id] = { ...p, profile, color: PALETTE[slot++] ?? NEUTRAL }
  for (const t of report.tasks) {
    const projectId = t.project_id ?? SCRATCH
    const project = out.projects[projectId]
    const key = t.kind === "scratch" || !project || projectId === SCRATCH ? t.title || "Untitled" : `${project.key}-${t.number}`
    out.tasks[t.id] = { id: t.id, hostId: host, profile, projectId, kind: t.kind, number: t.number, title: t.title, status: t.status, key }
  }
}

export const paddedFrom = (from: number, rules: Pick<Rules, "idleMin">) => from - rules.idleMin * MIN

export function activityOf(from: number, to: number, reports: ReadonlyArray<Answered<AnalyticsReport>>, errors: Array<string>, now: number): Activity {
  const out: Activity = { from, to, events: [], runs: [], ...named(), errors }
  for (const r of reports) {
    addNames(out, r)
    for (const e of r.report.events)
      out.events.push({ at: millisOf(e.at), taskId: e.task_id, kind: EVENT_KINDS.find((k) => k === e.kind) ?? "prompt", text: e.text })
    for (const run of r.report.runs) {
      if (run.kind === "compact") continue
      const start = Math.max(from, millisOf(run.started_at))
      const end = Math.min(to, run.ended_at ? millisOf(run.ended_at) : now)
      if (end > start) out.runs.push({ taskId: run.task_id, start, end, running: !run.ended_at })
    }
  }
  out.events.sort((a, b) => a.at - b.at)
  return out
}

export function contextOf(from: number, to: number, reports: ReadonlyArray<Answered<ContextReport>>, errors: Array<string>): ContextData {
  const out: ContextData = { from, to, turns: [], compactions: [], ...named(), errors }
  for (const r of reports) {
    addNames(out, r)
    for (const x of r.report.stats) {
      const at = millisOf(x.at)
      if (x.kind === "turn" && x.tokens !== null)
        out.turns.push({ at, taskId: x.task_id, tokens: x.tokens, startTokens: x.start_tokens, maxTokens: x.max_tokens, cost: x.cost_usd })
      else if (x.kind === "compact")
        out.compactions.push({
          at,
          taskId: x.task_id,
          source: COMPACT_SOURCES.find((s) => s === x.source) ?? "user",
          tokens: x.tokens,
          postTokens: x.post_tokens,
          durationMs: x.duration_ms,
        })
    }
  }
  out.turns.sort((a, b) => a.at - b.at)
  out.compactions.sort((a, b) => a.at - b.at)
  return out
}

export function tokensOf(from: number, to: number, reports: ReadonlyArray<Answered<TokenReport>>, errors: Array<string>): TokenData {
  const out: TokenData = { from, to, rows: [], reviews: [], rounds: [], followUps: [], ...named(), threads: {}, pending: 0, errors }
  for (const r of reports) {
    addNames(out, r)
    for (const t of r.report.tasks) out.threads[t.id] = { parentId: t.parent_id, taskType: t.task_type, groupName: t.group_name, model: t.model, kind: t.kind }
    for (const u of r.report.usage)
      out.rows.push({
        at: millisOf(u.at),
        runId: u.run_id,
        callId: u.run_id === null ? (u.call_id ?? `${u.kind}\u0000${u.task_id}\u0000${u.at}`) : null,
        threadId: u.task_id,
        runKind: u.kind,
        model: u.model,
        runtime: u.runtime,
        input: u.input_tokens,
        output: u.output_tokens,
        cacheRead: u.cache_read_tokens,
        cacheWrite: u.cache_write_tokens,
        cacheWrite1h: u.cache_write_1h_tokens ?? null,
        cacheWrite5m: u.cache_write_5m_tokens ?? null,
        reasoning: u.reasoning_tokens,
        cost: u.cost_usd,
        estimated: u.estimated,
      })
    for (const v of r.report.reviews)
      out.reviews.push({
        at: millisOf(v.at),
        taskId: v.task_id,
        threadId: v.thread_id,
        verdict: v.verdict,
        serious: v.serious,
        minor: v.minor,
        minorNoted: v.minor_noted,
        reviewer: v.label ? (v.model && !v.label.includes(v.model) ? `${v.label} · ${v.model}` : v.label) : (v.model ?? "Unknown"),
        model: v.model,
        round: v.round,
        effort: v.effort ?? null,
        taskModel: v.task_model ?? null,
      })
    for (const x of r.report.rounds)
      out.rounds.push({ taskId: x.task_id, round: x.round, at: millisOf(x.at), verdict: x.verdict, serious: x.serious, reviewers: x.reviewers })
    for (const f of r.report.follow_ups) out.followUps.push({ taskId: f.task_id, createdBy: f.created_by, at: millisOf(f.at) })
    out.pending += r.report.pending
  }
  out.rows.sort((a, b) => a.at - b.at)
  out.reviews.sort((a, b) => a.at - b.at)
  return out
}

export function activeSpans(a: Activity, rules: Rules): Span[] {
  const [idle, lead] = [rules.idleMin * MIN, rules.leadMin * MIN]
  const spans: Span[] = []
  let prev: number | null = null
  for (const e of a.events) {
    const gap = prev === null ? Infinity : e.at - prev
    prev = e.at
    const start = Math.max(a.from, e.at - (gap <= idle ? gap : Math.min(lead, gap)))
    const end = Math.min(a.to, e.at)
    if (end > start) spans.push({ taskId: e.taskId, start, end })
  }
  return spans
}

export function mergeSpans(spans: Span[]): Span[] {
  const out: Span[] = []
  for (const s of spans.toSorted((x, y) => x.start - y.start)) {
    const last = out.at(-1)
    if (last && last.taskId === s.taskId && s.start <= last.end) last.end = Math.max(last.end, s.end)
    else out.push({ ...s })
  }
  return out
}

const zone = DateTime.zoneMakeLocal()
const zoned = (t: number) => DateTime.makeZonedUnsafe(t, { timeZone: zone })
const millis = DateTime.toEpochMillis

export const partsOf = (t: number): DateTime.DateTime.PartsWithWeekday => DateTime.toParts(zoned(t))
export const startOfDay = (t: number) => millis(DateTime.startOf(zoned(t), "day"))
export const addDays = (t: number, n: number) => millis(DateTime.add(zoned(t), { days: n }))
export const addMonths = (t: number, n: number) => millis(DateTime.add(DateTime.setParts(zoned(t), { day: 1 }), { months: n }))
export const startOfWeek = (t: number) => {
  const d = startOfDay(t)
  return addDays(d, -((partsOf(d).weekDay + 6) % 7))
}
export const startOfMonth = (t: number) => millis(DateTime.setParts(zoned(startOfDay(t)), { day: 1 }))
export const atHour = (t: number, h: number) => millis(DateTime.setParts(zoned(t), { hour: h, minute: 0, second: 0, millisecond: 0 }))
export const localDay = (year: number, month: number, day: number) =>
  millis(DateTime.makeZonedUnsafe({ year, month, day }, { timeZone: zone, adjustForTimeZone: true }))
const pad2 = (n: number) => String(n).padStart(2, "0")
export const dayKey = (t: number) => {
  const d = partsOf(t)
  return `${d.year}-${pad2(d.month)}-${pad2(d.day)}`
}

export function splitByDay<T extends Span>(s: T): T[] {
  const out: T[] = []
  for (let start = s.start; start < s.end;) {
    const end = Math.min(addDays(startOfDay(start), 1), s.end)
    out.push({ ...s, start, end })
    start = end
  }
  return out
}

export function totalsByTask(events: AEvent[], spans: Span[], runs: Span[]): Map<string, TaskTotals> {
  const m = new Map<string, TaskTotals>()
  const get = (id: string) => {
    let t = m.get(id)
    if (!t) m.set(id, (t = { taskId: id, active: 0, agent: 0, prompts: 0, first: null, last: null }))
    return t
  }
  for (const s of spans) get(s.taskId).active += s.end - s.start
  for (const r of runs) get(r.taskId).agent += r.end - r.start
  for (const e of events) {
    const t = get(e.taskId)
    t.prompts++
    t.first = t.first === null ? e.at : Math.min(t.first, e.at)
    t.last = t.last === null ? e.at : Math.max(t.last, e.at)
  }
  return m
}

export function hm(ms: number) {
  const min = Math.round(ms / MIN)
  return min < 60 ? `${min}m` : `${Math.floor(min / 60)}h ${pad2(min % 60)}m`
}
export const hours = (ms: number) => (ms / HOUR).toFixed(2)
const csvCell = (v: string | number) => (/[",\n]/.test(String(v)) ? `"${String(v).replace(/"/g, '""')}"` : String(v))

export function toCsv(a: Activity, events: AEvent[], spans: Span[], runs: Span[]) {
  const rows = new Map<string, { day: string; taskId: string; active: number; agent: number; prompts: number }>()
  const row = (t: number, taskId: string) => {
    const day = dayKey(t)
    const k = `${day} ${taskId}`
    let r = rows.get(k)
    if (!r) rows.set(k, (r = { day, taskId, active: 0, agent: 0, prompts: 0 }))
    return r
  }
  for (const s of spans.flatMap(splitByDay)) row(s.start, s.taskId).active += s.end - s.start
  for (const s of runs.flatMap(splitByDay)) row(s.start, s.taskId).agent += s.end - s.start
  for (const e of events) row(e.at, e.taskId).prompts++
  const lines = ["Date,Project,Task,Title,Prompts,Active hours,Agent hours"]
  const sorted = [...rows.values()].toSorted((x, y) => x.day.localeCompare(y.day) || (a.tasks[x.taskId]?.key ?? "").localeCompare(a.tasks[y.taskId]?.key ?? ""))
  for (const r of sorted) {
    const t = a.tasks[r.taskId]
    lines.push(
      [r.day, a.projects[t?.projectId ?? SCRATCH]?.name ?? "", t?.key ?? "", t?.title ?? "", r.prompts, hours(r.active), hours(r.agent)].map(csvCell).join(","),
    )
  }
  return lines.join("\n") + "\n"
}
