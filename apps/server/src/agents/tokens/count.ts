import type { Agent } from "@huntaway/contracts"
import { isRecord, parseJson } from "../adapterSupport.ts"
import { add, counts, countsEqual, countsFromClaude, countsFromCodex, covers, fed, field, int, minus, sorted, total } from "./counts.ts"
import type { ByModel, Counts } from "./counts.ts"

export interface Counted {
  runtime: Agent
  models: ByModel
  session: string | null
  snapshot: ByModel
  tail: ByModel
  estimated: boolean
}

export const counted = (runtime: Agent): Counted => ({ runtime, models: {}, session: null, snapshot: {}, tail: {}, estimated: false })

export interface Before {
  readonly totals: ByModel
  readonly tail: ByModel
}

export type Earlier = (key: string) => Before | null

const isEmpty = (m: object) => Object.keys(m).length === 0
const copy = (m: ByModel): ByModel => Object.fromEntries(Object.entries(m).map(([k, c]) => [k, { ...c }]))

const at = (m: ByModel, k: string): Counts => (m[k] ??= counts())

const requestUsage = (v: unknown): readonly [string, string, Counts] | null => {
  const m = field(v, "message")
  const [model, id] = [field(m, "model"), field(m, "id")]
  if (typeof model !== "string" || model.startsWith("<") || typeof id !== "string") return null
  const u = field(m, "usage")
  const creation = field(u, "cache_creation")
  return [
    id,
    model,
    counts({
      input: int(field(u, "input_tokens")),
      output: int(field(u, "output_tokens")),
      cache_read: int(field(u, "cache_read_input_tokens")),
      cache_write: int(field(u, "cache_creation_input_tokens")),
      cache_write_1h: int(field(creation, "ephemeral_1h_input_tokens")),
      cache_write_5m: int(field(creation, "ephemeral_5m_input_tokens")),
    }),
  ]
}

const addRequest = (requests: Map<string, readonly [string, Counts]>, v: unknown) => {
  if (field(v, "type") !== "assistant") return
  const r = requestUsage(v)
  if (r === null) return
  const [id, model, c] = r
  const have = requests.get(id)
  if (have !== undefined) have[1].output = Math.max(have[1].output, c.output)
  else requests.set(id, [model, c])
}

