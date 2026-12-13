import { askerName, PERMISSION_MODES, takesTypedAnswer } from "@huntaway/client"
import { ProjectChange, ProjectCreation, TaskDeletion, TaskId, WorkflowChange, type PermissionMode } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Option, Predicate, Schema } from "effect"
import { Check, ChevronRight, FolderPlus, Map as MapIcon, MessageCircleQuestion, Send, ShieldAlert, Trash2, Workflow as WorkflowIcon, X } from "lucide-react"
import { memo, useEffect, useRef, useState, type ReactNode, type Ref, type RefObject } from "react"
import { useBoard } from "../../../state/board"
import { useAction, useMutation } from "../../../state/mutation"
import { useProject } from "../../boardHelpers"
import { graphText } from "../../settings/workflows/text"
import { Button, Select, str, Textarea } from "../../ui"
import { ProjectChangeDetail, ProjectCreationDetail, TaskDeletionDetail } from "./approvalDetails"
import { fieldsOf, listOf, stringOf } from "./fields"
import { Markdown } from "./Markdown"
import { answerPrompt } from "./promptAnswers"
import type { PromptData, QuestionData } from "./threadModel"
import { workflowGraph, WorkflowChangeDetail } from "./workflowChange"

interface AskedOption {
  readonly label: string
  readonly description: string | undefined
  readonly preview: string | undefined
}

interface AskedQuestion {
  readonly question: string
  readonly header: string | undefined
  readonly options: ReadonlyArray<AskedOption>
  readonly multiSelect: boolean
  readonly isOther: boolean | undefined
  readonly isSecret: boolean
}

export function questionsOf(data: PromptData): AskedQuestion[] {
  return listOf(fieldsOf(data.input).questions)
    .flatMap((q) => (typeof q === "object" && q !== null ? [fieldsOf(q)] : []))
    .map((q) => ({
      question: str(q.question) || "(no question)",
      header: str(q.header) || undefined,
      options: listOf(q.options)
        .map((o): AskedOption => {
          if (typeof o === "string") return { label: o, description: undefined, preview: undefined }
          const f = fieldsOf(o)
          return { label: str(f.label), description: str(f.description) || undefined, preview: str(f.preview) || undefined }
        })
        .filter((o) => o.label),
      multiSelect: q.multiSelect === true,
      isOther: typeof q.isOther === "boolean" ? q.isOther : undefined,
      isSecret: q.isSecret === true,
    }))
}

function planTitle(plan: string): string {
  const first =
    plan
      .split("\n")
      .map((l) => l.trim())
      .find(Boolean) ?? ""
  return first.startsWith("#")
    ? first
        .replace(/^#+\s*/, "")
        .replace(/^Plan:\s*/i, "")
        .trim()
    : ""
}

function withoutTitle(plan: string): string {
  const lines = plan.split("\n")
  const i = lines.findIndex((l) => l.trim())
  return i >= 0 && planTitle(plan)
    ? lines
        .slice(i + 1)
        .join("\n")
        .replace(/^\s*\n/, "")
    : plan
}

export const isWorkflowApproval = (a: PromptData): boolean =>
  (a.kind === "automation" || a.kind === "workflow") && Predicate.isReadonlyObject(a.input) && "workflow" in a.input

type Keyed = { id: number; el: () => HTMLElement | null; pick: (n: number) => void }
const keyed = new Set<Keyed>()

function onDigit(e: KeyboardEvent) {
  if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.repeat || !/^[1-9]$/.test(e.key)) return
  const t = e.target instanceof HTMLElement ? e.target : null
  if (t && (t.isContentEditable || ["INPUT", "TEXTAREA"].includes(t.tagName) || t.role === "combobox")) return
  const dialogs = document.querySelectorAll('[aria-modal="true"]')
  const top = dialogs.length ? dialogs[dialogs.length - 1] : null
  const shown = [...keyed].filter((k) => {
    const el = k.el()
    return !!el?.getClientRects().length && (!top || top.contains(el))
  })
  const card = shown.reduce<Keyed | null>((a, b) => (a === null || b.id > a.id ? b : a), null)
  if (!card) return
  e.preventDefault()
  card.pick(Number(e.key))
}

