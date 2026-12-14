import { assert, describe } from "@effect/vitest"
import { Effect, Stream } from "effect"
import { TaskId } from "@huntaway/contracts"
import { httpClient, isSnapshot, itLive, startServer, withSocket } from "./helpers.ts"

describe("threads.watch over a websocket", () => {
  itLive(
    "a new task's thread is an empty snapshot; a missing task's is NotFound",
    Effect.gen(function* () {
      const { port, token } = yield* startServer()
      const http = yield* httpClient(port, token)
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk" } })

      const { first, page, missing } = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const [message] = yield* socket["threads.watch"]({ task_id: task.id, limit: 50 }).pipe(Stream.take(1), Stream.runCollect)
          return {
            first: message,
            page: yield* socket["threads.page"]({ task_id: task.id, before: 0, limit: 50 }),
            missing: yield* Effect.flip(Stream.runCollect(socket["threads.watch"]({ task_id: TaskId.make("gone"), limit: 50 }))),
          }
        }),
      )

      assert.deepStrictEqual(
        isSnapshot(first) ? [first.thread.id, first.thread.status, first.thread.title, first.items, first.requests, first.seq, first.preview] : null,
        [task.id, "idle", "Talk", [], [], 0, null],
      )
      assert.deepStrictEqual([page.items, page.start, page.seq], [[], 0, 0])
      assert.deepStrictEqual(missing._tag === "NotFound" ? [missing.what, missing.id] : missing._tag, ["task", "gone"])
    }),
  )
})
