import type { Notice, Project, Status, Task, Timestamp, Todo } from "@huntaway/contracts"
import type { RunExitStatus } from "../platform/Changes.ts"
import { TODO_NUDGE, todoList } from "../prompts/todoNudge.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { Outcome } from "./Run.ts"
import type { Run, RunKind } from "./Run.ts"

const STDERR_TAIL = 4000
export const PLAN_READY = "Plan ready for review"
export const APPROVAL = "Approve or deny the merge"

const cut = (s: string, max: number): string => (s.length <= max ? s : `${s.slice(0, max)}…`)
const firstLine = (s: string): string | null => (s === "" ? null : (s.split("\n")[0]?.replace(/\r$/u, "") ?? null))

export const outcomeOf = (run: Pick<Run, "stop" | "result_error" | "saw_result">, exit: RunExitStatus, errorTail: string, detached = false): Outcome => {
  if (run.stop !== "none") return Outcome.cancelled
  if (run.result_error !== null) return Outcome.failed(run.result_error)
  if ((exit.code === 0 || detached) && run.saw_result) return Outcome.ok
  const how =
    exit.error ??
    (exit.code !== null
      ? `the agent exited with code ${exit.code}`
      : exit.signal !== null
        ? `the agent was killed by signal ${exit.signal}`
        : "the agent exited unexpectedly")
  const stderr = errorTail.trim()
  return Outcome.failed(stderr === "" ? how : `${how}\n${cut(stderr, STDERR_TAIL)}`)
}

export const unfinished = (task: Pick<Task, "kind" | "todos">): ReadonlyArray<Todo> =>
  task.kind === "task" ? task.todos.filter((x) => x.status !== "completed") : []
export const todoReason = (items: ReadonlyArray<Todo>): string => cut(`Todo list unfinished: ${items.map((x) => x.text).join("; ")}`, 200)
export const nudged = (last: { readonly text: string; readonly auto?: boolean } | null): boolean => last?.auto === true && last.text.startsWith(TODO_NUDGE)

export type Lasting = "assistant" | "pens" | "routine" | "stack" | "learning" | null

export const lastingOf = (task: Pick<Task, "kind" | "task_type" | "project_id">): Lasting => {
  if (task.kind !== "task") return null
  if (task.task_type === "stack" || task.task_type === "learning") return task.task_type
  if (task.project_id !== null) return null
  if (task.task_type === "assistant" || task.task_type === "routine") return task.task_type
  return task.task_type === "pens" || task.task_type === "pen" ? "pens" : null
}

export const reviewDue = (
  task: Pick<Task, "kind" | "worktree_state" | "worktree_path" | "branch">,
  project: Pick<Project, "auto_review" | "use_workflows"> | null,
  noAgents: boolean,
): boolean =>
  task.kind === "task" &&
  project !== null &&
  project.auto_review &&
  !project.use_workflows &&
  !noAgents &&
  task.worktree_state === "ready" &&
  task.worktree_path !== null &&
  task.branch !== null

export interface FinishFacts {
  readonly outcome: Outcome
  readonly run: Pick<Run, "kind" | "attention" | "finished">
  readonly task: Pick<Task, "kind" | "status" | "merging" | "remerge" | "merge_approval" | "task_type" | "project_id" | "todos" | "limit_reset_at">
  readonly limitAhead: boolean
  readonly limitWait: boolean
  readonly configName: string
  readonly mergeHeld: string | null
  readonly mergesToDone: boolean
  readonly finishDue: { readonly status: Status; readonly asksFinish: boolean } | null
  readonly planOnly: boolean
  readonly nudged: boolean
  readonly endOfMergeQueue: number
  readonly reviewDue: boolean
}

export interface FinishDecision {
  readonly notices: ReadonlyArray<Pick<Notice, "level" | "text"> & { readonly detail?: string | undefined }>
  readonly columns: TaskColumns
  readonly sendQueued: boolean
  readonly nudge: ReadonlyArray<Todo> | null
  readonly workDone: boolean
  readonly mergeFinished: boolean
  readonly review: boolean
}

type Column = readonly [Status | null, string | null]

