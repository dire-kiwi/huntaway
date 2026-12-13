import type { Item, NewEvent, SubagentState, SubagentStatus, Timestamp, ToolCall, ToolStatus } from "@huntaway/contracts"
import { BOARD_SERVER_NAMES } from "@huntaway/shared"
import { HashMap, HashSet, Option } from "effect"
import type { ItemMeta } from "../../threads/model.ts"
import { isRecord } from "../adapterSupport.ts"
import { makeTurnResult, RESULT_MAX_BYTES, sameJson, toolFields, truncate, uint } from "../claude/tools.ts"
import { field, ownThread, shownAtStart, strField, subagentId, toolOutput, toolUse } from "./items.ts"
import type { CodexLine } from "./lines.ts"

interface Placed {
  readonly call: ToolCall
  readonly pos: number
}

export interface CodexState {
  readonly calls: HashMap.HashMap<string, Placed>
  readonly others: HashSet.HashSet<string>
  readonly next: number
}

export const emptyState: CodexState = { calls: HashMap.empty(), others: HashSet.empty(), next: 0 }

export interface CodexLineContext {
  readonly session: string | null
  readonly compact: boolean
  readonly at: Timestamp
  readonly writeNo: number
  readonly stopping: boolean
  readonly sawResult: boolean
}

export type CodexEffect =
  | { readonly _tag: "SessionStarted"; readonly sessionId: string }
  | { readonly _tag: "TurnStarted"; readonly turnId: string }
  | { readonly _tag: "TurnEnded"; readonly error: string | null; readonly interrupted: boolean; readonly usageLimit: boolean }
  | { readonly _tag: "PreviewReset" }
  | { readonly _tag: "PreviewText"; readonly text: string }
  | { readonly _tag: "Working" }
  | { readonly _tag: "SubagentEnded"; readonly id: string; readonly status: SubagentStatus; readonly summary: string | null }
  | { readonly _tag: "Notice"; readonly text: string; readonly detail: string | null }
  | { readonly _tag: "RateLimits"; readonly rateLimits: unknown }
  | { readonly _tag: "TokenUsage"; readonly params: unknown }
  | { readonly _tag: "Compacted"; readonly trigger: "manual" | "auto" }
  | { readonly _tag: "ToolDone" }
  | { readonly _tag: "Echoed"; readonly uuid: string }
  | { readonly _tag: "BoardToolsRefused" }

export interface TranslateWarning {
  readonly code: string
  readonly text: string
}

export interface Translated {
  readonly state: CodexState
  readonly events: ReadonlyArray<NewEvent>
  readonly metas: ReadonlyMap<string, ItemMeta>
  readonly effects: ReadonlyArray<CodexEffect>
  readonly warnings: ReadonlyArray<TranslateWarning>
}

const DESCRIPTION_MAX = 200
const textOf = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined)
const has = (v: unknown, key: string): boolean => isRecord(v) && key in v

const apply = (s: CodexState, e: NewEvent): CodexState => {
  if (e.type === "item.added") {
    const item = e.item
    const was = Option.getOrUndefined(HashMap.get(s.calls, item.id))
    const known = was !== undefined || HashSet.has(s.others, item.id)
    const pos = was?.pos ?? s.next
    const next = known ? s.next : s.next + 1
    return item.type === "tool_call"
      ? { calls: HashMap.set(s.calls, item.id, { call: item, pos }), others: HashSet.remove(s.others, item.id), next }
      : { calls: HashMap.remove(s.calls, item.id), others: HashSet.add(s.others, item.id), next }
  }
  if (e.type === "item.updated") {
    const was = Option.getOrUndefined(HashMap.get(s.calls, e.item_id))
    if (was !== undefined) return { ...s, calls: HashMap.set(s.calls, e.item_id, { call: patchedCall(was.call, e.patch), pos: was.pos }) }
  }
  return s
}

const patchedCall = (call: ToolCall, patch: Readonly<Record<string, unknown>>): ToolCall => {
  const next: Record<string, unknown> = { ...call }
  for (const [k, v] of Object.entries(patch)) {
    if (k === "id" || k === "type") continue
    if (v === null) Reflect.deleteProperty(next, k)
    else next[k] = v
  }
  return { ...call, ...next, id: call.id, type: "tool_call" }
}

export const observe = (state: CodexState, events: ReadonlyArray<NewEvent>): CodexState => events.reduce(apply, state)
export const stateFromItems = (items: ReadonlyArray<Item>): CodexState =>
  observe(
    emptyState,
    items.map((item): NewEvent => ({ type: "item.added", item })),
  )

