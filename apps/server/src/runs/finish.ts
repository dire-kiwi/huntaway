import type { Notice, Project, Status, Task, Timestamp, Todo } from "@huntaway/contracts"
import { TODO_NUDGE, todoList } from "../prompts/todoNudge.ts"
import type { RunExitStatus } from "../platform/Changes.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { Outcome } from "./Run.ts"
import type { Run, RunKind } from "./Run.ts"

// The end of a run (docs/plan/07-agents.md, When a run ends; inventory 01, section 9, "What finish writes to the
// task"; huntaway's runner/output.ts `on_exit` and `finish`, runner/todos.ts, runner/plan.ts): plain functions over the
// facts the end gathers under the task's lock. Merges (M4), workflows (6.6), reviews and summaries (5.x) and routines'
// reports (6.5) give facts that are false or absent until their areas come; their rows are kept, in the old order.

/** How much of `err.log` a failure quotes. */
const STDERR_TAIL = 4000

/** The attention reason of a task whose plan waits for the user (HA-198). */
export const PLAN_READY = "Plan ready for review"
/** The attention reason of a merging task whose merge waits for the user's approval. */
export const APPROVAL = "Approve or deny the merge"

/** A string cut to `max` characters, marked. */
const cut = (s: string, max: number): string => (s.length <= max ? s : `${s.slice(0, max)}…`)

/** The first line of `s`, or null for an empty one (Rust's `s.lines().next()`). */
const firstLine = (s: string): string | null => (s === "" ? null : (s.split("\n")[0]?.replace(/\r$/u, "") ?? null))

/**
 * How a run ended (the old `on_exit`), the last turn's result deciding: a stop is cancelled; a last result that failed
 * is a failure with its error; exit 0 after a result is ok; anything else failed, with how it exited and the end of its
 * `err.log`. A run the board ended at its turn's end, leaving its dev servers running (`detached`, HA-409: see
 * `RunInput`), is ok too, however it was killed.
 */
