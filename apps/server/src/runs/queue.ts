import type { Task } from "@huntaway/contracts"
import { planRest } from "../agents/prompts/start.ts"
import { fromAgent } from "../tasks/TaskRepo.ts"
import type { MessageSource, QueuedRow } from "../tasks/TaskRepo.ts"
import type { RunKind, RunPhase } from "./Run.ts"

export interface Outgoing {
  readonly text: string
  readonly source: MessageSource
  readonly auto?: boolean | undefined
  readonly review_round?: number | undefined
  readonly automation_run_id?: string | undefined
  readonly review?: boolean | undefined
  readonly hops?: number | undefined
  readonly queue?: boolean | undefined
}

const slashRest = (text: string, cmd: string): string | null => {
  const t = text.trim()
  if (!t.startsWith(cmd)) return null
  const rest = t.slice(cmd.length)
  return rest === "" || /^\s/u.test(rest) ? rest : null
}

export const isCompact = (text: string): boolean => slashRest(text, "/compact") !== null
export const newCommand = (text: string): string | null => {
  const rest = slashRest(text, "/new")
  return rest === null ? null : rest.trim()
}

export const outputStyleCommand = (text: string): { readonly name: string; readonly rest: string } | null => {
  const t = text.trim()
  const end = t.indexOf("\n")
  const after = slashRest(end < 0 ? t : t.slice(0, end), "/output-style")
  return after === null ? null : { name: after.trim(), rest: end < 0 ? "" : t.slice(end + 1).trim() }
}

export const reachesAgent = (text: string): boolean => {
  const style = outputStyleCommand(text)
  return style === null ? text.trim() !== "" : style.rest !== ""
}

export interface Combined {
  readonly text: string
  readonly fromAgent: boolean
  readonly userText: string | null
  readonly routine: boolean
  readonly automationRuns: ReadonlyArray<string>
  readonly hops: number
}

const join = (a: string, b: string) => (a.trim() === "" ? b : b.trim() === "" ? a : `${a}\n\n${b}`)

export const rowOf = (message: Outgoing): QueuedRow => ({
  text: message.text.trim(),
  source: message.source,
  automation_run_id: message.automation_run_id ?? null,
  hops: message.hops ?? 0,
})

export const combine = (parts: ReadonlyArray<QueuedRow>): Combined => {
  let text = ""
  let userText: string | null = null
  let all = true
  let routine: boolean | null = null
  for (const part of parts) {
    const byAgent = fromAgent(part.source, part.text)
    all = all && byAgent
    if (!byAgent) userText = userText === null ? part.text : join(userText, part.text)
    if (part.text.trim() !== "") routine = (routine ?? true) && part.source === "routine"
    text = join(text, part.text)
  }
  return {
    text,
    fromAgent: parts.length > 0 && all,
    userText,
    routine: routine ?? false,
    automationRuns: parts.flatMap((p) => (p.automation_run_id === null ? [] : [p.automation_run_id])),
    hops: parts.length === 0 ? 0 : Math.min(...parts.map((p) => p.hops ?? 0)),
  }
}

export const goesAlone = (text: string): boolean => isCompact(text) || planRest(text) !== null

export const plainAhead = (queued: ReadonlyArray<{ readonly text: string }>): number => {
  const at = queued.findIndex((q) => goesAlone(q.text))
  return at < 0 ? queued.length : at
}

export const takenAtStart = (queued: ReadonlyArray<{ readonly text: string }>, take: Take): number => {
  const plain = plainAhead(queued)
  const says = queued.slice(0, plain).some((q) => q.text.trim() !== "")
  return says || take !== "Only" ? plain : Math.min(plain + 1, queued.length)
}

export type Take = "No" | "Ahead" | "Only"

export type Refusal =
  | { readonly _tag: "Archived"; readonly project: string }
  | { readonly _tag: "MergeQueued"; readonly after: string }
  | { readonly _tag: "NoAgents" }
  | { readonly _tag: "AlreadyRunning" }
  | { readonly _tag: "NoConversation" }

export type SendDecision =
  | { readonly _tag: "Refuse"; readonly refusal: Refusal }
  | { readonly _tag: "Nothing" }
  | { readonly _tag: "Steer" }
  | { readonly _tag: "Queue" }
  | { readonly _tag: "HoldForLead"; readonly lead: string }
  | { readonly _tag: "WaitForDependencies"; readonly unmet: ReadonlyArray<string> }
  | { readonly _tag: "Start"; readonly kind: RunKind; readonly take: Take }

export interface LiveRun {
  readonly kind: RunKind
  readonly phase: RunPhase
  readonly acceptsInput: boolean
  readonly betweenTurns: boolean
  readonly writesDocuments: boolean
}

export interface SendFacts {
  readonly task: Pick<Task, "kind" | "task_type" | "merging" | "merge_approval" | "session_id" | "queued_message">
  readonly message: Outgoing | null
  readonly plan: boolean
  readonly project: { readonly name: string; readonly archived: boolean } | null
  readonly activeMerge: { readonly title: string } | null
  readonly live: LiveRun | null
  readonly agents: boolean
  readonly unmet: ReadonlyArray<string>
  readonly heldBy?: string | null | undefined
}

const CONVERSATIONS: ReadonlySet<string> = new Set(["assistant", "pens", "pen", "stack", "learning"])

export const decideSend = (f: SendFacts): SendDecision => {
  const auto = f.message?.auto === true
  const text = f.message?.text.trim() ?? ""
  const kind: RunKind = f.message?.review === true ? "review" : "prompt"
  const queued = !auto && text === "" ? f.task.queued_message : null
  const compact = isCompact(text) || (queued !== null && isCompact(queued))
  if (f.project?.archived === true) return { _tag: "Refuse", refusal: { _tag: "Archived", project: f.project.name } }
  if (f.task.merging && !auto && f.task.merge_approval !== "pending" && f.activeMerge !== null)
    return { _tag: "Refuse", refusal: { _tag: "MergeQueued", after: f.activeMerge.title } }
  const conversation = f.task.kind === "task" && f.task.task_type !== null && CONVERSATIONS.has(f.task.task_type)
  if (conversation && f.live === null && f.task.session_id === null && text === "" && (f.task.queued_message ?? "").trim() === "") return { _tag: "Nothing" }
  if (f.heldBy != null && f.live === null) return { _tag: "HoldForLead", lead: f.heldBy }
  if (!auto && f.live !== null) {
    if (text === "") return { _tag: "Nothing" }
    const run = f.live
    const steerable = !isCompact(text) && !(f.plan && !run.writesDocuments) && run.kind !== "compact" && (run.phase === "preparing" || run.acceptsInput)
    return { _tag: steerable && (f.message?.queue !== true || (run.phase === "running" && run.betweenTurns)) ? "Steer" : "Queue" }
  }
  if (!auto && !compact && kind === "prompt" && f.task.kind === "task" && !f.task.merging && f.agents && f.unmet.length > 0)
    return { _tag: "WaitForDependencies", unmet: f.unmet }
  if (!f.agents) return { _tag: "Refuse", refusal: { _tag: "NoAgents" } }
  if (compact && f.task.session_id === null) return { _tag: "Refuse", refusal: { _tag: "NoConversation" } }
  if (f.live !== null) return { _tag: "Refuse", refusal: { _tag: "AlreadyRunning" } }
  const take: Take = f.message === null ? "Only" : !auto && (!isCompact(text) || queued !== null) ? "Ahead" : "No"
  return { _tag: "Start", kind: compact ? "compact" : kind, take }
}