const openCalls = (s: CodexState): ReadonlyArray<string> =>
  [...HashMap.values(s.calls)]
    .filter((p) => p.call.parent_id === undefined && (p.call.status === "running" || p.call.status === "pending") && p.call.kind !== "subagent")
    .toSorted((a, b) => a.pos - b.pos)
    .map((p) => p.call.id)

class Out {
  s: CodexState
  readonly ctx: CodexLineContext
  readonly events: Array<NewEvent> = []
  readonly metas = new Map<string, ItemMeta>()
  readonly effects: Array<CodexEffect> = []
  readonly warnings: Array<TranslateWarning> = []

  constructor(state: CodexState, ctx: CodexLineContext) {
    this.s = state
    this.ctx = ctx
  }

  private push(e: NewEvent): void {
    this.events.push(e)
    this.s = apply(this.s, e)
  }

  has(id: string): boolean {
    return HashMap.has(this.s.calls, id) || HashSet.has(this.s.others, id)
  }

  call(id: string): ToolCall | undefined {
    return Option.getOrUndefined(HashMap.get(this.s.calls, id))?.call
  }

  add(item: Item): void {
    this.push({ type: "item.added", item })
  }

  update(id: string, patch: Readonly<Record<string, unknown>>): void {
    const it: Readonly<Record<string, unknown>> | undefined = this.call(id)
    if (it === undefined) return
    const changes = Object.entries(patch).filter(([k, v]) => k !== "id" && k !== "type" && (v === null ? k in it : !sameJson(it[k], v)))
    if (changes.length > 0) this.push({ type: "item.updated", item_id: id, patch: Object.fromEntries(changes) })
  }
}

const isWaitTool = (name: string): boolean =>
  name.startsWith("mcp__") && name.endsWith("__wait") && name.length >= 11 && BOARD_SERVER_NAMES.includes(name.slice(5, name.length - 6))

export const numbered = (line: CodexLine): boolean => line._tag === "Notification" && (line.method === "turn/completed" || line.method === "thread/compacted")

export const translate = (state: CodexState, line: CodexLine, ctx: CodexLineContext): Translated => {
  const out = new Out(state, ctx)
  if (line._tag === "Echo" && line.uuid !== null) out.effects.push({ _tag: "Echoed", uuid: line.uuid })
  else if (line._tag === "BoardTools" && line.dynamic === false) out.effects.push({ _tag: "BoardToolsRefused" })
  else if (line._tag === "Notification") notification(out, line.method, line.params, line.emittedAtMs)
  return { state: out.s, events: out.events, metas: out.metas, effects: out.effects, warnings: out.warnings }
}

const subAgentOf = (src: unknown): unknown => (has(src, "subAgent") ? field(src, "subAgent") : field(src, "subagent"))

