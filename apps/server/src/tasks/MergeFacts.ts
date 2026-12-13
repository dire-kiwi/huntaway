import { Context, Effect, Layer, Ref } from "effect"
import type { Task, TaskPatch } from "@huntaway/contracts"
import type { PrApproval } from "./decide.ts"

export interface GitFacts {
  readonly gitWork: boolean
  readonly worktreeFolderExists: boolean
  readonly startCommit: string | null
  readonly prApproval: PrApproval
}

export const NO_GIT_FACTS: GitFacts = { gitWork: false, worktreeFolderExists: false, startCommit: null, prApproval: { _tag: "NotRequired" } }
export type GitFactsReader = (task: Task, patch: TaskPatch) => Effect.Effect<GitFacts>

export const needsGitFacts = (task: Task, patch: TaskPatch): boolean =>
  (patch.status === "ready_for_merge" && task.status !== "ready_for_merge" && task.kind === "task") ||
  (patch.merges_into !== undefined && task.branch !== null) ||
  (task.worktree_state === "error" && (patch.use_worktree !== undefined || patch.base_branch !== undefined || patch.start_from !== undefined))

export class MergeFacts extends Context.Service<MergeFacts>()("huntaway-server/tasks/MergeFacts", {
  make: Effect.gen(function* () {
    const reader = yield* Ref.make<GitFactsReader | null>(null)
    return {
      register: (r: GitFactsReader) => Ref.set(reader, r),
      read: (task: Task, patch: TaskPatch) =>
        Effect.flatMap(Ref.get(reader), (r) => (r === null || !needsGitFacts(task, patch) ? Effect.succeed(NO_GIT_FACTS) : r(task, patch))),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
