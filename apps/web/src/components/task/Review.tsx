import { useAtomValue } from "@effect/atom-react"
import { query, type HostTask as Task, type QueryResult } from "@huntaway/client"
import type { ChangeSummary, Review, ReviewerRun, ReviewState, Turn } from "@huntaway/contracts"
import { clsx } from "clsx"
import { AsyncResult, Atom } from "effect/reactivity"
import { AlertTriangle, CheckCircle2, ChevronDown, ChevronRight, CircleSlash, FileText, Loader2, MessageSquareText, RotateCw, ScanSearch } from "lucide-react"
import { Suspense, useMemo, useState, type MouseEvent } from "react"
import { useBoard } from "../../state/board"
import { useMutation } from "../../state/mutation"
import { openTask } from "../../state/route"
import { useProject, useShallow } from "../boardHelpers"
import { Button, CARD_BADGE, ErrorBox, localeString, plural, resultError, resultValue, Wide } from "../ui"
import { preloadable } from "../ui/preloadable"
import { Markdown } from "./thread/Markdown"
import { turnStat, useTurns } from "./turns"
import { useHydratedTask } from "./view/useSoughtTask"

const PatchBox = preloadable(() => import("../changes/git/Patches").then((m) => m.PatchBox))

export const reviewParts = (r: Review): ReadonlyArray<ReviewerRun> =>
  r.reviewers.length > 0 ? r.reviewers : [{ thread_id: r.thread_id, label: "", state: r.state, summary: r.summary, issues: r.issues }]

const useThreads = (r: Review | null | undefined) => useBoard(useShallow((s) => (r ? reviewParts(r).map((p) => s.tasks[p.thread_id]) : [])))

interface Described {
  readonly label: string
  readonly headline: string
  readonly title: string
  readonly tone: "running" | "ok" | "warn" | "muted"
}

function describe(
  r: { readonly state: ReviewState; readonly summary: string | null; readonly issues: ReadonlyArray<string> },
  threads: ReadonlyArray<Task | undefined>,
  done = 0,
  of = 1,
): Described {
  if (r.state === "running") {
    const waiting = threads.find((t) => t?.running && t.attention_reason)
    const progress = of > 1 ? ` ${done}/${of}` : ""
    return waiting
      ? { label: "review waiting", headline: "The reviewer is waiting for you", title: `The reviewer is waiting: ${waiting.attention_reason}`, tone: "warn" }
      : {
          label: `reviewing${progress}`,
          headline: `Reviewing…${progress}`,
          title: of > 1 ? `${of} reviewers are checking this task's changes` : "A reviewer is checking this task's changes",
          tone: "running",
        }
  }
  if (r.state === "passed") return { label: "reviewed", headline: "No serious issues", title: r.summary ?? "The review found no serious issues", tone: "ok" }
  if (r.state === "issues")
    return {
      label: plural(r.issues.length, "issue"),
      headline: `Found ${plural(r.issues.length, "serious issue")}`,
      title: r.summary ?? "The review found serious issues",
      tone: "warn",
    }
  if (r.state === "failed") return { label: "review failed", headline: "Review failed", title: r.summary ?? "The review didn't finish", tone: "muted" }
  return { label: "review stopped", headline: "Review stopped", title: r.summary ?? "The review was stopped", tone: "muted" }
}

const describeReview = (r: Review, threads: ReadonlyArray<Task | undefined>) => {
  const parts = reviewParts(r)
  return describe(
    r,
    parts.map((p, i) => (p.state === "running" ? threads[i] : undefined)),
    parts.filter((p) => p.state !== "running").length,
    parts.length,
  )
}

const threadToOpen = (r: Review) => {
  const parts = reviewParts(r)
  return (parts.find((p) => p.state === "issues") ?? parts.find((p) => p.state === "running") ?? parts[0])?.thread_id ?? r.thread_id
}

const TONE_TEXT = { running: "text-st-review", ok: "text-emerald-400/90", warn: "text-st-attention", muted: "text-faint" }
const ToneIcon = ({ tone }: { tone: Described["tone"] }) =>
  tone === "ok" ? <CheckCircle2 size={11} /> : tone === "warn" ? <AlertTriangle size={11} /> : <CircleSlash size={11} />

export const showsReview = (t: Task) => !!t.review && (t.review.state === "running" || (!t.running && t.status !== "done"))

