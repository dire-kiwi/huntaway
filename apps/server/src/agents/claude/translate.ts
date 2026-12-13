import { modelName } from "@huntaway/contracts"
import type { Compaction, Item, NewEvent, Notice, ThreadMetadata, Timestamp, ToolCall, ToolStatus } from "@huntaway/contracts"
import { HashMap, Predicate, Schema } from "effect"
import {
  type AssistantLine,
  type ClaudeLine,
  type CompactBoundaryLine,
  ModelFallbackLine,
  type NotificationLine,
  type ResultLine,
  type TaskLine,
  TextBlock,
  ThinkingBlock,
  ToolResultBlock,
  ToolUseBlock,
  type UserLine,
} from "./lines.ts"
import { type Call, Draft, get, type ItemMeta, sameSession, type TranslateWarning, type TranslatorState } from "./state.ts"
import { agentResultMeta, subagentResult, subagentResumed, subagentStarted, subagentTask } from "./subagents.ts"
import { isTruncated, jsonText, makeTurnResult, resultText, sameJson, str, toolFields, uint } from "./tools.ts"

export { emptyState, ItemMeta, observe, stateFromItems, type TranslateWarning, type TranslatorState } from "./state.ts"

export interface LineContext {
  readonly writeNo: number
  readonly at: Timestamp
  readonly turn?: TurnFacts
}

export interface TurnFacts {
  readonly cost: number
  readonly stopping: boolean
  readonly compact: boolean
}

export type LineEffect =
  | { readonly _tag: "SessionStarted"; readonly sessionId: string; readonly codeMode: boolean }
  | { readonly _tag: "TurnStarted"; readonly from: "init" | "message_start" | "assistant" }
  | { readonly _tag: "TurnEnded"; readonly error: string | null; readonly interrupted: boolean; readonly usageLimit: boolean }
  | { readonly _tag: "PreviewReset" }
  | { readonly _tag: "PreviewText"; readonly text: string }
  | { readonly _tag: "Echoed"; readonly uuid: string | null; readonly taskNotification: string | null }
  | { readonly _tag: "AgentAt"; readonly uuid: string }
  | { readonly _tag: "RateLimit"; readonly info: unknown }
  | { readonly _tag: "Compacted"; readonly metadata: CompactBoundaryLine["compact_metadata"] | null }
  | { readonly _tag: "ModelFallback"; readonly from: string; readonly to: string; readonly reason: "refusal" | "error" }
  | { readonly _tag: "ModelAnswered"; readonly model: string }

export interface Translated {
  readonly state: TranslatorState
  readonly events: ReadonlyArray<NewEvent>
  readonly metas: ReadonlyMap<string, ItemMeta>
  readonly effects: ReadonlyArray<LineEffect>
  readonly warnings: ReadonlyArray<TranslateWarning>
}

const isText = Schema.is(TextBlock)
const isModelFallback = Schema.is(ModelFallbackLine)
const isThinking = Schema.is(ThinkingBlock)
const isToolUse = Schema.is(ToolUseBlock)
const isToolResult = Schema.is(ToolResultBlock)

export const REPL_TOOL = "REPL"
const REJECTED = "The user doesn't want to proceed with this tool use."
const INTERRUPTED = "[Request interrupted"

class Step extends Draft {
  readonly effects: Array<LineEffect> = []
  readonly ctx: LineContext

  constructor(state: TranslatorState, ctx: LineContext) {
    super(state)
    this.ctx = ctx
  }

  id(suffix?: string | number): string {
    return suffix === undefined ? `legacy:${this.ctx.writeNo}` : `legacy:${this.ctx.writeNo}:${suffix}`
  }
}

