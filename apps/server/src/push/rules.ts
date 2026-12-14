import type { PushEvents, PushEventsPatch, Status, Task } from "@huntaway/contracts"
import { EXIT_PLAN, isQuestion, shownKind } from "../permissions/prompts.ts"

export type PushEvent = "attention" | "review" | "merge" | "done" | "prompt" | "reply" | "report"

export const DEFAULT_EVENTS: PushEvents = { attention: true, review: true, merge: false, done: false, prompts: "assistant", replies: false, reports: true }
export const MISSING_EVENTS: PushEvents = { attention: true, review: true, merge: false, done: false, prompts: "assistant", replies: false, reports: false }

export const mergedEvents = (old: PushEvents, patch: PushEventsPatch): PushEvents => ({
  attention: patch.attention ?? old.attention,
  review: patch.review ?? old.review,
  merge: patch.merge ?? old.merge,
  done: patch.done ?? old.done,
  prompts: patch.prompts ?? old.prompts,
  replies: patch.replies ?? old.replies,
  reports: patch.reports ?? old.reports,
})

const EVENT_STATUS: Partial<Record<PushEvent, Status>> = {
  attention: "needs_attention",
  prompt: "needs_attention",
  review: "in_review",
  merge: "ready_for_merge",
  done: "done",
}
export const eventStatus = (e: PushEvent): Status | null => EVENT_STATUS[e] ?? null

export const STOPPED = "Stopped by user"

export const readyToCheck = (t: Pick<Seen, "status" | "running" | "review">): boolean =>
  t.status === "in_review" && !t.running && (t.review === null || t.review.state === "passed")

export interface Seen extends Pick<Task, "kind" | "status" | "running" | "attention_reason"> {
  readonly review: { readonly state: NonNullable<Task["review"]>["state"] } | null
}

export const seenOf = ({ kind, status, running, attention_reason, review }: Seen): Seen => ({
  kind,
  status,
  running,
  attention_reason,
  review: review === null ? null : { state: review.state },
})

export const taskEvent = (prev: Seen, next: Seen): Exclude<PushEvent, "prompt" | "reply" | "report"> | null => {
  if (next.kind !== "task") return null
  if (next.status === "needs_attention" && prev.status !== "needs_attention") return next.attention_reason !== STOPPED ? "attention" : null
  if (readyToCheck(next) && !readyToCheck(prev)) return "review"
  if (next.status === "ready_for_merge" && prev.status !== "ready_for_merge") return "merge"
  return next.status === "done" && prev.status !== "done" ? "done" : null
}

export const wants = (events: PushEvents, e: PushEvent): boolean =>
  e === "reply" ? events.replies : e === "report" ? events.reports : e === "prompt" ? false : events[e]

export const wantsPrompt = (events: PushEvents, t: Pick<Task, "kind" | "task_type">): boolean =>
  t.kind === "task" && (events.prompts === "all" || (events.prompts === "assistant" && (t.task_type === "assistant" || t.task_type === "routine")))

const cut = (text: string): string => {
  const chars = Array.from(text)
  return chars.length > 200 ? `${chars.slice(0, 199).join("")}…` : text
}

const STATIC_BODY: Partial<Record<PushEvent, string>> = {
  merge: "Ready for merge",
  reply: "Replied",
  report: "Posted a report",
  prompt: "Waiting for your answer",
}

export const notificationText = (
  e: PushEvent,
  t: Pick<Task, "key" | "title" | "attention_reason" | "review" | "resolution">,
): { readonly title: string; readonly body: string } => {
  const body =
    STATIC_BODY[e] ??
    (e === "attention"
      ? t.attention_reason
        ? `Needs attention: ${t.attention_reason}`
        : "Needs attention"
      : e === "review"
        ? t.review?.state === "passed"
          ? "Ready to review: its review passed"
          : "Ready to review"
        : t.resolution === "not_done"
          ? "Closed: not done"
          : t.resolution === "wont_fix"
            ? "Closed: won't fix"
            : "Done")
  return { title: `${t.key} ${t.title}`, body: cut(body) }
}

const PROMPT_LABELS: Record<string, string> = {
  project: "Approve a project change?",
  delete_task: "Delete a task?",
  automation: "Approve an automation?",
  workflow: "Approve a workflow?",
}

export const promptText = (prompt: { readonly kind: string; readonly tool_name: string; readonly input: unknown }): string =>
  PROMPT_LABELS[shownKind(prompt.kind, prompt.input)] ??
  (isQuestion(prompt.tool_name)
    ? "The agent has questions for you"
    : prompt.tool_name === EXIT_PLAN
      ? "Plan ready for approval"
      : `Approve ${prompt.tool_name || "a tool"}?`)

export const reportText = (report: {
  readonly automation: string
  readonly outcome: string
  readonly text: string
}): { readonly title: string; readonly body: string } | null => {
  const first =
    report.text
      .split("\n")
      .map((l) => l.trim().replace(/^[#*\- ]+/, ""))
      .find((l) => l !== "") ?? ""
  const body = report.outcome === "reported" ? first || "Posted a report" : report.outcome === "failed" ? `Failed: ${first}` : null
  return body === null ? null : { title: report.automation || "A routine", body: cut(body) }
}

export const endpointProblem = (endpoint: string): string | null => {
  const url = URL.parse(endpoint)
  if (url === null) return "endpoint must be a URL"
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)
  return url.protocol === "https:" || (url.protocol === "http:" && local) ? null : "endpoint must be an https: URL"
}
