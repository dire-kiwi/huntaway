import type { AProject, ATask } from "./analytics/analytics"

export type Purpose = "task" | "review" | "summary" | "compaction" | "scratch" | "group" | "title" | "window"
export const PURPOSES: Purpose[] = ["task", "review", "summary", "compaction", "scratch", "group", "title", "window"]

export const PURPOSE_LABEL: Record<Purpose, string> = {
  task: "Tasks",
  review: "Reviews",
  summary: "Summaries",
  compaction: "Compactions",
  scratch: "Scratch",
  group: "Group tasks",
  title: "Titles",
  window: "Window restarts",
}

export const PURPOSE_HINT: Record<Purpose, string> = {
  task: "Agents working on tasks",
  review: "Reviewers reviewing tasks' changes",
  summary: "Summaries of tasks' changes, written once their review passed",
  compaction: "Compacting threads' conversations (the board's after a thread sat idle, and /compact)",
  scratch: "Scratch tasks, in no project",
  group: "Group tasks, planning the work across a group's projects",
  title: "Writing tasks' titles, as they're created and on each message the user sends them",
  window: "The short prompts that start a login's next 5-hour window as the last one ends",
}

export const perPurpose = <T>(f: (p: Purpose) => T): Record<Purpose, T> => ({
  task: f("task"),
  review: f("review"),
  summary: f("summary"),
  compaction: f("compaction"),
  scratch: f("scratch"),
  group: f("group"),
  title: f("title"),
  window: f("window"),
})

export interface URow {
  at: number
  runId: string | null
  callId: string | null
  threadId: string | null
  runKind: string
  model: string
  runtime: string
  input: number
  output: number
  cacheRead: number
  cacheWrite: number
  cacheWrite1h: number | null
  cacheWrite5m: number | null
  reasoning: number
  cost: number | null
  estimated: boolean
}

export interface UReview {
  at: number
  taskId: string
  threadId: string
  verdict: string
  serious: number
  minor: number | null
  minorNoted: boolean
  reviewer: string
  model: string | null
  round: number
  effort: string | null
  taskModel: string | null
}

export interface URound {
  taskId: string
  round: number
  at: number
  verdict: string
  serious: number
  reviewers: number
}

export interface UThread {
  parentId: string | null
  taskType: string | null
  groupName: string | null
  model: string | null
  kind: string
}

export interface TokenData {
  from: number
  to: number
  rows: URow[]
  reviews: UReview[]
  rounds: URound[]
  followUps: { taskId: string; createdBy: string; at: number }[]
  tasks: Record<string, ATask>
  projects: Record<string, AProject>
  threads: Record<string, UThread>
  pending: number
  errors: string[]
}

export type Metric = "tokens" | "output" | "cost"
export const METRIC_LABEL: Record<Metric, string> = { tokens: "All tokens", output: "Output tokens", cost: "Cost" }

export interface Totals {
  input: number
  output: number
  cacheRead: number
  cacheWrite: number
  cacheWrite1h: number
  cacheWrite5m: number
  cacheWriteUnsplit: number
  reasoning: number
  cost: number
  runs: number
  calls: number
  estimated: boolean
}

export const zero = (): Totals => ({
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  cacheWrite1h: 0,
  cacheWrite5m: 0,
  cacheWriteUnsplit: 0,
  reasoning: 0,
  cost: 0,
  runs: 0,
  calls: 0,
  estimated: false,
})

