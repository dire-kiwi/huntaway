import type { Item, NewEvent, RequestResolution, SubagentState, ThreadMetadata, ThreadRequest, Timestamp, ToolKind, ToolStatus } from "@huntaway/contracts"
import { HashMap, Option } from "effect"
import { ItemMeta } from "../../threads/model.ts"
import type { ToolResultBlock } from "./lines.ts"
import { sameJson, str } from "./tools.ts"

export { ItemMeta }

export interface Call {
  readonly item: string
  readonly callId: string
  readonly kind: ToolKind
  readonly status: ToolStatus
  readonly title: string | undefined
  readonly hasResult: boolean
  readonly subagent: SubagentState | undefined
  readonly model: string | undefined
  readonly parentRaw: string | null
  readonly session: string | undefined
  readonly input: unknown
  readonly metadata: ThreadMetadata | undefined
  readonly subagentTask: string | undefined
  readonly shownTasks: ReadonlyArray<string>
}

export type Job = { readonly agent: string } | "shown"

export interface EarlyResult {
  readonly writeNo: number
  readonly at: Timestamp
  readonly block: ToolResultBlock
  readonly meta: Readonly<Record<string, unknown>>
  readonly parentRaw: string | null
  readonly session: string | undefined
}

export interface WaitingPrompt {
  readonly request: string
  readonly input: unknown
  readonly linked: boolean
}

export interface TranslatorState {
  readonly calls: HashMap.HashMap<string, Call>
  readonly byCall: HashMap.HashMap<string, ReadonlyArray<string>>
  readonly jobs: HashMap.HashMap<string, Job>
  readonly requests: HashMap.HashMap<string, ThreadRequest>
  readonly compaction: HashMap.HashMap<string, string>
  readonly session: string | undefined
  readonly lastText: string | null
  readonly early: HashMap.HashMap<string, ReadonlyArray<EarlyResult>>
  readonly waitingPrompts: HashMap.HashMap<string, ReadonlyArray<WaitingPrompt>>
}

export const emptyState: TranslatorState = {
  calls: HashMap.empty(),
  byCall: HashMap.empty(),
  jobs: HashMap.empty(),
  requests: HashMap.empty(),
  compaction: HashMap.empty(),
  session: undefined,
  lastText: null,
  early: HashMap.empty(),
  waitingPrompts: HashMap.empty(),
}

export interface TranslateWarning {
  readonly code: string
  readonly text: string
}

export const get = <V>(map: HashMap.HashMap<string, V>, key: string): V | undefined => Option.getOrUndefined(HashMap.get(map, key))
export const sameSession = (a: string | undefined, b: string | undefined): boolean => a === undefined || b === undefined || a === b

export const callMeta = (c: Call): ItemMeta => ({
  ...(c.callId !== c.item ? { call_id: c.callId } : {}),
  ...(c.session === undefined ? {} : { session: c.session }),
  ...(c.subagentTask === undefined ? {} : { subagent_task: c.subagentTask }),
  ...(c.shownTasks.length > 0 ? { shown_tasks: c.shownTasks } : {}),
})

export class Draft {
  s: TranslatorState
  readonly events: Array<NewEvent> = []
  readonly metas = new Map<string, ItemMeta>()
  readonly warnings: Array<TranslateWarning> = []

  constructor(state: TranslatorState) {
    this.s = state
  }

  warn(code: string, text: string): void {
    this.warnings.push({ code, text })
  }

  noteItem(item: Item): void {
    const parent = item.parent_id ?? ""
    this.s = { ...this.s, compaction: item.type === "compaction" ? HashMap.set(this.s.compaction, parent, item.id) : HashMap.remove(this.s.compaction, parent) }
  }

  add(item: Item): void {
    this.noteItem(item)
    this.events.push({ type: "item.added", item })
  }

  update(id: string, patch: Readonly<Record<string, unknown>>): void {
    this.events.push({ type: "item.updated", item_id: id, patch })
  }

  setMeta(id: string, meta: ItemMeta): void {
    if (Object.keys(meta).length > 0) this.metas.set(id, meta)
  }

  open(request: ThreadRequest): void {
    this.s = { ...this.s, requests: HashMap.set(this.s.requests, request.id, request) }
    this.events.push({ type: "request.opened", request })
  }

  call(item: string): Call | undefined {
    return get(this.s.calls, item)
  }