function useDigitKeys(id: number, on: boolean, ref: RefObject<HTMLElement | null>, pick: (n: number) => void) {
  const latest = useRef(pick)
  useEffect(() => {
    latest.current = pick
  })
  useEffect(() => {
    if (!on) return undefined
    const entry: Keyed = { id, el: () => ref.current, pick: (n) => latest.current(n) }
    if (!keyed.size) document.addEventListener("keydown", onDigit)
    keyed.add(entry)
    return () => {
      keyed.delete(entry)
      if (!keyed.size) document.removeEventListener("keydown", onDigit)
    }
  }, [id, on, ref])
}

const FRAME_PENDING = {
  left: "border-line border-l-[3px] border-l-st-attention bg-panel",
  attention: "border-st-attention/50 bg-st-attention/[0.06]",
  danger: "border-red-500/40 bg-red-500/[0.05]",
} as const

export function Frame({
  pending,
  children,
  label,
  cardRef,
  tone = "left",
}: {
  pending: boolean
  children: ReactNode
  label?: string | undefined
  cardRef?: Ref<HTMLDivElement>
  tone?: keyof typeof FRAME_PENDING | undefined
}) {
  return (
    <div
      ref={cardRef}
      role={label ? "group" : undefined}
      aria-label={label}
      className={clsx("rounded-lg border p-3", pending ? FRAME_PENDING[tone] : "border-line bg-panel/60")}
    >
      {children}
    </div>
  )
}

const OUTCOME_CLS = {
  good: "bg-emerald-500/10 text-emerald-300",
  bad: "bg-red-500/10 text-red-300",
  plain: "bg-white/5 text-faint",
} as const

export function Outcome({ tone, children }: { tone: keyof typeof OUTCOME_CLS; children: ReactNode }) {
  return <span className={clsx("ml-auto shrink-0 rounded px-1.5 py-0.5 text-[11px]", OUTCOME_CLS[tone])}>{children}</span>
}

const SettledNote = ({ children, className = "mt-1.5" }: { children: ReactNode; className?: string }) => (
  <div className={clsx(className, "rounded-md border-l-2 border-line-strong bg-white/[0.03] px-3 py-1.5 text-[13px] whitespace-pre-wrap text-muted")}>
    {children}
  </div>
)

function ChoiceList({
  question,
  options,
  picked,
  multi,
  keys,
  disabled,
  onPick,
  className,
}: {
  question: string
  options: ReadonlyArray<AskedOption>
  picked: ReadonlyArray<string>
  multi: boolean
  keys: boolean
  disabled?: boolean
  onPick?: ((label: string) => void) | undefined
  className?: string
}) {
  return (
    <div className={clsx("grid gap-1.5", className)} role={multi ? "group" : "radiogroup"} aria-label={question}>
      {options.map((o, i) => {
        const isPicked = picked.includes(o.label)
        return (
          <button
            key={o.label}
            type="button"
            role={multi ? "checkbox" : "radio"}
            aria-checked={isPicked}
            disabled={disabled || !onPick}
            onClick={onPick ? () => onPick(o.label) : undefined}
            className={clsx(
              "flex w-full items-start gap-2.5 rounded-md border px-2.5 py-1.5 text-left text-[13px] transition-colors",
              isPicked ? "border-accent/60 bg-accent/10" : "border-line bg-panel-2",
              onPick && !disabled ? "hover:border-line-strong hover:bg-raised" : "cursor-default",
            )}
          >
            <span
              className={clsx(
                "mt-px flex h-[18px] min-w-[18px] shrink-0 items-center justify-center rounded border font-mono text-[11px]",
                isPicked ? "border-accent bg-accent text-white" : "border-line-strong text-faint",
                multi ? "rounded" : "rounded-full",
              )}
              aria-hidden
            >
              {isPicked ? <Check size={11} strokeWidth={3} /> : keys && i < 9 ? i + 1 : ""}
            </span>
            <span className="min-w-0 flex-1">
              <span className="block text-fg">{o.label}</span>
              {o.description && o.description !== o.label && <span className="block text-[12px] text-muted">{o.description}</span>}
            </span>
          </button>
        )
      })}
    </div>
  )
}