export const allTokens = (t: Pick<Totals, "input" | "output" | "cacheRead" | "cacheWrite">) => t.input + t.output + t.cacheRead + t.cacheWrite
export const fedTokens = (t: Pick<Totals, "input" | "cacheRead" | "cacheWrite">) => t.input + t.cacheRead + t.cacheWrite
export const hitRate = (t: Pick<Totals, "input" | "cacheRead" | "cacheWrite">): number | null => {
  const fed = fedTokens(t)
  return fed ? t.cacheRead / fed : null
}
export const POOR_HIT = 0.85
export const POOR_HIT_MIN = 1_000_000
export const poorHit = (t: Pick<Totals, "input" | "cacheRead" | "cacheWrite">) => fedTokens(t) >= POOR_HIT_MIN && (hitRate(t) ?? 1) < POOR_HIT
export const codexWrites = (t: Totals) => t.cacheWrite - t.cacheWrite1h - t.cacheWrite5m - t.cacheWriteUnsplit
export const runtimeName = (runtime: string | undefined): string => (runtime === "codex" ? "Codex" : runtime === "acp" ? "ACP" : "Claude")
export const value = (t: Totals, m: Metric) => (m === "tokens" ? allTokens(t) : m === "output" ? t.output : t.cost)

export function add(t: Totals, r: URow | Totals) {
  t.input += r.input
  t.output += r.output
  t.cacheRead += r.cacheRead
  t.cacheWrite += r.cacheWrite
  if (!("runId" in r)) {
    t.cacheWrite1h += r.cacheWrite1h
    t.cacheWrite5m += r.cacheWrite5m
    t.cacheWriteUnsplit += r.cacheWriteUnsplit
    t.runs += r.runs
    t.calls += r.calls
  } else if (r.cacheWrite1h !== null && r.cacheWrite5m !== null) {
    t.cacheWrite1h += r.cacheWrite1h
    t.cacheWrite5m += r.cacheWrite5m
  } else if (r.runtime === "claude") t.cacheWriteUnsplit += r.cacheWrite
  t.reasoning += r.reasoning
  t.cost += r.cost ?? 0
  t.estimated ||= r.estimated
}

export function total(rows: URow[]): Totals {
  const t = zero()
  const runs = new Set<string>()
  const calls = new Set<string>()
  for (const r of rows) {
    add(t, r)
    if (r.runId !== null) runs.add(r.runId)
    else if (r.callId !== null) calls.add(r.callId)
  }
  t.runs = runs.size
  t.calls = calls.size
  return t
}

export function tokens(n: number) {
  if (n < 1000) return String(Math.round(n))
  if (n < 1_000_000) return `${Math.round(n / 1000)}k`
  if (n < 1_000_000_000) return `${(n / 1_000_000).toFixed(n < 10_000_000 ? 1 : 0).replace(/\.0$/, "")}M`
  return `${(n / 1_000_000_000).toFixed(n < 10_000_000_000 ? 1 : 0).replace(/\.0$/, "")}B`
}

export function ticks(max: number): { top: number; ticks: number[] } {
  if (max <= 0) return { top: 1, ticks: [0] }
  const pow = 10 ** Math.floor(Math.log10(max / 4))
  const step = [1, 2, 2.5, 5, 10].map((m) => m * pow).find((st) => max / st <= 4) ?? 10 * pow
  const top = Math.ceil(max / step) * step
  const out = []
  for (let i = 0; i * step <= top + step / 1e6; i++) out.push(i * step)
  return { top, ticks: out }
}

export const usd = (n: number) => (n >= 100 ? `$${Math.round(n).toLocaleString()}` : `$${n.toFixed(2)}`)
export const format = (n: number, m: Metric) => (m === "cost" ? usd(n) : tokens(n))

export function purposeOf(d: Pick<TokenData, "threads">, r: Pick<URow, "runId" | "threadId" | "runKind">): Purpose {
  if (r.runId === null) return r.runKind === "window" ? "window" : "title"
  const t = r.threadId === null ? undefined : d.threads[r.threadId]
  if (t?.kind === "review") return t.taskType === "summary" ? "summary" : "review"
  if (r.runKind === "compact") return "compaction"
  if (t?.groupName) return "group"
  return t?.taskType === "scratch" ? "scratch" : "task"
}

export function ownerOf(d: Pick<TokenData, "threads">, threadId: string) {
  const t = d.threads[threadId]
  return t?.kind === "review" && t.parentId ? t.parentId : threadId
}

