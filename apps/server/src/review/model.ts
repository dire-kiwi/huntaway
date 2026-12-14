import { Cause, Option, Result, Schema } from "effect"
import type { ChangeSummary, Profile, Project, Review, Reviewer, ReviewerRun, Task, TaskId, Timestamp } from "@huntaway/contracts"
import { reviewFound, reviewIssues } from "../prompts/reviewFixes.ts"
import { outcomeOf } from "../runs/finish.ts"
import type { Outcome, Run } from "../runs/Run.ts"

export class ReviewRefused extends Schema.TaggedError<ReviewRefused, { readonly brand: unique symbol }>()("ReviewRefused", {
  reason: Schema.String,
  invalid: Schema.Boolean,
}) {
  static readonly conflict = (reason: string) => new ReviewRefused({ reason, invalid: false })
  static readonly invalid = (reason: string) => new ReviewRefused({ reason, invalid: true })
}

export const MAX_REVIEWERS = 6
export const SUMMARY = "summary"
export const DEFAULT_REVIEWER: Reviewer = { claude_config_id: null, model: null, effort: null }

export const nonBlank = (s: string | null | undefined): string | null => (s != null && s.trim() !== "" ? s : null)
export const same = (a: string | null | undefined, b: string | null | undefined): boolean => (a ?? null) === (b ?? null)

const lines = (s: string): Array<string> => {
  if (s === "") return []
  const out = s.split("\n").map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  if (s.endsWith("\n")) out.pop()
  return out
}

export const firstLine = (s: string): string => lines(s)[0] ?? ""

export const failureText = (cause: Cause.Cause<unknown>): string => {
  const found = Cause.findErrorOption(cause)
  if (Option.isSome(found)) {
    const e: unknown = found.value
    if (typeof e === "object" && e !== null) {
      if ("detail" in e && typeof e.detail === "string") return e.detail
      if ("reason" in e && typeof e.reason === "string") return e.reason
      if ("message" in e && typeof e.message === "string" && e.message !== "") return e.message
    }
  }
  return firstLine(Cause.pretty(cause)) || "it failed"
}

export const recoveredOutcome = (run: Run): Outcome =>
  outcomeOf(run, { code: run.saw_result ? 0 : null, signal: null, error: "the server stopped before the run's end was handled" }, "")

export const label = (configName: string | null, model: string | null, effort: string | null): string =>
  [configName ?? "Claude", model, effort].filter((x) => x !== null).join(" · ")

export const reviewersFor = (project: Pick<Project, "reviewers">, profile: Pick<Profile, "reviewers"> | null): ReadonlyArray<Reviewer> =>
  project.reviewers.length > 0 ? project.reviewers : profile !== null && profile.reviewers.length > 0 ? profile.reviewers : [DEFAULT_REVIEWER]

export const summarizersFor = (project: Pick<Project, "summarizers">, profile: Pick<Profile, "summarizers"> | null): ReadonlyArray<Reviewer> =>
  project.summarizers.length > 0 ? project.summarizers : profile !== null && profile.summarizers.length > 0 ? profile.summarizers : [DEFAULT_REVIEWER]

export const isSummary = (thread: Pick<Task, "kind" | "task_type">): boolean => thread.kind === "review" && thread.task_type === SUMMARY
export const isReviewer = (thread: Pick<Task, "kind" | "task_type">): boolean => thread.kind === "review" && thread.task_type === null

type Mutable<T> = { -readonly [K in keyof T]: T[K] }

export const withParts = (r: Review): Review => {
  if (r.reviewers.length > 0 || r.thread_id === "") return r
  const part: Mutable<ReviewerRun> = { thread_id: r.thread_id, label: "", state: r.state, summary: r.summary, issues: [...r.issues] }
  if (r.verdict !== undefined) part.verdict = r.verdict
  const { verdict: _verdict, ...rest } = r
  return { ...rest, reviewers: [part] }
}

export const inProgress = (review: Review | null, thread: TaskId): Review | null => {
  if (review === null || review.state !== "running") return null
  const r = withParts(review)
  return r.reviewers.some((p) => p.thread_id === thread && p.state === "running") ? r : null
}