export const decideFinish = (f: FinishFacts): FinishDecision => {
  const notices: Array<FinishDecision["notices"][number]> = []
  const failed = f.outcome._tag === "Failed" ? f.outcome.reason : null
  const isTask = f.task.kind === "task"
  if (f.run.kind === "compact") {
    if (f.outcome._tag === "Cancelled") notices.push({ level: "warning", text: "Compacting stopped" })
    else if (failed !== null) notices.push({ level: "error", text: "Compacting failed", detail: failed })
    return { notices, columns: { running: false }, sendQueued: true, nudge: null, workDone: false, mergeFinished: false, review: false }
  }
  const limit = failed !== null && f.limitAhead ? f.task.limit_reset_at : null
  const waitReset = limit !== null && isTask && !f.task.merging && f.limitWait
  const lasting = lastingOf(f.task)
  let mergeFinished = false
  let column: Column
  if (f.outcome._tag === "Cancelled") {
    notices.push({ level: "warning", text: "Run stopped" })
    column = ["needs_attention", "Stopped by user"]
  } else if (failed !== null && limit !== null) {
    notices.push({ level: "warning", text: `${f.configName} is out of usage`, detail: failed })
    if (waitReset) {
      notices.push({ level: "info", text: `Waiting for ${f.configName}'s usage limit to reset`, detail: `It resets at ${limit}` })
      column = ["in_progress", null]
    } else column = ["needs_attention", firstLine(failed) ?? "Out of usage"]
  } else if (failed !== null) {
    notices.push({ level: "error", text: "Run failed", detail: failed })
    column = ["needs_attention", `Run failed: ${firstLine(failed) ?? ""}`]
  } else if (f.run.attention !== null) column = ["needs_attention", f.run.attention]
  else if (f.task.status === "done") column = [null, null]
  else if (isTask && f.mergeHeld !== null) column = ["needs_attention", f.mergeHeld]
  else if (f.task.merging && f.task.merge_approval === "pending") column = ["needs_attention", APPROVAL]
  else if (f.task.merging && f.run.finished && f.mergesToDone) {
    column = [null, null]
    mergeFinished = true
  } else if (f.task.merging) {
    column = [
      "needs_attention",
      f.mergesToDone ? "The agent finished without saying the task is merged (with finish_work)" : "The agent finished without marking the task merged",
    ]
  } else if (f.task.remerge) column = ["ready_for_merge", null]
  else if (lasting === "assistant" || lasting === "pens" || lasting === "stack" || lasting === "learning") column = ["todo", null]
  else if (lasting === "routine") column = ["done", null]
  else column = ["in_review", null]

  let workDone = false
  if (isTask && column[0] === "in_review" && !f.task.merging && f.finishDue !== null && !f.planOnly) {
    if (f.finishDue.asksFinish && !f.run.finished) column = ["needs_attention", unfinishedWork(f.finishDue.status)]
    else {
      column = [null, null]
      workDone = true
    }
  }
  if (isTask && column[0] === "in_review" && f.planOnly) column = ["needs_attention", PLAN_READY]
  let nudge: ReadonlyArray<Todo> | null = null
  const leaving = isTask && (workDone || (column[0] !== null && column[0] !== "in_progress" && column[0] !== "needs_attention"))
  const items = leaving && f.task.status === "in_progress" && lasting === null ? unfinished(f.task) : []
  if (items.length > 0) {
    workDone = false
    if (f.nudged) column = ["needs_attention", todoReason(items)]
    else {
      column = [null, column[1]]
      nudge = items
    }
  }
  const review = isTask && column[0] === "in_review" && f.reviewDue
  if (review) column = ["in_progress", null]
  const [status, reason] = column
  const columns: { -readonly [K in keyof TaskColumns]: TaskColumns[K] } = { running: false, attention_reason: reason }
  if (waitReset) columns.waiting = true
  if (mergeFinished) columns.merging = false
  if (isTask && status === "needs_attention" && f.mergeHeld !== null) {
    columns.merging = false
    columns.remerge = false
    columns.merge_approval = null
  }
  if (isTask && status !== null) columns.status = status
  if (isTask && status === "ready_for_merge") {
    columns.merging = true
    columns.remerge = false
    columns.position = f.endOfMergeQueue
    notices.push({ level: "info", text: "Back in the merge queue" })
  }
  return { notices, columns, sendQueued: limit === null, nudge, workDone, mergeFinished, review }
}

const STATUS_LABELS: Record<Status, string> = {
  backlog: "Backlog",
  todo: "To do",
  in_progress: "In progress",
  needs_attention: "Needs attention",
  in_review: "In review",
  ready_for_merge: "Ready for merge",
  done: "Done",
}

export const unfinishedWork = (status: Status): string =>
  `The agent ended its turn without saying its work in ${STATUS_LABELS[status]} is done (with finish_work)`

export const nudgeNotice = (items: ReadonlyArray<Todo>) => ({
  level: "info" as const,
  text: "The todo list isn't complete, so the task stays in progress",
  detail: todoList(items),
})

export const isAhead = (at: Timestamp | null, now: Timestamp): boolean => at !== null && at > now
export type EndedKind = RunKind
