import { Cause, Context, Effect, Layer, Ref } from "effect"
import type { TaskId } from "@huntaway/contracts"

export interface TurnEnd {
  readonly compact: boolean
}

export interface TurnHook {
  readonly toolDone: (task: TaskId) => Effect.Effect<void>
  readonly turnEnded: (task: TaskId, end?: TurnEnd) => Effect.Effect<void>
}

export class TurnHooks extends Context.Service<TurnHooks>()("huntaway-server/runs/TurnHooks", {
  make: Effect.gen(function* () {
    const hooks = yield* Ref.make<ReadonlyArray<TurnHook>>([])
    const each = (task: TaskId, what: string, f: (hook: TurnHook) => Effect.Effect<void>) =>
      Effect.flatMap(Ref.get(hooks), (all) =>
        Effect.forEach(
          all,
          (hook) =>
            f(hook).pipe(
              Effect.catchCauseIf(
                (cause) => !Cause.hasInterruptsOnly(cause),
                (cause) => Effect.logWarning(`task=${task} ${what} failed`, cause),
              ),
            ),
          { concurrency: 1, discard: true },
        ),
      )
    return {
      register: (hook: TurnHook) => Ref.update(hooks, (all) => [...all, hook]),
      toolDone: (task: TaskId) => each(task, "following a tool call", (hook) => hook.toolDone(task)),
      turnEnded: (task: TaskId, end?: TurnEnd) => each(task, "following a turn's end", (hook) => hook.turnEnded(task, end)),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
