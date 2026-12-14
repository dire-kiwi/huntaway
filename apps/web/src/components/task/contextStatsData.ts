export type CompactSource = "auto" | "user" | "idle"

export interface CTurn {
  at: number
  taskId: string
  tokens: number
  startTokens: number | null
  maxTokens: number | null
  cost: number | null
}

export interface CCompaction {
  at: number
  taskId: string
  source: CompactSource
  tokens: number | null
  postTokens: number | null
  durationMs: number | null
}

export const SOURCE_LABEL: Record<CompactSource, string> = { idle: "Idle", user: "/compact", auto: "Agent's own" }
export const SOURCE_HINT: Record<CompactSource, string> = {
  idle: "The board compacted the session after it sat idle",
  user: "Someone sent /compact",
  auto: "The agent compacted by itself as its context filled up",
}

export const BUCKET_EDGES = [25_000, 50_000, 100_000, 150_000, 200_000, 300_000, 500_000, 750_000]
export const LIMITS = [50_000, 100_000, 150_000, 200_000, 300_000, 500_000]

export function tokens(n: number) {
  if (n < 1000) return String(Math.round(n))
  if (n < 1_000_000) return `${Math.round(n / 1000)}k`
  return `${(n / 1_000_000).toFixed(n < 10_000_000 ? 1 : 0).replace(/\.0$/, "")}M`
}

export function percentile(values: number[], p: number): number | null {
  if (!values.length) return null
  const sorted = values.toSorted((a, b) => a - b)
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(p * sorted.length) - 1))] ?? null
}

export interface Bucket {
  from: number
  to: number | null
  turns: number
  cost: number
}

export function histogram(turns: CTurn[]): Bucket[] {
  const edges = [0, ...BUCKET_EDGES]
  const out: Bucket[] = edges.map((from, i) => ({ from, to: edges[i + 1] ?? null, turns: 0, cost: 0 }))
  for (const t of turns) {
    let i = edges.length - 1
    while (i > 0 && t.tokens < (edges[i] ?? 0)) i--
    const bucket = out[i]
    if (!bucket) continue
    bucket.turns++
    bucket.cost += t.cost ?? 0
  }
  return out
}

export interface LimitRow {
  limit: number
  turns: number
  share: number
  cost: number
  costShare: number
  tasks: number
  compactions: number
}

export function limitRows(turns: CTurn[], compactions: CCompaction[], limits = LIMITS): LimitRow[] {
  const total = turns.length
  const totalCost = turns.reduce((s, t) => s + (t.cost ?? 0), 0)
  return limits.map((limit) => {
    const past = turns.filter((t) => t.tokens > limit)
    const cost = turns.filter((t) => (t.startTokens ?? 0) > limit).reduce((s, t) => s + (t.cost ?? 0), 0)
    return {
      limit,
      turns: past.length,
      share: total ? past.length / total : 0,
      cost,
      costShare: totalCost ? cost / totalCost : 0,
      tasks: new Set(past.map((t) => t.taskId)).size,
      compactions: compactions.filter((c) => c.source !== "auto" && (c.tokens ?? 0) > limit).length,
    }
  })
}

export interface TaskContext {
  taskId: string
  turns: number
  peak: number
  last: number | null
  compactions: number
  cost: number
}

export function byTask(turns: CTurn[], compactions: CCompaction[]): TaskContext[] {
  const m = new Map<string, TaskContext>()
  const get = (id: string) => {
    let t = m.get(id)
    if (!t) m.set(id, (t = { taskId: id, turns: 0, peak: 0, last: null, compactions: 0, cost: 0 }))
    return t
  }
  for (const t of turns.toSorted((a, b) => a.at - b.at)) {
    const r = get(t.taskId)
    r.turns++
    r.peak = Math.max(r.peak, t.tokens)
    r.last = t.tokens
    r.cost += t.cost ?? 0
  }
  for (const c of compactions) {
    const r = get(c.taskId)
    r.compactions++
    r.peak = Math.max(r.peak, c.tokens ?? 0)
  }
  return [...m.values()].toSorted((a, b) => b.peak - a.peak)
}