export const translate = (state: TranslatorState, line: ClaudeLine, ctx: LineContext): Translated => {
  const step = new Step(state, ctx)
  switch (line.type) {
    case "system":
      if (line.subtype === "init") {
        if (line.session_id !== undefined && line.session_id !== "") {
          step.effects.push({ _tag: "SessionStarted", sessionId: line.session_id, codeMode: Array.isArray(line.tools) && line.tools.includes(REPL_TOOL) })
        }
        step.effects.push({ _tag: "TurnStarted", from: "init" })
      } else if (line.subtype === "compact_boundary") compactBoundary(step, line)
      else if (isModelFallback(line)) modelFallback(step, line)
      else if (line.subtype === "notification") notification(step, line)
      else if (line.subtype !== "background_tasks_changed") job(step, line)
      break
    case "stream_event":
      streamEvent(step, line)
      break
    case "assistant":
      assistant(step, line)
      break
    case "user":
      user(step, line)
      break
    case "result":
      result(step, line)
      break
    case "rate_limit_event":
      if (line.rate_limit_info !== undefined) step.effects.push({ _tag: "RateLimit", info: line.rate_limit_info })
      break
    case "control_request":
    case "control_cancel_request":
    case "control_response":
      break
  }
  return { state: step.s, events: step.events, metas: step.metas, effects: step.effects, warnings: step.warnings }
}

const modelFallback = (step: Step, line: ModelFallbackLine): void => {
  const [from, to] = [modelName(line.original_model), modelName(line.fallback_model)]
  const refusal = line.subtype === "model_refusal_fallback"
  const local = refusal && line.scope === "local"
  const text = !refusal
    ? `${from} failed, so ${to} answers this turn.`
    : local
      ? `${from}'s safeguards stopped a subagent's answer, so ${to} answered it.`
      : `${from}'s safeguards flagged this session, so ${to} answers it from here.`
  const content = line.content ?? ""
  step.add({ id: step.id(), type: "notice", level: "warning", text, created_at: step.ctx.at, ...(content === "" ? {} : { detail: content }) })
  if (!local) step.effects.push({ _tag: "ModelFallback", from: line.original_model, to: line.fallback_model, reason: refusal ? "refusal" : "error" })
}

const notification = (step: Step, line: NotificationLine): void => {
  const text = line.text ?? ""
  if (!(line.key ?? "").startsWith("code-mode") || text === "") return
  const level = line.color === "error" ? "error" : line.color === "warning" ? "warning" : "info"
  step.add({ id: step.id(), type: "notice", level, text, created_at: step.ctx.at })
}

export const resultError = (line: ResultLine): string | null => {
  if (line.is_error !== true && (typeof line.subtype !== "string" || line.subtype === "success")) return null
  if (typeof line.result === "string") return line.result
  if (Array.isArray(line.errors)) return line.errors.filter((x): x is string => typeof x === "string").join("\n")
  return `run ended with ${jsonText(line.subtype ?? null)}`
}

export const turnCost = (line: ResultLine): { readonly total: number; readonly session: string | null; readonly counted: boolean } | null =>
  typeof line.total_cost_usd === "number"
    ? {
        total: line.total_cost_usd,
        session: line.session_id ?? null,
        counted: Predicate.isObject(line.modelUsage) && Object.keys(line.modelUsage).length > 0,
      }
    : null

const originKind = (origin: unknown): unknown => (Predicate.isObject(origin) ? origin["kind"] : undefined)

export const isForeignResult = (line: ResultLine, run: { readonly sawResult: boolean; readonly awaiting: boolean }): boolean => {
  if (originKind(line.origin) === "task-notification" && line.num_turns === 0 && !run.sawResult) return true
  if (!run.awaiting) return false
  if (line.origin !== undefined && line.origin !== null) return true
  return Array.isArray(line.user_message_uuids) && line.user_message_uuids.length > 0
}

const taskNotification = (line: UserLine): string | null => {
  if (originKind(line.origin) !== "task-notification" || (line.parent_tool_use_id ?? null) !== null) return null
  const c = line.message.content
  const text = typeof c === "string" ? c : c.map((b) => (isText(b) ? b.text : "")).join("")
  return /<task-id>([^<]+)<\/task-id>/.exec(text)?.[1]?.trim() ?? null
}