function OtherField({
  value,
  onChange,
  placeholder,
  disabled,
  secret,
  onEnter,
  label,
}: {
  value: string
  onChange: (v: string) => void
  placeholder: string
  disabled?: boolean
  secret?: boolean
  onEnter?: () => void
  label: string
}) {
  return (
    <input
      type={secret ? "password" : "text"}
      aria-label={label}
      value={value}
      disabled={disabled}
      placeholder={placeholder}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.shiftKey && onEnter) {
          e.preventDefault()
          onEnter()
        }
      }}
      className={clsx(
        "h-8 w-full rounded-md border bg-panel-2 px-2.5 text-[13px] text-fg placeholder:text-faint outline-none focus:border-accent/60 focus:ring-2 focus:ring-accent/15",
        value.trim() ? "border-accent/60" : "border-line",
      )}
    />
  )
}

type Draft = { picked: string[]; other: string }
const DISMISSED = "The user dismissed these questions without answering them."
const emptyDraft: Draft = { picked: [], other: "" }
const answerOf = (q: AskedQuestion, d: Draft) => {
  const typed = d.other.trim() ? [d.other.trim()] : []
  return q.multiSelect ? [...d.picked, ...typed] : typed.length ? typed : d.picked
}

export const AskCard = memo(function AskCard({
  id,
  data,
  hostId,
  from,
  movedOn,
}: {
  id: number
  data: PromptData
  hostId: string
  from?: ReactNode
  movedOn: boolean
}) {
  const questions = questionsOf(data)
  const codex = data.agent === "codex" || data.agent === "acp" || data.tool_name === "request_user_input"
  const late = data.status === "expired" && !movedOn
  const open = data.status === "pending" || late
  const [drafts, setDrafts] = useState<Draft[]>(() => questions.map(() => ({ ...emptyDraft })))
  const [current, setCurrent] = useState(0)
  const [{ busy, error }, run] = useAction()
  const ref = useRef<HTMLDivElement>(null)
  const answers = questions.map((q, i) => answerOf(q, drafts[i] ?? emptyDraft))
  const complete = answers.every((a) => a.length > 0)
  const submit = (list = answers) => void run(answerPrompt(hostId, data.request_id, { decision: "allow", answers: list }))
  const dismiss = () => void run(answerPrompt(hostId, data.request_id, { decision: "deny", message: DISMISSED }))
  const set = (i: number, d: Partial<Draft>) => setDrafts((all) => all.map((x, j) => (j === i ? { ...x, ...d } : x)))
  const pick = (i: number, label: string) => {
    const q = questions[i]
    if (!q || busy) return
    if (q.multiSelect) {
      const p = drafts[i]?.picked ?? []
      return set(i, { picked: p.includes(label) ? p.filter((x) => x !== label) : [...p, label] })
    }
    const next = drafts.map((x, j) => (j === i ? { picked: [label], other: "" } : x))
    setDrafts(next)
    if (questions.length === 1) return submit([[label]])
    const after = questions.findIndex((qq, j) => j > i && !answerOf(qq, next[j] ?? emptyDraft).length)
    setCurrent(after >= 0 ? after : i)
  }
  useDigitKeys(id, open && !busy, ref, (n) => {
    const o = questions[current]?.options[n - 1]
    if (o) pick(current, o.label)
  })
  const asker = data.agent === "acp" ? askerName(data.agent) : codex ? "Codex" : "Claude"
  const header = open
    ? `${asker} ${questions.length === 1 ? "asks" : `asks ${questions.length} questions`}`
    : `${asker} asked ${questions.length === 1 ? "a question" : `${questions.length} questions`}`
  return (
    <Frame pending={open} cardRef={ref} label={`Questions from ${asker}`}>
      <div className="mb-2 flex items-center gap-2 text-[12px] text-faint">
        <MessageCircleQuestion size={14} className={open ? "text-st-attention" : "text-faint"} />
        {header}
        {from}
        {!open &&
          (data.status === "allowed" ? (
            <Outcome tone="good">{data.late ? "answered by message" : "answered"}</Outcome>
          ) : data.status === "denied" ? (
            <Outcome tone="bad">{data.note?.startsWith("The user dismissed") || !data.note ? "dismissed" : "declined"}</Outcome>
          ) : (
            <Outcome tone="plain">{data.status === "expired" && movedOn ? "not answered" : data.status}</Outcome>
          ))}
      </div>
      {late && (
        <div className="mb-2 rounded-md bg-white/[0.03] px-2.5 py-1.5 text-[12px] text-muted">
          The agent's run ended before these were answered. Your answers go to it as your message.
        </div>
      )}
      <div className="grid gap-3">
        {questions.map((q, i) => {
          const d = drafts[i] ?? emptyDraft
          const given = data.answers?.[i]
          const active = open && i === current && questions.length > 1
          const takesOther = takesTypedAnswer(codex, q.isOther === undefined ? { options: q.options } : { isOther: q.isOther, options: q.options })
          const picked = open ? (q.multiSelect ? d.picked : d.other.trim() ? [] : d.picked) : (given ?? [])
          const preview = q.options.find((o) => picked.includes(o.label) && o.preview)?.preview
          const extra = !open && given ? given.filter((a) => !q.options.some((o) => o.label === a)) : []
          return (
            <div
              key={q.question}
              onFocusCapture={() => open && setCurrent(i)}
              onMouseDown={() => open && setCurrent(i)}
              className={clsx("rounded-md", questions.length > 1 && "border-l-2 py-0.5 pl-2.5", active ? "border-l-accent" : "border-l-line")}
            >
              <div className="mb-1 flex items-baseline gap-2">
                {q.header && <span className="shrink-0 rounded bg-white/[0.06] px-1.5 py-px text-[11px] text-muted">{q.header}</span>}
                <span className={clsx("text-[13.5px] font-semibold", open ? "text-fg" : "text-muted")}>{q.question}</span>
                {q.multiSelect && open && <span className="shrink-0 text-[11px] text-faint">pick any</span>}
              </div>
              <ChoiceList
                question={q.question}
                options={q.options}
                picked={picked}
                multi={q.multiSelect}
                keys={open && (i === current || questions.length === 1)}
                disabled={busy}
                onPick={open ? (label) => pick(i, label) : undefined}
              />
              {preview && (
                <pre className="mt-1.5 max-h-60 overflow-auto rounded-md border border-line bg-[#0c0c10] p-2 font-mono text-[12px] leading-[1.45] text-[#c9c9d6]">
                  {preview}
                </pre>
              )}
              {open && takesOther && (
                <div className="mt-1.5">
                  <OtherField
                    label={`Your own answer to: ${q.question}`}
                    value={d.other}
                    secret={q.isSecret}
                    onChange={(v) => set(i, { other: v })}
                    disabled={busy}
                    placeholder={q.options.length ? (q.multiSelect ? "Something else too (optional)" : "Other: your own answer") : "Your answer"}
                    onEnter={() => complete && submit()}
                  />
                </div>
              )}
              {extra.length > 0 && <SettledNote>{extra.join(", ")}</SettledNote>}
              {!open && given && !given.length && <div className="mt-1 text-[12px] text-faint">(no answer)</div>}
            </div>
          )
        })}
      </div>
      {open && (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button size="sm" variant="primary" disabled={busy || !complete} onClick={() => submit()}>
            <Send size={13} /> {late ? "Send answers" : questions.length === 1 ? "Answer" : "Submit answers"}
          </Button>
          {!late && (
            <Button size="sm" disabled={busy} onClick={dismiss} title="Tell the agent you won't answer these">
              <X size={13} /> Dismiss
            </Button>
          )}
          <span className="text-[11.5px] text-faint">{questions[current]?.options.length ? "Keys 1–9 pick an answer." : ""}</span>
          {error && <span className="text-xs text-red-400">{error}</span>}
        </div>
      )}
    </Frame>
  )
})