function collect<K, V>(items: ReadonlyArray<V>, keyOf: (v: V) => K): Map<K, V[]> {
  const m = new Map<K, V[]>()
  for (const v of items) {
    const k = keyOf(v)
    const g = m.get(k)
    if (g) g.push(v)
    else m.set(k, [v])
  }
  return m
}

export const groupBy = <K extends string>(rows: URow[], key: (r: URow) => K, metric: Metric): { key: K; totals: Totals }[] =>
  [...collect(rows, key)].map(([k, g]) => ({ key: k, totals: total(g) })).toSorted((a, b) => value(b.totals, metric) - value(a.totals, metric))

export function byDay(d: TokenData, rows: URow[], days: number[]): { day: number; parts: Record<Purpose, Totals> }[] {
  const out = days.map((day) => ({ day, parts: perPurpose(zero) }))
  for (const r of rows) {
    let i = days.length - 1
    while (i > 0 && (days[i] ?? 0) > r.at) i--
    const slot = out[i]
    if (i < 0 || r.at < (days[0] ?? 0) || slot === undefined) continue
    add(slot.parts[purposeOf(d, r)], r)
  }
  return out
}

export interface TaskUsage {
  taskId: string
  totals: Totals
  parts: Partial<Record<Purpose, Totals>>
  models: { model: string; totals: Totals }[]
}

export function byTask(d: TokenData, rows: URow[], metric: Metric): TaskUsage[] {
  const own = collect(
    rows.filter((r): r is URow & { threadId: string } => r.runId !== null && r.threadId !== null),
    (r) => ownerOf(d, r.threadId),
  )
  return [...own]
    .map(([taskId, all]) => {
      const parts: Partial<Record<Purpose, Totals>> = {}
      for (const p of PURPOSES) {
        const of = all.filter((r) => purposeOf(d, r) === p)
        if (of.length) parts[p] = total(of)
      }
      return { taskId, totals: total(all), parts, models: groupBy(all, (r) => r.model, metric).map((g) => ({ model: g.key, totals: g.totals })) }
    })
    .toSorted((a, b) => value(b.totals, metric) - value(a.totals, metric))
}

export interface TaskReviews {
  taskId: string
  rounds: URound[]
  model: string | null
  serious: number
  minorNoted: boolean
  followUps: number
}

export function reviewsByTask(d: TokenData): TaskReviews[] {
  return [...collect(d.reviews, (r) => r.taskId)].map(([taskId, rs]) => {
    const rounds = d.rounds.filter((r) => r.taskId === taskId).toSorted((a, b) => a.round - b.round)
    const firstMinor = rs.find((r) => r.minorNoted)?.at
    return {
      taskId,
      rounds,
      model: d.threads[taskId]?.model ?? null,
      serious: rs.reduce((n, r) => n + r.serious, 0),
      minorNoted: firstMinor !== undefined,
      followUps: firstMinor === undefined ? 0 : d.followUps.filter((f) => f.createdBy === taskId && f.at > firstMinor).length,
    }
  })
}

export interface ReviewSummary {
  reviews: number
  withIssues: number
  serious: number
  minor: number
  minorListed: number
  minorNoted: number
  tasks: number
  firstPassed: number
  roundsWithIssues: number
  minorTasks: number
  minorTasksFollowedUp: number
  followUps: number
}

export const summarise = (reviews: UReview[], tasks: TaskReviews[]): ReviewSummary => ({
  reviews: reviews.length,
  withIssues: reviews.filter((r) => r.verdict === "issues").length,
  serious: reviews.reduce((n, r) => n + r.serious, 0),
  minor: reviews.reduce((n, r) => n + (r.minor ?? 0), 0),
  minorListed: reviews.filter((r) => r.minor !== null).length,
  minorNoted: reviews.filter((r) => r.minorNoted).length,
  tasks: tasks.length,
  firstPassed: tasks.filter((t) => t.rounds[0]?.verdict === "pass").length,
  roundsWithIssues: tasks.reduce((n, t) => n + t.rounds.filter((r) => r.verdict === "issues").length, 0),
  minorTasks: tasks.filter((t) => t.minorNoted).length,
  minorTasksFollowedUp: tasks.filter((t) => t.followUps > 0).length,
  followUps: tasks.reduce((n, t) => n + t.followUps, 0),
})