const usageLimitInfo = (step: Step, line: AssistantLine | UserLine): void => {
  const params = line.api_error_params
  const info = Predicate.isObject(params) ? params["rate_limit_info"] : undefined
  if (line.api_error === "usage_limit_reached" && Predicate.isObject(info)) step.effects.push({ _tag: "RateLimit", info: { rate_limit_info: info } })
}

const streamEvent = (step: Step, line: Extract<ClaudeLine, { type: "stream_event" }>): void => {
  if ((line.parent_tool_use_id ?? null) !== null) return
  const event = line.event
  if (event.type === "message_start") step.effects.push({ _tag: "TurnStarted", from: "message_start" }, { _tag: "PreviewReset" })
  else if (event.type === "content_block_start") step.effects.push({ _tag: "PreviewReset" })
  else if (event.type === "content_block_delta" && event.delta?.type === "text_delta" && event.delta.text !== undefined)
    step.effects.push({ _tag: "PreviewText", text: event.delta.text })
}

const parentFor = (step: Step, parent: string | undefined, session: string | undefined): { readonly ok: string | undefined } | null => {
  if (parent === undefined) return { ok: undefined }
  const all = step.callsWith(parent)
  if (all.length === 0) return { ok: parent }
  const found = all.filter((c) => sameSession(c.session, session))
  const c = found.length === 1 ? found[0] : undefined
  if (c === undefined) {
    step.warn("ambiguous_parent", `its parent call ${parent} could be any of ${found.length} calls with the id`)
    return null
  }
  if (c.kind !== "subagent") step.warn("parent_not_subagent", `its parent ${parent} is a ${c.kind} call, not a subagent's`)
  return { ok: c.item }
}

const withParent = <T extends Item>(item: T, parent: string | undefined): T => (parent === undefined ? item : { ...item, parent_id: parent })

const compactBoundary = (step: Step, line: CompactBoundaryLine): void => {
  const meta = line.compact_metadata ?? {}
  step.effects.push({ _tag: "Compacted", metadata: line.compact_metadata ?? null })
  const parent = parentFor(step, str(line, "parent_tool_use_id"), str(line, "session_id"))
  if (parent === null) return
  const trigger = meta.trigger === "auto" || meta.trigger === "manual" ? meta.trigger : undefined
  const before = uint(meta.pre_tokens)
  const after = uint(meta.post_tokens)
  const item: Compaction = {
    id: step.id(),
    type: "compaction",
    created_at: step.ctx.at,
    ...(trigger === undefined ? {} : { trigger }),
    ...(before === undefined ? {} : { tokens_before: before }),
    ...(after === undefined ? {} : { metadata: { post_tokens: after } }),
  }
  step.add(withParent(item, parent.ok))
}

const assistant = (step: Step, line: AssistantLine): void => {
  usageLimitInfo(step, line)
  const parentRaw = str(line, "parent_tool_use_id")
  if (parentRaw === undefined) step.effects.push({ _tag: "TurnStarted", from: "assistant" })
  const model = line.message.model
  if (parentRaw === undefined && model !== undefined && model !== "" && !model.startsWith("<")) step.effects.push({ _tag: "ModelAnswered", model })
  const blocks: ReadonlyArray<unknown> = line.message.content.filter((b) => !(b.type === "thinking" && !(isThinking(b) && b.thinking !== "")))
  if (blocks.length === 0) return
  if (line.uuid !== undefined && parentRaw === undefined) step.effects.push({ _tag: "AgentAt", uuid: line.uuid })
  const session = str(line, "session_id")
  if (session !== undefined) step.s = { ...step.s, session }
  const parent = parentFor(step, parentRaw, session)
  if (parent === null) return
  if (line.is_api_error_message === true) {
    const text = blocks.flatMap((b) => (isText(b) ? [b.text] : []))
    const code = str(line, "api_error") ?? str(line, "error") ?? "api_error"
    step.add(withParent({ id: step.id(), type: "notice", level: "error", text: text.join("\n"), code, created_at: step.ctx.at }, parent.ok))
    return
  }
  const texts: Array<string> = []
  blocks.forEach((block, i) => {
    if (isText(block)) {
      if (!block.text.trim()) return
      step.add(withParent({ id: step.id(i), type: "assistant_message", text: block.text, created_at: step.ctx.at }, parent.ok))
      texts.push(block.text)
    } else if (isThinking(block)) {
      if (!block.thinking.trim()) return
      step.add(withParent({ id: step.id(i), type: "reasoning", text: block.thinking, created_at: step.ctx.at }, parent.ok))
    } else if (isToolUse(block)) toolUse(step, line, i, block, parent.ok)
    else if (!Predicate.isObject(block) || block["type"] !== "redacted_thinking")
      step.warn("unknown_block", `an assistant block of type ${jsonText(Predicate.isObject(block) ? block["type"] : null)}`)
  })
  if (parent.ok === undefined && texts.length > 0) step.s = { ...step.s, lastText: texts.join("\n") }
}