export const BoardQuestionCard = memo(function BoardQuestionCard({
  id,
  data,
  hostId,
  taskId,
  movedOn,
}: {
  id: number
  data: QuestionData
  hostId: string
  taskId: string
  movedOn: boolean
}) {
  const options: AskedOption[] = data.options
    .filter((o) => o.label)
    .map((o) => ({ label: o.label, description: o.description || undefined, preview: undefined }))
  const multi = data.multi_select
  const pending = data.status === "pending" && !movedOn
  const [picked, setPicked] = useState<string[]>([])
  const [text, setText] = useState("")
  const [{ busy, error }, answerQuestion] = useMutation("threads.answerQuestion")
  const ref = useRef<HTMLDivElement>(null)
  const answer = (choices: string[], typed: string) =>
    void answerQuestion(hostId, { task_id: TaskId.make(taskId), request_id: `legacy:${id}`, choices, text: typed.trim() || null })
  const pick = (label: string) => {
    if (busy) return
    if (!multi) answer([label], "")
    else setPicked((p) => (p.includes(label) ? p.filter((x) => x !== label) : [...p, label]))
  }
  useDigitKeys(id, pending && options.length > 0 && !busy, ref, (n) => {
    const o = options[n - 1]
    if (o) pick(o.label)
  })
  const answered: { readonly choices?: ReadonlyArray<string>; readonly text?: string | null } = data.answer ?? {}
  const canSend = multi ? picked.length > 0 || !!text.trim() : !!text.trim()
  const merge = data.merge_approval === true
  return (
    <Frame pending={pending} cardRef={ref} label={merge ? "Merge approval" : "Question from the agent"}>
      <div className="mb-1.5 flex items-center gap-2 text-[12px] text-faint">
        <MessageCircleQuestion size={14} className={pending ? "text-st-attention" : "text-faint"} />
        {merge ? "Merge approval" : pending ? "The agent asks" : "The agent asked"}
        {data.status === "answered" &&
          (merge ? (
            <Outcome tone={answered.choices?.includes("Approve") ? "good" : "bad"}>{answered.choices?.includes("Approve") ? "approved" : "denied"}</Outcome>
          ) : (
            <Outcome tone="good">answered</Outcome>
          ))}
        {data.status === "replied" && <Outcome tone="plain">{merge ? "not answered" : "answered in the thread"}</Outcome>}
        {(data.status === "replaced" || data.status === "expired" || (data.status === "pending" && movedOn)) && <Outcome tone="plain">not answered</Outcome>}
      </div>
      <div className={clsx("text-[13.5px] font-semibold whitespace-pre-wrap", pending ? "text-fg" : "text-muted")}>{data.question}</div>
      {options.length > 0 && (
        <ChoiceList
          className="mt-2"
          question={data.question}
          options={options}
          picked={pending ? picked : (answered.choices ?? [])}
          multi={multi}
          keys={pending}
          disabled={busy}
          onPick={pending ? pick : undefined}
        />
      )}
      {pending && options.length > 0 && data.allow_other && (
        <div className="mt-1.5 flex gap-2">
          <OtherField
            label="Your own answer"
            value={text}
            onChange={setText}
            disabled={busy}
            placeholder={multi ? "Something else (optional)" : "Or write your own answer"}
            onEnter={() => canSend && answer(picked, text)}
          />
          {!multi && (
            <Button size="md" disabled={busy || !text.trim()} onClick={() => answer([], text)} title="Send your answer">
              <Send size={13} /> Send
            </Button>
          )}
        </div>
      )}
      {pending && multi && (
        <div className="mt-2.5">
          <Button size="sm" variant="primary" disabled={busy || !canSend} onClick={() => answer(picked, text)}>
            <Send size={13} /> Send answer
          </Button>
        </div>
      )}
      {!pending && answered.text && <SettledNote className="mt-2">{answered.text}</SettledNote>}
      {pending && (
        <div className="mt-2 text-[11.5px] text-faint">
          {merge
            ? "Pick one (keys 1–2). To ask the agent about the merge first, reply below: you're asked again once it answers."
            : options.length > 0
              ? "Pick an answer (keys 1–9), or reply below in your own words."
              : "Reply below to answer it."}
        </div>
      )}
      {error && <div className="mt-1.5 text-xs text-red-400">{error}</div>}
    </Frame>
  )
})