const finishRequests = (requests: Map<string, readonly [string, Counts]>): Map<string, readonly [string, Counts]> => {
  for (const [id, [, c]] of requests) if (total(c) <= 0) requests.delete(id)
  return new Map([...requests].toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
}

const tailWasLost = (totals: ByModel, withTail: ByModel, without: ByModel, made: Map<string, readonly [string, Counts]>, out: Counted): boolean => {
  const tailModels = Object.keys(withTail).filter((m) => {
    const [w, t] = [without[m], withTail[m]]
    return w === undefined || t === undefined || !countsEqual(w, t)
  })
  const zero = counts()
  const fedSince = (from: ByModel) => tailModels.reduce((sum, m) => sum + fed(minus(totals[m] ?? zero, from[m] ?? zero)), 0)
  const [fromWith, fromWithout] = [fedSince(withTail), fedSince(without)]
  let f = 0
  for (const [m, c] of made.values()) if (tailModels.includes(m)) f += fed(c)
  if (f !== fromWith && f !== fromWithout) out.estimated = true
  return Math.abs(fromWithout - f) < Math.abs(fromWith - f)
}

export const claudeLineCounts = (line: string): boolean => line.includes('"assistant"') || line.includes('"result"') || line.includes('"init"')

export const countClaude = (lines: Iterable<string>, earlier: Earlier): Counted => {
  const counter = claudeCounter(earlier)
  for (const line of lines) counter.line(line)
  return counter.done()
}

export const claudeCounter = (earlier: Earlier): { readonly line: (line: string) => void; readonly done: () => Counted } => {
  const out = counted("claude")
  let session: string | null = null
  let baseSession: string | null = null
  let haveBase = false
  let withoutTail: ByModel | null = null
  let since = new Map<string, readonly [string, Counts]>()
  const line = (text: string): void => {
    const assistant = text.includes('"assistant"')
    if (!text.includes('"result"') && !text.includes('"init"')) {
      if (assistant) addRequest(since, parseJson(text))
      return
    }
    const v = parseJson(text)
    const type = field(v, "type")
    if (type === "assistant") {
      addRequest(since, v)
      return
    }
    if (type === "system" && field(v, "subtype") === "init") {
      const id = field(v, "session_id")
      if (typeof id === "string") session = id
      return
    }
    if (type !== "result") return
    const usage = field(v, "modelUsage")
    if (!isRecord(usage) || isEmpty(usage)) return
    const made = finishRequests(since)
    since = new Map()
    const resultSession = field(v, "session_id")
    const sid: string | null = typeof resultSession === "string" ? resultSession : session
    if (!haveBase || baseSession !== sid) {
      const before: Before = (sid !== null ? earlier(sid) : null) ?? { totals: {}, tail: {} }
      if (!isEmpty(before.tail)) {
        const t = copy(before.totals)
        for (const [m, tail] of Object.entries(before.tail)) if (t[m] !== undefined) t[m] = minus(t[m], tail)
        for (const [m, c] of Object.entries(t)) if (total(c) <= 0) delete t[m]
        withoutTail = t
      } else withoutTail = null
      out.snapshot = copy(before.totals)
      baseSession = sid
      haveBase = true
    }
    const totals: ByModel = {}
    for (const m of Object.keys(usage).toSorted()) totals[m] = countsFromClaude(usage[m])
    const covered = (before: ByModel) => Object.entries(before).every(([m, b]) => totals[m] !== undefined && covers(totals[m], b))
    const t = withoutTail
    withoutTail = null
    if (t !== null && covered(t) && (!covered(out.snapshot) || tailWasLost(totals, out.snapshot, t, made, out))) out.snapshot = t
    else if (!covered(out.snapshot)) out.snapshot = {}
    for (const [model, n] of Object.entries(totals)) add(at(out.models, model), minus(n, out.snapshot[model] ?? counts()))
    out.snapshot = totals
    out.session = sid
  }
  const done = (): Counted => {
    const requests = finishRequests(since)
    if (requests.size > 0 && !haveBase) {
      const before = session !== null ? earlier(session) : null
      if (before !== null) {
        out.snapshot = copy(before.totals)
        out.tail = copy(before.tail)
      }
      out.session = session
    }
    for (const [model, c] of requests.values()) {
      out.estimated = true
      add(at(out.models, model), c)
      add(at(out.snapshot, model), c)
      add(at(out.tail, model), c)
    }
    for (const [m, c] of Object.entries(out.models)) if (!(total(c) > 0 || c.cost > 0)) delete out.models[m]
    out.models = sorted(out.models)
    out.snapshot = sorted(out.snapshot)
    out.tail = sorted(out.tail)
    return out
  }
  return { line, done }
}

export const codexLineCounts = (line: string): boolean =>
  line.includes("collabAgentToolCall") || line.includes("subAgentActivity") || line.includes("thread/tokenUsage/updated") || line.includes("huntaway/model")

const started = (m: unknown) => (typeof m === "string" && m !== "" ? m : null)

export const countCodex = (lines: Iterable<string>, runModel: string, earlier: Earlier): Counted => {
  const out = counted("codex")
  let model = runModel
  const models = new Map<string, string>()
  const used: Array<readonly [string, Counts]> = []
  for (const line of lines) {
    if (!codexLineCounts(line)) continue
    const v = parseJson(line)
    if (v === undefined) continue
    const p = field(v, "params") ?? {}
    const method = field(v, "method")
    if (method === "huntaway/model") {
      const m = started(field(p, "model"))
      if (m !== null) model = m
      continue
    }
    const item = field(p, "item") ?? {}
    const itemType = field(item, "type")
    if (itemType === "collabAgentToolCall" && field(item, "tool") === "spawnAgent") {
      const m = started(field(item, "model"))
      const receivers = field(item, "receiverThreadIds")
      if (m !== null && Array.isArray(receivers)) for (const t of receivers) if (typeof t === "string") models.set(t, m)
      continue
    }
    if (itemType === "subAgentActivity") {
      const [m, thread] = [started(field(item, "model")), field(item, "agentThreadId")]
      if (typeof thread === "string" && m !== null) models.set(thread, m)
      continue
    }
    if (method !== "thread/tokenUsage/updated") continue
    const thread = field(p, "threadId")
    if (typeof thread !== "string") continue
    const usage = field(p, "tokenUsage")
    const [tot, last] = [countsFromCodex(field(usage, "total")), countsFromCodex(field(usage, "last"))]
    if (!(thread in out.snapshot)) {
      const before = earlier(thread)?.totals[thread]
      if (before !== undefined) out.snapshot[thread] = { ...before }
    }
    const before = out.snapshot[thread]
    const added = before !== undefined ? (covers(tot, before) ? minus(tot, before) : last) : total(tot) === total(last) ? tot : last
    used.push([thread, added])
    out.snapshot[thread] = tot
  }
  for (const [thread, added] of used) add(at(out.models, models.get(thread) ?? model), added)
  for (const [m, c] of Object.entries(out.models)) if (!(total(c) > 0)) delete out.models[m]
  out.models = sorted(out.models)
  out.snapshot = sorted(out.snapshot)
  return out
}

export const countAcp = (lines: Iterable<string>, runModel: string): Counted => ({ ...countCodex(lines, runModel, () => null), runtime: "acp" })

export const startedThread = (lines: Iterable<string>): string | null => {
  for (const l of lines) {
    if (!l.includes("thread/started")) continue
    const id = field(field(field(parseJson(l), "params"), "thread"), "id")
    if (typeof id === "string") return id
  }
  return null
}

export const rolloutModel = (lines: Iterable<string>): string | null => {
  for (const l of lines) {
    if (!l.includes('"turn_context"')) continue
    const m = field(field(parseJson(l), "payload"), "model")
    if (typeof m === "string") return m
  }
  return null
}