const notification = (out: Out, method: string, p: unknown, emittedAtMs: number | null): void => {
  const ctx = out.ctx
  const own = ownThread(p, ctx.session)
  switch (method) {
    case "thread/started": {
      const thread = field(p, "thread")
      const id = strField(thread, "id")
      const src = field(thread, "source")
      const sub = has(src, "subAgent") || has(src, "subagent")
      const sender = strField(thread, "parentThreadId") ?? strField(field(subAgentOf(src), "thread_spawn"), "parent_thread_id")
      if (id !== null && sender === null && !sub && ctx.session !== id) out.effects.push({ _tag: "SessionStarted", sessionId: id })
      break
    }
    case "turn/started":
      if (own) {
        const turn = strField(field(p, "turn"), "id")
        if (turn !== null) out.effects.push({ _tag: "TurnStarted", turnId: turn })
        out.effects.push({ _tag: "PreviewReset" })
      }
      break
    case "item/agentMessage/delta": {
      const t = strField(p, "delta")
      if (own && t !== null) out.effects.push({ _tag: "PreviewText", text: t })
      return
    }
    case "item/started": {
      const item = field(p, "item")
      const kind = strField(item, "type") ?? ""
      const tu = toolUse(item)
      if (own && (kind === "collabAgentToolCall" || (tu !== null && !isWaitTool(tu[0])))) out.effects.push({ _tag: "Working" })
      if (kind === "agentMessage" && own) out.effects.push({ _tag: "PreviewReset" })
      break
    }
    case "item/completed": {
      const kind = strField(field(p, "item"), "type") ?? ""
      if ((kind === "agentMessage" || kind === "plan") && own) out.effects.push({ _tag: "PreviewReset" })
      break
    }
    case "error":
      if (field(p, "willRetry") === true)
        out.effects.push({ _tag: "Notice", text: `Codex: ${strField(field(p, "error"), "message") ?? "error"} (retrying)`, detail: null })
      return
    case "warning": {
      const m = strField(p, "message")
      if (m !== null) out.effects.push({ _tag: "Notice", text: `Codex: ${m}`, detail: null })
      return
    }
    case "mcpServer/startupStatus/updated":
      if (field(p, "status") === "failed")
        out.effects.push({ _tag: "Notice", text: `MCP server ${strField(p, "name") ?? "?"} failed to start`, detail: strField(p, "error") })
      return
    case "account/rateLimits/updated":
      out.effects.push({ _tag: "RateLimits", rateLimits: field(p, "rateLimits") })
      return
    case "thread/tokenUsage/updated":
      out.effects.push({ _tag: "TokenUsage", params: p })
      return
  }
  map(out, method, p, emittedAtMs)
  if (method === "item/completed") {
    const item = field(p, "item")
    const kind = strField(item, "type") ?? ""
    if (kind === "contextCompaction") {
      if (own) out.effects.push({ _tag: "Compacted", trigger: ctx.compact ? "manual" : "auto" })
    } else if (!["agentMessage", "plan", "reasoning"].includes(kind) && toolUse(item) !== null) out.effects.push({ _tag: "ToolDone" })
  } else if (method === "turn/completed" && own) finishTurn(out, field(p, "turn"))
  else if (method === "thread/compacted" && own && ctx.compact) finishTurn(out, { status: "completed" })
}

const map = (out: Out, method: string, p: unknown, emittedAtMs: number | null): void => {
  const ctx = out.ctx
  const own = ownThread(p, ctx.session)
  const threadId = strField(p, "threadId")
  const parent = threadId !== null && !own ? subagentId(threadId) : undefined
  switch (method) {
    case "thread/started": {
      const thread = field(p, "thread")
      const id = strField(thread, "id")
      if (id === null) break
      const spawn = field(subAgentOf(field(thread, "source")), "thread_spawn")
      const sender = strField(thread, "parentThreadId") ?? strField(spawn, "parent_thread_id")
      if (sender !== null) {
        subagentStarted(out, id, sender, {
          prompt: field(thread, "preview"),
          description: field(thread, "agentNickname"),
          title: field(thread, "title"),
          subagent_type: strField(thread, "agentRole") ?? strField(spawn, "agent_role"),
        })
      }
      break
    }
    case "turn/started":
      if (!own && threadId !== null) subagentStatus(out, threadId, "running", null)
      break
    case "item/started": {
      const item = field(p, "item")
      const kind = strField(item, "type") ?? ""
      if (!shownAtStart(kind) || (kind === "collabAgentToolCall" && field(item, "tool") === "spawnAgent")) break
      const id = strField(item, "id")
      const tu = toolUse(item)
      if (id !== null && tu !== null && !out.has(id)) addCall(out, id, tu[0], tu[1], parent)
      break
    }
    case "item/completed":
      completed(out, p, parent)
      break
    case "turn/plan/updated": {
      const steps = field(p, "plan")
      const todos = (Array.isArray(steps) ? steps : []).map((s: unknown) => {
        const st = field(s, "status")
        return { content: field(s, "step"), status: st === "inProgress" ? "in_progress" : st === "completed" ? "completed" : "pending" }
      })
      const turn = strField(p, "turnId") ?? (emittedAtMs !== null && Number.isInteger(emittedAtMs) ? String(emittedAtMs) : "")
      const id = `plan-${threadId ?? ""}-${turn}`
      const fields = toolFields("TodoWrite", { todos })
      if (out.has(id)) out.update(id, { input: fields.input, todos: fields.todos ?? [] })
      else addCall(out, id, "TodoWrite", { todos }, parent, { status: "completed", result: { content: "" } })
      break
    }
    case "turn/completed":
      if (!own) {
        if (threadId === null) break
        const turn = field(p, "turn")
        const st = field(turn, "status")
        subagentStatus(out, threadId, st === "completed" ? "completed" : st === "interrupted" ? "stopped" : "failed", strField(field(turn, "error"), "message"))
      } else {
        for (const id of openCalls(out.s)) out.update(id, { status: "cancelled" })
      }
      break
    case "thread/status/changed":
      if (!own && field(field(p, "status"), "type") === "systemError" && threadId !== null) subagentStatus(out, threadId, "failed", null)
      break
    case "thread/closed":
      if (!own && threadId !== null) subagentStatus(out, threadId, "stopped", null)
      break
  }
}