const AFTER_PLAN: PermissionMode[] = ["default", "acceptEdits", "auto", "bypassPermissions"]
const modeLabel = (m: string) => PERMISSION_MODES.find((x) => x.id === m)?.label ?? m

export const PlanCard = memo(function PlanCard({
  data,
  hostId,
  taskId,
  from,
  movedOn,
}: {
  data: PromptData
  hostId: string
  taskId: string
  from?: ReactNode
  movedOn: boolean
}) {
  const plan = stringOf(fieldsOf(data.input).plan) ?? ""
  const late = data.status === "expired" && !movedOn
  const open = data.status === "pending" || late
  const task = useBoard((s) => s.tasks[taskId])
  const project = useProject(task?.project_id)
  const hostMode = useBoard((s) => s.hostSettings[hostId]?.default_permission_mode)
  const inherited: PermissionMode = project?.permission_mode ?? hostMode ?? "default"
  const own = task?.permission_mode !== "plan" ? task?.permission_mode : null
  const [mode, setMode] = useState<PermissionMode>(own ?? (inherited === "plan" ? "default" : inherited))
  const modes = AFTER_PLAN.includes(mode) ? AFTER_PLAN : [...AFTER_PLAN, mode]
  const [expanded, setExpanded] = useState(open)
  const [wasOpen, setWasOpen] = useState(open)
  if (wasOpen !== open) {
    setWasOpen(open)
    setExpanded(open)
  }
  const [feedback, setFeedback] = useState<string | null>(null)
  const [{ busy, error }, run] = useAction()
  const form = useRef<HTMLDivElement>(null)
  const asking = feedback !== null
  useEffect(() => {
    if (asking) form.current?.scrollIntoView({ block: "nearest" })
  }, [asking])
  const approve = () => void run(answerPrompt(hostId, data.request_id, { decision: "allow", mode }))
  const keepPlanning = () => void run(answerPrompt(hostId, data.request_id, { decision: "deny", feedback: feedback?.trim() ?? "" }))
  const title = planTitle(plan)
  return (
    <Frame pending={open} label="Plan from the agent">
      <div className="mb-2 flex items-center gap-2 text-[12px] text-faint">
        <MapIcon size={14} className={open ? "text-st-attention" : "text-faint"} />
        <span className="min-w-0 truncate">
          {open ? "Plan ready for approval" : "Plan"}
          {title && <span className={clsx("ml-1.5 font-medium", open ? "text-fg" : "text-muted")}>{title}</span>}
        </span>
        {from}
        {!open &&
          (data.status === "allowed" ? (
            <Outcome tone="good">approved{data.late ? " by message" : ""}</Outcome>
          ) : data.status === "denied" ? (
            <Outcome tone="plain">kept planning</Outcome>
          ) : (
            <Outcome tone="plain">{data.status === "expired" && movedOn ? "not answered" : data.status}</Outcome>
          ))}
      </div>
      {late && (
        <div className="mb-2 rounded-md bg-white/[0.03] px-2.5 py-1.5 text-[12px] text-muted">
          The agent's run ended before the plan was answered. Your answer goes to it as your message.
        </div>
      )}
      {expanded ? (
        <div className="relative">
          <div className={clsx("overflow-auto rounded-md border border-line bg-panel-2 px-3.5 py-2.5", open && "max-h-[28rem]")}>
            {plan ? <Markdown text={withoutTitle(plan)} /> : <span className="text-[12px] text-faint">(The plan is empty.)</span>}
          </div>
          {!open && (
            <button className="mt-1 text-[12px] text-faint hover:text-muted" onClick={() => setExpanded(false)}>
              Hide the plan
            </button>
          )}
        </div>
      ) : (
        <button className="flex items-center gap-1 text-[12px] text-faint hover:text-muted" onClick={() => setExpanded(true)}>
          <ChevronRight size={12} /> Show the plan
        </button>
      )}
      {!open && data.feedback && <SettledNote className="mt-2">{data.feedback}</SettledNote>}
      {open && feedback === null && (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button size="sm" variant="primary" disabled={busy} onClick={approve}>
            <Check size={13} /> Approve
          </Button>
          <label className="flex items-center gap-1.5 text-[12px] text-faint">
            and continue in
            <Select
              aria-label="Mode to continue in"
              value={mode}
              disabled={busy}
              onChange={(v) => setMode(modes.find((m) => m === v) ?? mode)}
              className="h-7 rounded-md border border-line bg-raised px-1.5 text-[12px] text-fg outline-none hover:border-line-strong focus:border-accent/60"
            >
              {modes.map((m) => (
                <option key={m} value={m}>
                  {modeLabel(m)}
                  {m === own ? " (this thread's)" : m === inherited ? " (thread default)" : ""}
                </option>
              ))}
            </Select>
          </label>
          <Button size="sm" disabled={busy} onClick={() => setFeedback("")}>
            Keep planning
          </Button>
          {error && <span className="text-xs text-red-400">{error}</span>}
        </div>
      )}
      {open && feedback !== null && (
        <div className="mt-3 grid gap-2" ref={form}>
          <Textarea
            autoFocus
            rows={3}
            aria-label="What should change in the plan"
            placeholder="What should change? (optional)"
            value={feedback}
            disabled={busy}
            onChange={(e) => setFeedback(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault()
                keepPlanning()
              }
              if (e.key === "Escape") {
                e.preventDefault()
                setFeedback(null)
              }
            }}
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="primary" disabled={busy} onClick={keepPlanning}>
              <Send size={13} /> Keep planning
            </Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setFeedback(null)}>
              Cancel
            </Button>
            {error && <span className="text-xs text-red-400">{error}</span>}
          </div>
        </div>
      )}
      {!open && data.status === "allowed" && data.mode && <div className="mt-1.5 text-[12px] text-faint">Continued in {modeLabel(data.mode)}.</div>}
    </Frame>
  )
})