export const combine = (r: Review): Review => {
  if (r.reviewers.some((p) => p.state === "running")) return Object.assign({}, r, { state: "running" as const })
  const several = r.reviewers.length > 1
  const issues = r.reviewers.flatMap((p) => p.issues.map((i) => (several ? `(${p.label}) ${i}` : i)))
  const all = (st: ReviewerRun["state"]) => r.reviewers.every((p) => p.state === st)
  const state = issues.length > 0 ? "issues" : all("passed") ? "passed" : all("stopped") ? "stopped" : "failed"
  const each = r.reviewers.filter((p) => p.summary !== null).map((p) => `**${p.label}:** ${p.summary}`)
  const summary = r.reviewers.length === 1 ? (r.reviewers[0]?.summary ?? null) : each.length > 0 ? each.join("\n\n") : null
  const { verdict: _verdict, ...rest } = r
  return { ...rest, state, issues, summary, ...(state === "passed" ? { fixes: 0, extra_rounds: 0 } : {}) }
}

export const endPart = (
  review: Review | null,
  thread: TaskId,
  end: (p: ReviewerRun) => Pick<ReviewerRun, "state" | "summary">,
  at: Timestamp,
): Review | null => {
  const r = inProgress(review, thread)
  if (r === null) return null
  const reviewers = r.reviewers.map((p) => {
    if (p.thread_id !== thread) return p
    const ended = end(p)
    const { verdict: _verdict, ...rest } = p
    return { ...rest, state: ended.state, summary: ended.summary, issues: ended.state === "issues" ? p.issues : [] }
  })
  return Object.assign({}, combine(Object.assign({}, r, { reviewers })), { updated_at: at })
}

export const reviewerEnd =
  (outcome: Outcome, attention: string | null) =>
  (part: ReviewerRun): Pick<ReviewerRun, "state" | "summary"> => {
    if (outcome._tag === "Cancelled") return { state: "stopped", summary: "The review was stopped." }
    if (outcome._tag === "Failed") return { state: "failed", summary: `The review failed: ${firstLine(outcome.reason)}` }
    if (attention !== null) return { state: "failed", summary: `The reviewer asked: ${attention}` }
    if (part.verdict === undefined) return { state: "failed", summary: "The reviewer finished without submitting a verdict." }
    return { state: part.verdict === "pass" ? "passed" : "issues", summary: part.summary }
  }

export interface Submitted {
  readonly verdict: "pass" | "needs_fixes"
  readonly summary?: string | undefined
  readonly serious_issues: ReadonlyArray<string>
  readonly minor_issues?: ReadonlyArray<string> | undefined
}

const trimmed = (list: ReadonlyArray<string>) => list.map((i) => i.trim()).filter((i) => i !== "")

export const submission = (args: Submitted) => {
  const summary = nonBlank(args.summary)?.trim() ?? null
  const issues = trimmed(args.serious_issues)
  if (args.verdict === "needs_fixes" && issues.length === 0) {
    issues.push(summary ?? "The reviewer asked for fixes without saying what they are; see the review thread.")
  }
  return {
    summary,
    verdict: issues.length > 0 ? ("issues" as const) : ("pass" as const),
    issues,
    minor: args.minor_issues === undefined ? null : trimmed(args.minor_issues),
  }
}

export const submitted = (review: Review, thread: TaskId, s: ReturnType<typeof submission>, at: Timestamp): Review =>
  Object.assign({}, review, {
    reviewers: review.reviewers.map((p) => (p.thread_id === thread ? Object.assign({}, p, { summary: s.summary, verdict: s.verdict, issues: s.issues }) : p)),
    updated_at: at,
  })

export const stopReview = (review: Review | null, why: string, at: Timestamp): { readonly review: Review; readonly running: ReadonlyArray<TaskId> } | null => {
  if (review === null || review.state !== "running") return null
  const r = withParts(review)
  const running = r.reviewers.filter((p) => p.state === "running").map((p) => p.thread_id)
  const reviewers = r.reviewers.map((p) => {
    if (p.state !== "running") return p
    const { verdict: _verdict, ...rest } = p
    return { ...rest, state: "stopped" as const, summary: why }
  })
  const { verdict: _verdict, ...rest } = r
  return { review: { ...rest, reviewers, state: "stopped", issues: [], summary: why, updated_at: at }, running }
}

export const found = (review: Review): string => reviewFound(review.issues.length, review.reviewers.length)
export const listed = (review: Review): string => reviewIssues(review.issues)

