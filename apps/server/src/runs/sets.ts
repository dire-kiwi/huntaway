import type { Task, TaskId } from "@huntaway/contracts"
import type { FinishDecision } from "./finish.ts"

export const isLead = (t: Pick<Task, "kind" | "lead_id" | "set_branch">): boolean =>
  t.kind === "task" && (t.lead_id ?? null) === null && typeof t.set_branch === "string" && t.set_branch !== ""

export const awaitsLead = (t: Pick<Task, "kind" | "lead_id" | "status" | "running">): boolean =>
  t.kind === "task" && (t.lead_id ?? null) !== null && t.status === "todo" && !t.running

export const takesGrant = (t: Pick<Task, "kind" | "lead_id" | "status" | "running" | "worktree_state" | "worktree_path">): boolean =>
  awaitsLead(t) && t.worktree_state === "ready" && t.worktree_path !== null

export const leadFinished = (d: Pick<FinishDecision, "columns" | "review" | "workDone">): boolean => d.columns.status === "in_review" || d.review || d.workDone

export interface FollowerFacts {
  readonly task: Pick<Task, "id" | "kind" | "lead_id" | "status" | "running">
  readonly work: boolean
}

export type FollowerMove = { readonly _tag: "Review"; readonly task: TaskId } | { readonly _tag: "Close"; readonly task: TaskId }

export const decideFollowers = (
  decision: Pick<FinishDecision, "columns" | "review" | "workDone">,
  followers: ReadonlyArray<FollowerFacts>,
): ReadonlyArray<FollowerMove> =>
  leadFinished(decision) ? followers.filter((f) => awaitsLead(f.task)).map((f): FollowerMove => ({ _tag: f.work ? "Review" : "Close", task: f.task.id })) : []

export const NO_CHANGES = "no changes in this repository"