export function ReviewBadge({ task, compact }: { task: Task; compact?: boolean | undefined }) {
  const r = task.review
  const threads = useThreads(r)
  if (!r || !showsReview(task)) return null
  const { label, title, tone } = describeReview(r, threads)
  return (
    <button
      onClick={(e: MouseEvent) => {
        e.stopPropagation()
        openTask(threadToOpen(r))
      }}
      title={`${compact ? `Review: ${label}\n` : ""}${title}\n\nClick to open the review thread.`}
      className={clsx(CARD_BADGE, "hover:underline", TONE_TEXT[tone])}
    >
      {tone === "running" ? <span className="inline-block h-1.5 w-1.5 animate-pulse-dot rounded-full bg-st-review" /> : <ToneIcon tone={tone} />}
      {!compact ? (
        label
      ) : r.state === "issues" ? (
        <span>
          {r.issues.length}
          <Wide> {r.issues.length === 1 ? "issue" : "issues"}</Wide>
        </span>
      ) : (
        <Wide>{label}</Wide>
      )}
    </button>
  )
}

export function ReviewDot({ task }: { task: Task }) {
  const r = task.review
  const threads = useThreads(r)
  if (!r || !showsReview(task)) return null
  const { title, tone } = describeReview(r, threads)
  if (tone !== "running" && tone !== "warn") return null
  return (
    <span title={title} className={clsx("inline-block h-1.5 w-1.5 rounded-full", tone === "running" ? "animate-pulse-dot bg-st-review" : "bg-st-attention")} />
  )
}

function Findings({ summary, issues, running }: { summary: string | null; issues: ReadonlyArray<string>; running: boolean }) {
  return (
    <>
      {summary && !running && (
        <div className="text-muted">
          <Markdown text={summary} />
        </div>
      )}
      {issues.length > 0 && (
        <ol className="list-decimal space-y-1.5 pl-4 text-muted">
          {issues.map((i) => (
            <li key={i}>
              <Markdown text={i} />
            </li>
          ))}
        </ol>
      )}
    </>
  )
}

function ReviewerPart({ part, thread, current }: { part: ReviewerRun; thread: Task | undefined; current: boolean }) {
  const d = describe(part, [thread])
  return (
    <div className={clsx("space-y-1.5 rounded-lg border p-2.5", current ? "border-st-review/40" : "border-line")}>
      <div className="flex items-center gap-1.5">
        {part.state === "running" ? (
          <Loader2 size={11} className="shrink-0 animate-spin text-st-review" />
        ) : (
          <span className={clsx("shrink-0", TONE_TEXT[d.tone])}>
            <ToneIcon tone={d.tone} />
          </span>
        )}
        <span className="min-w-0 truncate font-medium text-fg" title={part.label}>
          {part.label || "Reviewer"}
        </span>
        <span className={clsx("shrink-0", TONE_TEXT[d.tone])}>{d.label}</span>
        {!current && (
          <button className="ml-auto shrink-0 text-faint hover:text-fg" title="Open this reviewer's thread" onClick={() => openTask(part.thread_id)}>
            <MessageSquareText size={12} />
          </button>
        )}
      </div>
      <Findings summary={part.summary} issues={part.issues} running={part.state === "running"} />
    </div>
  )
}

export function ReviewVerdict({ task }: { task: Task }) {
  const hydrated = useHydratedTask(task) ?? task
  const r = hydrated.review
  const threads = useThreads(r)
  if (!r) return <div className="text-faint">{hydrated.detail_omitted ? "Loading review…" : "Not reviewed yet"}</div>
  const d = describeReview(r, threads)
  const parts = reviewParts(r)
  return (
    <div className="space-y-1.5">
      <button
        className={clsx("flex items-center gap-1.5 hover:underline", TONE_TEXT[d.tone])}
        title={`${d.title}\n\nClick to open the review thread.`}
        onClick={() => openTask(threadToOpen(r))}
      >
        {r.state === "running" ? <Loader2 size={12} className="animate-spin" /> : <ScanSearch size={12} />}
        {d.headline}
      </button>
      {parts.length > 1 ? (
        parts.map((p, i) => <ReviewerPart key={p.thread_id} part={p} thread={threads[i]} current={false} />)
      ) : (
        <Findings summary={r.summary} issues={r.issues} running={r.state === "running"} />
      )}
    </div>
  )
}

const roundsOf = (r: Review, rounds: number) => rounds + r.extra_rounds

