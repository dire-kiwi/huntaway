import { assert, describe, it } from "@effect/vitest"
import { Effect, Ref } from "effect"
import { NoServer, StartFailed, startWithFallback } from "./fallback.ts"

type Outcome = "ok" | "exit" | "slow" | "backup"

interface Run {
  readonly order: ReadonlyArray<string>
  readonly servers: Readonly<Record<string, Outcome>>
  readonly failed?: ReadonlyArray<string>
  readonly portTaken?: (started: ReadonlyArray<string | null>) => boolean
  readonly stopping?: Ref.Ref<boolean>
}

const fallback = (run: Run) =>
  Effect.gen(function* () {
    const [started, saved, failed, late] = [
      yield* Ref.make<ReadonlyArray<string | null>>([]),
      yield* Ref.make<ReadonlyArray<string>>([]),
      yield* Ref.make(run.failed ?? []),
      yield* Ref.make<ReadonlyArray<Effect.Effect<void>>>([]),
    ]
    const result = yield* startWithFallback({
      choose: (skip) => Effect.succeed({ version: run.order.find((v) => !skip.includes(v)) ?? null }),
      start: ({ version }, lateReady) =>
        Effect.gen(function* () {
          yield* Ref.update(started, (s) => [...s, version])
          const what = run.servers[version ?? "bundled"]
          if (what === "ok") return `token-${version}`
          if (what === "slow") yield* Ref.update(late, (l) => [...l, lateReady])
          return yield* new StartFailed({
            message: what ?? "missing",
            early: what === "exit" || what === "backup",
            backup: what === "backup" ? { reason: "space", why: "No space left", dir: "/backups" } : null,
          })
        }),
      portTaken: Effect.map(Ref.get(started), (s) => run.portTaken?.(s) ?? false),
      failed,
      saveBad: (v) => Ref.update(saved, (s) => [...s, v]),
      stopping: run.stopping === undefined ? Effect.succeed(false) : Ref.get(run.stopping),
    }).pipe(Effect.result)
    const runLate = Effect.forEach(yield* Ref.get(late), (e) => e, { concurrency: 1, discard: true })
    return { result, started: yield* Ref.get(started), saved: Ref.get(saved), failed: Ref.get(failed), runLate }
  })

