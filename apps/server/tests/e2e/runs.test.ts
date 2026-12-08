import * as NodeServices from "@effect/platform-node/NodeServices"
import { SqliteClient } from "@effect/sql-sqlite-node"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Fiber, Schema, Stream } from "effect"
import { RpcClient } from "effect/rpc"
import { SqlClient } from "effect/sql"
import { ItemAdded, TaskChanged, ThreadSnapshot } from "@huntaway/contracts"
import type { Item, Task } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE } from "@huntaway/testing"
import { CliRpcs, httpRpcClientLayer } from "../../src/cli/rpc.ts"
import { socketRpcClientLayer, startServer } from "./launch.ts"

// A Claude run on a whole server, with the fake `claude` (packages/testing/bin/fake-claude) under the checkout's real
// ia-shim: a message starts a run, a second one sent while the agent works is steered into its turn, and a stop
// interrupts it. The thread is watched over the websocket until the agent's reply and the turn's result arrive. The
// fake agent sleeps a while before it answers, so that the second message and the stop come during its turn. The end
// of the run (the task's column) is plan task 2.6's; here the run's row says it was stopped.

const isSnapshot = Schema.is(ThreadSnapshot)
const isAdded = Schema.is(ItemAdded)
const isTaskEvent = Schema.is(TaskChanged)

const shim = ensureShim()

