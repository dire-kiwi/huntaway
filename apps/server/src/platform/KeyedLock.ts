import { Context, Effect, Layer, Ref, Semaphore } from "effect"

/** Lock acquisition order: folder < project < merges < restack < worktree < review/summary/workflows/suggestions/forward < task < run. */
export type LockKey = readonly [
  (
    | "project"
    | "merges"
    | "restack"
    | "worktree"
    | "review"
    | "summary"
    | "task"
    | "run"
    | "workspace"
    | "folder"
    | "workflows"
    | "workflowRun"
    | "suggestions"
    | "forward"
  ),
  string,
]

interface Entry {
  readonly semaphore: Semaphore.Semaphore
  readonly users: number
}

export class KeyedLock extends Context.Service<KeyedLock>()("huntaway-server/platform/KeyedLock", {
  make: Effect.gen(function* () {
    const entries = yield* Ref.make<ReadonlyMap<string, Entry>>(new Map())
    const acquire = (id: string) =>
      Effect.flatMap(Semaphore.make(1), (fresh) =>
        Ref.modify(entries, (map) => {
          const entry = map.get(id) ?? { semaphore: fresh, users: 0 }
          const next = new Map(map)
          next.set(id, { semaphore: entry.semaphore, users: entry.users + 1 })
          return [entry.semaphore, next] as const
        }),
      )
    const release = (id: string) =>
      Ref.update(entries, (map) => {
        const entry = map.get(id)
        if (entry === undefined) return map
        const next = new Map(map)
        if (entry.users <= 1) next.delete(id)
        else next.set(id, { semaphore: entry.semaphore, users: entry.users - 1 })
        return next
      })
    const withLock =
      (key: LockKey) =>
      <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> => {
        const id = `${key[0]}:${key[1]}`
        return Effect.acquireUseRelease(
          acquire(id),
          (semaphore) => Semaphore.withPermits(semaphore, 1)(effect),
          () => release(id),
        )
      }
    return { withLock }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type KeyedLockShape = (typeof KeyedLock)["Service"]
