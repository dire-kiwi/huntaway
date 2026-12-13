import { describe, expect, it } from "@effect/vitest"
import { Effect, Stream } from "effect"
import { TestClock } from "effect/testing"
import { watchBoard } from "../src/board/watch.ts"
import { fakeHost } from "./fakeHost.ts"

const subscribed = (a: { readonly subscriptions: ReadonlyArray<unknown> }, n: number) =>
  Effect.gen(function* () {
    while (a.subscriptions.length < n) yield* Effect.yieldNow
  })

describe("watchBoard", () => {
  it.effect("backs off exponentially on unreadable snapshots and resets once readable", () =>
    Effect.gen(function* () {
      const a = yield* fakeHost("host-a")
      a.unreadable = true
      yield* watchBoard(a.id, undefined).pipe(Stream.runDrain, Effect.provide(a.layer), Effect.forkScoped)
      yield* subscribed(a, 1)
      for (const wait of [1, 2, 4, 8, 16, 30, 30]) {
        const before = a.subscriptions.length
        yield* TestClock.adjust(`${wait - 0.5} seconds`)
        expect(a.subscriptions.length).toBe(before)
        yield* TestClock.adjust("0.5 seconds")
        yield* subscribed(a, before + 1)
      }
      a.unreadable = false
      yield* TestClock.adjust("30 seconds")
      yield* subscribed(a, 9)
      yield* a.drop
      yield* a.reconnect
      yield* subscribed(a, 10)
    }).pipe(Effect.scoped),
  )

  it.effect("resubscribes immediately on quiet board reconnects", () =>
    Effect.gen(function* () {
      const a = yield* fakeHost("host-a")
      yield* watchBoard(a.id, undefined).pipe(Stream.runDrain, Effect.provide(a.layer), Effect.forkScoped)
      yield* subscribed(a, 1)
      for (let n = 2; n <= 8; n++) {
        yield* a.drop
        yield* a.reconnect
        yield* subscribed(a, n)
        expect(a.subscriptions.at(-1)).toEqual({ boot: "boot-1", seq: a.snapshot.seq })
      }
    }).pipe(Effect.scoped),
  )
})
