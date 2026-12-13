import { Context, Effect, Layer } from "effect"
import { Invalid } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound, Tasks } from "../tasks/Tasks.ts"
import { untrack } from "./trackedList.ts"

export class Tracked extends Context.Service<Tracked>()("huntaway-server/assistant/Tracked", {
  make: Effect.gen(function* () {
    const tasks = yield* Tasks
    const repo = yield* TaskRepo

    const remove = Effect.fn("Tracked.remove")(function* (id: TaskId, ids: ReadonlyArray<string>) {
      const t = yield* repo.get(id)
      if (t === null) return yield* new TaskNotFound({ id })
      if (t.kind !== "task" || t.task_type !== "assistant") return yield* new Invalid({ field: "id", reason: "only an assistant has tracked work" })
      return yield* tasks.change(
        id,
        (now) => {
          const { list, removed } = untrack(now.tracked, ids)
          return removed === 0 ? null : { tracked: list }
        },
        Actor.user,
      )
    })

    return { remove }
  }),
}) {
  static readonly layer = Layer.effect(Tracked, Tracked.make)
}