export const SkippedLine = ({ status }: { status: string }) =>
  status === "skipped" ? <div className="mt-1.5 text-[12px] text-faint">Skipped: you sent a message</div> : null

function ApprovalCard({
  data,
  hostId,
  title,
  deletion,
  icon,
  detail,
  summary,
}: {
  data: PromptData
  hostId: string
  title: ReactNode
  deletion?: boolean | undefined
  icon?: typeof ShieldAlert | undefined
  detail?: ReactNode
  summary?: string | undefined
}) {
  const pending = data.status === "pending"
  const [open, setOpen] = useState(false)
  const [{ busy, error }, run] = useAction()
  const decide = (decision: "allow" | "deny") => void run(answerPrompt(hostId, data.request_id, { decision }))
  const Icon = icon ?? (deletion ? Trash2 : ShieldAlert)
  const shortly = summary ?? stringOf(fieldsOf(data.input).reason)
  const tone = data.status === "allowed" ? "good" : data.status === "denied" ? "bad" : "plain"
  return (
    <Frame pending={pending} tone={deletion ? "danger" : "attention"}>
      <div className="mb-2 flex items-center gap-2 text-[13px]">
        <Icon size={15} className={pending ? (deletion ? "text-red-400" : "text-st-attention") : "text-faint"} />
        <span className={clsx("min-w-0 truncate", pending ? "text-fg" : "text-muted")}>{title}</span>
        {!pending && (
          <Outcome tone={tone}>
            {data.status === "allowed" ? (deletion ? "confirmed" : "approved") : data.status === "denied" && deletion ? "kept" : data.status}
          </Outcome>
        )}
      </div>
      {detail !== undefined && (pending || open)
        ? detail
        : shortly &&
          (detail === undefined ? (
            <div className="truncate text-[12px] text-faint">{shortly}</div>
          ) : (
            <button className="block max-w-full truncate text-left text-[12px] text-faint hover:text-muted" onClick={() => setOpen(true)}>
              {shortly}
            </button>
          ))}
      <SkippedLine status={data.status} />
      {pending && (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button size="sm" variant={deletion ? "danger" : "primary"} disabled={busy} onClick={() => decide("allow")}>
            <Check size={13} /> {deletion ? "Delete" : "Approve"}
          </Button>
          <Button size="sm" disabled={busy} onClick={() => decide("deny")}>
            {deletion ? "Keep it" : "Deny"}
          </Button>
          {error && <span className="text-xs text-red-400">{error}</span>}
        </div>
      )}
    </Frame>
  )
}