export type IssuesDecision =
  | { readonly _tag: "MovedOn" }
  | { readonly _tag: "OutOfRounds"; readonly reason: string }
  | { readonly _tag: "SendFixes"; readonly review: Review }

export const decideIssues = (task: Pick<Task, "status" | "running">, review: Review, rounds: number): IssuesDecision => {
  if (task.status !== "in_progress" || task.running) return { _tag: "MovedOn" }
  if (review.fixes >= rounds + review.extra_rounds) {
    const what = found(review)
    const reason = review.fixes === 0 ? what : review.fixes === 1 ? `${what} after a round of fixes` : `${what} after ${review.fixes} rounds of fixes`
    return { _tag: "OutOfRounds", reason }
  }
  return { _tag: "SendFixes", review: Object.assign({}, review, { fixes: review.fixes + 1 }) }
}

export const decideExtend = (
  task: Pick<Task, "status" | "merging" | "review" | "running">,
  rounds: number,
): { readonly _tag: "Refused"; readonly reason: string } | { readonly _tag: "Extended"; readonly review: Review; readonly more: number } => {
  const previous = task.review
  if (previous === null || previous.state !== "issues" || previous.issues.length === 0) {
    return { _tag: "Refused", reason: "the task's latest review didn't find issues to fix" }
  }
  if (previous.fixes < rounds + previous.extra_rounds) return { _tag: "Refused", reason: "the task hasn't used up its rounds of fixes" }
  if (task.running) return { _tag: "Refused", reason: "the agent is working on the task; wait for it to finish or stop it" }
  if (task.status === "done" || task.merging) return { _tag: "Refused", reason: "the task is done or merging; move it to another column first" }
  const more = Math.max(rounds, 1)
  return { _tag: "Extended", review: { ...previous, extra_rounds: previous.extra_rounds + more, fixes: previous.fixes + 1 }, more }
}

const MINOR = new Set(["minor", "nit", "nits", "nitpick", "nitpicks", "suggestion", "suggestions"])
const DENIAL = new Set(["no", "without", "nor", "any", "zero"])

export const mentionsMinor = (summary: string): boolean =>
  summary
    .toLowerCase()
    .split(/[.,;:!?\n]/u)
    .some((clause) => {
      const words = clause.split(/[^\p{Alphabetic}\p{Nd}\p{Nl}\p{No}]/u).filter((w) => w !== "")
      return words.some((w, i) => MINOR.has(w) && !words.slice(Math.max(0, i - 4), i).some((p) => DENIAL.has(p)))
    })

export const minorNoted = (minor: number | null, summary: string | null): boolean =>
  (minor !== null && minor > 0) || (summary !== null && mentionsMinor(summary))

const jsonText = Schema.encodeResult(Schema.fromJsonString(Schema.Unknown))

export const variantKey = (spec: Reviewer): string => {
  const name = spec.name?.trim() ?? ""
  const prompt = spec.prompt?.trim() ?? ""
  const skills = spec.skills ?? []
  return name === "" && prompt === "" && skills.length === 0 ? "" : Result.getOrElse(jsonText({ name, prompt, skills }), () => "")
}

export const summaryEnd = (outcome: Outcome, attention: string | null, written: string | null): Pick<ChangeSummary, "state" | "text"> => {
  if (outcome._tag === "Cancelled") return { state: "stopped", text: "The summary was stopped." }
  if (outcome._tag === "Failed") return { state: "failed", text: `The summary failed: ${firstLine(outcome.reason)}` }
  if (attention !== null) return { state: "failed", text: `The summarizer asked: ${attention}` }
  const w = written?.trim() ?? ""
  return w !== "" ? { state: "done", text: w } : { state: "failed", text: "The summarizer finished without writing a summary." }
}

export const stopSummaries = (
  all: ReadonlyArray<ChangeSummary>,
  why: string,
  at: Timestamp,
): { readonly summaries: ReadonlyArray<ChangeSummary>; readonly running: ReadonlyArray<TaskId> } | null => {
  const running = all.filter((s) => s.state === "running").map((s) => s.thread_id)
  if (running.length === 0) return null
  return { summaries: all.map((s) => (s.state === "running" ? Object.assign({}, s, { state: "stopped" as const, text: why, updated_at: at }) : s)), running }
}