const toolUse = (step: Step, line: AssistantLine, i: number, block: ToolUseBlock, parent: string | undefined): void => {
  const callId = block.id
  const id = callId !== "" && step.call(callId) === undefined ? callId : step.id(i)
  if (id !== callId) step.warn("duplicate_call", `tool call ${jsonText(callId)} is there twice; this one is ${id}`)
  const fields = toolFields(block.name, block.input)
  const item: ToolCall = { id, type: "tool_call", ...fields, status: "running", created_at: step.ctx.at }
  step.add(withParent(item, parent))
  const session = str(line, "session_id")
  const parentRaw = str(line, "parent_tool_use_id") ?? null
  const c: Call = {
    item: id,
    callId,
    kind: fields.kind,
    status: "running",
    title: fields.title,
    hasResult: false,
    subagent: undefined,
    model: str(block.input, "model"),
    parentRaw,
    session,
    input: fields.input,
    metadata: undefined,
    subagentTask: undefined,
    shownTasks: [],
  }
  step.putCall(c)
  for (const r of HashMap.values(step.s.requests)) {
    if (r.tool_call_id === id && parent !== undefined && r.parent_id === undefined) step.open({ ...r, parent_id: parent })
  }
  const prompts = get(step.s.waitingPrompts, callId) ?? []
  const p = prompts.findIndex((w) => sameJson(w.input, fields.input))
  const waiting = prompts[p]
  if (waiting !== undefined) {
    const rest = prompts.filter((_, j) => j !== p)
    step.s = { ...step.s, waitingPrompts: rest.length > 0 ? HashMap.set(step.s.waitingPrompts, callId, rest) : HashMap.remove(step.s.waitingPrompts, callId) }
    const r = get(step.s.requests, waiting.request)
    if (r !== undefined) step.open({ ...r, tool_call_id: id, ...(parent === undefined ? {} : { parent_id: parent }) })
  }
  const early = get(step.s.early, callId) ?? []
  const e = early.findIndex((x) => x.parentRaw === parentRaw && sameSession(x.session, session))
  const held = early[e]
  if (held !== undefined) {
    const rest = early.filter((_, j) => j !== e)
    step.s = { ...step.s, early: rest.length > 0 ? HashMap.set(step.s.early, callId, rest) : HashMap.remove(step.s.early, callId) }
    toolResult(step, held.at, c, held.block, held.meta)
  }
}

