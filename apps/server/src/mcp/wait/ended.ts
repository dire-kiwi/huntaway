import { Result } from "effect"
import type { AgentWait, ReviewState, Status, Task, TaskId, WaitTask } from "@huntaway/contracts"
import { note as prNote } from "../../github/prWatch/pr.ts"

export const DEFAULT_SECS = 600
export const MAX_SECS = 3600
export const UNWATCHED_MAX_SECS = 30
export const COMMAND_MAX_SECS = 600
export const SHORTEST_SECS = 1
export const TICK = "5 seconds"

export type Ended =
  | { readonly _tag: "Timeout" | "Message" | "Stopped" | "Resumed" }
  | { readonly _tag: "Tasks"; readonly tasks: ReadonlyArray<TaskId>; readonly reviews?: ReadonlyArray<{ readonly id: TaskId; readonly state: ReviewState }> }
  | { readonly _tag: "Subagent"; readonly agent: unknown }
  | { readonly _tag: "Moved"; readonly status: Status }
  | { readonly _tag: "Command"; readonly code: number | null; readonly output: string }
  | { readonly _tag: "PullRequest"; readonly news: unknown }

const ENDED_NAMES: { readonly [T in Ended["_tag"]]: string } = {
  Timeout: "timeout",
  Tasks: "tasks_changed",
  Subagent: "subagent_finished",
  Message: "message",
  Stopped: "stopped",
  Resumed: "resumed",
  Moved: "task_moved",
  Command: "command_exited",
  PullRequest: "pull_request",
}
export const endedName = (e: Ended): string => ENDED_NAMES[e._tag]

const REVIEW_ENDED: { readonly [S in ReviewState]: string } = {
  running: "is running",
  passed: "passed",
  issues: "found issues",
  failed: "failed",
  stopped: "was stopped",
}
const NOTES = {
  Timeout: "The wait period is over. Check on what you were waiting for, and wait again if it isn't ready yet.",
  Subagent: "A subagent finished (see subagent).",
  Message: "A message was sent to you; you'll read it once this call returns.",
  Stopped: "The run was stopped.",
  Resumed: "The wait ended because you carried on with other work (another tool call).",
} as const

export const note = (e: Ended, watched: ReadonlyArray<WaitTask>): string => {
  const key = (id: TaskId) => watched.find((w) => w.id === id)?.key ?? id
  if (e._tag === "PullRequest") return prNote(e.news)
  if (e._tag === "Tasks") {
    const parts = [
      ...(e.tasks.length > 0 ? [`${e.tasks.map(key).join(", ")} changed status`] : []),
      ...(e.reviews ?? []).map((r) => `${key(r.id)}'s review ${REVIEW_ENDED[r.state]}`),
    ]
    return `${parts.join("; ")} (see tasks).`
  }
  if (e._tag === "Moved") return `The task was moved to ${e.status} on the board.`
  if (e._tag === "Command")
    return e.code !== null ? `Your command exited with code ${e.code} (see command.output).` : "Your command was ended by a signal (see command.output)."
  return NOTES[e._tag]
}

export const COMMAND_STOPPED = "Your command hadn't exited, so it was stopped (its output so far is in command.output)."

export interface PeriodRequest {
  readonly seconds: number | null
  readonly tasks: ReadonlyArray<unknown>
  readonly command: string | null
  readonly pullRequest: boolean
}

export const period = (req: PeriodRequest): Result.Result<number, string> => {
  const hasCommand = (req.command ?? "").trim() !== ""
  const unwatched = req.tasks.length === 0 && !hasCommand && !req.pullRequest
  const max = unwatched ? UNWATCHED_MAX_SECS : hasCommand ? COMMAND_MAX_SECS : MAX_SECS
  if (req.seconds === null) return Result.succeed(unwatched ? UNWATCHED_MAX_SECS : DEFAULT_SECS)
  if (unwatched && req.seconds > max) {
    return Result.fail(
      `The wait didn't start: without a command, tasks or a pull request, a wait lasts ${max} seconds at most, because little but a ` +
        `message or a subagent can end it early, so it would carry on long after what you're waiting for is ready. Either give the ` +
        `pull_request you're waiting on (its checks, reviews or merge), a command that exits once it's ready (e.g. 'until curl -sf ` +
        `https://example.com/health; do sleep 15; done'), list the tasks you're waiting for in tasks, or wait ${max} seconds at a ` +
        `time, checking in between.`,
    )
  }
  return Result.succeed(Math.min(Math.max(req.seconds, SHORTEST_SECS), max))
}

export const resuming = (task: Pick<Task, "agent_wait">, call: string): AgentWait | null => (task.agent_wait?.call_id === call ? task.agent_wait : null)

export interface Watched {
  readonly status: Status
  readonly review: { readonly state: ReviewState; readonly updated_at: string } | null
}

export const tasksChanged = (watched: ReadonlyArray<WaitTask>, now: (id: TaskId) => Watched | null): Ended | null => {
  const changed: Array<TaskId> = []
  const reviews: Array<{ readonly id: TaskId; readonly state: ReviewState }> = []
  for (const w of watched) {
    const t = now(w.id)
    if (t === null || t.status !== w.status) changed.push(w.id)
    const r = t?.review ?? null
    if (w.review_at !== undefined && r !== null && r.state !== "running" && r.updated_at !== w.review_at) reviews.push({ id: w.id, state: r.state })
  }
  return changed.length === 0 && reviews.length === 0
    ? null
    : reviews.length > 0
      ? { _tag: "Tasks", tasks: changed, reviews }
      : { _tag: "Tasks", tasks: changed }
}