export function MoreFixRounds({ task, className }: { task: Task; className?: string | undefined }) {
  const r = task.review
  const rounds = useProject(task.project_id)?.review_rounds
  const [{ busy, error: err }, extendReview] = useMutation("tasks.extendReview")
  const out = r?.state === "issues" && r.issues.length > 0 && rounds !== undefined && r.fixes >= roundsOf(r, rounds)
  if (!r || !out || rounds === undefined || task.kind !== "task" || task.running || task.status === "done" || task.merging) return null
  const more = Math.max(rounds, 1)
  return (
    <div className={clsx("flex flex-wrap gap-2", className)}>
      <Button
        size="sm"
        disabled={busy}
        onClick={() => void extendReview(task.host_id, { id: task.id })}
        title={`Send the review's ${plural(r.issues.length, "issue")} to the agent to fix, and review its changes again after each round, up to ${roundsOf(r, rounds) + more} rounds in all`}
      >
        {busy ? <Loader2 size={12} className="animate-spin" /> : <RotateCw size={12} />}{" "}
        {more === 1 ? "Another round of fixes" : `${more} more rounds of fixes`}
      </Button>
      {err && <ErrorBox className="basis-full">{err}</ErrorBox>}
    </div>
  )
}

export function ReviewSummary({ task: rawTask, threadId }: { task: Task; threadId?: string | undefined }) {
  const task = useHydratedTask(rawTask) ?? rawTask
  const r = task.review
  const threads = useThreads(r)
  const rounds = useProject(task.project_id)?.review_rounds
  const [{ busy, error: err }, review] = useMutation("tasks.review")
  const d = r && describeReview(r, threads)
  const parts = r ? reviewParts(r) : []
  return (
    <div className="space-y-2.5 text-[12.5px]">
      {!r || !d ? (
        <div className="text-muted">Not reviewed yet. The task's changes are reviewed when its agent finishes.</div>
      ) : (
        <>
          <div className={clsx("flex items-center gap-1.5", d.tone === "ok" ? "text-emerald-300" : d.tone === "muted" ? "text-muted" : TONE_TEXT[d.tone])}>
            {r.state === "running" ? <Loader2 size={12} className="animate-spin" /> : <ScanSearch size={12} />}
            <span>{d.headline}</span>
            {r.head && <span className="ml-auto font-mono text-[11px] text-faint">{r.head.slice(0, 7)}</span>}
          </div>
          {parts.length > 1 ? (
            parts.map((p, i) => <ReviewerPart key={p.thread_id} part={p} thread={threads[i]} current={p.thread_id === threadId} />)
          ) : (
            <Findings summary={r.summary} issues={r.issues} running={r.state === "running"} />
          )}
          {r.state === "issues" && r.fixes > 0 && (
            <div className="text-[11.5px] text-faint">
              Sent to the agent to fix (round {r.fixes}
              {rounds !== undefined && ` of ${roundsOf(r, rounds)}`}).
            </div>
          )}
        </>
      )}
      <div className="flex flex-wrap gap-2 pt-1">
        {r && !threadId && parts.length === 1 && (
          <Button size="sm" variant="ghost" onClick={() => openTask(r.thread_id)}>
            <MessageSquareText size={12} /> Review thread
          </Button>
        )}
        {r?.state !== "running" && task.kind === "task" && (
          <Button
            size="sm"
            disabled={busy || task.running}
            onClick={() => void review(task.host_id, { id: task.id })}
            title={task.running ? "Wait for the agent to finish" : undefined}
          >
            {busy ? <Loader2 size={12} className="animate-spin" /> : <ScanSearch size={12} />} {r ? "Review again" : "Review now"}
          </Button>
        )}
        <MoreFixRounds task={task} className="contents" />
      </div>
      {err && <ErrorBox>{err}</ErrorBox>}
      {!threadId && task.kind === "task" && <FixRounds task={task} />}
    </div>
  )
}

