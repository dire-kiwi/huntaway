import { describe, expect, it } from "@effect/vitest"
import { Effect } from "effect"
import { AsyncResult, AtomRegistry } from "effect/reactivity"
import { TaskId, Timestamp } from "@huntaway/contracts"
import { boardAtom, mutate, query } from "../src/index.ts"
import { fakeHost } from "./fakeHost.ts"
import { task } from "./fixtures.ts"
import { registryFor, until } from "./registry.ts"

const T1 = TaskId.make("task-1")
const LATER = Timestamp.make("2026-11-02T09:00:00.000Z")

const setup = Effect.gen(function* () {
  const a = yield* fakeHost("host-a")
  let reads = 0
  a.on("git.status", () => Effect.sync(() => ({ available: true, reason: `read ${++reads}` })))
    .on("git.stage", () => Effect.void)
    .on("tasks.update", () => Effect.succeed(task()))
  const registry = yield* registryFor(a)
  yield* until(registry, boardAtom, (b) => b.loaded)
  const atom = query("git.status", a.id, { id: T1 })
  registry.mount(atom)
  return { a, registry, atom, reads: () => reads }
})

describe("queries", () => {
  it.effect("memoizes by payload, invalidates on same-group mutations, and follows board triggers", () =>
    Effect.gen(function* () {
      const { a, registry, atom, reads } = yield* setup
      expect(query("git.status", a.id, { id: T1 })).toBe(atom)
      const first = yield* until(registry, atom, AsyncResult.isSuccess)
      expect(AsyncResult.getOrThrow(first).reason).toBe("read 1")
      yield* mutate("tasks.update", a.id, { id: T1, patch: { title: "Other" } }).pipe(Effect.provideService(AtomRegistry.AtomRegistry, registry))
      expect(reads()).toBe(1)
      yield* mutate("git.stage", a.id, { id: T1, paths: ["a.txt"] }).pipe(Effect.provideService(AtomRegistry.AtomRegistry, registry))
      yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.reason === "read 2")
      yield* a.emit({ type: "task", task: task({ title: "Renamed", updated_at: LATER }) })
      yield* until(registry, boardAtom, (b) => b.tasks[T1]?.title === "Renamed")
      expect(reads()).toBe(2)
      yield* a.emit({ type: "task", task: task({ running: true, updated_at: LATER }) })
      yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.reason === "read 3")
    }).pipe(Effect.scoped),
  )
})