const deletionOf = Schema.decodeUnknownOption(TaskDeletion)
const creationOf = Schema.decodeUnknownOption(ProjectCreation)
const projectChangeOf = Schema.decodeUnknownOption(ProjectChange)
const workflowChangeOf = Schema.decodeUnknownOption(WorkflowChange)
const taskName = (t: { readonly key: string; readonly title: string } | undefined) => (t ? `${t.key}${t.key && t.title ? " " : ""}${t.title}` : "")

export function TaskDeletionCard({ data, hostId }: { data: PromptData; hostId: string }) {
  const deletion = Option.getOrUndefined(deletionOf(data.input))
  return (
    <ApprovalCard
      data={data}
      hostId={hostId}
      deletion
      title={
        <>
          Delete the task <span className="font-medium">{taskName(deletion?.delete)}</span>
        </>
      }
      detail={deletion ? <TaskDeletionDetail deletion={deletion} /> : undefined}
    />
  )
}

export function ProjectChangeCard({ data, hostId }: { data: PromptData; hostId: string }) {
  if (data.tool_name === "create_project") {
    const creation = Option.getOrUndefined(creationOf(data.input))
    return (
      <ApprovalCard
        data={data}
        hostId={hostId}
        icon={FolderPlus}
        title={
          <>
            Add the project <span className="font-medium">{creation?.project.name}</span>
          </>
        }
        detail={creation ? <ProjectCreationDetail creation={creation} /> : undefined}
        summary={creation?.repo_path}
      />
    )
  }
  const change = Option.getOrUndefined(projectChangeOf(data.input))
  return (
    <ApprovalCard
      data={data}
      hostId={hostId}
      title={
        <>
          Change the project <span className="font-medium">{change?.project.name}</span>
        </>
      }
      detail={change ? <ProjectChangeDetail change={change} /> : undefined}
      summary={(change?.changes ?? []).map((c) => c.field).join(", ")}
    />
  )
}

