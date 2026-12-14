import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Queue, Ref, Stream } from "effect"
import { TestClock } from "effect/testing"
import { coalesced, DELAY } from "./SettingsSyncExchange.ts"

describe("the exchange's schedule", () => {
  it.effect("triggers close together run it once, after the delay; one while it runs runs it again after", () =>
    Effect.gen(function* () {
      const [runs, started, release] = [yield* Ref.make(0), yield* Queue.unbounded<number>(), yield* Queue.unbounded<void>()]
      const run = Effect.gen(function* () {
        yield* Queue.offer(started, yield* Ref.updateAndGet(runs, (x) => x + 1))
        yield* Queue.take(release)
      })
      const trigger = yield* coalesced(run, DELAY)
      const takeOne = Stream.fromQueue(started).pipe(Stream.take(1), Stream.runCollect, Effect.forkChild)
      const next = yield* takeOne
      for (let i = 0; i < 3; i++) yield* trigger
      yield* TestClock.adjust("199 millis")
      assert.strictEqual(yield* Ref.get(runs), 0)
      yield* TestClock.adjust("1 millis")
      assert.deepStrictEqual(yield* Fiber.join(next), [1])
      yield* trigger
      yield* trigger
      yield* Queue.offer(release, undefined)
      const again = yield* takeOne
      yield* TestClock.adjust(DELAY)
      assert.deepStrictEqual(yield* Fiber.join(again), [2])
      yield* Queue.offer(release, undefined)
      yield* TestClock.adjust("1 second")
      assert.strictEqual(yield* Ref.get(runs), 2)
    }).pipe(Effect.scoped),
  )
})