  callsWith(callId: string): ReadonlyArray<Call> {
    return (get(this.s.byCall, callId) ?? []).flatMap((id) => {
      const c = this.call(id)
      return c === undefined ? [] : [c]
    })
  }

  putCall(c: Call): void {
    const was = this.call(c.item)
    const byCall = was === undefined ? HashMap.set(this.s.byCall, c.callId, [...(get(this.s.byCall, c.callId) ?? []), c.item]) : this.s.byCall
    this.s = { ...this.s, calls: HashMap.set(this.s.calls, c.item, c), byCall }
    const meta = callMeta(c)
    if (!sameJson(was === undefined ? {} : callMeta(was), meta)) this.setMeta(c.item, meta)
  }

  setJob(task: string, job: Job): void {
    this.s = { ...this.s, jobs: HashMap.set(this.s.jobs, task, job) }
  }

  denied(item: string): boolean {
    for (const r of HashMap.values(this.s.requests)) if (r.tool_call_id === item && r.type !== "question" && r.resolution?.outcome === "deny") return true
    return false
  }

  parentOf(c: Call): string | undefined {
    if (c.parentRaw === null) return undefined
    return this.callsWith(c.parentRaw).find((x) => sameSession(x.session, c.session))?.item ?? c.parentRaw
  }
}

const know = (d: Draft, item: Item, meta: ItemMeta | undefined): void => {
  d.noteItem(item)
  if (item.type === "user_message") d.s = { ...d.s, lastText: null }
  if (item.type !== "tool_call") return
  const parent = item.parent_id === undefined ? undefined : d.call(item.parent_id)
  d.putCall({
    item: item.id,
    callId: meta?.call_id ?? item.id,
    kind: item.kind,
    status: item.status,
    title: item.title,
    hasResult: item.result !== undefined,
    subagent: item.subagent,
    model: str(item.input, "model"),
    parentRaw: parent === undefined ? (item.parent_id ?? null) : parent.callId,
    session: meta?.session,
    input: item.input,
    metadata: item.metadata,
    subagentTask: meta?.subagent_task,
    shownTasks: meta?.shown_tasks ?? [],
  })
  if (meta?.session !== undefined) d.s = { ...d.s, session: meta.session }
  if (meta?.subagent_task !== undefined) d.setJob(meta.subagent_task, { agent: item.id })
  for (const job of meta?.shown_tasks ?? []) d.setJob(job, "shown")
}

const resolved = (d: Draft, id: string, resolution: RequestResolution): void => {
  const r = get(d.s.requests, id)
  if (r !== undefined) d.s = { ...d.s, requests: HashMap.set(d.s.requests, id, { ...r, resolution }) }
}

export const observe = (state: TranslatorState, events: ReadonlyArray<NewEvent>, metas: ReadonlyMap<string, ItemMeta> = new Map()): TranslatorState => {
  const d = new Draft(state)
  for (const e of events) {
    if (e.type === "item.added") know(d, e.item, metas.get(e.item.id))
    else if (e.type === "request.opened") d.s = { ...d.s, requests: HashMap.set(d.s.requests, e.request.id, e.request) }
    else if (e.type === "request.resolved") resolved(d, e.request_id, e.resolution)
  }
  return d.s
}

const writeOf = (id: string): number | undefined => {
  const m = /^legacy:(\d+)/.exec(id)
  return m === null ? undefined : Number(m[1])
}

export const stateFromItems = (
  items: ReadonlyArray<Item>,
  requests: ReadonlyArray<ThreadRequest>,
  meta: (id: string) => ItemMeta | undefined,
): TranslatorState => {
  const d = new Draft({ ...emptyState, requests: HashMap.fromIterable(requests.map((r) => [r.id, r] as const)) })
  for (const item of items) know(d, item, meta(item.id))
  let lastText: string | null = null
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i]
    if (item === undefined || item.type === "user_message" || item.type === "turn_result") break
    if (item.type !== "assistant_message" || item.parent_id !== undefined) continue
    const write = writeOf(item.id)
    const texts: Array<string> = []
    for (let j = i; j >= 0; j--) {
      const it = items[j]
      if (it === undefined || it.type === "user_message" || it.type === "turn_result") break
      if (it.type === "assistant_message" && it.parent_id === undefined && write !== undefined && writeOf(it.id) === write) texts.unshift(it.text)
    }
    lastText = texts.length > 0 ? texts.join("\n") : item.text
    break
  }
  return { ...d.s, lastText }
}
