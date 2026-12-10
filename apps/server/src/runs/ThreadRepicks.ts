import { Effect, Layer, Schema } from "effect"
import { TaskId } from "@huntaway/contracts"
import { Actor, Changes } from "../platform/Changes.ts"
import { nowTimestamp, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ThreadRepick } from "../profiles/ThreadRepick.ts"
import { deriveColumns } from "../tasks/decide.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { LaunchFacts } from "./LaunchFacts.ts"
import { RunRepo } from "./RunRepo.ts"

// HE-162: what runs registers with `ThreadRepick` (profiles), which `Profiles.update`, a config's deletion and settings
// sync ask once a profile's picks have changed (the old `repick_threads`): its threads in no project that haven't started a
// conversation and aren't running start on what it picks for them now (`LaunchFacts.threadStart`): the assistant and its
// routine threads, with the model and effort for their agent, and the pens' threads. Under each thread's lock, as
// `Runs.newSession` re-picks.

const idRows = rowsOf(Schema.Struct({ id: TaskId, task_type: Schema.NullOr(Schema.String) }))

export const ThreadRepicks = Layer.effectDiscard(
  Effect.gen(function* () {
    const db = yield* Db
    const tasks = yield* TaskRepo
    const runs = yield* RunRepo
    const facts = yield* LaunchFacts
    const locks = yield* KeyedLock
    const events = yield* Events
    const changes = yield* Changes

    const repick = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      if (task === null || task.session_id !== null || task.running || (yield* runs.hasActive(id))) return
      const picked = yield* facts.threadStart(task)
      if (picked === undefined) return
      const same =
        picked.claude_config_id === task.claude_config_id &&
        (picked.model === undefined || picked.model === task.model) &&
        (picked.effort === undefined || picked.effort === task.effort)
      if (same) return
      const at = yield* nowTimestamp
      yield* tasks.write(id, deriveColumns(task, picked, at), at)
      const after = yield* tasks.get(id)
      if (after === null) return
      yield* events.emit({ type: "task", task: after })
      yield* changes.offer({ _tag: "TaskChanged", before: task, after, cause: Actor.board })
    })

    yield* (yield* ThreadRepick).register(
      Effect.fnUntraced(function* (profile, which) {
        const types = new Set([...(which.assistant ? ["assistant", "routine"] : []), ...(which.threads ? ["pens", "pen"] : [])])
        const found = yield* idRows(
          db.sql`SELECT id, task_type FROM tasks WHERE profile_id = ${profile} AND project_id IS NULL AND kind = 'task' AND session_id IS NULL`,
        )
        for (const row of found) {
          if (!types.has(row.task_type ?? "")) continue
          yield* locks
            .withLock(["task", row.id])(repick(row.id))
            .pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${row.id} re-picking its config`, cause)))
        }
      }),
    )
  }),
)