describe("startWithFallback", () => {
  it.effect("a version that exits before it's ready is passed over, and marked bad once another comes up", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "ok" } })
      assert.deepStrictEqual(f.result._tag === "Success" ? f.result.success : null, { token: "token-0.2.0", choice: { version: "0.2.0" } })
      assert.deepStrictEqual([f.started, yield* f.saved, yield* f.failed], [["0.3.0", "0.2.0"], ["0.3.0"], []])
      const g = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "exit", bundled: "ok" } })
      assert.strictEqual(g.result._tag === "Success" ? g.result.success.token : null, "token-null")
      assert.deepStrictEqual(yield* g.saved, ["0.3.0", "0.2.0"])
    }),
  )

  it.effect("a trying version (or one that exited after the timeout) is skipped, and marked bad once another comes up", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.4.0", "0.2.0"], servers: { "0.2.0": "ok" }, failed: ["0.4.0"] })
      assert.deepStrictEqual([f.result._tag, f.started, yield* f.saved], ["Success", ["0.2.0"], ["0.4.0"]])
    }),
  )

  it.effect("when another launch's server takes the port, no version is marked bad", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "ok" }, failed: ["0.4.0"], portTaken: (s) => s.length > 0 })
      assert.strictEqual(f.result._tag === "Failure" ? f.result.failure.message : null, "exit")
      assert.deepStrictEqual([f.started, yield* f.saved, yield* f.failed], [["0.3.0"], [], []])
    }),
  )

  it.effect("a failure every server has (none comes up) marks nothing bad", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "exit", bundled: "exit" } })
      assert.deepStrictEqual([f.result._tag, f.started, yield* f.saved, yield* f.failed], ["Failure", ["0.3.0", "0.2.0", null], [], []])
    }),
  )

  it.effect("a slow start, or one stopped by quitting, isn't a bad version and isn't fallen back from", () =>
    Effect.gen(function* () {
      const slow = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "slow", "0.2.0": "ok" } })
      assert.strictEqual(slow.result._tag === "Failure" ? slow.result.failure.message : null, "slow")
      assert.deepStrictEqual(slow.started, ["0.3.0"])
      const quit = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "ok" }, stopping: yield* Ref.make(true) })
      assert.deepStrictEqual([quit.result._tag, quit.started, yield* quit.saved], ["Failure", ["0.3.0"], []])
    }),
  )

  it.effect("a server that couldn't back up the database isn't fallen back from, and nothing is marked bad", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.4.1", "0.4.0"], servers: { "0.4.1": "backup", "0.4.0": "ok", bundled: "ok" }, failed: ["0.5.0"] })
      assert.strictEqual(f.result._tag === "Failure" && "backup" in f.result.failure ? f.result.failure.backup?.reason : null, "space")
      assert.deepStrictEqual([f.started, yield* f.saved, yield* f.failed], [["0.4.1"], [], []])
    }),
  )

  it.effect("versions that exit after the wait timed out, one after another, reach the bundled server and are all marked bad", () =>
    Effect.gen(function* () {
      const servers = { "0.3.0": "slow", "0.2.0": "slow", bundled: "ok" } as const
      const first = yield* fallback({ order: ["0.3.0", "0.2.0"], servers })
      const second = yield* fallback({ order: ["0.3.0", "0.2.0"], servers, failed: ["0.3.0"] })
      const third = yield* fallback({ order: ["0.3.0", "0.2.0"], servers, failed: ["0.3.0", "0.2.0"] })
      assert.deepStrictEqual([first.result._tag, second.result._tag, yield* second.failed], ["Failure", "Failure", ["0.3.0"]])
      assert.strictEqual(third.result._tag === "Success" ? third.result.success.token : null, "token-null")
      assert.deepStrictEqual([first.started, second.started, third.started], [["0.3.0"], ["0.2.0"], [null]])
      assert.deepStrictEqual([yield* third.saved, yield* third.failed], [["0.3.0", "0.2.0"], []])
    }),
  )

  it.effect("with no server left to try, the failures are forgotten", () =>
    Effect.gen(function* () {
      const failed = yield* Ref.make<ReadonlyArray<string>>(["0.3.0"])
      const result = yield* startWithFallback({
        choose: () => Effect.fail(new NoServer({ message: "no server" })),
        start: () => Effect.die("not started"),
        portTaken: Effect.succeed(false),
        failed,
        saveBad: () => Effect.die("nothing is saved"),
        stopping: Effect.succeed(false),
      }).pipe(Effect.flip)
      assert.strictEqual(result.message, "no server")
      assert.deepStrictEqual(yield* Ref.get(failed), [])
    }),
  )

  it.effect("versions that exited, then a server that's ready only after the timeout: they're saved then", () =>
    Effect.gen(function* () {
      const f = yield* fallback({ order: ["0.3.0", "0.2.0"], servers: { "0.3.0": "exit", "0.2.0": "exit", bundled: "slow" } })
      assert.deepStrictEqual([f.result._tag, f.started, yield* f.saved], ["Failure", ["0.3.0", "0.2.0", null], []])
      yield* f.runLate
      assert.deepStrictEqual([yield* f.saved, yield* f.failed], [["0.3.0", "0.2.0"], []])
    }),
  )

  it.effect("a slow installed version that comes up late isn't blamed, and nothing is saved if the app is quitting", () =>
    Effect.gen(function* () {
      const stopping = yield* Ref.make(false)
      const quitting = yield* fallback({ order: ["0.4.0", "0.3.0"], servers: { "0.3.0": "slow" }, failed: ["0.4.0"], stopping })
      yield* Ref.set(stopping, true)
      yield* quitting.runLate
      assert.deepStrictEqual(yield* quitting.saved, [])
      const f = yield* fallback({ order: ["0.4.0", "0.3.0"], servers: { "0.3.0": "slow" }, failed: ["0.4.0"] })
      yield* f.runLate
      assert.deepStrictEqual(yield* f.saved, ["0.4.0"])
    }),
  )
})
