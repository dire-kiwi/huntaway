import { Context, Effect, Layer } from "effect"
import { Conflict, threadKindOf } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { AgentTools } from "../agents/AgentTools.ts"
import { Worktrees } from "../git/Worktrees.ts"
import type { Actor } from "../platform/Changes.ts"
import { StackThreads } from "../tasks/StackThreads.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound, Tasks } from "../tasks/Tasks.ts"
import { Runs } from "./Runs.ts"

export class TaskDeletion extends Context.Service<TaskDeletion>()("huntaway-server/runs/TaskDeletion", {
  make: Effect.gen(function* () {
    const runs = yield* Runs
    const repo = yield* TaskRepo
    const tasks = yield* Tasks
    const worktrees = yield* Worktrees
    const agentTools = yield* AgentTools
    const stackThreads = yield* StackThreads

    const remove = Effect.fn("TaskDeletion.delete")(function* (id: TaskId, options: { readonly deleteBranch: boolean }, by: Actor) {
      const task = yield* repo.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      if (task.kind === "task" && task.task_type === "assistant")
        return yield* new Conflict({ reason: "in_use", detail: "the profile's assistant can't be deleted" })
      yield* runs.abort(id)
      const reviewThreads = yield* repo.reviewThreads(id)
      for (const r of reviewThreads) yield* runs.abort(r.id)
      const stack = yield* stackThreads.beforeDelete(task)
      yield* worktrees.forDeletion(task, options.deleteBranch)
      const homeless = yield* stackThreads.rehome(task, stack)
      if (homeless !== null) yield* runs.abort(homeless)
      const withSkills = threadKindOf(task)._tag === "Learning" ? [task, ...reviewThreads] : reviewThreads
      const skillFolders = Effect.forEach(
        withSkills,
        (r) =>
          r.project_id !== null
            ? agentTools.removeThreadSkills({ project: r.project_id }, r.id)
            : r.id === task.id
              ? agentTools.removeThreadSkills({ profile: r.profile_id }, r.id)
              : Effect.void,
        { concurrency: 1, discard: true },
      )
      return yield* tasks.delete(id, options, by).pipe(Effect.tap(() => skillFolders))
    })

    return { delete: remove }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