const addCall = (out: Out, id: string, name: string, input: unknown, parent: string | undefined, extra: Partial<ToolCall> = {}): void => {
  out.add({
    id,
    type: "tool_call",
    ...toolFields(name, input),
    status: "running",
    created_at: out.ctx.at,
    ...extra,
    ...(parent === undefined ? {} : { parent_id: parent }),
  })
}

const put = (out: Out, item: Item): void => {
  if (!out.has(item.id)) out.add(item)
}

const completed = (out: Out, p: unknown, parent: string | undefined): void => {
  const item = field(p, "item")
  const kind = strField(item, "type") ?? ""
  const id = strField(item, "id") ?? ""
  subagentItem(out, p)
  const under = <T extends Item>(it: T): T => (parent === undefined ? it : { ...it, parent_id: parent })
  if (kind === "agentMessage" || kind === "plan") {
    const text = strField(item, "text")
    if (text !== null && text.trim() !== "") put(out, under({ id, type: "assistant_message", text, created_at: out.ctx.at }))
  } else if (kind === "reasoning") {
    const parts = (k: string): ReadonlyArray<string> => {
      const v = field(item, k)
      return Array.isArray(v) ? v.filter((x: unknown): x is string => typeof x === "string") : []
    }
    const text = parts("summary")
    const joined = (text.length > 0 ? text : parts("content")).join("\n\n")
    if (joined.trim() !== "") put(out, under({ id, type: "reasoning", text: joined, created_at: out.ctx.at }))
  } else if (kind === "contextCompaction") {
    put(out, under({ id, type: "compaction", trigger: out.ctx.compact ? "manual" : "auto", created_at: out.ctx.at }))
  } else {
    const tu = toolUse(item)
    if (tu === null) return
    if (!out.has(id)) addCall(out, id, tu[0], tu[1], parent)
    const [text, isError] = toolOutput(item)
    const content = truncate(text, RESULT_MAX_BYTES)
    const exit = field(item, "exitCode")
    const result = {
      content,
      ...(content !== text ? { truncated: true } : {}),
      ...(kind === "commandExecution" && typeof exit === "number" && Number.isInteger(exit) ? { exit_code: exit } : {}),
    }
    const status: ToolStatus = field(item, "status") === "declined" ? "denied" : isError ? "failed" : "completed"
    out.update(id, { status, result })
  }
}

const subagentStarted = (
  out: Out,
  thread: string,
  sender: string | null,
  meta: {
    readonly prompt?: unknown
    readonly description?: unknown
    readonly title?: unknown
    readonly model?: unknown
    readonly subagent_type?: unknown
  },
): void => {
  const ctx = out.ctx
  if (thread === ctx.session) return
  const id = subagentId(thread)
  const parent = sender !== null && sender !== ctx.session ? subagentId(sender) : undefined
  const prompt = typeof meta.prompt === "string" ? meta.prompt : ""
  const title = textOf(meta.title)
  const description = truncate(title ?? (prompt === "" ? (typeof meta.description === "string" ? meta.description : "") : prompt), DESCRIPTION_MAX)
  const had = out.call(id)
  if (had === undefined && out.has(id)) return
  const it: ToolCall = had ?? {
    id,
    type: "tool_call",
    ...toolFields("Agent", { description, prompt, model: meta.model ?? null, subagent_type: meta.subagent_type ?? null, run_in_background: true }),
    status: "running",
    created_at: ctx.at,
    ...(parent === undefined ? {} : { parent_id: parent }),
  }
  const s: { -readonly [K in keyof SubagentState]: SubagentState[K] } = {
    ...(it.subagent ?? { status: "running" }),
    status: it.subagent?.status ?? "running",
    background: true,
  }
  const type = textOf(meta.subagent_type)
  if (type !== undefined) s.agent_type = type
  const model = textOf(meta.model) ?? textOf(field(it.input, "model"))
  if (model !== undefined) s.model = model
  const said: Record<string, unknown> = { ...it.metadata }
  if (description !== "") said["description"] = description
  if (prompt !== "") said["prompt"] = prompt
  const patch: Record<string, unknown> = { subagent: s }
  if (Object.keys(said).length > 0) patch["metadata"] = said
  if (it.status === "running" && it.result === undefined) patch["status"] = "completed"
  if (had === undefined) {
    out.add(patchedCall(it, patch))
    out.metas.set(id, { subagent_task: thread })
  } else out.update(id, patch)
}

