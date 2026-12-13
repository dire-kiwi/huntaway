import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Stream } from "effect"
import { ensureShim, FAKE_CLAUDE } from "@huntaway/testing"
import { httpClient, itLive, queryDb, startServer, streamItems, waitTask, withSocket } from "./helpers.ts"

const shim = ensureShim()

describe.skipIf(shim === null)("a Claude run on a whole server", () => {
  itLive(
    "a message starts a run; one sent meanwhile is steered in; the reply and the turn's result arrive; a stop interrupts it",
    Effect.gen(function* () {
      const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE], { HUNTAWAY_FAKE_CLAUDE_SLEEP: "3" })
      const http = yield* httpClient(port, token)
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk" } })

      const seen = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const watched = yield* streamItems(socket, task.id).pipe(
            Stream.takeUntil((i) => i.type === "turn_result"),
            Stream.runCollect,
            Effect.forkChild({ startImmediately: true }),
          )
          const written = yield* waitTask(socket, (t) => t.id === task.id && t.steering.some((s) => s.written))
          assert.isTrue((yield* http["tasks.send"]({ id: task.id, text: "hello" })).running)
          const steered = yield* http["tasks.send"]({ id: task.id, text: "and this too" })
          assert.deepStrictEqual([steered.steering.map((s) => s.text), steered.queued_message], [["and this too"], null])
          yield* Fiber.join(written)
          assert.deepStrictEqual(yield* http["tasks.stop"]({ id: task.id }), { stopped: true })
          return yield* Fiber.join(watched)
        }),
      )

      const items = [...seen]
      assert.deepStrictEqual(
        items.map((i) => (i.type === "user_message" ? `user${i.steered === true ? " (steered)" : ""}: ${i.text}` : i.type)),
        ["user: hello", "user (steered): and this too", "assistant_message", "turn_result"],
      )
      const reply = items.find((i) => i.type === "assistant_message")
      const text = reply?.type === "assistant_message" ? reply.text : ""
      assert.isTrue(text.startsWith("Fake reply to: # S-1: Talk") && text.endsWith("hello (and to: and this too)"), text)
      const after = yield* http["tasks.get"]({ id: task.id })
      assert.deepStrictEqual([after.steering, after.queued_message, after.session_id !== null], [[], null, true])

      const run = yield* queryDb(
        dataDir,
        (sql) =>
          sql<{
            readonly stop: string
            readonly saw_result: number
            readonly kind: string
            readonly id: string
          }>`SELECT stop, saw_result, kind, id FROM runs WHERE task_id = ${task.id}`,
        true,
      )
      assert.deepStrictEqual(
        run.map((r) => ({ stop: r.stop, saw_result: r.saw_result, kind: r.kind })),
        [{ stop: "interrupted", saw_result: 1, kind: "prompt" }],
      )
      const mcp = yield* FileSystem.FileSystem.pipe(Effect.flatMap((fs) => fs.readFileString(`${dataDir}/runs/${run[0]?.id ?? ""}/mcp.json`)))
      assert.include(mcp, `"http://127.0.0.1:${port}/api/mcp/`)
    }),
  )

  itLive(
    "a turn that ends with only a dev server listening moves the task to In review, with the server left up for its Stop (HE-56)",
    Effect.gen(function* () {
      const { port, token } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
      const http = yield* httpClient(port, token)
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Serve" } })
      yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const reviewed = yield* waitTask(socket, (t) => t.id === task.id && t.status === "in_review" && !t.running && t.servers.length > 0)
          yield* http["tasks.send"]({ id: task.id, text: "start it: fake-dev-server" })
          const server = (yield* Fiber.join(reviewed).pipe(Effect.timeout("60 seconds"))).servers[0]
          assert.isDefined(server)
          assert.strictEqual(server?.detached, true)
          const gone = yield* waitTask(socket, (t) => t.id === task.id && t.servers.length === 0)
          yield* http["tasks.stopServer"]({ id: task.id, port: server?.port ?? 0 })
          yield* Fiber.join(gone).pipe(Effect.timeout("30 seconds"))
        }),
      )
      const after = yield* http["tasks.get"]({ id: task.id })
      assert.deepStrictEqual([after.status, after.attention_reason], ["in_review", null])
    }),
    120_000,
  )
})