const user = (step: Step, line: UserLine): void => {
  usageLimitInfo(step, line)
  if (line.isReplay === true) {
    step.effects.push({ _tag: "Echoed", uuid: line.uuid ?? null, taskNotification: taskNotification(line) })
    return
  }
  const content = line.message.content
  if (Array.isArray(content) && content.length === 0) return
  const parentRaw = str(line, "parent_tool_use_id")
  if (line.uuid !== undefined && parentRaw === undefined) step.effects.push({ _tag: "AgentAt", uuid: line.uuid })
  const session = str(line, "session_id")
  if (session !== undefined) step.s = { ...step.s, session }
  if (typeof content === "string") {
    const parent = parentFor(step, parentRaw, session)
    if (parent === null) return
    const id = get(step.s.compaction, parent.ok ?? "")
    if (line.isSynthetic === true && id !== undefined) step.update(id, { summary: content })
    else step.warn("unplaced_text", "user text from Claude Code that isn't a compaction's summary")
    return
  }
  for (const block of content as ReadonlyArray<unknown>) {
    if (isToolResult(block)) resultFor(step, line, block.tool_use_id ?? "", block)
    else if (isText(block)) {
      if (line.isSynthetic === true) continue
      const interrupted = block.text.startsWith(INTERRUPTED)
      if (parentRaw !== undefined && !interrupted) continue
      if (!interrupted) {
        step.warn("unplaced_text", "user text from Claude Code that isn't a tool's result")
        continue
      }
      const parent = parentFor(step, parentRaw, session)
      if (parent === null) continue
      const notice: Notice = { id: step.id(), type: "notice", level: "info", code: "interrupted", text: block.text, created_at: step.ctx.at }
      step.add(withParent(notice, parent.ok))
    } else step.warn("unknown_block", `a user block of type ${jsonText(Predicate.isObject(block) ? block["type"] : null)}`)
  }
}

const resultFor = (step: Step, line: UserLine, id: string, block: ToolResultBlock): void => {
  const parentRaw = str(line, "parent_tool_use_id") ?? null
  const session = str(line, "session_id")
  const meta = agentResultMeta(line.tool_use_result)
  const all = step.callsWith(id)
  const found = all.filter((c) => c.parentRaw === parentRaw && sameSession(c.session, session) && !c.hasResult)
  const c = found.length === 1 ? found[0] : undefined
  if (c !== undefined) toolResult(step, step.ctx.at, c, block, meta)
  else if (found.length > 1) step.warn("ambiguous_call", `a result for call ${id}, which ${found.length} calls with the id are waiting for`)
  else if (all.length > 0) step.warn("unmatched_result", `a result for call ${id}, which no call with the id is waiting for`)
  else {
    const held = [...(get(step.s.early, id) ?? []), { writeNo: step.ctx.writeNo, at: step.ctx.at, block, meta, parentRaw, session }]
    step.s = { ...step.s, early: HashMap.set(step.s.early, id, held) }
  }
}

const toolResult = (step: Step, at: Timestamp, c: Call, block: ToolResultBlock, meta: Readonly<Record<string, unknown>>): void => {
  const text = resultText(block.content)
  const isError = block.is_error === true
  const interrupted = text.startsWith(INTERRUPTED) || text.startsWith(REJECTED)
  const status: ToolStatus = !isError ? "completed" : step.denied(c.item) ? "denied" : interrupted ? "cancelled" : "failed"
  const patch: Record<string, unknown> = { status, result: isTruncated(text) ? { content: text, truncated: true } : { content: text } }
  if (c.hasResult) step.warn("second_result", `call ${c.callId} has a result already; this one replaces it`)
  let next: Call = { ...c, status, hasResult: true }
  if (c.kind === "subagent") {
    const s = subagentResult(c.subagent, isError, interrupted, meta, text, at)
    if (s !== undefined) {
      patch["subagent"] = s
      next = { ...next, subagent: s }
    }
  }
  step.putCall(next)
  step.update(c.item, patch)
}