const firstLine = (text: string | null | undefined) =>
  (text ?? "")
    .split("\n")
    .map((l) =>
      l
        .replace(/^\s*(#+|[-*>]|\d+\.)\s*/, "")
        .replace(/[*_`]/g, "")
        .trim(),
    )
    .find((l) => l.length > 0) ?? ""

export function SummaryBar({ task }: { task: Task }) {
  const [open, setOpen] = useState(false)
  const all = task.summaries
  const running = all.some((s) => s.state === "running")
  const done = all.find((s) => s.state === "done" && s.text)
  const stale = !!done?.head && !!task.review?.head && done.head !== task.review.head
  const label = running
    ? "Summarising the changes…"
    : done
      ? all.length > 1
        ? `${all.length} summaries of the changes`
        : "Summary of the changes"
      : all.some((s) => s.state === "failed")
        ? "Summary failed"
        : all.length > 0
          ? "Summary stopped"
          : "No summary yet"
  const preview = running ? "" : firstLine(done?.text)
  return (
    <div className="shrink-0 px-5 pb-2 narrow:px-2" data-summary-bar={open ? "open" : "folded"}>
      <div className="mx-auto w-full max-w-3xl rounded-xl border border-line bg-panel-2/60 text-[12px]">
        <button
          type="button"
          onClick={() => setOpen(!open)}
          aria-expanded={open}
          className="flex w-full min-w-0 items-center gap-1.5 px-3 py-1.5 text-left"
          title={open ? "Fold the summary" : "Show the summary of the changes"}
        >
          {open ? <ChevronDown size={12} className="shrink-0 text-faint" /> : <ChevronRight size={12} className="shrink-0 text-faint" />}
          {running ? <Loader2 size={12} className="shrink-0 animate-spin text-st-review" /> : <FileText size={12} className="shrink-0 text-muted" />}
          <span className={clsx("shrink-0", running ? "text-st-review" : done ? "text-fg" : "text-muted")}>{label}</span>
          {stale && <span className="shrink-0 text-st-attention">· out of date</span>}
          {!open && preview && <span className="min-w-0 truncate text-faint">· {preview}</span>}
        </button>
        {open && (
          <div className="max-h-[45vh] overflow-y-auto border-t border-line px-3 py-2.5">
            <ChangeSummaryView task={task} />
          </div>
        )}
      </div>
    </div>
  )
}

export function ChangeSummaryView({ task: rawTask, threadId }: { task: Task; threadId?: string | undefined }) {
  const task = useHydratedTask(rawTask) ?? rawTask
  const all = task.summaries
  const list = threadId ? all.filter((s) => s.thread_id === threadId) : all
  const auto = useProject(task.project_id)?.auto_summary
  const [{ busy, error: err }, summarizeCall] = useMutation("tasks.summarize")
  const running = all.some((s) => s.state === "running")
  return (
    <div className="space-y-2.5 text-[12.5px]">
      {!list.length ? (
        <div className="text-muted">
          No summary yet.{" "}
          {auto === false
            ? "This project doesn't summarise changes automatically (Settings → Review)."
            : "An agent summarises the changes here once the task's review passes."}
        </div>
      ) : (
        list.map((s) => <SummaryBlock key={s.thread_id} task={task} s={s} several={all.length > 1 && !threadId} link={!threadId} />)
      )}
      <div className="flex flex-wrap gap-2 pt-1">
        {!running && task.kind === "task" && (
          <Button
            size="sm"
            disabled={busy || task.running}
            onClick={() => void summarizeCall(task.host_id, { id: task.id })}
            title={task.running ? "Wait for the agent to finish" : undefined}
          >
            {busy ? <Loader2 size={12} className="animate-spin" /> : <FileText size={12} />}{" "}
            {all.length > 0 ? (all.length > 1 ? "Summarise all again" : "Summarise again") : "Summarise now"}
          </Button>
        )}
      </div>
      {err && <ErrorBox>{err}</ErrorBox>}
    </div>
  )
}

function SummaryBlock({ task, s, several, link }: { task: Task; s: ChangeSummary; several: boolean; link: boolean }) {
  const thread = useBoard((st) => st.tasks[s.thread_id])
  const stale = !!s.head && !!task.review?.head && s.head !== task.review.head
  const waiting = s.state === "running" && thread?.running && thread.attention_reason
  return (
    <div className={clsx("space-y-2", several && "rounded-md border border-line p-2.5")}>
      <div className={clsx("flex items-center gap-1.5", s.state === "running" ? "text-st-review" : s.state === "done" ? "text-muted" : "text-faint")}>
        {s.state === "running" ? <Loader2 size={12} className="animate-spin" /> : <FileText size={12} />}
        <span>
          {s.state === "running"
            ? waiting
              ? "The summarizer is waiting for you"
              : "Summarising the changes…"
            : s.state === "done"
              ? "Summary of the changes"
              : s.state === "failed"
                ? "Summary failed"
                : "Summary stopped"}
        </span>
        {s.name && <span className="font-medium text-fg">· {s.name}</span>}
        {s.label && <span className="text-faint">· {s.label}</span>}
        {s.head && <span className="ml-auto font-mono text-[11px] text-faint">{s.head.slice(0, 7)}</span>}
      </div>
      {(!!s.skills?.length || s.custom_prompt) && (
        <div className="flex flex-wrap items-center gap-1 text-[11px] text-faint">
          {s.skills?.map((k) => (
            <span key={k} className="rounded bg-panel px-1.5 py-0.5 font-mono" title="A skill this summarizer was asked to use">
              {k}
            </span>
          ))}
          {s.custom_prompt && <span className="rounded bg-panel px-1.5 py-0.5">own prompt</span>}
        </div>
      )}
      {stale && <div className="text-[11.5px] text-st-attention">The agent has changed the work since this summary was written.</div>}
      {s.text && s.state !== "running" && (
        <div className={s.state === "done" ? "text-fg" : "text-muted"}>
          <Markdown text={s.text} />
        </div>
      )}
      {link && (
        <div>
          <Button size="sm" variant="ghost" onClick={() => openTask(s.thread_id)}>
            <MessageSquareText size={12} /> Summary thread
          </Button>
        </div>
      )}
    </div>
  )
}

interface Round {
  round: number
  first: Turn
  last: Turn
  turns: number
}
const noDiff: Atom.Atom<QueryResult<"checkpoints.turnDiff">> = Atom.make<QueryResult<"checkpoints.turnDiff">>(AsyncResult.initial())

function FixRounds({ task }: { task: Task }) {
  const { data } = useTurns(task)
  const rounds = useMemo(() => {
    const out: Array<Round> = []
    for (const t of data?.turns ?? []) {
      const last = out.at(-1)
      if (t.review_round) out.push({ round: t.review_round, first: t, last: t, turns: 1 })
      else if (last && t.run_id && t.run_id === last.first.run_id) {
        last.last = t
        last.turns += 1
      }
    }
    return out.toReversed()
  }, [data])
  if (!rounds.length) return null
  return (
    <div className="space-y-1.5 border-t border-line pt-3">
      <div className="text-[11.5px] font-medium text-muted">What each round of fixes changed</div>
      {rounds.map((r) => (
        <FixRound key={r.first.n} task={task} r={r} />
      ))}
    </div>
  )
}

function FixRound({ task, r }: { task: Task; r: Round }) {
  const [open, setOpen] = useState(false)
  const [asked, setAsked] = useState(false)
  const from = r.first.before_n
  const can = from !== null && r.first.diff && r.last.diff
  const result = useAtomValue(asked && from !== null ? query("checkpoints.turnDiff", task.host_id, { task_id: task.id, from, to: r.last.n }) : noDiff)
  const error = resultError(result)
  const diff = error !== null ? { error } : (resultValue(result) ?? null)
  const stat = diff && "stats" in diff ? turnStat(Object.assign({}, r.last, { stats: diff.stats })) : r.turns === 1 ? turnStat(r.last) : `${r.turns} turns`
  return (
    <div className="rounded-lg border border-line">
      <button
        className="flex w-full items-center gap-1.5 px-2.5 py-1.5 text-left hover:bg-white/[0.03]"
        onClick={() => {
          setOpen(!open)
          if (!open && can) setAsked(true)
        }}
        disabled={!can}
        title={can ? undefined : "There are no checkpoints from around this round"}
      >
        {open ? <ChevronDown size={12} className="shrink-0 text-faint" /> : <ChevronRight size={12} className="shrink-0 text-faint" />}
        <span className="font-medium text-fg">Round {r.round}</span>
        <span className="min-w-0 flex-1 truncate text-faint">
          {stat}
          {r.last.stale && " · rewound"}
        </span>
        <span className="shrink-0 text-[11px] text-faint">{localeString(r.last.at)}</span>
      </button>
      {open && (
        <div className="px-2.5 pb-2.5">
          {!diff ? (
            <Loader2 size={12} className="animate-spin text-faint" />
          ) : "error" in diff ? (
            <div className="text-[11.5px] text-red-300">{diff.error}</div>
          ) : (
            <>
              {diff.excluded.length > 0 && (
                <div className="mb-1.5 text-[11.5px] text-faint" title={diff.excluded.join("\n")}>
                  Left out: {plural(diff.excluded.length, "file")} git brought in (a merge, pull or rebase).
                </div>
              )}
              {diff.too_large ? (
                <div className="text-[11.5px] text-amber-300">The diff is too big to show here: see the Changes tab's Turns.</div>
              ) : (
                <Suspense fallback={null}>
                  <PatchBox patch={diff.patch} empty="No changes in this round" />
                </Suspense>
              )}
            </>
          )}
        </div>
      )}
    </div>
  )
}