export const AutomationChangeCard = ({ data, hostId }: { data: PromptData; hostId: string }) => (
  <ApprovalCard data={data} hostId={hostId} title={fieldsOf(data.input).op === "delete" ? "Delete an automation?" : "Approve an automation?"} />
)

const WORKFLOW_CARD: Record<string, string> = { create: "Add the workflow", update: "Change the workflow", delete: "Delete the workflow" }

export function WorkflowChangeCard({ data, hostId }: { data: PromptData; hostId: string }) {
  const change = Option.getOrUndefined(workflowChangeOf(data.input))
  const op = change?.op ?? "create"
  const w = change?.workflow
  const graph = workflowGraph(w)
  const project = change?.project.name ?? ""
  return (
    <ApprovalCard
      data={data}
      hostId={hostId}
      deletion={op === "delete"}
      icon={op === "delete" ? Trash2 : WorkflowIcon}
      title={
        <>
          {WORKFLOW_CARD[op] ?? "Change the workflow"} <span className="font-medium">{w?.name}</span>
          {op === "create" ? ` to ${project}` : ` in ${project}`}
        </>
      }
      detail={change ? <WorkflowChangeDetail change={change} /> : undefined}
      summary={change?.reason || (graph ? graphText(graph) : undefined)}
    />
  )
}