const subagentStatus = (out: Out, thread: string, status: SubagentStatus, summary: string | null): void => {
  const id = subagentId(thread)
  const it = out.call(id)
  if (it === undefined) return
  if (status !== "running") out.effects.push({ _tag: "SubagentEnded", id, status, summary: summary === null ? null : truncate(summary, RESULT_MAX_BYTES) })
  const s = it.subagent
  if (s === undefined) return
  const next: { -readonly [K in keyof SubagentState]: SubagentState[K] } = { ...s }
  if (status === "running") {
    next.status = "running"
    delete next.summary
    delete next.ended_at
  } else {
    if (s.status === "running") {
      next.status = status
      next.ended_at ??= out.ctx.at
    }
    if (s.background === true && textOf(summary) !== undefined && summary !== null) next.summary = truncate(summary, RESULT_MAX_BYTES)
  }
  out.update(id, { subagent: next })
}

const STATES: Readonly<Record<string, SubagentStatus>> = {
  pendingInit: "running",
  running: "running",
  completed: "completed",
  errored: "failed",
  notFound: "failed",
  shutdown: "stopped",
  interrupted: "stopped",
}

const subagentItem = (out: Out, p: unknown): void => {
  const session = out.ctx.session
  const item = field(p, "item")
  const sender = strField(item, "senderThreadId") ?? strField(p, "threadId")
  const type = field(item, "type")
  if (type === "subAgentActivity") {
    const thread = strField(item, "agentThreadId")
    if (thread === null || thread === session) return
    const kind = field(item, "kind")
    if (kind === "started") subagentStarted(out, thread, sender, { model: field(item, "model"), description: field(item, "agentPath") })
    const status: SubagentStatus | null = kind === "started" ? "running" : kind === "completed" ? "completed" : kind === "interrupted" ? "stopped" : null
    if (status !== null) subagentStatus(out, thread, status, null)
    return
  }
  if (type !== "collabAgentToolCall") return
  const tool = strField(item, "tool") ?? ""
  const listed = field(item, "receiverThreadIds")
  const receivers = (Array.isArray(listed) ? listed : []).filter((t: unknown): t is string => typeof t === "string" && t !== session)
  const failed = field(item, "status") === "failed"
  for (const thread of receivers) {
    if (tool === "spawnAgent" && !failed) subagentStarted(out, thread, sender, { prompt: field(item, "prompt"), model: field(item, "model") })
    if (!failed) {
      const status: SubagentStatus | null = ["resumeAgent", "sendInput", "followupTask"].includes(tool)
        ? "running"
        : ["closeAgent", "interruptAgent"].includes(tool)
          ? "stopped"
          : null
      if (status !== null) subagentStatus(out, thread, status, null)
    }
  }
  const states = field(item, "agentsStates")
  if (!isRecord(states)) return
  for (const thread of Object.keys(states).toSorted()) {
    if (thread === session) continue
    const st = states[thread]
    const status = STATES[strField(st, "status") ?? ""]
    if (status !== undefined) subagentStatus(out, thread, status, strField(st, "message"))
  }
}

const finishTurn = (out: Out, turn: unknown): void => {
  const ctx = out.ctx
  if (ctx.compact && ctx.sawResult) return
  const status = strField(turn, "status") ?? "completed"
  const error =
    status === "completed"
      ? null
      : status === "interrupted"
        ? "The turn was interrupted"
        : (strField(field(turn, "error"), "message") ?? `the turn ended as ${status}`)
  const usageLimit = field(field(turn, "error"), "codexErrorInfo") === "usageLimitExceeded"
  const interrupted = ctx.stopping && error !== null
  out.effects.push({ _tag: "TurnEnded", error, interrupted, usageLimit })
  const ok = error === null
  const subtype = ok ? "success" : "error_during_execution"
  const id = `legacy:${ctx.writeNo}`
  const built = makeTurnResult({
    id,
    at: ctx.at,
    ok,
    interrupted,
    text: textOf(error),
    fallbackError: subtype,
    durationMs: uint(field(turn, "durationMs")),
    compact: ctx.compact,
    metadata: { subtype, num_turns: ctx.compact ? 0 : 1, total_cost_usd: 0 },
  })
  out.add(built.item)
  if (Object.keys(built.meta).length > 0) out.metas.set(id, built.meta)
}
