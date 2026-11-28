import { clsx } from "clsx"
import { Bot, Brain, Check, ChevronRight, CircleAlert, Clock, Layers, ShieldQuestion } from "lucide-react"
import { memo, useState, type ReactNode } from "react"
import { useAtomValue } from "@effect/atom-react"
import { askerName, experimentsAtom, QUESTION_TOOLS } from "@huntaway/client"
import { useAction } from "../../../state/mutation"
import { Button, duration, localeTimeString } from "../../ui"
import { useSubagentView, subagentTitle } from "./subagentView"
import { answerPrompt } from "./promptAnswers"
import { AskCard, BoardQuestionCard, PlanCard, questionsOf, SkippedLine } from "./requestCards"
import { ConnectionCard } from "./ConnectionCard"
import { QuizCard } from "./QuizCard"
import { DraftCard } from "./draftCards"
import { SignInsCard } from "./SignInsCard"
import { signInsAsk } from "./signIns"
import { draftOf } from "./drafts"
import { useThread } from "./context"
import { Markdown } from "./Markdown"
import type { CompactMeta, ConnectionData, PromptData, QuestionData, QuizData, ResultData } from "./threadModel"
import { CodeBlock, toolMeta, ToolInput } from "./tools"
import { workedMs, type FoldedTurn } from "./turnFold"

export function Collapsible({ label, icon, text }: { label: string; icon: ReactNode; text: string }) {
  const [open, setOpen] = useState(false)
  return (
    <div className="text-[12.5px]">
      <button onClick={() => setOpen(!open)} className="flex items-center gap-1.5 text-faint hover:text-muted">
        {icon} {label}
        <ChevronRight size={12} className={clsx("transition-transform", open && "rotate-90")} />
      </button>
      {open && <div className="mt-1.5 border-l-2 border-line pl-3 whitespace-pre-wrap text-muted">{text}</div>}
    </div>
  )
}

export function Thinking({ text }: { text: string }) {
  return <Collapsible label="Thinking" icon={<Brain size={13} />} text={text} />
}

export function EventLine({ level, text, detail }: { level: string; text: string; detail?: string | null | undefined }) {
  const [open, setOpen] = useState(false)
  const color = level === "error" ? "text-red-400" : level === "warn" ? "text-amber-400" : "text-faint"
  return (
    <div className="text-[12px]">
      <button disabled={!detail} onClick={() => setOpen(!open)} className={clsx("flex items-center gap-1.5", color, detail && "hover:text-muted")}>
        {level === "error" ? <CircleAlert size={12} /> : <span className="h-1 w-1 rounded-full bg-current" />}
        {text}
        {detail && <ChevronRight size={11} className={clsx("transition-transform", open && "rotate-90")} />}
      </button>
      {open && detail && (
        <div className="mt-1.5">
          <CodeBlock text={detail} tone={level === "error" ? "error" : undefined} />
        </div>
      )}
    </div>
  )
}

/** Which subagent asked for a prompt (its link opens the subagent's thread), unless it's the thread that's shown. */
function PromptFrom({ data }: { data: PromptData }) {
  const taskId = useThread((t) => t.taskId)
  const show = useSubagentView((s) => s.show)
  const viewing = useSubagentView((s) => s.open[taskId])
  const fromId = useThread((t) => (data.tool_use_id ? t.callParent.get(data.tool_use_id) : undefined))
  // In the subagent's own thread, it's plain where the prompt is from.
  const from = useThread((t) => (fromId && fromId !== viewing ? t.subagents.get(fromId) : undefined))
  if (!from) return null
  return (
    <button
      onClick={() => show(taskId, from.id)}
      className="flex min-w-0 items-center gap-1 text-[12px] text-faint hover:text-muted"
      title="Open the subagent's thread"
    >
      <Bot size={12} className="shrink-0" />
      <span className="truncate">from {subagentTitle(from)}</span>
    </button>
  )
}

/** A question the agent asked with request_user_input. */
export function QuestionRow({ id, data, hostId }: { id: number; data: QuestionData; hostId: string }) {
  const taskId = useThread((t) => t.taskId)
  const movedOn = useThread((t) => t.lastSent > id)
  return <BoardQuestionCard id={id} data={data} hostId={hostId} taskId={taskId} movedOn={movedOn} />
}

/** A quiz question's card in a learning thread (HE-130): answered once, and not after the conversation moved past it. */
export function QuizRow({ id, data, hostId }: { id: number; data: QuizData; hostId: string }) {
  const taskId = useThread((t) => t.taskId)
  const movedOn = useThread((t) => t.lastSent > id)
  return <QuizCard id={id} data={data} hostId={hostId} taskId={taskId} movedOn={movedOn} />
}

/** A connection card (HE-28): settled once, like a question, so one the conversation has moved past isn't answered. */
export function ConnectionRow({ id, data, hostId }: { id: number; data: ConnectionData; hostId: string }) {
  const taskId = useThread((t) => t.taskId)
  const movedOn = useThread((t) => t.lastSent > id)
  return <ConnectionCard id={id} data={data} hostId={hostId} taskId={taskId} movedOn={movedOn} />
}