export const byImplementer = (d: TokenData, tasks: TaskReviews[]) =>
  [...collect(tasks, (t) => t.model ?? "Unknown")]
    .map(([model, ts]) => ({
      model,
      summary: summarise(
        ts.flatMap((t) => d.reviews.filter((r) => r.taskId === t.taskId)),
        ts,
      ),
    }))
    .toSorted((a, b) => b.summary.tasks - a.summary.tasks)

export const byReviewer = (reviews: UReview[]) =>
  [...collect(reviews, (r) => r.reviewer)]
    .map(([reviewer, rs]) => ({ reviewer, summary: summarise(rs, []) }))
    .toSorted((a, b) => b.summary.reviews - a.summary.reviews)

export interface IssueCell {
  tasks: number
  reviews: number
  withIssues: number
  serious: number
}

export interface IssueRow {
  model: string
  all: IssueCell
  byEffort: Record<string, IssueCell>
}

export const DEFAULT_EFFORT = "default"
const EFFORT_ORDER = ["minimal", "low", "medium", "high", "xhigh", "max"]
const effortRank = (e: string) => (e === DEFAULT_EFFORT ? Infinity : EFFORT_ORDER.includes(e) ? EFFORT_ORDER.indexOf(e) : EFFORT_ORDER.length)
type Acc = { tasks: Set<string>; reviews: number; withIssues: number; serious: number }
const acc = (): Acc => ({ tasks: new Set(), reviews: 0, withIssues: 0, serious: 0 })
export const effortLabel = (e: string) => (e === DEFAULT_EFFORT ? "Default" : e)
export const implementerOf = (d: Pick<TokenData, "threads">, r: UReview) => r.taskModel ?? d.threads[r.taskId]?.model ?? "Unknown"

export function issuesByModelAndEffort(d: Pick<TokenData, "threads">, reviews: UReview[]): { efforts: string[]; models: IssueRow[]; total: IssueRow } {
  const cell = (a: Acc): IssueCell => ({ tasks: a.tasks.size, reviews: a.reviews, withIssues: a.withIssues, serious: a.serious })
  const rows = new Map<string, { all: Acc; byEffort: Map<string, Acc> }>()
  const overall = { all: acc(), byEffort: new Map<string, Acc>() }
  const put = (a: Acc, r: UReview) => {
    a.tasks.add(r.taskId)
    a.reviews++
    if (r.verdict === "issues") a.withIssues++
    a.serious += r.serious
  }
  for (const r of reviews) {
    const model = implementerOf(d, r)
    const effort = r.effort?.trim() || DEFAULT_EFFORT
    let row = rows.get(model)
    if (!row) rows.set(model, (row = { all: acc(), byEffort: new Map() }))
    for (const g of [row, overall]) {
      put(g.all, r)
      let a = g.byEffort.get(effort)
      if (!a) g.byEffort.set(effort, (a = acc()))
      put(a, r)
    }
  }
  const efforts = [...overall.byEffort.keys()].toSorted((a, b) => effortRank(a) - effortRank(b) || a.localeCompare(b))
  const out = (model: string, g: { all: Acc; byEffort: Map<string, Acc> }): IssueRow => ({
    model,
    all: cell(g.all),
    byEffort: Object.fromEntries([...g.byEffort].map(([e, a]) => [e, cell(a)])),
  })
  const models = [...rows]
    .map(([m, g]) => out(m, g))
    .toSorted((a, b) => b.all.serious - a.all.serious || b.all.reviews - a.all.reviews || a.model.localeCompare(b.model))
  return { efforts, models, total: out("All models", overall) }
}
