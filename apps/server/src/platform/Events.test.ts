import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Stream, type Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { AgentConfigId, ProjectId, TaskId } from "@huntaway/contracts"
import { Db } from "./Db.ts"
import { BACKLOG, Events, keep, TAIL, type Tail } from "./Events.ts"

const TestLive = Events.layer.pipe(Layer.provideMerge(Db.layerMemory), Layer.provideMerge(SecureRandom.layerWebCrypto))
type Env = Layer.Success<typeof TestLive> | Scope.Scope
const test = (name: string, f: (ev: typeof Events.Service, db: typeof Db.Service) => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const [ev, db] = [yield* Events, yield* Db]
      return yield* Effect.gen(() => f(ev, db))
    }).pipe(Effect.scoped, Effect.provide(TestLive)),
  )

const gone = (id: string) => ({ type: "project_deleted" as const, id: ProjectId.make(id) })
const taskGone = (id: string) => ({ type: "task_deleted" as const, id: TaskId.make(id), project_id: null })
const usage = (config: string, plan: string) => ({
  type: "usage" as const,
  usage: { config_id: AgentConfigId.make(config), limits: [], plan, updated_at: null, error: null, out_until: null, accounts: null },
})

describe("Events", () => {
  test("numbers events, publishes tx on commit only, replays by boot/seq, and enforces backlog resync", function* (ev, db) {
    const watch = yield* ev.watch(undefined)
    yield* db.tx(
      Effect.gen(function* () {
        yield* ev.emit(gone("in-tx"))
        assert.strictEqual(yield* ev.seq, 0)
      }),
    )
    assert.strictEqual(yield* ev.seq, 1)
    yield* db.tx(Effect.andThen(ev.emit(gone("rolled-back")), Effect.fail("no"))).pipe(Effect.ignore)
    yield* ev.emit(gone("after"))
    const seen = yield* watch.live.pipe(Stream.take(2), Stream.runCollect)
    const summary = seen.map((e) => [e.type, e.seq, e.type === "project_deleted" ? e.id : ""])
    assert.deepStrictEqual(summary, [
      ["project_deleted", 1, "in-tx"],
      ["project_deleted", 2, "after"],
    ])
    yield* ev.emit(gone("3"))
    const resumed = yield* ev.watch({ boot: ev.boot, seq: 1 })
    assert.deepStrictEqual([resumed.replay?.map((e) => e.seq), resumed.seq], [[2, 3], 3])
    assert.isNull((yield* ev.watch({ boot: "another", seq: 1 })).replay)
    assert.isNull((yield* ev.watch({ boot: ev.boot, seq: 99 })).replay)
    assert.isNull((yield* ev.watch(undefined)).replay)
    const slow = yield* ev.watch(undefined)
    for (let i = 0; i <= BACKLOG; i++) yield* ev.emit(gone(String(i)))
    const cut = yield* slow.live.pipe(Stream.runCollect)
    assert.deepStrictEqual([cut.length, cut.at(-1)?.type], [BACKLOG + 1, "resync"])
  })

  test("replaces duplicate task/config events (HE-104) and enforces TAIL cap on replay and mixed traffic", function* (ev) {
    for (const e of [usage("c1", "pro"), gone("p"), taskGone("t1"), usage("c1", "max"), usage("c2", "pro"), taskGone("t1")]) yield* ev.emit(e)
    assert.deepStrictEqual(
      (yield* ev.watch({ boot: ev.boot, seq: 0 })).replay?.map((e) => e.seq),
      [2, 4, 5, 6],
    )
    assert.deepStrictEqual(
      (yield* ev.watch({ boot: ev.boot, seq: 3 })).replay?.map((e) => e.seq),
      [4, 5, 6],
    )
    const tail: Tail = { events: new Map(), latest: new Map(), floor: 0 }
    let most = 0
    for (let seq = 1; seq <= 4 * TAIL; seq++) {
      keep(tail, seq % 2 === 0 ? { ...taskGone(`busy-${seq % 3}`), seq } : { ...gone(String(seq)), seq })
      most = Math.max(most, tail.events.size)
    }
    assert.deepStrictEqual([most, [...tail.events.values()].filter((e) => e.type === "task_deleted").length, tail.latest.size], [TAIL, 3, 3])
    assert.isBelow(tail.floor, Math.min(...tail.events.keys()))
  })

  test("keeps TAIL events besides those replaced; a since before the oldest dropped can't be replayed", function* (ev) {
    for (let i = 0; i < 3 * TAIL; i++) yield* ev.emit(taskGone("busy"))
    for (let i = 0; i < TAIL - 1; i++) yield* ev.emit(gone(String(i)))
    const whole = yield* ev.watch({ boot: ev.boot, seq: 0 })
    assert.deepStrictEqual([whole.replay?.length, whole.replay?.[0]?.seq], [TAIL, 3 * TAIL])
    yield* ev.emit(gone("last"))
    const after = yield* ev.watch({ boot: ev.boot, seq: 3 * TAIL })
    assert.deepStrictEqual(
      [(yield* ev.watch({ boot: ev.boot, seq: 3 * TAIL - 1 })).replay, after.replay?.length, after.replay?.at(-1)?.seq],
      [null, TAIL, 4 * TAIL],
    )
  })
})