/**
 * A permission prompt: a question or a plan gets its own card, and with the "Show outgoing mail and events as drafts"
 * experiment on, a mail to send or an event to make or change is shown as one (draftCards.tsx).
 */
export function PromptCard({ id, data, hostId }: { id: number; data: PromptData; hostId: string }) {
  const taskId = useThread((t) => t.taskId)
  // A message's been sent to the agent since: one whose run ended isn't answered any more.
  const movedOn = useThread((t) => t.lastSent > id)
  const drafts = useAtomValue(experimentsAtom, (on) => on.includes("draft_cards"))
  if (QUESTION_TOOLS.includes(data.tool_name) && questionsOf(data).length)
    return <AskCard id={id} data={data} hostId={hostId} from={<PromptFrom data={data} />} movedOn={movedOn} />
  if (data.tool_name === "ExitPlanMode") return <PlanCard data={data} hostId={hostId} taskId={taskId} from={<PromptFrom data={data} />} movedOn={movedOn} />
  // HE-49: bringing the host's sign-ins into a Space, with the sites the user can trim.
  const signIns = data.kind ? null : signInsAsk(data.tool_name, data.input)
  if (signIns) return <SignInsCard ask={signIns} data={data} hostId={hostId} from={<PromptFrom data={data} />} />
  const draft = drafts && !data.kind ? draftOf(data.tool_name, data.input) : null
  if (draft) {
    const footer = (
      <>
        <PromptRule data={data} pending={data.status === "pending"} />
        <SkippedLine status={data.status} />
      </>
    )
    return <DraftCard draft={draft} data={data} hostId={hostId} from={<PromptFrom data={data} />} footer={footer} />
  }
  return <PermissionCard data={data} hostId={hostId} />
}

/** A tool call the agent asks to make: Allow, Always allow (in this thread) and Deny while it waits. */
const PermissionCard = memo(function PermissionCard({ data, hostId }: { data: PromptData; hostId: string }) {
  const pending = data.status === "pending"
  const [{ busy, error }, run] = useAction()
  const decide = (decision: "allow" | "allow_always" | "deny") => void run(answerPrompt(hostId, data.request_id, { decision }))
  const m = toolMeta(data.tool_name, data.input)
  return (
    <div className={clsx("rounded-lg border p-3", pending ? "border-st-attention/50 bg-st-attention/[0.06]" : "border-line bg-panel/60")}>
      <div className="mb-2 flex items-center gap-2 text-[13px]">
        <ShieldQuestion size={15} className={pending ? "text-st-attention" : "text-faint"} />
        <span className={pending ? "text-fg" : "text-muted"}>
          {pending ? `${askerName(data.agent)} wants to use ` : "Permission for "}
          <span className="font-mono">{data.tool_name}</span>
        </span>
        <PromptFrom data={data} />
        {!pending && (
          <span
            className={clsx(
              "ml-auto rounded px-1.5 py-0.5 text-[11px]",
              data.status === "allowed"
                ? "bg-emerald-500/10 text-emerald-300"
                : data.status === "denied"
                  ? "bg-red-500/10 text-red-300"
                  : "bg-white/5 text-faint",
            )}
          >
            {data.status}
          </span>
        )}
      </div>
      {pending ? <ToolInput name={data.tool_name} input={data.input} /> : <div className="truncate font-mono text-[12px] text-faint">{m.summary}</div>}
      <PromptRule data={data} pending={pending} />
      <SkippedLine status={data.status} />
      {pending && (
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" variant="primary" disabled={busy} onClick={() => decide("allow")} className="narrow:px-4">
            <Check size={13} /> Allow
          </Button>
          {/* What an approval rule asks about is asked each time. */}
          {!data.rule && (
            <Button
              size="sm"
              disabled={busy}
              onClick={() => decide("allow_always")}
              className="narrow:order-last narrow:h-auto narrow:min-h-9 narrow:py-1.5 narrow:break-all narrow:whitespace-normal"
            >
              Always allow {data.tool_name} for this thread
            </Button>
          )}
          <Button size="sm" variant="danger" disabled={busy} onClick={() => decide("deny")} className="narrow:px-4">
            Deny
          </Button>
          {error && <span className="self-center text-xs text-red-400">{error}</span>}
        </div>
      )}
    </div>
  )
})

/** Why a prompt asks (an approval rule, API 115), and when one from a routine run is denied if nobody answers it. */
function PromptRule({ data, pending }: { data: PromptData; pending: boolean }) {
  const expires = data.expires_at ?? null
  if (!data.rule && !expires) return null
  const at = expires === null ? undefined : localeTimeString(expires, { hour: "numeric", minute: "2-digit" }, [])
  return (
    <div className="mt-2 space-y-0.5 text-[11.5px] text-muted">
      {data.rule && (
        <div>
          Your approval rule <span className="font-mono">{data.rule.tool}</span> asks first, whatever the thread's mode.
        </div>
      )}
      {expires && pending && (
        <div className="flex items-center gap-1">
          <Clock size={11} /> From a routine run: denied at {at} if nobody answers, and the agent carries on without it.
        </div>
      )}
      {expires && data.status === "expired" && data.note && <div>Nobody answered in time, so it was denied.</div>}
    </div>
  )
}

