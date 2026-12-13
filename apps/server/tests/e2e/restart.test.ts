import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Stream } from "effect"
import type { Item, TaskId } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE } from "@huntaway/testing"
import { e2eDataDir, httpClient, itLive, queryDb, startServer, streamItems, waitTask, withSocket } from "./helpers.ts"

const shim = ensureShim()
const server = (dataDir: string, sleep: string) => startServer(["--claude-bin", FAKE_CLAUDE], { HUNTAWAY_FAKE_CLAUDE_SLEEP: sleep }, dataDir)

const startRun = (port: number, token: string) =>
  Effect.gen(function* () {
    const http = yield* httpClient(port, token)
    const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
    const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk" } })
    yield* withSocket(port, token, (socket) =>
      Effect.gen(function* () {
        const written = yield* waitTask(socket, (t) => t.id === task.id && t.steering.some((s) => s.written))
        yield* http["tasks.send"]({ id: task.id, text: "hello" })
        yield* http["tasks.send"]({ id: task.id, text: "and this too" })
        yield* Fiber.join(written)
      }),
    )
    return task.id
  })

const untilEnded = (port: number, token: string, id: TaskId) =>
  withSocket(port, token, (socket) =>
    Effect.gen(function* () {
      const column = yield* waitTask(socket, (t) => t.id === id && !t.running)
      const items = yield* streamItems(socket, id).pipe(
        Stream.takeUntil((item) => item.type === "turn_result"),
        Stream.runCollect,
      )
      const now = yield* (yield* httpClient(port, token))["tasks.get"]({ id })
      return { items: [...items], task: now.running ? yield* Fiber.join(column) : now }
    }),
  )

const summary = (items: ReadonlyArray<Item>) =>
  items.map((i) => (i.type === "user_message" ? `user${i.steered === true ? " (steered)" : ""}: ${i.text}` : i.type))

const EXPECTED = ["user: hello", "user (steered): and this too", "assistant_message", "turn_result"]

describe.skipIf(shim === null)("restarts under a running agent", () => {
  itLive(
    "the next server adopts the run, follows it on, and ends it in its column",
    Effect.gen(function* () {
      const dataDir = yield* e2eDataDir
      const { id, token } = yield* Effect.scoped(
        Effect.gen(function* () {
          const first = yield* server(dataDir, "4")
          return { id: yield* startRun(first.port, first.token), token: first.token }
        }),
      )
      const second = yield* server(dataDir, "4")
      assert.strictEqual(second.token, token)
      const { items, task } = yield* untilEnded(second.port, second.token, id)
      assert.deepStrictEqual(summary(items), EXPECTED)
      assert.deepStrictEqual([task.running, task.status, task.steering, task.queued_message], [false, "in_review", [], null])
    }),
  )

  itLive(
    "after a power cut, the run's output is applied again from the offset the database kept, adding nothing twice",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dataDir = yield* e2eDataDir
      const copy = `${dataDir}/board-before.db`
      const id = yield* Effect.scoped(
        Effect.gen(function* () {
          const first = yield* server(dataDir, "2")
          const started = yield* startRun(first.port, first.token)
          yield* queryDb(dataDir, (sql) => sql`VACUUM INTO ${copy}`)
          const { items } = yield* untilEnded(first.port, first.token, started)
          assert.deepStrictEqual(summary(items), EXPECTED)
          return started
        }),
      )
      for (const file of ["board.db-wal", "board.db-shm"]) yield* fs.remove(`${dataDir}/${file}`, { force: true })
      yield* fs.rename(copy, `${dataDir}/board.db`)
      const second = yield* server(dataDir, "2")
      const { items, task } = yield* untilEnded(second.port, second.token, id)
      assert.deepStrictEqual(summary(items), EXPECTED)
      assert.deepStrictEqual([task.running, task.status], [false, "in_review"])
    }),
  )
})