describe.skipIf(shim === null)("a Claude run on a whole server", () => {
  it.live("a message starts a run; one sent meanwhile is steered in; the reply and the turn's result arrive; a stop interrupts it", () =>
    Effect.gen(function* () {
      const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE], { HUNTAWAY_FAKE_CLAUDE_SLEEP: "3" })
      const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk" } })

      const seen = yield* Effect.gen(function* () {
        const socket = yield* RpcClient.make(CliRpcs)
        // Everything the thread gets, until the turn's result.
        const watched = yield* socket["threads.watch"]({ task_id: task.id, limit: 50 }).pipe(
          Stream.flatMap((m) => Stream.fromIterable(isSnapshot(m) ? m.items : isAdded(m) ? [m.item] : [])),
          Stream.takeUntil((item: Item) => item.type === "turn_result"),
          Stream.runCollect,
          Effect.forkChild({ startImmediately: true }),
        )
        // The board's events, until the steered message has been written to the agent's input: its run has started.
        const written = yield* socket["board.watch"]({}).pipe(
          Stream.filter((m) => isTaskEvent(m) && m.task.id === task.id && m.task.steering.some((s) => s.written)),
          Stream.take(1),
          Stream.runDrain,
          Effect.forkChild({ startImmediately: true }),
        )
        const started = yield* http["tasks.send"]({ id: task.id, text: "hello" })
        assert.isTrue(started.running)
        const steered = yield* http["tasks.send"]({ id: task.id, text: "and this too" })
        assert.deepStrictEqual(
          steered.steering.map((s) => s.text),
          ["and this too"],
        )
        assert.strictEqual(steered.queued_message, null)
        yield* Fiber.join(written)
        assert.deepStrictEqual(yield* http["tasks.stop"]({ id: task.id }), { stopped: true })
        return yield* Fiber.join(watched)
      }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)))

      const items = [...seen]
      assert.deepStrictEqual(
        items.map((i) => (i.type === "user_message" ? `user${i.steered === true ? " (steered)" : ""}: ${i.text}` : i.type)),
        ["user: hello", "user (steered): and this too", "assistant_message", "turn_result"],
      )
      // The fake agent answers what it was sent: the task's first prompt, then the steered message.
      const reply = items.find((i) => i.type === "assistant_message")
      const text = reply?.type === "assistant_message" ? reply.text : ""
      assert.isTrue(text.startsWith("Fake reply to: # S-1: Talk") && text.endsWith("hello (and to: and this too)"), text)
      const after = yield* http["tasks.get"]({ id: task.id })
      assert.deepStrictEqual([after.steering, after.queued_message, after.session_id !== null], [[], null, true])

      // The run's row: stopped, its turn's end recorded with it.
      const run = yield* Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient
        return yield* sql<{
          readonly stop: string
          readonly saw_result: number
          readonly kind: string
          readonly id: string
        }>`SELECT stop, saw_result, kind, id FROM runs WHERE task_id = ${task.id}`
      }).pipe(Effect.provide(SqliteClient.layer({ filename: `${dataDir}/board.db`, busyTimeout: "5 seconds", readonly: true })))
      assert.deepStrictEqual(
        run.map((r) => ({ stop: r.stop, saw_result: r.saw_result, kind: r.kind })),
        [{ stop: "interrupted", saw_result: 1, kind: "prompt" }],
      )
      // The run reaches the board's MCP servers on the port the server listens on, not `--port 0` (HE-7).
      const mcp = yield* FileSystem.FileSystem.pipe(Effect.flatMap((fs) => fs.readFileString(`${dataDir}/runs/${run[0]?.id ?? ""}/mcp.json`)))
      assert.include(mcp, `"http://127.0.0.1:${port}/api/mcp/`)
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live(
    "a turn that ends with only a dev server listening moves the task to In review, with the server left up for its Stop (HE-56)",
    () =>
      Effect.gen(function* () {
        const { port, token } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
        const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
        const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
        const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Serve" } })
        yield* Effect.gen(function* () {
          const socket = yield* RpcClient.make(CliRpcs)
          const events = socket["board.watch"]({}).pipe(Stream.filter((m) => isTaskEvent(m) && m.task.id === task.id))
          // The agent starts a dev server and ends its turn; the board ends its run, and the server is found by its port.
          const reviewed = yield* events.pipe(
            Stream.filter((m) => isTaskEvent(m) && m.task.status === "in_review" && !m.task.running && m.task.servers.length > 0),
            Stream.take(1),
            Stream.runCollect,
            Effect.forkChild({ startImmediately: true }),
          )
          yield* http["tasks.send"]({ id: task.id, text: "start it: fake-dev-server" })
          const [seen] = [...(yield* Fiber.join(reviewed).pipe(Effect.timeout("60 seconds")))]
          const server = seen !== undefined && isTaskEvent(seen) ? seen.task.servers[0] : undefined
          assert.isDefined(server)
          assert.strictEqual(server?.detached, true)
          // The banner's Stop ends it.
          const gone = yield* events.pipe(
            Stream.filter((m) => isTaskEvent(m) && m.task.servers.length === 0),
            Stream.take(1),
            Stream.runDrain,
            Effect.forkChild({ startImmediately: true }),
          )
          yield* http["tasks.stopServer"]({ id: task.id, port: server?.port ?? 0 })
          yield* Fiber.join(gone).pipe(Effect.timeout("30 seconds"))
        }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)))
        const after = yield* http["tasks.get"]({ id: task.id })
        assert.deepStrictEqual([after.status, after.attention_reason], ["in_review", null])
      }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
    120_000,
  )

  it.live(
    "the assistant's brief is kept as its agent's turn writes it, and served (6.7)",
    () =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        // The fake agent makes its tool calls, then holds halfway through its reply until this file exists.
        const hold = `${yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-e2e-hold-" })}/go`
        const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE], { HUNTAWAY_FAKE_CLAUDE_STREAM_HOLD: hold })
        const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
        const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
        const assistant = yield* http["assistant.get"]({ profile_id: profile.id })
        const dir = `${dataDir}/assistants/${assistant.id}`
        const brief = http["tasks.document"]({ id: assistant.id, label: "brief" })
        assert.deepInclude(yield* brief, { file: `${dir}/brief.html`, versions: [], version: null, content: null, items: [] })
        yield* Effect.gen(function* () {
          const socket = yield* RpcClient.make(CliRpcs)
          const until = (ok: (t: Task) => boolean) =>
            socket["board.watch"]({}).pipe(
              Stream.filter((m) => isTaskEvent(m) && m.task.id === assistant.id && ok(m.task)),
              Stream.take(1),
              Stream.runDrain,
              Effect.timeout("60 seconds"),
              Effect.forkChild({ startImmediately: true }),
            )
          // The page its agent has written by a tool call's end: the day's version, still open.
          const followed = yield* until((t) => t.document_at !== null)
          yield* fs.writeFileString(`${dir}/brief.html`, "<h1>Half of it</h1>")
          yield* http["assistant.send"]({ profile_id: profile.id, text: "fake-subagent" })
          yield* Fiber.join(followed)
          const during = yield* brief
          assert.deepStrictEqual([during.version, during.content, during.versions.map((v) => v.open)], [1, "<h1>Half of it</h1>", [true]])
          // The rest, by the turn's end: the same version, closed, with its items.
          const ended = yield* until((t) => !t.running)
          yield* fs.writeFileString(`${dir}/brief.html`, "<h1>All of it</h1>")
          yield* fs.writeFileString(`${dir}/brief.json`, `[{"kind": "mail", "topic": "Newsletters", "title": "This week in gardening"}]`)
          yield* fs.writeFileString(hold, "")
          yield* fs.writeFileString(`${hold}.done`, "")
          yield* Fiber.join(ended)
        }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)))
        const after = yield* brief
        assert.deepStrictEqual([after.version, after.content, after.versions.map((v) => v.open)], [1, "<h1>All of it</h1>", [false]])
        assert.deepStrictEqual(after.items, [{ kind: "mail", topic: "Newsletters", title: "This week in gardening" }])
      }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
    120_000,
  )
})
