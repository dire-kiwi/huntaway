import type { SubagentState, SubagentStatus, Timestamp } from "@huntaway/contracts"
import { Predicate } from "effect"
import type { TaskLine } from "./lines.ts"
import { str, uint } from "./tools.ts"

const SUBAGENT_END: Readonly<Record<string, SubagentStatus>> = {
  completed: "completed",
  success: "completed",
  failed: "failed",
  error: "failed",
  killed: "stopped",
  stopped: "stopped",
  cancelled: "stopped",
  interrupted: "stopped",
}

export const subagentEnd = (status: unknown): SubagentStatus | undefined => (typeof status === "string" ? SUBAGENT_END[status] : undefined)

const ended = (s: SubagentState, status: SubagentStatus, at: Timestamp): SubagentState => ({ ...s, status, ended_at: s.ended_at ?? at })

export const subagentStarted = (s: SubagentState | undefined, line: TaskLine, model: string | undefined): SubagentState => {
  const type = str(line, "subagent_type")
  const named = str(line, "model") ?? model
  return {
    ...s,
    status: "running",
    ...(line.is_backgrounded === true ? { background: true } : {}),
    ...(type === undefined ? {} : { agent_type: type }),
    ...(named === undefined ? {} : { model: named }),
  }
}

export const subagentResumed = (s: SubagentState): SubagentState => {
  const { summary: _summary, ended_at: _ended, ...rest } = s
  return { ...rest, status: "running" }
}

export const subagentTask = (s: SubagentState, line: TaskLine, at: Timestamp): SubagentState => {
  const running = s.status === "running"
  const toolUses = uint(line.usage?.tool_uses)
  if (line.subtype === "task_progress") {
    const activity = str(line, "description")
    return { ...s, ...(activity === undefined ? {} : { activity }), ...(toolUses === undefined ? {} : { tool_uses: toolUses }) }
  }
  if (line.subtype === "task_updated") {
    if (line.patch?.status === "running") return subagentResumed(s)
    const end = subagentEnd(line.patch?.status)
    return end !== undefined && running ? ended(s, end, at) : { ...s }
  }
  if (line.subtype === "task_notification") {
    const end = subagentEnd(line.status)
    const summary = str(line, "summary")
    return {
      ...(end !== undefined && running ? ended(s, end, at) : s),
      ...(toolUses === undefined ? {} : { tool_uses: toolUses }),
      ...(s.background === true && summary !== undefined ? { summary } : {}),
    }
  }
  return s
}

export const agentResultMeta = (toolUseResult: unknown): Readonly<Record<string, unknown>> =>
  Predicate.isObject(toolUseResult) && toolUseResult["agentId"] !== undefined ? toolUseResult : {}

export const subagentResult = (
  s: SubagentState | undefined,
  isError: boolean,
  interrupted: boolean,
  meta: Readonly<Record<string, unknown>>,
  text: string,
  at: Timestamp,
): SubagentState | undefined => {
  if (s === undefined && isError) return undefined
  const model = str(meta, "resolvedModel")
  const type = str(meta, "agentType")
  const n = uint(meta["totalToolUseCount"])
  const next: SubagentState = {
    ...(s ?? { status: "running" }),
    ...(model === undefined ? {} : { model }),
    ...(type === undefined ? {} : { agent_type: type }),
    ...(n === undefined ? {} : { tool_uses: n }),
  }
  if (meta["isAsync"] === true || meta["status"] === "async_launched" || text.trimStart().startsWith("Async agent launched"))
    return { ...next, background: true }
  return next.status !== "running" ? next : ended(next, isError ? (interrupted ? "stopped" : "failed") : (subagentEnd(meta["status"]) ?? "completed"), at)
}