export const outcomeOf = (run: Pick<Run, "stop" | "result_error" | "saw_result">, exit: RunExitStatus, errorTail: string, detached = false): Outcome => {
  if (run.stop !== "none") return Outcome.cancelled
  if (run.result_error !== null) return Outcome.failed(run.result_error)
  if (exit.code === 0 && run.saw_result) return Outcome.ok
  if (detached && run.saw_result) return Outcome.ok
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

/** The items of a task's todo list that aren't completed. */
export const unfinished = (task: Pick<Task, "kind" | "todos">): ReadonlyArray<Todo> =>
  task.kind === "task" ? task.todos.filter((x) => x.status !== "completed") : []

/** The attention reason of a task its list still held after its agent was asked to finish it. */
export const todoReason = (items: ReadonlyArray<Todo>): string => cut(`Todo list unfinished: ${items.map((x) => x.text).join("; ")}`, 200)

/** Whether the last message the agent was sent is the board's nudge: it was asked to finish its list, and hasn't. */
export const nudged = (last: { readonly text: string; readonly auto?: boolean } | null): boolean => last?.auto === true && last.text.startsWith(TODO_NUDGE)

/**
 * A thread that lasts (the profile's assistant, its routines, the pens threads; HE-105: a stack's own thread, in its
 * project): never held, never reviewed.
 */
export type Lasting = "assistant" | "pens" | "routine" | "stack" | "learning" | null

export const lastingOf = (task: Pick<Task, "kind" | "task_type" | "project_id">): Lasting => {
  if (task.kind === "task" && task.task_type === "stack") return "stack"
  // HE-127: a learning subject's thread, in its project or (HE-135) in none.
  if (task.kind === "task" && task.task_type === "learning") return "learning"
  if (task.kind !== "task" || task.project_id !== null) return null
  if (task.task_type === "assistant") return "assistant"
  if (task.task_type === "pens" || task.task_type === "pen") return "pens"
  if (task.task_type === "routine") return "routine"
  return null
}

/**
 * 4.6: whether `task`'s project reviews its work when its agent finishes (`Reviews.start`'s first checks): a task in a
 * project that reviews automatically and doesn't use workflows, with a ready worktree on a branch, on a host that runs
 * agents. Whether there's anything new to review is for the review to say.
 */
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

/** What the end of a run knows. */
export interface FinishFacts {
  readonly outcome: Outcome
  readonly run: Pick<Run, "kind" | "attention" | "finished">
  readonly task: Pick<Task, "kind" | "status" | "merging" | "remerge" | "merge_approval" | "task_type" | "project_id" | "todos" | "limit_reset_at">
  /** The task's usage limit resets in the future (it ran out in this run). */
  readonly limitAhead: boolean
  /** Its profile has a task out of usage wait for the reset rather than need attention. */
  readonly limitWait: boolean
  /** Its config's name, for what the thread is told. */
  readonly configName: string
  /** Why it needs attention when its merge target (or the level it lands after) was closed or deleted while it ran (`tasks/lanes.ts` `heldReasonOf`). */
  readonly mergeHeld: string | null
  /** Its project's workflow moves a merged task to Done. */
  readonly mergesToDone: boolean
  /**
   * 6.6: the workflow column that takes the task on once its agent's work is done (In progress's, or the one whose prompt
   * it was sent): the status of that column and whether it asked the agent to say so with `finish_work`.
   */
  readonly finishDue: { readonly status: Status; readonly asksFinish: boolean } | null
  /** The run may have written or revised only the task's plan, and no other work (HA-198). */
  readonly planOnly: boolean
  /** The last message its agent was sent was the board's nudge to finish its todo list. */
  readonly nudged: boolean
  /** The end of the Ready for merge column, for a task rejoining the merge queue. */
  readonly endOfMergeQueue: number
  /**
   * 4.6: its project reviews its work automatically (`reviewDue`): one that would go to In review stays in In progress
   * while it's reviewed (HE-66), and goes on to In review once the review lets it.
   */
  readonly reviewDue: boolean
}

/** What the end of a run writes to its task, says in its thread, and does next. */
export interface FinishDecision {
  /** Said in the thread, in order, before what is queued is sent. */
  readonly notices: ReadonlyArray<Pick<Notice, "level" | "text"> & { readonly detail?: string | undefined }>
  /** The task's columns, `running: false` among them. */
  readonly columns: TaskColumns
  /** Send what is queued first (the card then stays where it is), unless the config is out of usage. */
  readonly sendQueued: boolean
  /** Ask the agent to finish its todo list: the items it hasn't. */
  readonly nudge: ReadonlyArray<Todo> | null
  /** 6.6: the task stays in its column for the workflow column whose work this was (`finishDue`), which goes on from there. */
  readonly workDone: boolean
  /** 6.6: its merging agent said it's merged, for its workflow to move it to Done. */
  readonly mergeFinished: boolean
  /** 4.6: the task stays in In progress for its review (`reviewDue`), which is started next. */
  readonly review: boolean
}

type Column = readonly [Status | null, string | null]

/** The old `finish`, first match wins. */
export const decideFinish = (f: FinishFacts): FinishDecision => {
  const notices: Array<FinishDecision["notices"][number]> = []
  const failed = f.outcome._tag === "Failed" ? f.outcome.reason : null
  const isTask = f.task.kind === "task"
  if (f.run.kind === "compact") {
    // A compaction never moves the card.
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
  // The agent marked its own task done (after merging it, say).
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
  // The workflow column whose work this was takes the task on once it's done (HA-276): it stays in its column for it,
  // rather than going to In review. One that waits for the agent to say so needs attention without that (but not for a
  // plan, which isn't the work yet).
  let workDone = false
  if (isTask && column[0] === "in_review" && !f.task.merging && f.finishDue !== null && !f.planOnly) {
    if (f.finishDue.asksFinish && !f.run.finished) column = ["needs_attention", unfinishedWork(f.finishDue.status)]
    else {
      column = [null, null]
      workDone = true
    }
  }
  // A run that only wrote or revised the plan: it waits for the user (`Checkpoints.planOnly`, from its turns' checkpoints).
  if (isTask && column[0] === "in_review" && f.planOnly) column = ["needs_attention", PLAN_READY]
  // An unfinished todo list holds the task in In progress (HA-330): its agent is asked to finish it, once.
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
  // A task its project reviews stays in In progress while it's reviewed (HE-66).
  const review = isTask && column[0] === "in_review" && f.reviewDue
  if (review) column = ["in_progress", null]
  const [status, reason] = column
  const columns: { -readonly [K in keyof TaskColumns]: TaskColumns[K] } = { running: false, attention_reason: reason }
  if (waitReset) columns.waiting = true
  // Out of the merge queue, so it isn't asked to merge again while the workflow moves it on.
  if (mergeFinished) columns.merging = false
  if (isTask && status === "needs_attention" && f.mergeHeld !== null) {
    columns.merging = false
    columns.remerge = false
    columns.merge_approval = null
  }
  if (isTask && status !== null) columns.status = status
  if (isTask && status === "ready_for_merge") {
    // At the back of the queue, as the tasks behind it moved up while it was away.
    columns.merging = true
    columns.remerge = false
    columns.position = f.endOfMergeQueue
    notices.push({ level: "info", text: "Back in the merge queue" })
  }
  return { notices, columns, sendQueued: limit === null, nudge, workDone, mergeFinished, review }
}

/** Why a task whose agent ended its turn without saying its work in a workflow's column was done needs attention. */
export const unfinishedWork = (status: Status): string => {
  const label = {
    backlog: "Backlog",
    todo: "To do",
    in_progress: "In progress",
    needs_attention: "Needs attention",
    in_review: "In review",
    ready_for_merge: "Ready for merge",
    done: "Done",
  }[status]
  return `The agent ended its turn without saying its work in ${label} is done (with finish_work)`
}

/** The notice before the nudge: the list the task stays in progress for. */
export const nudgeNotice = (items: ReadonlyArray<Todo>) => ({
  level: "info" as const,
  text: "The todo list isn't complete, so the task stays in progress",
  detail: todoList(items),
})

/** Whether a stored limit is still ahead of `now`. */
export const isAhead = (at: Timestamp | null, now: Timestamp): boolean => at !== null && at > now

/** A run's kind as the end of it treats it. */
export type EndedKind = RunKind