function tokens(n: number) {
  return n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n)
}

export function CompactLine({ meta, summary, result }: { meta: CompactMeta; summary?: string | undefined; result?: ResultData | undefined }) {
  const [open, setOpen] = useState(false)
  const bits = [
    meta.pre_tokens != null &&
      (meta.post_tokens != null ? `${tokens(meta.pre_tokens)} → ${tokens(meta.post_tokens)} tokens` : `${tokens(meta.pre_tokens)} tokens`),
    result?.duration_ms != null && `${(result.duration_ms / 1000).toFixed(1)}s`,
    result?.total_cost_usd != null && `$${result.total_cost_usd.toFixed(3)}`,
  ].filter(Boolean)
  return (
    <div className="text-[12px]">
      <button disabled={!summary} onClick={() => setOpen(!open)} className={clsx("flex w-full items-center gap-2 text-faint", summary && "hover:text-muted")}>
        <span className="h-px flex-1 bg-line" />
        <Layers size={12} />
        {meta.trigger === "auto" ? "Context full, conversation compacted" : "Conversation compacted"}
        {bits.map((b) => ` · ${b}`).join("")}
        {summary && <ChevronRight size={11} className={clsx("transition-transform", open && "rotate-90")} />}
        <span className="h-px flex-1 bg-line" />
      </button>
      {open && summary && (
        <div className="mt-2 rounded-md border border-line bg-panel/60 px-3 py-2">
          <Markdown text={summary} />
        </div>
      )}
    </div>
  )
}

export function ResultLine({ data }: { data: ResultData }) {
  const bits = [
    data.duration_ms != null && `${(data.duration_ms / 1000).toFixed(1)}s`,
    data.num_turns != null && `${data.num_turns} turn${data.num_turns === 1 ? "" : "s"}`,
    data.total_cost_usd != null && `$${data.total_cost_usd.toFixed(3)}`,
  ].filter(Boolean)
  const error = !data.interrupted && (data.is_error || (data.subtype && data.subtype !== "success"))
  return (
    <div className={clsx("flex items-center gap-2 text-[11.5px]", error ? "text-red-400" : "text-faint")}>
      <span className="h-px flex-1 bg-line" />
      {data.interrupted ? "Interrupted" : error ? `Ended: ${data.subtype ?? "error"}` : "Turn complete"} · {bits.join(" · ")}
      <span className="h-px flex-1 bg-line" />
    </div>
  )
}

/**
 * A finished turn folded into one row (the "Fold finished turns" experiment): how long it worked, its steps and its
 * cost, an amber dot if a step waited for approval and a red one if a step failed or was refused. Clicking it shows the
 * steps (and the result line) as they are drawn without it, and folds them again.
 */
export function FoldedTurnRow({ turn, running, open, onToggle }: { turn: FoldedTurn; running: boolean; open: boolean; onToggle: () => void }) {
  const { result } = turn
  const worked = result === null ? null : workedMs(result)
  const steps = turn.calls.length
  const error = result !== null && !result.interrupted && (result.is_error || (result.subtype && result.subtype !== "success"))
  // HE-130: a learning thread's turn still going folds too (or one whose run ended without a result).
  const bits = [
    result === null && running ? "Working" : worked !== null ? `Worked for ${duration(worked)}` : "Worked",
    `${steps} step${steps === 1 ? "" : "s"}`,
    result?.total_cost_usd != null && `$${result.total_cost_usd.toFixed(3)}`,
  ].filter(Boolean)
  return (
    <button
      type="button"
      data-folded-turn
      aria-expanded={open}
      onClick={onToggle}
      title={open ? "Fold the steps" : "Show the steps"}
      className="flex w-fit max-w-full items-center gap-2 rounded-lg border border-line bg-panel/60 px-3 py-1 text-[12.5px] text-muted hover:text-fg"
    >
      {turn.waited && <span data-dot="waited" className="h-1.5 w-1.5 shrink-0 rounded-full bg-amber-400" title="A step waited for approval" />}
      {turn.failed && <span data-dot="failed" className="h-1.5 w-1.5 shrink-0 rounded-full bg-red-400" title="A step failed or was refused" />}
      <span className="min-w-0 truncate">
        {bits.join(" · ")}
        {result?.interrupted ? " · Interrupted" : error ? <span className="text-red-400"> · Ended: {result?.subtype || "error"}</span> : null}
      </span>
      <ChevronRight size={12} className={clsx("shrink-0 text-faint transition-transform", open && "rotate-90")} />
    </button>
  )
}