const job = (step: Step, line: TaskLine): void => {
  const task = line.task_id ?? ""
  const calls = step.callsWith(line.tool_use_id ?? "")
  const only = calls.length === 1 ? calls[0] : undefined
  if (line.subtype === "task_started") {
    const type = line.task_type ?? null
    if (type !== null && type !== "local_agent") {
      if (task) step.setJob(task, "shown")
      if (only !== undefined && task) step.putCall({ ...only, shownTasks: [...only.shownTasks, task] })
      if (type !== "local_bash") step.warn("unknown_task_type", `a background task of type ${jsonText(type)}`)
      return
    }
    const known = task ? get(step.s.jobs, task) : undefined
    if (known !== undefined && known !== "shown" && known.agent !== only?.item) {
      const c = step.call(known.agent)
      if (c?.subagent !== undefined && c.subagent.status !== "running") {
        const next = subagentResumed(c.subagent)
        step.putCall({ ...c, subagent: next })
        step.update(c.item, { subagent: next })
      }
      return
    }
    if (only === undefined) {
      if (task) step.setJob(task, "shown")
      if (calls.length === 0) step.warn("missing_parent", `a subagent started by call ${jsonText(line.tool_use_id ?? "")}, which isn't in the thread`)
      else step.warn("ambiguous_call", `a subagent started by call ${line.tool_use_id ?? ""}, which ${calls.length} calls have as their id`)
      return
    }
    startedJob(step, line, only, task)
    return
  }
  let found = get(step.s.jobs, task)
  if (found === undefined && only?.subagent !== undefined) found = { agent: only.item }
  if (found === undefined) {
    step.warn("unknown_task", `a ${line.subtype} for a background task that never started (${jsonText(task)})`)
    return
  }
  if (found === "shown") return
  const c = step.call(found.agent)
  if (c?.subagent === undefined) return
  const next = subagentTask(c.subagent, line, step.ctx.at)
  if (sameJson(next, c.subagent)) return
  step.putCall({ ...c, subagent: next })
  step.update(c.item, { subagent: next })
}

const startedJob = (step: Step, line: TaskLine, c: Call, task: string): void => {
  const started = subagentStarted(c.subagent, line, c.model)
  const s = c.subagent === undefined ? started : { ...started, status: c.subagent.status }
  const patch: Record<string, unknown> = { subagent: s }
  let next: Call = { ...c, subagent: s }
  if (c.kind !== "subagent") {
    patch["kind"] = "subagent"
    next = { ...next, kind: "subagent" }
    const title = str(line, "description")
    if (title !== undefined && !c.title) {
      patch["title"] = title
      next = { ...next, title }
    }
  }
  const said: Record<string, unknown> = { ...c.metadata }
  for (const k of ["description", "prompt"]) {
    const v = str(line, k)
    if (v !== undefined) said[k] = v
  }
  if (!sameJson(said, c.metadata ?? {})) {
    const metadata: ThreadMetadata = said
    patch["metadata"] = metadata
    next = { ...next, metadata }
  }
  if (s.background === true && c.status === "running" && !c.hasResult) {
    patch["status"] = "completed"
    next = { ...next, status: "completed" }
  }
  if (task) {
    next = { ...next, subagentTask: task }
    step.setJob(task, { agent: c.item })
  }
  step.putCall(next)
  step.update(c.item, patch)
}

const result = (step: Step, line: ResultLine): void => {
  const facts = step.ctx.turn ?? { cost: 0, stopping: false, compact: false }
  const error = resultError(line)
  const interrupted = facts.stopping && error !== null
  step.effects.push({ _tag: "TurnEnded", error, interrupted, usageLimit: line.api_error === "usage_limit_reached" })
  const ok = line.subtype === "success" && line.is_error !== true
  const said = step.s.lastText
  step.s = { ...step.s, lastText: null }
  const text = str(line, "result")
  if (text !== undefined && ok && text.trim() && said?.trim() !== text.trim()) {
    const id = step.id("result")
    step.add({ id, type: "assistant_message", text, created_at: step.ctx.at, metadata: { from_result: true } })
    step.setMeta(id, { from_result: true })
  }
  const id = step.id()
  const built = makeTurnResult({
    id,
    at: step.ctx.at,
    ok,
    interrupted,
    text,
    fallbackError: str(line, "subtype") ?? "error",
    durationMs: uint(line.duration_ms),
    compact: facts.compact,
    metadata: {
      ...(typeof line.subtype === "string" ? { subtype: line.subtype } : {}),
      ...(typeof line.num_turns === "number" ? { num_turns: line.num_turns } : {}),
      total_cost_usd: facts.cost,
    },
  })
  step.add(built.item)
  step.setMeta(id, built.meta)
}
