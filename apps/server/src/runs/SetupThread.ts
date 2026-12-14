import { Context, Effect, Layer, Option } from "effect"
import { Conflict } from "@huntaway/contracts"
import type { ProjectId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { ProjectNotFound } from "../projects/Projects.ts"
import { setupThread } from "../prompts/setupThread.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Runs } from "./Runs.ts"

export class SetupThread extends Context.Service<SetupThread>()("huntaway-server/runs/SetupThread", {
  make: Effect.gen(function* () {
    const projects = yield* ProjectRepo
    const repo = yield* TaskRepo
    const tasks = yield* Tasks
    const runs = yield* Runs
    const db = yield* Db
    const events = yield* Events
    const locks = yield* KeyedLock

    const start = Effect.fn("SetupThread.start")(function* (id: ProjectId, message: string) {
      const made = yield* locks.withLock(["project", id])(
        Effect.gen(function* () {
          const project = Option.getOrNull(yield* projects.get(id))
          if (project === null) return yield* new ProjectNotFound({ id })
          const existing = project.setup_task_id === null ? null : yield* repo.get(project.setup_task_id)
          if (existing !== null) return { task: existing, fresh: false }
          if (project.is_git && project.has_commits)
            return yield* new Conflict({ reason: "worktree_made", detail: `${project.repo_path} is ready for worktrees already` })
          const task = yield* tasks.create(
            { project_id: id, title: "Get the folder ready for worktrees", description: setupThread(project), use_worktree: false },
            Actor.user,
          )
          yield* db.tx(
            Effect.gen(function* () {
              yield* projects.update(id, { setup_task_id: task.id })
              const now = yield* projects.get(id)
              if (Option.isSome(now)) yield* events.emit({ type: "project", project: now.value })
            }),
          )
          return { task, fresh: true }
        }),
      )
      return made.fresh ? yield* runs.send(made.task.id, { text: message.trim(), source: "user" }) : made.task
    })

    return { start }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
