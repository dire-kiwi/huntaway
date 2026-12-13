import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber, Layer, Schema, Stream, type Scope } from "effect"
import { SqlClient } from "effect/sql"
import { Headers } from "effect/http"
import { RpcMiddleware, RpcTest } from "effect/rpc"
import { Auth, ItemAdded, ProfileId, TaskId, ThreadRpcs, ThreadSnapshot, Timestamp } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { AuthLive } from "./AuthLive.ts"
import { ThreadHandlers } from "./threads.ts"

const [AT, EPOCH] = [Timestamp.make("2026-11-12T00:00:00.000Z"), Timestamp.make("1970-01-01T00:00:00.000Z")]
const [isSnapshot, isAdded] = [Schema.is(ThreadSnapshot), Schema.is(ItemAdded)]
const BoardToken = RpcMiddleware.layerClient(Auth, ({ next, request }) =>
  next({ ...request, headers: Headers.set(request.headers, "authorization", "Bearer test-token") }),
)
const TestLayer = Layer.mergeAll(ThreadHandlers, AuthLive, BoardToken).pipe(Layer.provideMerge(TestBoard()))
type Env = Layer.Success<typeof TestLayer> | Scope.Scope
const makeClient = RpcTest.makeClient(ThreadRpcs)
type Client = Effect.Success<typeof makeClient>
const test = (name: string, f: (c: Client) => Generator<Effect.Effect<unknown, object | string | void, Env>, void, never>) =>
  it.effect(name, () => Effect.flatMap(makeClient, (c) => Effect.gen(() => f(c))).pipe(Effect.scoped, Effect.provide(TestLayer)))

const makeTask = Effect.gen(function* () {
  yield* (yield* SqlClient.SqlClient)`INSERT INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`.pipe(Effect.orDie)
  return (yield* (yield* Tasks).create({ profile_id: ProfileId.make("p") }, Actor.user).pipe(Effect.orDie)).id
})

describe("ThreadRpcs", () => {
  test("watch streams a snapshot, then what the board writes; page has what is before a window", function* (c) {
    const [threads, task, first] = [yield* Threads, yield* makeTask, yield* Deferred.make<void>()]
    for (const text of ["a", "b", "c"]) yield* threads.notice(task, "info", text)
    const watcher = yield* c["threads.watch"]({ task_id: task, limit: 2 }).pipe(
      Stream.tap(() => Deferred.succeed(first, undefined)),
      Stream.take(2),
      Stream.runCollect,
      Effect.forkChild,
    )
    yield* Deferred.await(first)
    yield* threads.notice(task, "error", "d")
    const [snapshot, added] = yield* Fiber.join(watcher)
    const page = yield* c["threads.page"]({ task_id: task, before: 2, limit: 10 })
    assert.deepStrictEqual(isSnapshot(snapshot) ? [snapshot.seq, snapshot.start, snapshot.items.map((i) => i.id)] : null, [3, 1, ["legacy:2", "legacy:3"]])
    assert.deepStrictEqual(isAdded(added) ? [added.seq, added.item] : null, [
      4,
      { id: "legacy:4", type: "notice", level: "error", text: "d", created_at: EPOCH },
    ])
    assert.deepStrictEqual([page.start, page.items.map((i) => i.id), page.seq], [0, ["legacy:1", "legacy:2"], 4])
  })

  test("a task that isn't there is NotFound; answerQuestion: no such card or task is not found", function* (c) {
    const gone = TaskId.make("gone")
    const task = yield* makeTask
    const errs = [
      yield* Effect.flip(Stream.runCollect(c["threads.watch"]({ task_id: gone, limit: 10 }))),
      yield* Effect.flip(c["threads.page"]({ task_id: gone, before: 0, limit: 10 })),
      yield* Effect.flip(c["threads.answerQuestion"]({ task_id: task, request_id: "legacy:1", choices: ["A"] })),
      yield* Effect.flip(c["threads.answerQuestion"]({ task_id: gone, request_id: "legacy:1", text: "x" })),
    ]
    assert.deepStrictEqual(
      errs.map((e) => (e._tag === "NotFound" ? [e.what, e.id] : e._tag)),
      [
        ["task", "gone"],
        ["task", "gone"],
        ["question", "legacy:1"],
        ["task", "gone"],
      ],
    )
  })
})
